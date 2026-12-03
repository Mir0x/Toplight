//! Son : barres de fréquence de l'app qui joue, et détection d'un casque.
//!
//! La capture utilise le « process loopback » de Windows : on n'écoute que le
//! son émis par l'app en cours (et ses sous-processus), pas le reste du système.
//! Le fil de capture ne tourne que pendant la lecture, l'encoche visible.

use std::{
    f32::consts::PI,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};
use windows::{
    core::{implement, w, Interface, IUnknown, Result, HRESULT, PCWSTR, PROPVARIANT},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Media::Audio::*,
        System::Com::*,
        UI::Shell::PropertiesSystem::PROPERTYKEY,
        UI::WindowsAndMessaging::PostMessageW,
    },
};

pub const BARS: usize = 5;
pub type Levels = Arc<Mutex<[f32; BARS]>>;

pub enum VisCmd {
    /// Écouter ce processus (ou tout le système si `None`).
    Start(Option<u32>),
    Stop,
}

// ── Activation asynchrone de l'interface de capture par processus ───────────

#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Done(Mutex<Option<mpsc::Sender<()>>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _op: Option<&IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(());
        }
        Ok(())
    }
}

impl IAgileObject_Impl for Done_Impl {}

#[repr(C)]
struct BlobVariant {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    cb: u32,
    data: *const u8,
}

unsafe fn process_client(pid: u32) -> Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let pv = BlobVariant {
        vt: 65, // VT_BLOB
        r1: 0,
        r2: 0,
        r3: 0,
        cb: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &params as *const _ as *const u8,
    };
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Done(Mutex::new(Some(tx))).into();
    let op = ActivateAudioInterfaceAsync(
        w!("VAD\\Process_Loopback"),
        &IAudioClient::IID,
        Some(&pv as *const _ as *const PROPVARIANT),
        &handler,
    )?;
    rx.recv_timeout(Duration::from_secs(3)).map_err(|_| windows::core::Error::from(HRESULT(0x80004005u32 as i32)))?;
    let mut hr = HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    op.GetActivateResult(&mut hr, &mut unk)?;
    hr.ok()?;
    unk.ok_or_else(|| windows::core::Error::from(HRESULT(0x80004005u32 as i32)))?.cast()
}

unsafe fn system_client() -> Result<IAudioClient> {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
}

/// Format natif du moteur audio Windows (48 kHz, flottant) : aucune conversion à faire.
const RATE: u32 = 48_000;

struct Capture {
    client: IAudioClient,
    cap: IAudioCaptureClient,
}

impl Capture {
    unsafe fn open(pid: Option<u32>) -> Result<Self> {
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let (client, extra) = match pid.map(|p| process_client(p)) {
            Some(Ok(c)) => (c, 0),
            // Repli : tout le son du périphérique par défaut, converti au même format.
            _ => (system_client()?, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY),
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | extra, 2_000_000, 0, &fmt, None)?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok(Self { client, cap })
    }

    /// Ajoute les échantillons disponibles (mono, -1..1) à `ring`.
    unsafe fn read(&self, ring: &mut Vec<f32>) -> Result<()> {
        loop {
            if self.cap.GetNextPacketSize()? == 0 {
                return Ok(());
            }
            let mut data = std::ptr::null_mut();
            let (mut frames, mut flags) = (0u32, 0u32);
            self.cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if silent || data.is_null() {
                ring.extend(std::iter::repeat(0.0).take(frames as usize));
            } else {
                let s = std::slice::from_raw_parts(data as *const f32, frames as usize * 2);
                ring.extend(s.chunks_exact(2).map(|c| (c[0] + c[1]) * 0.5));
            }
            self.cap.ReleaseBuffer(frames)?;
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

// ── Analyse spectrale ───────────────────────────────────────────────────────

const N: usize = 1024;
const EDGES: [f32; BARS + 1] = [60.0, 200.0, 600.0, 1800.0, 5000.0, 14000.0];

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let nr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nr;
            }
        }
        len <<= 1;
    }
}

struct Analyzer {
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    smooth: [f32; BARS],
}

