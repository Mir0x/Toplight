//! Dessin de l'encoche : Direct2D (rendu logiciel) + DirectWrite dans un bitmap
//! 32 bits, puis UpdateLayeredWindow. Rien n'est redessiné tant que rien ne change.
//! Fermée, seule la surface de l'encoche est rendue (fenêtre réduite à sa taille).
//!
//! Toutes les coordonnées sont en pixels logiques (96 dpi).

use crate::{
    airpods::{Buds, Model, PodsInfo},
    audio::BARS,
    image::Image,
    media::{AppKind, MediaInfo},
    pods3d,
};
use std::sync::Arc;
use windows::{
    core::*,
    Foundation::Numerics::Matrix3x2,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::*,
            Gdi::*,
        },
        UI::WindowsAndMessaging::*,
    },
};

// ── Géométrie ───────────────────────────────────────────────────────────────

pub const WIN_W: f32 = 520.0;
pub const WIN_H: f32 = 184.0;
const CX: f32 = WIN_W / 2.0;

/// Largeur de l'encoche fermée, fixe : [app][barres] …… [casque][heure].
pub const W_CLOSED: f32 = 236.0;
const H_CLOSED: f32 = 32.0;

#[derive(Clone, Copy)]
pub struct Geo {
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub ear: f32,
}

const EXPANDED: Geo = Geo { w: 480.0, h: 172.0, r: 28.0, ear: 10.0 };

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `p` : ouverture 0..1 ; `cw` : largeur fermée courante.
pub fn geo(p: f32, cw: f32) -> Geo {
    Geo {
        w: lerp(cw, EXPANDED.w, p),
        h: lerp(H_CLOSED, EXPANDED.h, p),
        r: lerp(14.0, EXPANDED.r, p),
        ear: lerp(8.0, EXPANDED.ear, p),
    }
}

pub fn inside(p: f32, cw: f32, x: f32, y: f32) -> bool {
    let g = geo(p, cw);
    x >= CX - g.w / 2.0 - g.ear && x <= CX + g.w / 2.0 + g.ear && y >= 0.0 && y <= g.h
}

/// Zone occupée (gauche, largeur, hauteur), marge d'1 px pour l'anticrénelage.
pub fn bounds(p: f32, cw: f32) -> (f32, f32, f32) {
    let g = geo(p, cw);
    let left = CX - g.w / 2.0 - g.ear - 1.0;
    (left, g.w + 2.0 * g.ear + 2.0, g.h + 1.0)
}

// ── Mise en page de l'encoche ouverte (grille de 4 px) ─────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Gear,
    Prev,
    Play,
    Next,
    Player,
    AirPods,
    Drop,
    /// Icône presse-papiers de l'en-tête.
    Clip,
    /// Ligne de l'historique du presse-papiers.
    ClipRow(usize),
}

#[derive(Clone, Copy)]
struct R {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl R {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

const L: f32 = CX - EXPANDED.w / 2.0;
const PAD: f32 = 16.0;
const CARD_Y: f32 = 36.0;
const CARD_H: f32 = 120.0;

const GEAR: R = R::new(L + EXPANDED.w - PAD - 28.0, 2.0, 28.0, 28.0);
// AirPods à gauche, lecteur au centre, Blip à droite.
const PODS: R = R::new(L + PAD, CARD_Y, 116.0, CARD_H);
const MEDIA: R = R::new(L + PAD + 124.0, CARD_Y, 200.0, CARD_H);
const DROP: R = R::new(L + PAD + 332.0, CARD_Y, 116.0, CARD_H);
const BTN_Y: f32 = CARD_Y + CARD_H - 12.0 - 28.0;
const PREV: R = R::new(MEDIA.x + 50.0, BTN_Y, 28.0, 28.0);
const PLAY: R = R::new(MEDIA.x + 86.0, BTN_Y, 28.0, 28.0);
const NEXT: R = R::new(MEDIA.x + 122.0, BTN_Y, 28.0, 28.0);
const COVER: R = R::new(MEDIA.x + 12.0, 48.0, 56.0, 56.0);
/// Bord gauche des barres de fréquence dans l'encoche fermée (après l'icône de l'app).
const BARS_X: f32 = CX - W_CLOSED / 2.0 + 16.0 + 26.0;

const CLIP: R = R::new(GEAR.x - 32.0, 2.0, 28.0, 28.0);
const ROW_H: f32 = 24.0;
fn clip_row(i: usize) -> R {
    R::new(L + PAD, CARD_Y + i as f32 * ROW_H, EXPANDED.w - 2.0 * PAD, ROW_H)
}

/// `clips` : nombre d'entrées du presse-papiers ; `clip_view` : liste affichée à la place des cartes.
pub fn hit(x: f32, y: f32, clips: usize, clip_view: bool) -> Option<Hit> {
    if clips > 0 && CLIP.contains(x, y) {
        return Some(Hit::Clip);
    }
    if clip_view {
        return if GEAR.contains(x, y) { Some(Hit::Gear) } else { (0..clips).find(|&i| clip_row(i).contains(x, y)).map(Hit::ClipRow) };
    }
    [
        (GEAR, Hit::Gear),
        (PREV, Hit::Prev),
        (PLAY, Hit::Play),
        (NEXT, Hit::Next),
        (R::new(MEDIA.x, MEDIA.y, MEDIA.w, BTN_Y - 4.0 - MEDIA.y), Hit::Player),
        (PODS, Hit::AirPods),
        (DROP, Hit::Drop),
    ]
    .into_iter()
    .find(|(r, _)| r.contains(x, y))
    .map(|(_, h)| h)
}

// ── Palette ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub struct Rgba(f32, f32, f32, f32);

const fn hex(h: u32) -> Rgba {
    Rgba(((h >> 16) & 255) as f32 / 255.0, ((h >> 8) & 255) as f32 / 255.0, (h & 255) as f32 / 255.0, 1.0)
}
const fn alpha(c: Rgba, a: f32) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}
/// Même couleur, opacité multipliée par `t` (fondus).
fn dim(c: Rgba, t: f32) -> Rgba {
    Rgba(c.0, c.1, c.2, c.3 * t)
}

pub struct Palette {
    bg: Rgba,
    surface: Rgba,
    hover: Rgba,
    hairline: Rgba,
    t1: Rgba,
    t2: Rgba,
    t3: Rgba,
    accent: Rgba,
    danger: Rgba,
    light: bool,
    /// Fond translucide sur flou DWM.
    pub glass: bool,
}

/// Contrastes sur #000 : t1 19,3:1 · t2 8,3:1 · t3 6,4:1 · accent 10,7:1.
pub const DARK: Palette = Palette {
    bg: hex(0x000000),
    surface: hex(0x1C1C1E),
    hover: alpha(hex(0xFFFFFF), 0.08),
    hairline: alpha(hex(0xFFFFFF), 0.10),
    t1: hex(0xF5F5F7),
    t2: hex(0xA1A1A6),
    t3: hex(0x8E8E93),
    accent: hex(0x30D158),
    danger: hex(0xFF453A),
    light: false,
    glass: false,
};

/// Verre sombre : le flou de l'arrière-plan transparaît sous une teinte à 62 %.
pub const BLUR: Palette = Palette {
    bg: alpha(hex(0x161618), 0.62),
    surface: alpha(hex(0xFFFFFF), 0.08),
    hover: alpha(hex(0xFFFFFF), 0.10),
    hairline: alpha(hex(0xFFFFFF), 0.14),
    glass: true,
    ..DARK
};

/// Contrastes sur #FFF : t1 16,8:1 · t2 8,0:1 · t3 5,1:1 · accent 4,6:1.
pub const LIGHT: Palette = Palette {
    bg: hex(0xF5F5F7),
    surface: hex(0xFFFFFF),
    hover: alpha(hex(0x000000), 0.05),
    hairline: alpha(hex(0x000000), 0.10),
    t1: hex(0x1D1D1F),
    t2: hex(0x515154),
    t3: hex(0x6E6E73),
    accent: hex(0x248A3D),
    danger: hex(0xD70015),
    light: true,
    glass: false,
};

/// Couleur des barres : celle de la source, pour savoir d'un coup d'œil qui joue.
fn source_tint(app: AppKind, pal: &Palette) -> Rgba {
    match app {
        AppKind::Spotify => hex(0x1ED760),
        AppKind::YouTube => hex(0xFF3B30),
        _ => pal.t1,
    }
}

// ── Vue ─────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DropState {
    Idle,
    Over,
    Sending,
    Sent,
    Failed,
}

