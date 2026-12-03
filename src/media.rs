//! Lecture en cours via les contrôles média système (SMTC) : Spotify, YouTube
//! dans un navigateur, ou toute autre app. Piloté par événements, sans scrutation.

use crate::{
    image::{self, Image},
    procs,
};
use std::sync::Arc;

/// Rappel appelé (depuis un fil système) quand la lecture change.
pub type Notify = Arc<dyn Fn() + Send + Sync>;
use windows::{
    Foundation::{EventRegistrationToken, TypedEventHandler},
    Media::Control::*,
    Storage::Streams::DataReader,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AppKind {
    #[default]
    None,
    Spotify,
    YouTube,
    Other,
}

#[derive(Clone, Default)]
pub struct MediaInfo {
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub app: AppKind,
    pub app_name: String,
    pub art: Option<Arc<Image>>,
    pub icon: Option<Arc<Image>>,
    /// Processus racine de l'app (capture audio, mise au premier plan).
    pub pid: Option<u32>,
    /// (position s, durée s, instant de la position en s Unix).
    pub timeline: Option<(f64, f64, f64)>,
}

impl MediaInfo {
    /// Avancement du morceau 0..1, extrapolé depuis la dernière position publiée.
    pub fn progress(&self) -> Option<f32> {
        let (pos, dur, at) = self.timeline?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
        // Horodatage absent ou faux chez certaines apps : on borne l'extrapolation.
        let run = if self.playing { (now - at).clamp(0.0, dur) } else { 0.0 };
        Some(((pos + run) / dur).clamp(0.0, 1.0) as f32)
    }
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

impl PartialEq for MediaInfo {
    fn eq(&self, o: &Self) -> bool {
        self.has_session == o.has_session
            && self.title == o.title
            && self.artist == o.artist
            && self.playing == o.playing
            && self.app == o.app
            && self.app_name == o.app_name
            && self.pid == o.pid
            && self.timeline == o.timeline
            && same(&self.art, &o.art)
            && same(&self.icon, &o.icon)
    }
}

#[derive(Clone, Copy)]
pub enum MediaCmd {
    PlayPause,
    Next,
    Prev,
}

type Session = GlobalSystemMediaTransportControlsSession;

pub struct Media {
    mgr: Option<GlobalSystemMediaTransportControlsSessionManager>,
    notify: Notify,
    subs: Vec<(Session, EventRegistrationToken, EventRegistrationToken)>,
    track_key: String,
    art: Option<Arc<Image>>,
    art_tries: u8,
    app_key: String,
    app: (AppKind, String, Option<u32>, Option<Arc<Image>>),
}

const BROWSERS: [(&str, &str, &str); 7] = [
    ("chrome", "chrome.exe", "Chrome"),
    ("msedge", "msedge.exe", "Edge"),
    ("308046b0af4a39cb", "firefox.exe", "Firefox"),
    ("firefox", "firefox.exe", "Firefox"),
    ("brave", "brave.exe", "Brave"),
    ("opera", "opera.exe", "Opera"),
    ("vivaldi", "vivaldi.exe", "Vivaldi"),
];

impl Media {
    pub fn new(notify: Notify) -> Self {
        let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().and_then(|op| op.get()).ok();
        let mut m = Self {
            mgr,
            notify,
            subs: Vec::new(),
            track_key: String::new(),
            art: None,
            art_tries: 0,
            app_key: String::new(),
            app: (AppKind::None, String::new(), None, None),
        };
        m.subscribe_manager();
        m.resubscribe();
        m
    }

    fn handler<S, A>(&self) -> TypedEventHandler<S, A>
    where
        S: windows::core::RuntimeType + 'static,
        A: windows::core::RuntimeType + 'static,
    {
        let n = self.notify.clone();
        TypedEventHandler::new(move |_, _| {
            n();
            Ok(())
        })
    }

    fn subscribe_manager(&self) {
        if let Some(m) = &self.mgr {
            let _ = m.SessionsChanged(&self.handler());
            let _ = m.CurrentSessionChanged(&self.handler());
        }
    }

    /// (Ré)abonne aux changements de lecture et de titre de chaque session.
    pub fn resubscribe(&mut self) {
        // Rien à refaire si l'ensemble des sessions n'a pas changé.
        let ids: Vec<String> = self
            .mgr
            .as_ref()
            .and_then(|m| m.GetSessions().ok())
            .map(|ss| (0..ss.Size().unwrap_or(0)).filter_map(|i| ss.GetAt(i).ok()).map(|s| aumid(&s)).collect())
            .unwrap_or_default();
        if !self.subs.is_empty() && ids == self.subs.iter().map(|(s, _, _)| aumid(s)).collect::<Vec<_>>() {
            return;
        }
        for (s, a, b) in self.subs.drain(..) {
            let _ = s.RemovePlaybackInfoChanged(a);
            let _ = s.RemoveMediaPropertiesChanged(b);
        }
        let Some(sessions) = self.mgr.as_ref().and_then(|m| m.GetSessions().ok()) else { return };
        for i in 0..sessions.Size().unwrap_or(0) {
            let Ok(s) = sessions.GetAt(i) else { continue };
            let a = s.PlaybackInfoChanged(&self.handler());
            let b = s.MediaPropertiesChanged(&self.handler());
            if let (Ok(a), Ok(b)) = (a, b) {
                self.subs.push((s, a, b));
            }
        }
    }

    /// Session affichée : celle qui joue (Spotify d'abord), sinon la session courante.
    fn pick(&self) -> Option<Session> {
        let mgr = self.mgr.as_ref()?;
        let sessions = mgr.GetSessions().ok()?;
        let all: Vec<Session> = (0..sessions.Size().ok()?).filter_map(|i| sessions.GetAt(i).ok()).collect();
        let playing = |s: &Session| {
            s.GetPlaybackInfo()
                .and_then(|p| p.PlaybackStatus())
                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false)
        };
        let spotify = |s: &Session| aumid(s).contains("spotify");
        all.iter()
            .find(|s| playing(s) && spotify(s))
            .or_else(|| all.iter().find(|s| playing(s)))
            .cloned()
            .or_else(|| mgr.GetCurrentSession().ok())
            .or_else(|| all.iter().find(|s| spotify(s)).cloned())
    }

    pub fn query(&mut self) -> MediaInfo {
        let Some(s) = self.pick() else {
            self.track_key.clear();
            self.app_key.clear();
            self.art = None;
            return MediaInfo::default();
        };
        let id = aumid(&s);
        let mut info = MediaInfo { has_session: true, ..Default::default() };
        let props = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()).ok();
        if let Some(p) = &props {
            info.title = p.Title().map(|t| t.to_string()).unwrap_or_default();
            info.artist = p.Artist().map(|t| t.to_string()).unwrap_or_default();
        }
        info.playing = s
            .GetPlaybackInfo()
            .and_then(|p| p.PlaybackStatus())
            .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);
        // shortcut: relu seulement sur changement de lecture/morceau ; un saut dans le morceau
        // n'apparaît qu'au prochain événement. S'abonner à TimelinePropertiesChanged si gênant.
        info.timeline = s.GetTimelineProperties().ok().and_then(|t| {
            let sec = |x: windows::Foundation::TimeSpan| x.Duration as f64 / 1e7;
            let start = sec(t.StartTime().ok()?);
            let dur = sec(t.EndTime().ok()?) - start;
            let pos = sec(t.Position().ok()?) - start;
            let at = t.LastUpdatedTime().ok()?.UniversalTime as f64 / 1e7 - 11_644_473_600.0;
            (dur > 1.0).then_some((pos, dur, at))
        });

        // Pochette : rechargée seulement quand le morceau change (quelques essais,
        // certaines apps publient la miniature après le titre).
        let key = format!("{id}\n{}\n{}", info.title, info.artist);
        let track_changed = key != self.track_key;
        if track_changed {
            self.track_key = key;
            self.art = None;
            self.art_tries = 0;
        }
        if self.art.is_none() && self.art_tries < 3 && !info.title.is_empty() {
            self.art_tries += 1;
            self.art = props.as_ref().and_then(load_art).map(Arc::new);
        }

        // App : identifiée au changement d'app, ou de morceau pour un navigateur (onglet YouTube ou non).
        let is_browser = BROWSERS.iter().any(|b| id.contains(b.0));
        if id != self.app_key || (is_browser && track_changed) || self.app.2.is_none() {
            self.app_key = id.clone();
            self.app = identify(&id, is_browser, &self.app);
        }
        info.app = self.app.0;
        info.app_name = self.app.1.clone();
        info.pid = self.app.2;
        info.icon = self.app.3.clone();
        info.art = self.art.clone();
        info
    }

    pub fn command(&self, cmd: MediaCmd) {
        let Some(s) = self.pick() else { return };
        let op = match cmd {
            MediaCmd::PlayPause => s.TryTogglePlayPauseAsync(),
            MediaCmd::Next => s.TrySkipNextAsync(),
            MediaCmd::Prev => s.TrySkipPreviousAsync(),
        };
        let _ = op.and_then(|op| op.get());
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        for (s, a, b) in self.subs.drain(..) {
            let _ = s.RemovePlaybackInfoChanged(a);
            let _ = s.RemoveMediaPropertiesChanged(b);
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_extrapolates_and_clamps() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        let m = |playing, at| MediaInfo { playing, timeline: Some((30.0, 120.0, at)), ..Default::default() };
        assert_eq!(m(false, now - 60.0).progress(), Some(0.25));
        assert!((m(true, now - 30.0).progress().unwrap() - 0.5).abs() < 0.01);
        // Horodatage absurde (0 = 1970) : borné, pas d'explosion.
        assert_eq!(m(true, 0.0).progress(), Some(1.0));
        assert_eq!(m(true, now + 999.0).progress(), Some(0.25));
    }
}

