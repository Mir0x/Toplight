//! Historique du presse-papiers : derniers textes copiés, en mémoire seulement.

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT},
    },
};

pub const MAX: usize = 5;
/// Au-delà, on ne garde pas : ce n'est plus un extrait qu'on veut recopier d'un clic.
const MAX_LEN: usize = 64 * 1024;

/// Ajoute en tête, sans doublon, borné à MAX.
pub fn push(list: &mut Vec<String>, s: String) {
    if s.trim().is_empty() || s.len() > MAX_LEN {
        return;
    }
    list.retain(|x| *x != s);
    list.insert(0, s);
    list.truncate(MAX);
}

/// Texte du presse-papiers, sauf si l'app source a demandé qu'il ne soit pas
/// conservé (gestionnaires de mots de passe).
pub fn read(hwnd: HWND) -> Option<String> {
    unsafe {
        for f in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(f)).is_ok() {
                return None;
            }
        }
        OpenClipboard(hwnd).ok()?;
        let text = (|| {
            // « CanIncludeInClipboardHistory » à 0 : exclu de l'historique Windows, donc du nôtre.
            if let Ok(h) = GetClipboardData(RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"))) {
                let p = GlobalLock(HGLOBAL(h.0)) as *const u32;
                let no = !p.is_null() && *p == 0;
                let _ = GlobalUnlock(HGLOBAL(h.0));
                if no {
                    return None;
                }
            }
            let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(HGLOBAL(h.0)) / 2;
            let mut n = 0;
            while n < max && *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(s)
        })();
        let _ = CloseClipboard();
        text
    }
}

pub fn write(hwnd: HWND, s: &str) -> Result<()> {
    let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        OpenClipboard(hwnd)?;
        let r = (|| {
            EmptyClipboard()?;
            let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2)?;
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(h);
                return Err(Error::from_win32());
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            let _ = GlobalUnlock(h);
            // Réussi, le presse-papiers possède la mémoire ; sinon on la libère.
            if let Err(e) = SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(h.0)) {
                let _ = GlobalFree(h);
                return Err(e);
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_dedupes_and_caps() {
        let mut l = Vec::new();
        for s in ["a", "b", " ", "a", "c", "d", "e", "f"] {
            push(&mut l, s.into());
        }
        assert_eq!(l, ["f", "e", "d", "c", "a"]);
    }
}