pub struct View<'a> {
    pub p: f32,
    pub cw: f32,
    pub pal: &'a Palette,
    pub media: &'a MediaInfo,
    pub pods: &'a PodsInfo,
    pub buds: Buds,
    /// Survol de la carte AirPods, 0..1 (animé).
    pub pods_hover: f32,
    pub headphones: bool,
    pub levels: [f32; BARS],
    pub time: &'a str,
    pub hovered: Option<Hit>,
    pub drop: DropState,
    /// Derniers textes copiés, le plus récent d'abord.
    pub clips: &'a [String],
    pub clip_view: bool,
    /// Fondu du survol de `hovered` (0..1).
    pub hover_t: f32,
    /// Élément enfoncé et profondeur (0..1).
    pub press: Option<(Hit, f32)>,
    /// Arrivée du morceau courant (0..1).
    pub track_t: f32,
}

const IC_GEAR: &str = "\u{E713}";
const IC_MUSIC: &str = "\u{EC4F}";
const IC_HEADPHONES: &str = "\u{E7F6}";
const IC_SHARE: &str = "\u{E72D}";
const IC_CHECK: &str = "\u{E73E}";
const IC_ERROR: &str = "\u{E783}";
const IC_CLIP: &str = "\u{E77F}";

struct Fonts {
    label: IDWriteTextFormat,
    label_c: IDWriteTextFormat,
    body: IDWriteTextFormat,
    title: IDWriteTextFormat,
    title_c: IDWriteTextFormat,
    clock: IDWriteTextFormat,
    icon14: IDWriteTextFormat,
    icon16: IDWriteTextFormat,
    icon20: IDWriteTextFormat,
    icon24: IDWriteTextFormat,
}

const PF: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

pub struct Renderer {
    d2d: ID2D1Factory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    dash: ID2D1StrokeStyle,
    /// Trait plein aux jointures arrondies : adoucit les pointes des icônes lecture.
    round: ID2D1StrokeStyle,
    fonts: Fonts,
    memdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub w_px: i32,
    pub h_px: i32,
    scale: f32,
    fade: std::cell::Cell<f32>,
    // caches : recréés seulement quand l'image source change
    /// (clé, pochette, fond flouté de la pochette).
    art: Option<(usize, ID2D1Bitmap, Option<ID2D1Bitmap>)>,
    icon: Option<(usize, ID2D1Bitmap)>,
    /// (modèle, clair, survol en centièmes) : redessiné seulement pendant l'animation.
    pods_img: Option<((Model, bool, i32), ID2D1Bitmap)>,
    /// Thème Flou : l'écran derrière la fenêtre, réduit et flouté.
    blur: Option<ID2D1Bitmap>,
    /// Cible de dessin courante : la fenêtre, ou le calque statique de l'encoche fermée.
    cur: ID2D1RenderTarget,
    /// Ce qui est dessiné dans l'encoche fermée, hors barres : si rien ne change, seules les barres sont redessinées.
    compact_key: Option<String>,
    /// Pixels du bitmap (BGRA prémultiplié), pour écrire les barres sans passer par Direct2D.
    bits: *mut u32,
}

fn v(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

unsafe fn family_exists(dw: &IDWriteFactory, name: &str) -> bool {
    let mut coll: Option<IDWriteFontCollection> = None;
    if dw.GetSystemFontCollection(&mut coll, false).is_err() {
        return false;
    }
    let Some(coll) = coll else { return false };
    let (mut idx, mut exists) = (0u32, BOOL(0));
    coll.FindFamilyName(&HSTRING::from(name), &mut idx, &mut exists).is_ok() && exists.as_bool()
}

unsafe fn text_format(dw: &IDWriteFactory, family: &str, size: f32, weight: DWRITE_FONT_WEIGHT, center: bool) -> Result<IDWriteTextFormat> {
    let f = dw.CreateTextFormat(
        &HSTRING::from(family),
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("fr-FR"),
    )?;
    f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    f.SetTextAlignment(if center { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING })?;
    let sign = dw.CreateEllipsisTrimmingSign(&f)?;
    f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &sign)?;
    Ok(f)
}

fn key<T>(a: &Option<Arc<T>>) -> Option<usize> {
    a.as_ref().map(|x| Arc::as_ptr(x) as usize)
}