fn aumid(s: &Session) -> String {
    s.SourceAppUserModelId().map(|h| h.to_string().to_lowercase()).unwrap_or_default()
}

fn identify(
    id: &str,
    is_browser: bool,
    prev: &(AppKind, String, Option<u32>, Option<Arc<Image>>),
) -> (AppKind, String, Option<u32>, Option<Arc<Image>>) {
    let procs = procs::list();
    let (kind, name, exe): (AppKind, String, Option<String>) = if id.contains("spotify") {
        (AppKind::Spotify, "Spotify".into(), Some("spotify.exe".into()))
    } else if let Some(b) = BROWSERS.iter().find(|b| id.contains(b.0)) {
        (AppKind::Other, b.2.into(), Some(b.1.into()))
    } else if id.ends_with(".exe") {
        let exe = id.rsplit(['\\', '/']).next().unwrap_or(id).to_string();
        let mut name = exe.trim_end_matches(".exe").to_string();
        if let Some(c) = name.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        (AppKind::Other, name, Some(exe))
    } else {
        // App empaquetée : « Editeur.NomApp_hash!App » → « NomApp »
        let base = id.split('_').next().unwrap_or(id);
        let name = base.rsplit('.').next().unwrap_or(base).to_string();
        (AppKind::Other, name, None)
    };
    let pid = exe.as_deref().and_then(|e| procs::root_pid(&procs, e));

    let youtube = is_browser && pid.is_some_and(|p| procs::find_window(p, Some("YouTube")).is_some());
    if youtube {
        return (AppKind::YouTube, "YouTube".into(), pid, None);
    }
    let kind = if kind == AppKind::Spotify { AppKind::Spotify } else { AppKind::Other };

    // Icône : réutilisée si l'app n'a pas changé.
    let icon = if prev.1 == name && prev.3.is_some() {
        prev.3.clone()
    } else {
        let path = match pid.and_then(procs::exe_path) {
            Some(p) => p,
            None => format!("shell:AppsFolder\\{id}"),
        };
        image::shell_icon(path, 64).map(Arc::new)
    };
    (kind, name, pid, icon)
}

fn load_art(p: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<Image> {
    let thumb = p.Thumbnail().ok()?;
    let stream = thumb.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 8 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    reader.LoadAsync(size).ok()?.get().ok()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    image::decode_square(&bytes, 128)
}