impl Analyzer {
    fn new() -> Self {
        let window = (0..N).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (N - 1) as f32).cos()).collect();
        Self { window, re: vec![0.0; N], im: vec![0.0; N], smooth: [0.0; BARS] }
    }

    fn run(&mut self, samples: &[f32]) -> [f32; BARS] {
        for i in 0..N {
            self.re[i] = samples[i] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im);
        let hz = RATE as f32 / N as f32;
        for b in 0..BARS {
            let lo = (EDGES[b] / hz) as usize;
            let hi = ((EDGES[b + 1] / hz) as usize).min(N / 2);
            let peak = (lo.max(1)..hi.max(lo + 2))
                .map(|k| (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt())
                .fold(0.0f32, f32::max);
            let db = 20.0 * (peak / (N as f32 / 4.0) + 1e-9).log10();
            // Les aigus portent moins d'énergie : léger rehaussement par bande.
            let level = ((db + 4.0 * b as f32 + 48.0) / 44.0).clamp(0.0, 1.0);
            let s = &mut self.smooth[b];
            *s = if level > *s { *s * 0.35 + level * 0.65 } else { *s * 0.82 };
        }
        self.smooth
    }
}

/// Fil de capture. Inactif (bloqué sur le canal) tant qu'on ne lui demande rien.
pub fn spawn(hwnd: isize, msg: u32, levels: Levels) -> mpsc::Sender<VisCmd> {
    let (tx, rx) = mpsc::channel::<VisCmd>();
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut analyzer = Analyzer::new();
        let mut next: Option<VisCmd> = None;
        loop {
            let cmd = match next.take() {
                Some(c) => c,
                None => match rx.recv() {
                    Ok(c) => c,
                    Err(_) => return,
                },
            };
            let VisCmd::Start(pid) = cmd else { continue };
            let Ok(cap) = Capture::open(pid) else { continue };
            let mut ring: Vec<f32> = Vec::with_capacity(N * 4);
            let mut quiet_frames = 0;
            loop {
                match rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(c) => {
                        next = Some(c);
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if cap.read(&mut ring).is_err() {
                    break;
                }
                if ring.len() < N {
                    continue;
                }
                let out = analyzer.run(&ring[ring.len() - N..]);
                let keep = ring.len() - N;
                ring.drain(..keep);
                // En silence, on cesse de redessiner une fois les barres retombées.
                let silent = out.iter().all(|v| *v < 0.01);
                quiet_frames = if silent { quiet_frames + 1 } else { 0 };
                if quiet_frames > 2 {
                    continue;
                }
                *levels.lock().unwrap() = out;
                let _ = PostMessageW(HWND(hwnd as _), msg, WPARAM(0), LPARAM(0));
            }
            analyzer.smooth = [0.0; BARS];
            *levels.lock().unwrap() = [0.0; BARS];
            let _ = PostMessageW(HWND(hwnd as _), msg, WPARAM(0), LPARAM(0));
        }
    });
    tx
}

// ── Casque connecté ? ───────────────────────────────────────────────────────

const PKEY_FORM_FACTOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e),
    pid: 0,
};

/// La sortie audio par défaut est-elle un casque ou des écouteurs (filaires ou Bluetooth) ?
pub fn headphones(en: &IMMDeviceEnumerator) -> bool {
    unsafe {
        let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eMultimedia) else { return false };
        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else { return false };
        let Ok(v) = store.GetValue(&PKEY_FORM_FACTOR) else { return false };
        let ff = u32::try_from(&v).unwrap_or(0);
        ff == Headphones.0 as u32 || ff == Headset.0 as u32
    }
}

/// Prévient quand la sortie audio change (branchement, AirPods connectés…) : aucune scrutation.
#[implement(IMMNotificationClient)]
pub struct DeviceWatch(pub Arc<dyn Fn() + Send + Sync>);

impl IMMNotificationClient_Impl for DeviceWatch_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        (self.0)();
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
        if flow == eRender {
            (self.0)();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

const PKEY_CONTAINER_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c),
    pid: 2,
};

/// Conteneurs d'appareil des sorties et entrées audio actives : des AirPods
/// sont « connectés » quand l'un de leurs points de terminaison audio est actif.
pub fn active_containers(en: &IMMDeviceEnumerator) -> Vec<windows::core::GUID> {
    let mut out = Vec::new();
    unsafe {
        let Ok(list) = en.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(dev) = list.Item(i) else { continue };
            let Ok(store) = dev.OpenPropertyStore(STGM_READ) else { continue };
            if let Ok(v) = store.GetValue(&PKEY_CONTAINER_ID) {
                if let Ok(g) = windows::Win32::System::Com::StructuredStorage::PropVariantToGUID(&v) {
                    out.push(g);
                }
            }
        }
    }
    out
}

pub fn enumerator() -> Option<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() }
}