/// Moyenne de blocs f×f (pixels BGRX de l'écran), alpha forcé à 255.
fn downscale(src: &[u32], w: usize, sw: usize, sh: usize, f: usize) -> Vec<u32> {
    let mut out = vec![0u32; sw * sh];
    for (i, o) in out.iter_mut().enumerate() {
        let (bx, by) = (i % sw * f, i / sw * f);
        let mut acc = [0u32; 3];
        for y in by..by + f {
            for &p in &src[y * w + bx..y * w + bx + f] {
                acc = [acc[0] + (p >> 16 & 255), acc[1] + (p >> 8 & 255), acc[2] + (p & 255)];
            }
        }
        let n = (f * f) as u32;
        *o = 0xFF00_0000 | (acc[0] / n) << 16 | (acc[1] / n) << 8 | acc[2] / n;
    }
    out
}

/// Flou de boîte séparable, rayon 2, trois passes (≈ gaussien).
fn blur(px: &[u32], w: usize, h: usize) -> Vec<u32> {
    let mut cur = px.to_vec();
    for _ in 0..3 {
        for (dx, dy) in [(1isize, 0isize), (0, 1)] {
            let src = cur.clone();
            for y in 0..h {
                for x in 0..w {
                    let mut acc = [0u32; 3];
                    for k in -2isize..=2 {
                        let xx = (x as isize + k * dx).clamp(0, w as isize - 1) as usize;
                        let yy = (y as isize + k * dy).clamp(0, h as isize - 1) as usize;
                        let p = src[yy * w + xx];
                        acc = [acc[0] + (p >> 16 & 255), acc[1] + (p >> 8 & 255), acc[2] + (p & 255)];
                    }
                    cur[y * w + x] = 0xFF00_0000 | (acc[0] / 5) << 16 | (acc[1] / 5) << 8 | acc[2] / 5;
                }
            }
        }
    }
    cur
}

/// Couleur saturée un peu, puis assombrie pour que le texte blanc reste lisible.
fn readable(c: [f32; 3]) -> [f32; 3] {
    let gray = (c[0] + c[1] + c[2]) / 3.0;
    // Plancher : une pochette noire ne doit pas se confondre avec l'encoche.
    let c = c.map(|v| (gray + (v - gray) * 1.25).clamp(0.09, 1.0));
    let lin = |v: f32| v.powf(2.2);
    let lum = 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);
    let k = if lum > 0.08 { (0.08 / lum).powf(1.0 / 2.2) } else { 1.0 };
    c.map(|v| v * k)
}

/// Fond du lecteur : la pochette réduite 8× (16×16), très floutée, chaque pixel rendu lisible.
fn backdrop(img: &Image) -> (Vec<u32>, u32) {
    let px: Vec<u32> = img.px.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect();
    let (w, h) = (img.w as usize, img.h as usize);
    let (sw, sh) = ((w / 8).max(1), (h / 8).max(1));
    let small = blur(&downscale(&px, w, sw, sh, if w >= 8 && h >= 8 { 8 } else { 1 }), sw, sh);
    let out = small
        .iter()
        .map(|&p| {
            let c = readable([(p >> 16 & 255) as f32 / 255.0, (p >> 8 & 255) as f32 / 255.0, (p & 255) as f32 / 255.0]);
            let b = |v: f32| (v * 255.0 + 0.5) as u32;
            0xFF00_0000 | b(c[0]) << 16 | b(c[1]) << 8 | b(c[2])
        })
        .collect();
    (out, sw as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(bgra: [u8; 4]) -> Image {
        Image { w: 4, h: 4, px: bgra.repeat(16) }
    }

    #[test]
    fn backdrop_keeps_white_text_readable() {
        for c in [[255, 255, 255, 255], [0, 200, 255, 255], [40, 180, 30, 255], [0, 0, 0, 255]] {
            let mut im = img(c);
            (im.w, im.h, im.px) = (32, 32, c.repeat(32 * 32));
            let (px, w) = backdrop(&im);
            assert_eq!((px.len(), w), (16, 4));
            for p in px {
                let f = |s: u32| ((p >> s & 255) as f32 / 255.0).powf(2.2);
                let lum = 0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0);
                assert!(lum <= 0.082, "{c:?} → {lum}");
                assert!(lum >= 0.004, "{c:?} trop proche du noir de l'encoche");
            }
        }
    }

    #[test]
    fn blur_averages_and_stays_opaque() {
        // 16×8 moitié noire, moitié blanche → 2×1 après réduction 8×.
        let src: Vec<u32> = (0..128).map(|i| if i % 16 < 8 { 0 } else { 0x00FF_FFFF }).collect();
        let small = downscale(&src, 16, 2, 1, 8);
        assert_eq!(small, vec![0xFF00_0000, 0xFFFF_FFFF]);
        let b = blur(&small, 2, 1);
        assert!(b.iter().all(|p| p >> 24 == 255));
        assert!(b[0] & 255 > 0 && b[1] & 255 < 255, "les deux moitiés se mélangent");
        assert_eq!(blur(&vec![0xFF12_3456; 12], 4, 3), vec![0xFF12_3456; 12]);
    }
}

