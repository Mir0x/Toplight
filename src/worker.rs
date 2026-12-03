//! Fil de fond piloté par événements : changements de lecture (SMTC) et de
//! sortie audio (MMDevice). Aucune scrutation : il dort tant que rien ne bouge.

use crate::{
    airpods::{self, PodsInfo},
    audio,
    media::{Media, MediaCmd, MediaInfo},
};
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::Devices::Bluetooth::Advertisement::BluetoothLEAdvertisementWatcher;
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Media::Audio::IMMNotificationClient,
    System::Com::{CoInitializeEx, COINIT_MULTITHREADED},
    UI::WindowsAndMessaging::PostMessageW,
};

pub enum Cmd {
    Media(MediaCmd),
    MediaChanged,
    AudioChanged,
    /// L'encoche vient de s'ouvrir.
    Opened,
}

#[derive(Default)]
pub struct Shared {
    pub media: MediaInfo,
    pub pods: PodsInfo,
    pub buds: airpods::Buds,
    pub headphones: bool,
}

pub fn spawn(
    hwnd: isize,
    msg: u32,
    shared: Arc<Mutex<Shared>>,
    mut last_pods: String,
) -> mpsc::Sender<Cmd> {
    let (tx, rx) = mpsc::channel::<Cmd>();
    let tx_out = tx.clone();
    thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let send = |c: fn() -> Cmd| {
            let tx = Mutex::new(tx.clone());
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(c());
            }) as Arc<dyn Fn() + Send + Sync>
        };
        let mut media = Media::new(send(|| Cmd::MediaChanged));
        let enumerator = audio::enumerator();
        let watch: IMMNotificationClient = audio::DeviceWatch(send(|| Cmd::AudioChanged)).into();
        if let Some(en) = &enumerator {
            unsafe {
                let _ = en.RegisterEndpointNotificationCallback(&watch);
            }
        }

        let post = || unsafe {
            let _ = PostMessageW(HWND(hwnd as _), msg, WPARAM(0), LPARAM(0));
        };
        let mut last_pods_query: Option<Instant> = None;
        let mut ble: Option<(u16, BluetoothLEAdvertisementWatcher)> = None;
        let mut followups: Vec<Instant> = Vec::new();
        let (mut do_media, mut do_audio, mut do_pods) = (true, true, true);

        loop {
            if do_media {
                let m = media.query();
                let mut s = shared.lock().unwrap();
                if s.media != m {
                    s.media = m;
                    drop(s);
                    post();
                }
            }
            if do_audio {
                let h = enumerator.as_ref().is_some_and(audio::headphones);
                let mut s = shared.lock().unwrap();
                if s.headphones != h {
                    s.headphones = h;
                    drop(s);
                    post();
                }
            }
            if do_pods {
                let active = enumerator.as_ref().map(audio::active_containers).unwrap_or_default();
                let p = airpods::query(&active, &last_pods);
                last_pods_query = Some(Instant::now());
                if p.connected {
                    last_pods = p.name.clone();
                }
                // Batteries détaillées : écoute BLE seulement tant que les AirPods sont connectés.
                let want = p.connected.then_some(p.pid);
                if want != ble.as_ref().map(|b| b.0) {
                    if let Some((_, w)) = ble.take() {
                        let _ = w.Stop();
                    }
                    shared.lock().unwrap().buds = Default::default();
                    if let Some(pid) = want {
                        let sh = shared.clone();
                        ble = airpods::watch(pid, move |b| {
                            let mut s = sh.lock().unwrap();
                            if s.buds != b {
                                s.buds = b;
                                drop(s);
                                unsafe {
                                    let _ = PostMessageW(HWND(hwnd as _), msg, WPARAM(0), LPARAM(0));
                                }
                            }
                        })
                        .map(|w| (pid, w));
                    }
                }
                let mut s = shared.lock().unwrap();
                if s.pods != p {
                    s.pods = p;
                    drop(s);
                    post();
                }
            }
            (do_media, do_audio, do_pods) = (false, false, false);

            // Attente du prochain événement. Les apps publient parfois leur nouvel
            // état un peu après l'avoir annoncé : on relit à +0,5 s et +1,5 s.
            let next = followups.first().copied();
            let first = match next {
                Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                    Ok(c) => Some(c),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                },
                None => match rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => break,
                },
            };
            let now = Instant::now();
            if first.is_none() {
                followups.retain(|t| *t > now);
                do_media = true;
                continue;
            }
            thread::sleep(Duration::from_millis(60));
            let mut sessions_dirty = false;
            for c in first.into_iter().chain(rx.try_iter()) {
                match c {
                    Cmd::Media(c) => {
                        media.command(c);
                        do_media = true;
                        followups = vec![now + Duration::from_millis(500), now + Duration::from_millis(1500)];
                    }
                    Cmd::MediaChanged => {
                        do_media = true;
                        sessions_dirty = true;
                        followups = vec![now + Duration::from_millis(500), now + Duration::from_millis(1500)];
                    }
                    Cmd::AudioChanged => {
                        do_audio = true;
                        do_pods = true;
                    }
                    Cmd::Opened => {
                        do_media = true;
                        do_pods |= last_pods_query.map_or(true, |t| t.elapsed() > Duration::from_secs(15));
                    }
                }
            }
            if sessions_dirty {
                media.resubscribe();
            }
        }

        if let Some(en) = &enumerator {
            unsafe {
                let _ = en.UnregisterEndpointNotificationCallback(&watch);
            }
        }
    });
    tx_out
}

