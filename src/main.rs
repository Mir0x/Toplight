//! Toplight : une encoche façon iPhone X–14 en haut de l'écran principal.
//! Fermée : app en cours, heure, casque, barres de fréquence.
//! Survol : lecteur avec pochette, AirPods, dépôt de fichiers vers Blip.
//!
//! Sobriété : aucune scrutation. Le fil de fond dort jusqu'aux événements
//! système, l'horloge se réveille une fois par minute, la capture audio ne
//! tourne que pendant la lecture, et fermée la fenêtre se réduit à l'encoche.

#![windows_subsystem = "windows"]

mod airpods;
mod audio;
mod blip;
mod clip;
mod config;
mod drop;
mod iconart;
mod image;
mod media;
mod pods3d;
mod procs;
mod render;
mod tray;
mod worker;

use audio::{Levels, VisCmd, BARS};
use config::{Config, ThemeMode};
use media::{AppKind, MediaCmd};
use render::{DropState, Hit, Renderer, View, BLUR, DARK, LIGHT, W_CLOSED};
use std::{
    cell::RefCell,
    sync::{atomic::{AtomicU32, Ordering}, mpsc::Sender, Arc, Mutex},
    time::Instant,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{DataExchange::AddClipboardFormatListener, LibraryLoader::*, Ole::*, SystemInformation::GetLocalTime, Threading::CreateMutexW},
        UI::{Accessibility::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};
use worker::{Cmd, Shared};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_DATA: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const WM_APP_BLIP: u32 = WM_APP + 3;
const WM_APP_VIS: u32 = WM_APP + 4;
const WM_APP_BAR: u32 = WM_APP + 5;

const T_ANIM: usize = 1;
const T_DWELL: usize = 2;
const T_COLLAPSE: usize = 3;
const T_CLOCK: usize = 4;
const T_DROP_RESET: usize = 5;
const T_GRAB: usize = 6;

const ID_VISIBLE: u32 = 10;
const ID_THEME_AUTO: u32 = 11;
const ID_THEME_DARK: u32 = 12;
const ID_THEME_LIGHT: u32 = 13;
const ID_AUTOSTART: u32 = 14;
const ID_FULLSCREEN: u32 = 15;
const ID_THEME_BLUR: u32 = 16;
const ID_QUIT: u32 = 99;

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Actions qui peuvent relancer une boucle de messages : exécutées hors emprunt de l'état.
enum Action {
    None,
    Menu,
    Open(&'static str),
    Focus(u32, Option<&'static str>),
    OpenBlip,
}

/// Ressort critique (aucun rebond).
#[derive(Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
    target: f32,
}

impl Spring {
    fn new(x: f32) -> Self {
        Self { x, v: 0.0, target: x }
    }
    /// Avance d'un pas ; renvoie `true` une fois au repos.
    fn step(&mut self, dt: f32, omega: f32, tol: f32) -> bool {
        let a = omega * omega * (self.target - self.x) - 2.0 * omega * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
        if (self.target - self.x).abs() < tol && self.v.abs() < tol * 10.0 {
            self.x = self.target;
            self.v = 0.0;
            return true;
        }
        false
    }
    fn snap(&mut self) {
        self.x = self.target;
        self.v = 0.0;
    }
}

struct App {
    hwnd: HWND,
    renderer: Renderer,
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Cmd>,
    vis_tx: Sender<VisCmd>,
    levels: Levels,
    vis_running: Option<Option<u32>>,
    scale: f32,
    origin: (i32, i32),
    win_dx: i32,
    open: Spring,
    /// Survol de la carte AirPods (0..1).
    pods_h: Spring,
    /// Apparition du survol de l'élément sous le pointeur (0..1).
    hover_s: Spring,
    /// Enfoncement de `press_hit` (0..1) : monte au clic, redescend au relâché.
    press_s: Spring,
    press_hit: Option<Hit>,
    /// Arrivée d'un nouveau morceau (0..1).
    track_s: Spring,
    track: String,
    last_tick: Instant,
    animating: bool,
    hovered: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    dwell: bool,
    drag_over: bool,
    drop: DropState,
    dark: bool,
    fullscreen: bool,
    shown: bool,
    reduce_motion: bool,
    time: String,
    clips: Vec<String>,
    /// Liste du presse-papiers affichée à la place des cartes.
    clip_view: bool,
}

fn reduce_motion() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    !on.as_bool()
}

/// Menus contextuels clairs ou sombres selon le thème (uxtheme, ordinaux 135/136 non documentés).
fn set_menu_theme(dark: bool) {
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(lib, PCSTR(135 as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(if dark { 2 } else { 3 });
        }
        if let Some(f) = GetProcAddress(lib, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

fn primary_monitor() -> (RECT, f32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (mi.rcMonitor, dx as f32 / 96.0)
    }
}

fn now_hm() -> (String, u32) {
    let t = unsafe { GetLocalTime() };
    (format!("{:02}:{:02}", t.wHour, t.wMinute), (60 - t.wSecond as u32) * 1000 - t.wMilliseconds as u32)
}

impl App {
    fn blur(&self) -> bool {
        self.cfg.theme == ThemeMode::Blur
    }

    /// Thème Flou : recapture l'écran derrière l'encoche (la fenêtre est exclue des captures).
    fn grab(&mut self) {
        if self.blur() && self.shown {
            self.renderer.grab(self.origin);
            self.render();
        }
    }
    fn palette(&self) -> &'static render::Palette {
        match self.cfg.theme {
            ThemeMode::Blur => &BLUR,
            _ if self.dark => &DARK,
            _ => &LIGHT,
        }
    }

    fn refresh_theme(&mut self) {
        self.dark = match self.cfg.theme {
            ThemeMode::Auto => config::apps_dark(),
            ThemeMode::Dark | ThemeMode::Blur => true,
            ThemeMode::Light => false,
        };
        set_menu_theme(self.dark);
        // Flou : l'encoche doit être absente de sa propre capture d'arrière-plan.
        // Effet de bord : elle n'apparaît pas non plus sur les captures d'écran.
        unsafe {
            let _ = SetWindowDisplayAffinity(self.hwnd, WINDOW_DISPLAY_AFFINITY(if self.blur() { 0x11 } else { 0 }));
        }
        self.grab();
    }

    fn place(&mut self) {
        let (rc, scale) = primary_monitor();
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            let _ = self.renderer.resize(scale);
        }
        self.origin = (rc.left + (rc.right - rc.left - self.renderer.w_px) / 2, rc.top);
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn render(&mut self) {
        if !self.shown {
            return;
        }
        let s = self.shared.lock().unwrap();
        let view = View {
            p: self.open.x.clamp(0.0, 1.0),
            cw: W_CLOSED,
            pal: self.palette(),
            media: &s.media,
            pods: &s.pods,
            buds: s.buds,
            pods_hover: self.pods_h.x.clamp(0.0, 1.0),
            headphones: s.headphones,
            // À l'arrêt, barres au repos (la capture peut avoir laissé les derniers niveaux).
            levels: if s.media.playing { *self.levels.lock().unwrap() } else { [0.0; BARS] },
            time: &self.time,
            hovered: self.hovered,
            drop: if self.drag_over { DropState::Over } else { self.drop },
            clips: &self.clips,
            clip_view: self.clip_view,
            hover_t: self.hover_s.x.clamp(0.0, 1.0),
            press: self.press_hit.map(|h| (h, self.press_s.x.clamp(0.0, 1.0))),
            track_t: self.track_s.x.clamp(0.0, 1.0),
        };
        // Fermée et immobile : on ne rend que la surface de l'encoche.
        let compact = self.open.x <= 0.0 && self.open.target <= 0.0;
        let dx = self.renderer.present(self.hwnd, self.origin, &view, compact);
        drop(s);
        if let Ok(dx) = dx {
            self.win_dx = dx;
        }
    }

    fn apply_visibility(&mut self) {
        let show = self.cfg.visible && !(self.cfg.hide_fullscreen && self.fullscreen);
        if show != self.shown {
            self.shown = show;
            unsafe {
                if show {
                    self.grab();
                    self.render();
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                } else {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                    self.open = Spring::new(0.0);
                }
            }
        }
        self.sync_vis();
    }

    /// La capture audio ne tourne que si quelque chose joue et que l'encoche est visible.
    fn sync_vis(&mut self) {
        let (playing, pid, app) = {
            let s = self.shared.lock().unwrap();
            (s.media.playing, s.media.pid, s.media.app)
        };
        let want = (self.shown && playing).then(|| if app == AppKind::None { None } else { pid });
        if want != self.vis_running {
            let _ = self.vis_tx.send(match want {
                Some(pid) => VisCmd::Start(pid),
                None => VisCmd::Stop,
            });
            self.vis_running = want;
        }
    }

    fn animate(&mut self) {
        if self.reduce_motion {
            for s in [&mut self.open, &mut self.pods_h, &mut self.hover_s, &mut self.press_s, &mut self.track_s] {
                s.snap();
            }
            self.render();
            return;
        }
        if !self.animating {
            self.animating = true;
            self.last_tick = Instant::now();
            unsafe {
                SetTimer(self.hwnd, T_ANIM, 15, None);
            }
        }
    }

    fn set_open(&mut self, t: f32) {
        if self.open.target == t {
            return;
        }
        self.open.target = t;
        if t > 0.5 {
            let _ = self.tx.send(Cmd::Opened);
            self.grab();
        } else {
            self.hovered = None;
            self.pods_h.target = 0.0;
            self.clip_view = false;
        }
        self.animate();
    }

    fn set_hovered(&mut self, h: Option<Hit>) {
        if h == self.hovered {
            return;
        }
        self.hovered = h;
        self.pods_h.target = if h == Some(Hit::AirPods) { 1.0 } else { 0.0 };
        // Le survol de chaque élément apparaît en fondu, depuis zéro.
        self.hover_s = Spring { target: 1.0, ..Spring::new(0.0) };
        self.animate();
        self.render();
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.034);
        self.last_tick = now;
        // Pas de court-circuit : chaque ressort avance à chaque image.
        let rest = [
            self.open.step(dt, 20.0, 0.002),
            self.pods_h.step(dt, 22.0, 0.002),
            self.hover_s.step(dt, 30.0, 0.002),
            self.press_s.step(dt, 40.0, 0.002),
            self.track_s.step(dt, 14.0, 0.002),
        ];
        if rest.iter().all(|&r| r) {
            self.animating = false;
            unsafe {
                let _ = KillTimer(self.hwnd, T_ANIM);
            }
        }
        self.render();
    }

    fn logical(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as i16 as i32 + self.win_dx;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
        (x as f32 / self.scale, y as f32 / self.scale)
    }

    /// Élément sous le pointeur, seulement une fois l'encoche ouverte.
    fn hit_at(&self, lp: LPARAM) -> Option<Hit> {
        let (x, y) = self.logical(lp);
        if self.open.x > 0.9 { render::hit(x, y, self.clips.len(), self.clip_view) } else { None }
    }

    fn cursor_inside(&self) -> bool {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let x = (pt.x - self.origin.0) as f32 / self.scale;
        let y = (pt.y - self.origin.1) as f32 / self.scale;
        render::inside(self.open.x.max(self.open.target), W_CLOSED, x, y)
    }

    fn on_move(&mut self, lp: LPARAM) {
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.tracking = true;
        }
        unsafe {
            let _ = KillTimer(self.hwnd, T_COLLAPSE);
        }
        if self.open.target < 0.5 {
            // Petite attente : on n'ouvre pas quand le pointeur ne fait que passer.
            if !self.dwell {
                self.dwell = true;
                unsafe {
                    SetTimer(self.hwnd, T_DWELL, 120, None);
                }
            }
            return;
        }
        let h = self.hit_at(lp);
        self.set_hovered(h);
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        self.set_hovered(None);
        if !self.drag_over {
            unsafe {
                SetTimer(self.hwnd, T_COLLAPSE, 300, None);
            }
        }
    }

    fn on_click(&mut self, lp: LPARAM) -> Action {
        self.press_s.target = 0.0;
        self.animate();
        let h = self.hit_at(lp);
        if h.is_none() || h != self.pressed.take() {
            return Action::None;
        }
        let (has_session, app, pid) = {
            let s = self.shared.lock().unwrap();
            (s.media.has_session, s.media.app, s.media.pid)
        };
        let send = |c: MediaCmd| {
            let _ = self.tx.send(Cmd::Media(c));
            Action::None
        };
        match h.unwrap() {
            Hit::Gear => Action::Menu,
            Hit::Prev => send(MediaCmd::Prev),
            Hit::Next => send(MediaCmd::Next),
            Hit::Play if has_session => send(MediaCmd::PlayPause),
            Hit::Play => Action::Open("spotify:"),
            Hit::Player => match (app, pid) {
                (AppKind::Spotify, _) | (AppKind::None, _) => Action::Open("spotify:"),
                (AppKind::YouTube, Some(p)) => Action::Focus(p, Some("YouTube")),
                (_, Some(p)) => Action::Focus(p, None),
                _ => Action::None,
            },
            Hit::AirPods => Action::Open("ms-settings:bluetooth"),
            Hit::Drop => Action::OpenBlip,
            Hit::Clip => {
                self.clip_view = !self.clip_view;
                self.render();
                Action::None
            }
            Hit::ClipRow(i) => {
                if let Some(s) = self.clips.get(i).cloned() {
                    let _ = clip::write(self.hwnd, &s);
                }
                self.clip_view = false;
                self.render();
                Action::None
            }
        }
    }

    fn on_timer(&mut self, id: usize) {
        unsafe {
            if id != T_ANIM {
                let _ = KillTimer(self.hwnd, id);
            }
        }
        match id {
            T_ANIM => self.tick(),
            T_DWELL => {
                self.dwell = false;
                if self.cursor_inside() {
                    self.set_open(1.0);
                }
            }
            T_COLLAPSE => {
                if !self.drag_over && !self.cursor_inside() {
                    self.set_open(0.0);
                }
            }
            T_CLOCK => {
                self.tick_clock();
                self.grab();
            }
            T_GRAB => {
                if self.shown {
                    let _ = unsafe { SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
                }
                self.grab();
            }
            T_DROP_RESET => {
                self.drop = DropState::Idle;
                self.render();
                if !self.cursor_inside() {
                    self.set_open(0.0);
                }
            }
            _ => {}
        }
    }

    /// Une seule réveil par minute, calé sur le changement de minute.
    fn tick_clock(&mut self) {
        let (t, ms) = now_hm();
        if t != self.time {
            self.time = t;
            self.render();
        }
        unsafe {
            SetTimer(self.hwnd, T_CLOCK, ms + 30, None);
        }
    }

    fn on_data(&mut self) {
        let pods = {
            let s = self.shared.lock().unwrap();
            (s.pods.connected && s.pods.name != self.cfg.last_pods).then(|| s.pods.name.clone())
        };
        if let Some(name) = pods {
            self.cfg.last_pods = name;
            self.cfg.save();
        }
        // Nouveau morceau : pochette et titres arrivent en fondu glissé.
        let track = {
            let m = &self.shared.lock().unwrap().media;
            format!("{}\n{}", m.title, m.artist)
        };
        if track != self.track {
            let first = self.track.is_empty();
            self.track = track;
            // Fermée, le lecteur n'est pas visible : rien à animer.
            if !first && self.open.target > 0.5 {
                self.track_s = Spring { target: 1.0, ..Spring::new(0.0) };
                self.animate();
            }
        }
        self.sync_vis();
        self.render();
    }

    fn apply_menu(&mut self, id: u32) -> bool {
        match id {
            ID_VISIBLE => self.cfg.visible = !self.cfg.visible,
            ID_THEME_AUTO => self.cfg.theme = ThemeMode::Auto,
            ID_THEME_DARK => self.cfg.theme = ThemeMode::Dark,
            ID_THEME_LIGHT => self.cfg.theme = ThemeMode::Light,
            ID_THEME_BLUR => self.cfg.theme = ThemeMode::Blur,
            ID_AUTOSTART => config::set_autostart(!config::autostart_enabled()),
            ID_FULLSCREEN => self.cfg.hide_fullscreen = !self.cfg.hide_fullscreen,
            ID_QUIT => return false,
            _ => return true,
        }
        self.cfg.save();
        self.refresh_theme();
        self.apply_visibility();
        self.render();
        true
    }
}

fn show_menu(hwnd: HWND) {
    let Some(cfg) = with_app(|a| a.cfg.clone()) else { return };
    let autostart = config::autostart_enabled();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let Ok(theme) = CreatePopupMenu() else { return };
        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(theme, check(cfg.theme == ThemeMode::Auto), ID_THEME_AUTO as usize, w!("Automatique"));
        let _ = AppendMenuW(theme, check(cfg.theme == ThemeMode::Dark), ID_THEME_DARK as usize, w!("Sombre"));
        let _ = AppendMenuW(theme, check(cfg.theme == ThemeMode::Light), ID_THEME_LIGHT as usize, w!("Clair"));
        let _ = AppendMenuW(theme, check(cfg.theme == ThemeMode::Blur), ID_THEME_BLUR as usize, w!("Flou"));

        let _ = AppendMenuW(menu, check(cfg.visible), ID_VISIBLE as usize, w!("Afficher l'encoche"));
        let _ = AppendMenuW(menu, MF_POPUP, theme.0 as usize, w!("Thème"));
        let _ = AppendMenuW(menu, check(cfg.hide_fullscreen), ID_FULLSCREEN as usize, w!("Masquer en plein écran"));
        let _ = AppendMenuW(menu, check(autostart), ID_AUTOSTART as usize, w!("Lancer au démarrage"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT as usize, w!("Quitter Toplight"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None).0 as u32;
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        if id != 0 && with_app(|a| a.apply_menu(id)) == Some(false) {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn run(action: Action) {
    match action {
        Action::None => {}
        Action::Menu => {}
        Action::OpenBlip => blip::open(),
        Action::Focus(pid, needle) => {
            if let Some(w) = procs::find_window(pid, needle).or_else(|| procs::find_window(pid, None)) {
                procs::focus(w);
            }
        }
        Action::Open(uri) => unsafe {
            let r = ShellExecuteW(None, w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL);
            if r.0 as isize <= 32 && uri == "spotify:" {
                ShellExecuteW(None, w!("open"), w!("https://open.spotify.com"), None, None, SW_SHOWNORMAL);
            }
        },
    }
}

pub fn on_drag(over: bool) {
    with_app(|a| {
        a.drag_over = over;
        if over {
            a.drop = DropState::Idle;
            a.set_open(1.0);
        } else {
            unsafe {
                SetTimer(a.hwnd, T_COLLAPSE, 300, None);
            }
        }
        a.render();
    });
}

pub fn on_drop(files: Vec<String>) {
    with_app(|a| {
        a.drop = DropState::Sending;
        a.render();
        blip::send(files, a.hwnd.0 as isize, WM_APP_BLIP);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tb = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tb != 0 && msg == tb {
        tray::add(hwnd, WM_APP_TRAY, config::taskbar_dark());
        // Explorer (ou un mod Windhawk) vient de recréer la barre : on repasse devant.
        unsafe {
            SetTimer(hwnd, T_GRAB, 1500, None);
        }
        return LRESULT(0);
    }
    match msg {
        WM_MOUSEMOVE => {
            with_app(|a| a.on_move(lp));
        }
        WM_MOUSELEAVE => {
            with_app(|a| a.on_leave());
        }
        WM_LBUTTONDOWN => {
            with_app(|a| {
                a.pressed = a.hit_at(lp);
                if a.pressed.is_some() {
                    a.press_hit = a.pressed;
                    a.press_s.target = 1.0;
                    a.animate();
                }
            });
        }
        WM_LBUTTONUP => match with_app(|a| a.on_click(lp)).unwrap_or(Action::None) {
            Action::Menu => show_menu(hwnd),
            a => run(a),
        },
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            with_app(|a| a.on_timer(wp.0));
        }
        WM_APP_DATA => {
            with_app(|a| a.on_data());
        }
        WM_CLIPBOARDUPDATE => {
            with_app(|a| {
                if let Some(s) = clip::read(hwnd) {
                    clip::push(&mut a.clips, s);
                    a.render();
                }
            });
        }
        WM_APP_VIS => {
            with_app(|a| a.render());
        }
        WM_APP_BLIP => {
            with_app(|a| {
                a.drop = if wp.0 != 0 { DropState::Sent } else { DropState::Failed };
                a.render();
                SetTimer(hwnd, T_DROP_RESET, 2200, None);
            });
        }
        // Notification de barre d'application : une app passe en plein écran ou en sort.
        WM_APP_BAR => {
            if wp.0 as u32 == ABN_FULLSCREENAPP {
                with_app(|a| {
                    a.fullscreen = lp.0 != 0;
                    a.apply_visibility();
                });
            }
        }
        WM_APP_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => {
                with_app(|a| a.apply_menu(ID_VISIBLE));
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
            _ => {}
        },
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            with_app(|a| {
                a.reduce_motion = reduce_motion();
                a.refresh_theme();
                a.render();
            });
            tray::set_icon(hwnd, config::taskbar_dark());
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with_app(|a| {
                a.place();
                a.render();
                a.grab();
            });
        }
        // Réveil après veille : l'heure a changé.
        WM_POWERBROADCAST => {
            with_app(|a| a.tick_clock());
            return LRESULT(1);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Une autre fenêtre passe au premier plan : ce qui est derrière l'encoche a sans doute changé.
// shortcut: un contenu qui bouge sans changement de fenêtre active (vidéo, défilement) n'est
// repris qu'à l'ouverture ou à la minute suivante ; passer à Windows.Graphics.Capture si gênant.
unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    // L'explorateur remet la barre des tâches au premier plan quand elle s'active ;
    // une barre placée en haut (Windhawk) recouvrirait alors l'encoche et sa souris.
    // On laisse la fenêtre finir d'apparaître, puis on repasse devant.
    with_app(|a| {
        SetTimer(a.hwnd, T_GRAB, 350, None);
    });
}

fn appbar(hwnd: HWND, msg: u32) {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APP_BAR,
        ..Default::default()
    };
    unsafe {
        SHAppBarMessage(msg, &mut abd);
    }
}

fn main() -> Result<()> {
    unsafe {
        let _guard = CreateMutexW(None, true, w!("Local\\Toplight.SingleInstance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        let (cfg, first_run) = Config::load();
        config::register_startup_entry(first_run);

        let hinst = GetModuleHandleW(None)?;
        let class = w!("ToplightWindow");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!("Toplight"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst,
            None,
        )?;

        let (_, scale) = primary_monitor();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let levels: Levels = Arc::new(Mutex::new([0.0; BARS]));
        let tx = worker::spawn(hwnd.0 as isize, WM_APP_DATA, shared.clone(), cfg.last_pods.clone());
        let vis_tx = audio::spawn(hwnd.0 as isize, WM_APP_VIS, levels.clone());

        let mut app = App {
            hwnd,
            renderer: Renderer::new(scale)?,
            cfg,
            shared,
            tx,
            vis_tx,
            levels,
            vis_running: None,
            scale,
            origin: (0, 0),
            win_dx: 0,
            open: Spring::new(0.0),
            pods_h: Spring::new(0.0),
            hover_s: Spring::new(1.0),
            press_s: Spring::new(0.0),
            press_hit: None,
            track_s: Spring::new(1.0),
            track: String::new(),
            last_tick: Instant::now(),
            animating: false,
            hovered: None,
            pressed: None,
            tracking: false,
            dwell: false,
            drag_over: false,
            drop: DropState::Idle,
            dark: true,
            fullscreen: false,
            shown: false,
            reduce_motion: reduce_motion(),
            time: now_hm().0,
            clips: Vec::new(),
            clip_view: false,
        };
        app.refresh_theme();
        app.place();
        APP.with(|c| *c.borrow_mut() = Some(app));
        with_app(|a| {
            a.apply_visibility();
            a.tick_clock();
        });

        let target: IDropTarget = drop::Target::default().into();
        RegisterDragDrop(hwnd, &target)?;
        tray::add(hwnd, WM_APP_TRAY, config::taskbar_dark());
        appbar(hwnd, ABM_NEW);
        let _ = AddClipboardFormatListener(hwnd);
        let hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = UnhookWinEvent(hook);
        appbar(hwnd, ABM_REMOVE);
        let _ = RevokeDragDrop(hwnd);
        tray::remove(hwnd);
        APP.with(|c| c.borrow_mut().take());
        OleUninitialize();
        Ok(())
    }
}