impl Renderer {
    pub fn new(scale: f32) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // Logiciel : la fenêtre est minuscule, inutile de charger le pilote GPU (~30 Mo).
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: PF,
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = d2d.CreateDCRenderTarget(&props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None)?;
            let dash = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_CUSTOM,
                    dashOffset: 0.0,
                },
                Some(&[4.0, 3.0]),
            )?;
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;
            let ui = if family_exists(&dw, "Segoe UI Variable Text") { "Segoe UI Variable Text" } else { "Segoe UI" };
            let icons = if family_exists(&dw, "Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let (n, sb) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let fonts = Fonts {
                label: text_format(&dw, ui, 11.0, n, false)?,
                label_c: text_format(&dw, ui, 11.0, n, true)?,
                body: text_format(&dw, ui, 12.0, n, false)?,
                title: text_format(&dw, ui, 13.0, sb, false)?,
                title_c: text_format(&dw, ui, 13.0, sb, true)?,
                clock: {
                    // Calée à droite de l'encoche.
                    let f = text_format(&dw, ui, 13.0, sb, false)?;
                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
                    f
                },
                icon14: text_format(&dw, icons, 14.0, n, true)?,
                icon16: text_format(&dw, icons, 16.0, n, true)?,
                icon20: text_format(&dw, icons, 20.0, n, true)?,
                icon24: text_format(&dw, icons, 24.0, n, true)?,
            };
            let rt_any: ID2D1RenderTarget = rt.cast()?;
            let mut r = Self {
                d2d,
                rt,
                brush,
                dash,
                round,
                fonts,
                memdc: CreateCompatibleDC(None),
                bmp: HBITMAP::default(),
                old: HGDIOBJ::default(),
                w_px: 0,
                h_px: 0,
                scale,
                fade: std::cell::Cell::new(1.0),
                art: None,
                icon: None,
                pods_img: None,
                blur: None,
                cur: rt_any,
                compact_key: None,
                bits: std::ptr::null_mut(),
            };
            r.resize(scale)?;
            Ok(r)
        }
    }

    pub fn resize(&mut self, scale: f32) -> Result<()> {
        unsafe {
            if !self.bmp.is_invalid() {
                SelectObject(self.memdc, self.old);
                let _ = DeleteObject(self.bmp);
            }
            self.scale = scale;
            self.w_px = (WIN_W * scale).round() as i32;
            self.h_px = (WIN_H * scale).round() as i32;
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.w_px,
                    biHeight: -self.h_px,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            self.bmp = CreateDIBSection(self.memdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            self.bits = bits as *mut u32;
            self.old = SelectObject(self.memdc, self.bmp);
            self.rt.SetDpi(96.0 * scale, 96.0 * scale);
            self.pods_img = None;
            self.compact_key = None;
            Ok(())
        }
    }

    /// Dessine et affiche. Renvoie le décalage horizontal (px) de la fenêtre
    /// par rapport à `origin`, pour convertir les coordonnées de la souris.
    pub fn present(&mut self, hwnd: HWND, origin: (i32, i32), view: &View, compact: bool) -> Result<i32> {
        unsafe {
            let s = self.scale;
            let (left, w, h) = if compact { bounds(0.0, view.cw) } else { (0.0, WIN_W, WIN_H) };
            let lx = (left * s).floor() as i32;
            let wpx = ((left + w) * s).ceil() as i32 - lx;
            let hpx = ((h * s).ceil() as i32).min(self.h_px);
            let rect = RECT { left: 0, top: 0, right: wpx.min(self.w_px), bottom: hpx };
            self.prepare(view);
            let dst = POINT { x: origin.0 + lx, y: origin.1 };
            let size = SIZE { cx: rect.right, cy: rect.bottom };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };

            // Encoche fermée et inchangée hors barres : le bitmap garde l'image
            // précédente, on ne redessine et ne recompose que le rectangle des barres.
            let m = view.media;
            let k = format!(
                "{:.1}|{}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{:?}",
                view.cw,
                view.time,
                key(&m.icon),
                m.app,
                m.has_session,
                m.playing,
                view.headphones,
                view.pal.light,
                view.pal.glass,
                lx,
                // Anneau d'avancement : redessiné au plus 240 fois par morceau.
                m.progress().map(|p| (p * 240.0) as i32)
            );
            // shortcut: en thème Flou le fond des barres n'est pas uni, on repasse par Direct2D
            // (~2× plus de CPU en lecture) ; garder une copie du fond si ça compte.
            if compact && m.playing && !view.pal.glass && self.compact_key.as_deref() == Some(k.as_str()) {
                let dirty = RECT {
                    left: ((BARS_X - 1.0) * s).floor() as i32 - lx,
                    top: (7.0 * s).floor() as i32,
                    right: ((BARS_X + 25.0) * s).ceil() as i32 - lx,
                    bottom: (25.0 * s).ceil() as i32,
                };
                self.bars_direct(view, lx, &dirty);
                let info = UPDATELAYEREDWINDOWINFO {
                    cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    hdcDst: HDC::default(),
                    pptDst: &dst,
                    psize: &size,
                    hdcSrc: self.memdc,
                    pptSrc: &src,
                    crKey: COLORREF(0),
                    pblend: &blend,
                    dwFlags: ULW_ALPHA,
                    prcDirty: &dirty,
                };
                let _ = UpdateLayeredWindowIndirect(hwnd, &info);
                return Ok(lx);
            }
            self.compact_key = compact.then_some(k);

            self.rt.BindDC(self.memdc, &rect)?;
            self.rt.BeginDraw();
            self.rt.SetTransform(&Matrix3x2::translation(-(lx as f32) / s, 0.0));
            self.rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            self.draw(view);
            self.rt.EndDraw(None, None)?;
            UpdateLayeredWindow(hwnd, None, Some(&dst), Some(&size), self.memdc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA)?;
            Ok(lx)
        }
    }

    /// Capture l'écran sous la fenêtre (taille ouverte) et le floute, réduit 8×.
    /// Quelques millisecondes, seulement sur événement (ouverture, fenêtre active, minute).
    pub fn grab(&mut self, origin: (i32, i32)) {
        const F: i32 = 8;
        unsafe {
            let (w, h) = (self.w_px, self.h_px);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            let bmi = BITMAPINFO {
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
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, bmp);
                if BitBlt(dc, 0, 0, w, h, screen, origin.0, origin.1, SRCCOPY).is_ok() {
                    let src = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
                    let (sw, sh) = ((w / F).max(1) as usize, (h / F).max(1) as usize);
                    let small = blur(&downscale(src, w as usize, sw, sh, F as usize), sw, sh);
                    let props = D2D1_BITMAP_PROPERTIES { pixelFormat: PF, dpiX: 96.0, dpiY: 96.0 };
                    self.blur = self
                        .rt
                        .CreateBitmap(D2D_SIZE_U { width: sw as u32, height: sh as u32 }, Some(small.as_ptr() as *const _), sw as u32 * 4, &props)
                        .ok();
                    self.compact_key = None;
                }
                SelectObject(dc, old);
                let _ = DeleteObject(bmp);
            }
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
        }
    }

    /// Barres écrites directement dans les pixels : quelques centaines de pixels,
    /// sans le coût fixe d'un BeginDraw/EndDraw Direct2D à chaque image.
    unsafe fn bars_direct(&self, view: &View, lx: i32, dirty: &RECT) {
        let _ = GdiFlush();
        let s = self.scale;
        let bg = view.pal.bg;
        let tint = source_tint(view.media.app, view.pal);
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let stride = self.w_px as isize;
        let r = 1.5 * s;
        for py in dirty.top..dirty.bottom {
            let y = py as f32 + 0.5;
            for px in dirty.left..dirty.right {
                let x = (px + lx) as f32 + 0.5;
                // Couverture : capsule verticale la plus proche (distance signée).
                let mut cov = 0.0f32;
                for i in 0..BARS {
                    let cx = (BARS_X + i as f32 * 5.0 + 1.5) * s;
                    let half = (3.0 + 13.0 * view.levels[i]) * s / 2.0;
                    let cy = 16.0 * s;
                    let dy = ((y - cy).abs() - (half - r)).max(0.0);
                    let d = ((x - cx).powi(2) + dy * dy).sqrt() - r;
                    cov = cov.max((0.5 - d).clamp(0.0, 1.0));
                }
                let mix = |a: f32, b: f32| to8(a + (b - a) * cov);
                let p = 0xFF00_0000 | (mix(bg.0, tint.0) << 16) | (mix(bg.1, tint.1) << 8) | mix(bg.2, tint.2);
                *self.bits.offset(py as isize * stride + px as isize) = p;
            }
        }
    }

    fn bitmap(&self, img: &Image) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: PF, dpiX: 96.0, dpiY: 96.0 };
        unsafe {
            self.rt
                .CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(img.px.as_ptr() as *const _), img.w * 4, &props)
                .ok()
        }
    }

    fn prepare(&mut self, vw: &View) {
        let m = vw.media;
        if key(&m.art) != self.art.as_ref().map(|c| c.0) {
            self.art = m.art.as_ref().and_then(|a| {
                let (px, w) = backdrop(a);
                let bd = Image { w, h: px.len() as u32 / w, px: px.iter().flat_map(|p| p.to_le_bytes()).collect() };
                self.bitmap(a).map(|b| (key(&m.art).unwrap(), b, self.bitmap(&bd)))
            });
        }
        if key(&m.icon) != self.icon.as_ref().map(|c| c.0) {
            self.icon = m.icon.as_ref().and_then(|a| self.bitmap(a).map(|b| (key(&m.icon).unwrap(), b)));
        }
        let want = (vw.pods.model, vw.pal.light, (vw.pods_hover * 100.0).round() as i32);
        if vw.p > 0.0 && self.pods_img.as_ref().map(|c| c.0) != Some(want) {
            self.pods_img = self.render_pods(want.0, want.1, vw.pods_hover).ok().map(|b| (want, b));
        }
    }

    fn render_pods(&self, model: Model, light: bool, t: f32) -> Result<ID2D1Bitmap> {
        unsafe {
            let size = D2D_SIZE_F { width: pods3d::W, height: pods3d::H };
            let bt = self.rt.CreateCompatibleRenderTarget(Some(&size), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)?;
            bt.BeginDraw();
            bt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let r = pods3d::draw(&bt.cast()?, model, light, t);
            bt.EndDraw(None, None)?;
            r?;
            bt.GetBitmap()
        }
    }

    // ── Primitives ──────────────────────────────────────────────────────────

    fn color(&self, c: Rgba) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a: c.3 * self.fade.get() }) };
        &self.brush
    }

    fn fill_rr(&self, r: R, rad: f32, c: Rgba) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.cur.FillRoundedRectangle(&rr, self.color(c)) }
    }

    fn circle(&self, cx: f32, cy: f32, rad: f32, c: Rgba) {
        let e = D2D1_ELLIPSE { point: v(cx, cy), radiusX: rad, radiusY: rad };
        unsafe { self.cur.FillEllipse(&e, self.color(c)) }
    }

    fn text(&self, s: &str, f: &IDWriteTextFormat, r: R, c: Rgba) {
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.cur.DrawText(&w, f, &r.d2d(), self.color(c), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) }
    }

    /// Image aux coins arrondis (pochette, icône).
    fn image(&self, bmp: &ID2D1Bitmap, r: R, rad: f32) {
        unsafe {
            let props = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            let Ok(b) = self.cur.CreateBitmapBrush(bmp, Some(&props), None) else { return };
            let sz = bmp.GetSize();
            b.SetTransform(&Matrix3x2 { M11: r.w / sz.width, M12: 0.0, M21: 0.0, M22: r.h / sz.height, M31: r.x, M32: r.y });
            b.SetOpacity(self.fade.get());
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
            self.cur.FillRoundedRectangle(&rr, &b);
        }
    }

    fn path(&self, pts: &[(f32, f32)]) -> Option<ID2D1PathGeometry> {
        unsafe {
            let path = self.d2d.CreatePathGeometry().ok()?;
            let s = path.Open().ok()?;
            s.BeginFigure(v(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for p in &pts[1..] {
                s.AddLine(v(p.0, p.1));
            }
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            s.Close().ok()?;
            Some(path)
        }
    }

    fn notch_path(&self, g: &Geo) -> Result<ID2D1PathGeometry> {
        unsafe {
            let path = self.d2d.CreatePathGeometry()?;
            let s = path.Open()?;
            let l = CX - g.w / 2.0;
            let r = CX + g.w / 2.0;
            let arc = |to: D2D_POINT_2F, rad: f32, dir: D2D1_SWEEP_DIRECTION| {
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: to,
                    size: D2D_SIZE_F { width: rad, height: rad },
                    rotationAngle: 0.0,
                    sweepDirection: dir,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                })
            };
            s.BeginFigure(v(l - g.ear, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            arc(v(l, g.ear), g.ear, D2D1_SWEEP_DIRECTION_CLOCKWISE);
            s.AddLine(v(l, g.h - g.r));
            arc(v(l + g.r, g.h), g.r, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE);
            s.AddLine(v(r - g.r, g.h));
            arc(v(r, g.h - g.r), g.r, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE);
            s.AddLine(v(r, g.ear));
            arc(v(r + g.ear, 0.0), g.ear, D2D1_SWEEP_DIRECTION_CLOCKWISE);
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            s.Close()?;
            Ok(path)
        }
    }

    // ── Scène ───────────────────────────────────────────────────────────────

    fn draw(&self, vw: &View) {
        let pal = vw.pal;
        let g = geo(vw.p, vw.cw);
        let fade = ((vw.p - 0.55) / 0.45).clamp(0.0, 1.0);
        self.fade.set(1.0);


        if let Ok(path) = self.notch_path(&g) {
            unsafe {
                // Flou : l'écran capturé, étiré sur toute la fenêtre, puis la teinte par-dessus.
                if let (true, Some(bmp)) = (pal.glass, &self.blur) {
                    let props = D2D1_BITMAP_BRUSH_PROPERTIES {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    };
                    if let Ok(b) = self.cur.CreateBitmapBrush(bmp, Some(&props), None) {
                        let sz = bmp.GetSize();
                        b.SetTransform(&Matrix3x2 { M11: WIN_W / sz.width, M12: 0.0, M21: 0.0, M22: WIN_H / sz.height, M31: 0.0, M32: 0.0 });
                        self.cur.FillGeometry(&path, &b, None);
                    }
                }
                self.cur.FillGeometry(&path, self.color(pal.bg), None);
                if pal.light || pal.glass {
                    self.cur.DrawGeometry(&path, self.color(pal.hairline), 1.0, None);
                }
            }
        }

        self.draw_status(vw, &g, fade);
        self.draw_bars(vw, &g, fade);

        if fade <= 0.01 {
            return;
        }
        self.fade.set(fade);
        let hov = |h: Hit| if vw.hovered == Some(h) { vw.hover_t } else { 0.0 };
        self.pressed(vw, Hit::Gear, GEAR, 0.85, || {
            self.circle(GEAR.x + 14.0, GEAR.y + 14.0, 14.0, dim(pal.hover, hov(Hit::Gear)));
            self.text(IC_GEAR, &self.fonts.icon16, GEAR, pal.t2);
        });
        // Presse-papiers : l'icône n'existe que s'il y a eu une copie.
        if !vw.clips.is_empty() {
            self.pressed(vw, Hit::Clip, CLIP, 0.85, || {
                let t = if vw.clip_view { 1.0 } else { hov(Hit::Clip) };
                self.circle(CLIP.x + 14.0, CLIP.y + 14.0, 14.0, dim(pal.hover, t));
                self.text(IC_CLIP, &self.fonts.icon16, CLIP, if vw.clip_view { pal.t1 } else { pal.t2 });
            });
        }
        if vw.clip_view {
            for (i, s) in vw.clips.iter().enumerate() {
                let r = clip_row(i);
                self.pressed(vw, Hit::ClipRow(i), r, 0.98, || {
                    self.fill_rr(r, 8.0, dim(pal.hover, hov(Hit::ClipRow(i))));
                    let line: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
                    self.text(&line, &self.fonts.body, R::new(r.x + 10.0, r.y, r.w - 20.0, r.h), pal.t1);
                });
            }
            return;
        }
        self.pressed(vw, Hit::Player, MEDIA, 0.97, || self.draw_media(vw, &hov));
        self.pressed(vw, Hit::AirPods, PODS, 0.96, || self.draw_pods(vw, &hov));
        self.pressed(vw, Hit::Drop, DROP, 0.96, || self.draw_drop(vw, &hov));
    }

    /// Dessine `f` rétréci autour du centre de `r` tant que `h` est enfoncé (k : échelle au fond).
    fn pressed(&self, vw: &View, h: Hit, r: R, k: f32, f: impl FnOnce()) {
        let d = match vw.press {
            Some((p, d)) if p == h && d > 0.001 => d,
            _ => return f(),
        };
        let k = 1.0 - (1.0 - k) * d;
        let (tx, ty) = ((r.x + r.w / 2.0) * (1.0 - k), (r.y + r.h / 2.0) * (1.0 - k));
        unsafe {
            let mut t = Matrix3x2::default();
            self.cur.GetTransform(&mut t);
            self.cur.SetTransform(&Matrix3x2 {
                M11: k * t.M11,
                M12: k * t.M12,
                M21: k * t.M21,
                M22: k * t.M22,
                M31: tx * t.M11 + ty * t.M21 + t.M31,
                M32: tx * t.M12 + ty * t.M22 + t.M32,
            });
            f();
            self.cur.SetTransform(&t);
        }
    }

    /// Dégradé radial d'une couleur vers le transparent, calé sur `r` : bords fondus.
    fn soft(&self, r: R, c: Rgba) -> Option<ID2D1RadialGradientBrush> {
        let a = c.3 * self.fade.get();
        let stop = |position: f32, a: f32| D2D1_GRADIENT_STOP { position, color: D2D1_COLOR_F { r: c.0, g: c.1, b: c.2, a } };
        unsafe {
            let stops = self.cur.CreateGradientStopCollection(&[stop(0.62, a), stop(1.0, 0.0)], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: v(r.x + r.w / 2.0, r.y + r.h / 2.0),
                gradientOriginOffset: v(0.0, 0.0),
                // √2 : les coins tombent à zéro, le milieu des bords garde ~80 %.
                radiusX: r.w / 2.0 * 1.42,
                radiusY: r.h / 2.0 * 1.42,
            };
            self.cur.CreateRadialGradientBrush(&props, None, &stops).ok()
        }
    }

    /// Bande du haut, visible fermée comme ouverte :
    /// [app] [barres] ……… [casque] [heure]
    fn draw_status(&self, vw: &View, g: &Geo, fade: f32) {
        let pal = vw.pal;
        let l = CX - g.w / 2.0 + 16.0;
        self.app_badge(vw.media, R::new(l, 7.0, 18.0, 18.0), pal);
        // Anneau d'avancement du morceau autour de l'icône.
        if let (true, Some(p)) = (vw.media.has_session, vw.media.progress()) {
            let tint = if vw.media.playing { source_tint(vw.media.app, pal) } else { pal.t3 };
            self.ring(l + 9.0, 16.0, 12.0, p, alpha(pal.t3, 0.35), tint);
        }

        // À droite ; la place de l'engrenage (et du presse-papiers) se libère à l'ouverture.
        let icons = if vw.clips.is_empty() { 36.0 } else { 68.0 };
        let xr = CX + g.w / 2.0 - 16.0 - icons * fade;
        self.text(vw.time, &self.fonts.clock, R::new(xr - 48.0, 0.0, 48.0, 32.0), pal.t1);
        if vw.headphones {
            self.text(IC_HEADPHONES, &self.fonts.icon14, R::new(xr - 60.0, 8.0, 16.0, 16.0), pal.t2);
        }
    }

    /// Barres de fréquence, juste après l'icône de l'app. Toujours là : au repos
    /// (rien ne joue, ou silence) elles restent posées, à leur hauteur minimale.
    fn draw_bars(&self, vw: &View, g: &Geo, _fade: f32) {
        let tint = if vw.media.playing { source_tint(vw.media.app, vw.pal) } else { vw.pal.t3 };
        let x = BARS_X + (W_CLOSED - g.w) / 2.0;
        for i in 0..BARS {
            let h = 3.0 + 13.0 * vw.levels[i];
            self.fill_rr(R::new(x + i as f32 * 5.0, 16.0 - h / 2.0, 3.0, h), 1.5, tint);
        }
    }

    /// Cercle de fond puis arc de `frac` tour, depuis midi, dans le sens horaire.
    fn ring(&self, cx: f32, cy: f32, r: f32, frac: f32, track: Rgba, c: Rgba) {
        unsafe {
            let e = D2D1_ELLIPSE { point: v(cx, cy), radiusX: r, radiusY: r };
            self.cur.DrawEllipse(&e, self.color(track), 2.0, None);
            if frac >= 0.999 {
                self.cur.DrawEllipse(&e, self.color(c), 2.0, None);
                return;
            }
            if frac <= 0.0 {
                return;
            }
            let a = frac * std::f32::consts::TAU;
            let Ok(path) = self.d2d.CreatePathGeometry() else { return };
            let Ok(s) = path.Open() else { return };
            s.BeginFigure(v(cx, cy - r), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: v(cx + r * a.sin(), cy - r * a.cos()),
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if frac > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
            if s.Close().is_ok() {
                self.cur.DrawGeometry(&path, self.color(c), 2.0, &self.round);
            }
        }
    }

    /// Icône de l'app en cours (YouTube dessiné, les autres depuis leur exe).
    fn app_badge(&self, m: &MediaInfo, r: R, pal: &Palette) {
        if m.app == AppKind::YouTube {
            self.fill_rr(R::new(r.x, r.y + 2.5, r.w, r.h - 5.0), 4.0, hex(0xFF0033));
            let (x, y) = (r.x + 7.0, r.y + 5.5);
            if let Some(tri) = self.path(&[(x, y), (x, y + 7.0), (x + 5.5, y + 3.5)]) {
                unsafe { self.cur.FillGeometry(&tri, self.color(hex(0xFFFFFF)), None) };
            }
        } else if let Some((_, bmp)) = &self.icon {
            self.image(bmp, r, 4.0);
        } else {
            self.text(IC_MUSIC, &self.fonts.icon14, r, pal.t2);
        }
    }

    fn card(&self, r: R, pal: &Palette, hover: f32) {
        self.fill_rr(r, 12.0, pal.surface);
        self.fill_rr(r, 12.0, dim(pal.hover, hover));
    }

    /// Lecteur : la pochette très floutée en fond, bords fondus dans l'encoche,
    /// textes et commandes en blanc.
    fn draw_media(&self, vw: &View, hov: &dyn Fn(Hit) -> f32) {
        let m = vw.media;
        // Changement de morceau : le fond remonte en fondu, pochette et titres glissent en place.
        let (base, t) = (self.fade.get(), vw.track_t);
        self.fade.set(base * (0.4 + 0.6 * t));
        let art = self.art.as_ref().filter(|_| m.has_session);
        let white = hex(0xFFFFFF);
        // Contrastes sur le fond (luminance ≤ 0,08 par pixel) : t2 ≥ 6:1, t3 ≥ 4,5:1.
        let (t1, t2, t3, hover) = match art {
            Some(_) => (white, alpha(white, 0.78), alpha(white, 0.65), alpha(white, 0.12)),
            None => (vw.pal.t1, vw.pal.t2, vw.pal.t3, vw.pal.hover),
        };
        match art.and_then(|a| a.2.as_ref()) {
            Some(bd) => unsafe {
                // Pochette carrée étirée pour couvrir la carte, centrée verticalement.
                let props = D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                };
                let sz = bd.GetSize();
                let k = MEDIA.w / sz.width;
                let rr = D2D1_ROUNDED_RECT { rect: MEDIA.d2d(), radiusX: 12.0, radiusY: 12.0 };
                if let (Ok(b), Ok(geo), Some(mask)) = (
                    self.cur.CreateBitmapBrush(bd, Some(&props), None),
                    self.d2d.CreateRoundedRectangleGeometry(&rr),
                    self.soft(MEDIA, white),
                ) {
                    b.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: MEDIA.x, M32: MEDIA.y + (MEDIA.h - sz.height * k) / 2.0 });
                    self.cur.FillGeometry(&geo, &b, &mask);
                }
                self.fade.set(base);
                if let Some(h) = self.soft(MEDIA, dim(hover, hov(Hit::Player))) {
                    self.cur.FillRoundedRectangle(&rr, &h);
                }
            },
            None => {
                self.fill_rr(MEDIA, 12.0, vw.pal.surface);
                self.fade.set(base);
                self.fill_rr(MEDIA, 12.0, dim(hover, hov(Hit::Player)));
            }
        }

        // Pochette : grandit de 92 à 100 % en apparaissant.
        self.fade.set(base * t);
        let k = 0.92 + 0.08 * t;
        let cover = R::new(COVER.x + COVER.w * (1.0 - k) / 2.0, COVER.y + COVER.h * (1.0 - k) / 2.0, COVER.w * k, COVER.h * k);
        match art {
            Some((_, bmp, _)) => self.image(bmp, cover, 8.0),
            None => {
                self.fill_rr(cover, 8.0, hover);
                self.text(IC_MUSIC, &self.fonts.icon24, cover, t3);
            }
        }

        let x = COVER.x + COVER.w + 12.0;
        let w = MEDIA.x + MEDIA.w - 12.0 - x;
        let (title, sub, src) = if m.has_session && !m.title.is_empty() {
            (m.title.as_str(), if m.artist.is_empty() { "Artiste inconnu" } else { m.artist.as_str() }, m.app_name.as_str())
        } else if m.has_session {
            ("En pause", "", m.app_name.as_str())
        } else {
            ("Rien en lecture", "Ouvrir Spotify", "")
        };
        let dy = (1.0 - t) * 8.0;
        self.text(title, &self.fonts.title, R::new(x, 50.0 + dy, w, 18.0), t1);
        self.text(sub, &self.fonts.body, R::new(x, 68.0 + dy * 1.3, w, 16.0), t2);
        self.text(src, &self.fonts.label, R::new(x, 86.0 + dy * 1.6, w, 16.0), t3);
        self.fade.set(base);

        // Commandes en icônes pleines (façon SF Symbols *.fill), qui s'enfoncent au clic.
        for (r, h) in [(PREV, Hit::Prev), (PLAY, Hit::Play), (NEXT, Hit::Next)] {
            self.pressed(vw, h, r, 0.8, || {
                self.circle(r.x + 14.0, r.y + 14.0, 14.0, dim(hover, hov(h)));
                let c = if !m.has_session && h != Hit::Play { t3 } else { t1 };
                let (x, y) = (r.x + 14.0, r.y + 14.0);
                match h {
                    Hit::Play if m.playing => {
                        self.fill_rr(R::new(x - 5.5, y - 7.0, 4.0, 14.0), 1.2, c);
                        self.fill_rr(R::new(x + 1.5, y - 7.0, 4.0, 14.0), 1.2, c);
                    }
                    Hit::Play => self.glyph(&[&[(x - 4.5, y - 7.5), (x - 4.5, y + 7.5), (x + 7.5, y)]], c),
                    Hit::Next => self.glyph(&[&[(x - 8.0, y - 5.5), (x - 8.0, y + 5.5), (x, y)], &[(x, y - 5.5), (x, y + 5.5), (x + 8.0, y)]], c),
                    _ => self.glyph(&[&[(x + 8.0, y - 5.5), (x + 8.0, y + 5.5), (x, y)], &[(x, y - 5.5), (x, y + 5.5), (x - 8.0, y)]], c),
                }
            });
        }
    }

    /// Polygones pleins aux coins adoucis par un trait à jointures rondes.
    fn glyph(&self, polys: &[&[(f32, f32)]], c: Rgba) {
        for pts in polys {
            if let Some(g) = self.path(pts) {
                unsafe {
                    self.cur.FillGeometry(&g, self.color(c), None);
                    self.cur.DrawGeometry(&g, self.color(c), 1.5, &self.round);
                }
            }
        }
    }

    fn draw_pods(&self, vw: &View, hov: &dyn Fn(Hit) -> f32) {
        let pal = vw.pal;
        let p = vw.pods;
        self.card(PODS, pal, hov(Hit::AirPods));
        let x = PODS.x + 12.0;
        let w = PODS.w - 24.0;

        if let Some((_, bmp)) = &self.pods_img {
            let dest = D2D_RECT_F { left: x, top: 44.0, right: x + pods3d::W, bottom: 44.0 + pods3d::H };
            let op = if p.connected || !p.found { 1.0 } else { 0.55 };
            unsafe {
                self.cur.DrawBitmap(bmp, Some(&dest), op * self.fade.get(), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }

        let name = if p.name.is_empty() { "AirPods" } else { p.name.as_str() };
        self.text(name, &self.fonts.title, R::new(x, 94.0, w, 16.0), pal.t1);
        // Détail gauche/droite/boîtier quand les AirPods l'annoncent, sinon niveau global.
        let pct = |v: Option<(u8, bool)>| v.map(|(b, c)| format!("{b}\u{202F}%{}", if c { " \u{26A1}" } else { "" }));
        let [l, r, case] = vw.buds;
        let detailed = p.connected && (l.is_some() || r.is_some());
        let status = match (p.found, p.connected, p.battery) {
            (false, _, _) => "Non appairés".to_string(),
            _ if detailed => match (pct(l), pct(r)) {
                (Some(a), Some(b)) if a == b => a,
                (a, b) => format!("G {} · D {}", a.as_deref().unwrap_or("–"), b.as_deref().unwrap_or("–")),
            },
            (true, true, Some(b)) => format!("{b}\u{202F}% · Connectés"),
            (true, true, None) => "Connectés".to_string(),
            (true, false, _) => "Déconnectés".to_string(),
        };
        self.text(&status, &self.fonts.label, R::new(x, 112.0, w, 16.0), pal.t2);

        if detailed {
            if let Some(c) = pct(case) {
                self.text(&format!("Boîtier {c}"), &self.fonts.label, R::new(x, 128.0, w, 16.0), pal.t3);
            }
            return;
        }
        self.fill_rr(R::new(x, 134.0, w, 4.0), 2.0, pal.hairline);
        if let (true, Some(b)) = (p.connected, p.battery) {
            let c = if b <= 20 { pal.danger } else { pal.accent };
            self.fill_rr(R::new(x, 134.0, (w * b as f32 / 100.0).max(4.0), 4.0), 2.0, c);
        }
    }

    fn draw_drop(&self, vw: &View, hov: &dyn Fn(Hit) -> f32) {
        let pal = vw.pal;
        let r = DROP;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: r.x + 0.5, top: r.y + 0.5, right: r.x + r.w - 0.5, bottom: r.y + r.h - 0.5 },
            radiusX: 12.0,
            radiusY: 12.0,
        };
        if vw.drop == DropState::Over {
            self.fill_rr(r, 12.0, alpha(pal.accent, 0.14));
            unsafe { self.cur.DrawRoundedRectangle(&rr, self.color(pal.accent), 1.0, None) }
        } else {
            self.fill_rr(r, 12.0, dim(pal.hover, hov(Hit::Drop)));
            unsafe { self.cur.DrawRoundedRectangle(&rr, self.color(alpha(pal.t3, 0.5)), 1.0, &self.dash) }
        }
        let (icon, icon_c, title, sub) = match vw.drop {
            DropState::Idle => (IC_SHARE, pal.t2, "Blip", "Déposer ici"),
            DropState::Over => (IC_SHARE, pal.accent, "Blip", "Relâcher pour envoyer"),
            DropState::Sending => (IC_SHARE, pal.t2, "Envoi…", "Ouverture de Blip"),
            DropState::Sent => (IC_CHECK, pal.accent, "Envoyé", "Choisis l'appareil"),
            DropState::Failed => (IC_ERROR, pal.danger, "Échec", "Blip introuvable"),
        };
        self.text(icon, &self.fonts.icon20, R::new(r.x, 64.0, r.w, 24.0), icon_c);
        self.text(title, &self.fonts.title_c, R::new(r.x + 8.0, 94.0, r.w - 16.0, 18.0), pal.t1);
        self.text(sub, &self.fonts.label_c, R::new(r.x + 8.0, 112.0, r.w - 16.0, 16.0), pal.t3);
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.memdc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.memdc);
        }
    }
}
