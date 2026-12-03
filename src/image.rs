//! Images décodées en mémoire : pochettes (WIC) et icônes d'applications (Shell).
//! Format unique : BGRA 32 bits prémultiplié, prêt pour Direct2D.

use windows::{
    core::HSTRING,
    Win32::{
        Foundation::SIZE,
        Graphics::{Gdi::*, Imaging::*},
        System::Com::*,
        UI::Shell::*,
    },
};

pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Décode une image (JPEG/PNG…) recadrée en carré au centre, à `side` px de côté.
pub fn decode_square(bytes: &[u8], side: u32) -> Option<Image> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let dec = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let s = w.min(h);
        let clip = wic.CreateBitmapClipper().ok()?;
        let rect = WICRect { X: ((w - s) / 2) as i32, Y: ((h - s) / 2) as i32, Width: s as i32, Height: s as i32 };
        clip.Initialize(&frame, &rect).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&clip, side, side, WICBitmapInterpolationModeFant).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let mut px = vec![0u8; (side * side * 4) as usize];
        conv.CopyPixels(std::ptr::null(), side * 4, &mut px).ok()?;
        Some(Image { w: side, h: side, px })
    }
}

/// Icône d'un exe ou d'une app empaquetée (`shell:AppsFolder\<AUMID>`).
/// Exécuté sur un fil STA éphémère : l'API Shell l'exige, et c'est rare (changement d'app).
pub fn shell_icon(path: String, size: i32) -> Option<Image> {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = shell_icon_sta(&path, size);
        CoUninitialize();
        r
    })
    .join()
    .ok()
    .flatten()
}

unsafe fn shell_icon_sta(path: &str, size: i32) -> Option<Image> {
    let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
    let hbmp = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
    let img = read_hbitmap(hbmp);
    let _ = DeleteObject(hbmp);
    img
}

unsafe fn read_hbitmap(hbmp: HBITMAP) -> Option<Image> {
    let mut bm = BITMAP::default();
    if GetObjectW(hbmp, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(None);
    let lines = GetDIBits(dc, hbmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
    let _ = DeleteDC(dc);
    if lines == 0 {
        return None;
    }
    // Les bitmaps du Shell sont parfois en alpha droit : on prémultiplie si besoin.
    let straight = px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    if straight {
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Some(Image { w: w as u32, h: h as u32, px })
}
