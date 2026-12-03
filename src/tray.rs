//! Icône de la zone de notification (seul point d'accès quand l'encoche est masquée).

use crate::iconart::notch_icon;
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

fn nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

pub fn add(hwnd: HWND, msg: u32, dark_taskbar: bool) {
    let mut n = nid(hwnd);
    n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = msg;
    n.hIcon = make_icon(dark_taskbar);
    let tip: Vec<u16> = "Toplight — clic droit pour les réglages".encode_utf16().collect();
    n.szTip[..tip.len()].copy_from_slice(&tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &n);
        let _ = DestroyIcon(n.hIcon);
    }
}

pub fn set_icon(hwnd: HWND, dark_taskbar: bool) {
    let mut n = nid(hwnd);
    n.uFlags = NIF_ICON;
    n.hIcon = make_icon(dark_taskbar);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &n);
        let _ = DestroyIcon(n.hIcon);
    }
}

pub fn remove(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid(hwnd));
    }
}

fn make_icon(dark_taskbar: bool) -> HICON {
    let s = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let fg = if dark_taskbar { (255, 255, 255) } else { (28, 28, 30) };
    let px = notch_icon(s as u32, fg, None);
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: s,
                biHeight: -s,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HICON::default();
        };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        let mask = CreateBitmap(s, s, 1, 1, None);
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}
