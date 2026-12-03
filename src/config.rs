//! Réglages persistants (%APPDATA%\Toplight\config.ini) et lancement au démarrage.
//!
//! Le démarrage suit le mécanisme standard de Windows : une entrée dans
//! HKCU\...\Run et son état dans StartupApproved. Le même interrupteur apparaît
//! donc dans Paramètres › Applications › Démarrage et dans le menu de Toplight.

use std::{fs, path::PathBuf};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{Foundation::FILETIME, System::{Registry::*, SystemInformation::GetSystemTimeAsFileTime}},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    Auto,
    Dark,
    Light,
    /// Verre sombre sur flou de l'arrière-plan.
    Blur,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub visible: bool,
    pub theme: ThemeMode,
    pub hide_fullscreen: bool,
    /// Nom des derniers AirPods vus connectés.
    pub last_pods: String,
}

impl Default for Config {
    fn default() -> Self {
        Self { visible: true, theme: ThemeMode::Dark, hide_fullscreen: true, last_pods: String::new() }
    }
}

fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Toplight").join("config.ini")
}

impl Config {
    /// Renvoie aussi `true` au tout premier lancement.
    pub fn load() -> (Self, bool) {
        let mut c = Self::default();
        let Ok(text) = fs::read_to_string(path()) else {
            c.save();
            return (c, true);
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "visible" => c.visible = v == "1",
                "hide_fullscreen" => c.hide_fullscreen = v == "1",
                "last_pods" => c.last_pods = v.to_string(),
                "theme" => {
                    c.theme = match v {
                        "auto" => ThemeMode::Auto,
                        "light" => ThemeMode::Light,
                        "blur" => ThemeMode::Blur,
                        _ => ThemeMode::Dark,
                    }
                }
                _ => {}
            }
        }
        (c, false)
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let theme = match self.theme {
            ThemeMode::Auto => "auto",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
            ThemeMode::Blur => "blur",
        };
        let b = |v: bool| if v { 1 } else { 0 };
        let _ = fs::write(
            p,
            format!(
                "visible={}\ntheme={}\nhide_fullscreen={}\nlast_pods={}\n",
                b(self.visible),
                theme,
                b(self.hide_fullscreen),
                self.last_pods.replace('\n', " ")
            ),
        );
    }
}

// ── Démarrage ───────────────────────────────────────────────────────────────

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const NAME: PCWSTR = w!("Toplight");

fn run_value_exists() -> bool {
    let mut size = 0u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), NAME, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok()
    }
}

/// Inscrit (ou met à jour) le chemin de l'exe dans Run, sans toucher à l'état activé/désactivé.
pub fn register_startup_entry(first_run: bool) {
    if !first_run && !run_value_exists() {
        return; // l'utilisateur a supprimé l'entrée : on la respecte
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let value: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN),
            NAME,
            REG_SZ.0,
            Some(value.as_ptr() as *const _),
            (value.len() * 2) as u32,
        );
    }
}

/// Activé si l'entrée Run existe et que Windows ne l'a pas désactivée.
pub fn autostart_enabled() -> bool {
    if !run_value_exists() {
        return false;
    }
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(APPROVED),
            NAME,
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .is_ok()
    };
    // Octet 0 : pair = activé (02, 06), impair = désactivé (01, 03).
    !ok || data[0] & 1 == 0
}

pub fn set_autostart(on: bool) {
    register_startup_entry(true);
    let mut data = [0u8; 12];
    data[0] = if on { 2 } else { 3 };
    if !on {
        let ft: FILETIME = unsafe { GetSystemTimeAsFileTime() };
        data[4..8].copy_from_slice(&ft.dwLowDateTime.to_le_bytes());
        data[8..12].copy_from_slice(&ft.dwHighDateTime.to_le_bytes());
    }
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(APPROVED),
            NAME,
            REG_BINARY.0,
            Some(data.as_ptr() as *const _),
            data.len() as u32,
        );
    }
}

// ── Thème Windows ───────────────────────────────────────────────────────────

fn read_dword(subkey: &str, name: &str) -> Option<u32> {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(subkey),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(v)
}

const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

pub fn apps_dark() -> bool {
    read_dword(PERSONALIZE, "AppsUseLightTheme").map_or(true, |v| v == 0)
}

pub fn taskbar_dark() -> bool {
    read_dword(PERSONALIZE, "SystemUsesLightTheme").map_or(true, |v| v == 0)
}
