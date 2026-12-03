//! AirPods dessinés en volume (dégradés Direct2D), selon le modèle détecté.
//! Rendu une seule fois dans un bitmap mis en cache, jamais à chaque image.

use crate::airpods::Model;
use windows::{
    core::Result,
    Foundation::Numerics::Matrix3x2,
    Win32::Graphics::Direct2D::{Common::*, *},
};

pub const W: f32 = 92.0;
pub const H: f32 = 46.0;

fn c(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 255) as f32 / 255.0,
        g: ((hex >> 8) & 255) as f32 / 255.0,
        b: (hex & 255) as f32 / 255.0,
        a,
    }
}

fn p(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

struct Ctx<'a> {
    rt: &'a ID2D1RenderTarget,
    light: bool,
}

impl Ctx<'_> {
    fn stops(&self, s: &[(f32, u32)]) -> Result<ID2D1GradientStopCollection> {
        let v: Vec<D2D1_GRADIENT_STOP> =
            s.iter().map(|(pos, col)| D2D1_GRADIENT_STOP { position: *pos, color: c(*col, 1.0) }).collect();
        unsafe { self.rt.CreateGradientStopCollection(&v, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }
    }

    fn linear(&self, a: D2D_POINT_2F, b: D2D_POINT_2F, s: &[(f32, u32)]) -> Result<ID2D1LinearGradientBrush> {
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: a, endPoint: b };
        unsafe { self.rt.CreateLinearGradientBrush(&props, None, &self.stops(s)?) }
    }

    fn radial(&self, center: D2D_POINT_2F, origin: D2D_POINT_2F, rx: f32, ry: f32, s: &[(f32, u32)]) -> Result<ID2D1RadialGradientBrush> {
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES { center, gradientOriginOffset: origin, radiusX: rx, radiusY: ry };
        unsafe { self.rt.CreateRadialGradientBrush(&props, None, &self.stops(s)?) }
    }

    fn solid(&self, hex: u32, a: f32) -> Result<ID2D1SolidColorBrush> {
        unsafe { self.rt.CreateSolidColorBrush(&c(hex, a), None) }
    }

    fn ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, b: &ID2D1Brush) {
        let e = D2D1_ELLIPSE { point: p(cx, cy), radiusX: rx, radiusY: ry };
        unsafe {
            self.rt.FillEllipse(&e, b);
            if self.light {
                if let Ok(o) = self.solid(0x000000, 0.10) {
                    self.rt.DrawEllipse(&e, &o, 0.6, None);
                }
            }
        }
    }

    fn rrect(&self, l: f32, t: f32, r: f32, b: f32, rad: f32, br: &ID2D1Brush) {
        let rr = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b }, radiusX: rad, radiusY: rad };
        unsafe {
            self.rt.FillRoundedRectangle(&rr, br);
            if self.light {
                if let Ok(o) = self.solid(0x000000, 0.10) {
                    self.rt.DrawRoundedRectangle(&rr, &o, 0.6, None);
                }
            }
        }
    }

    /// `lift` 0..1 : plus l'objet s'élève, plus l'ombre s'élargit et pâlit.
    fn shadow(&self, cx: f32, cy: f32, rx: f32, lift: f32) -> Result<()> {
        let a = if self.light { 0x22 } else { 0x55 };
        let rx = rx + 4.0 * lift;
        let b = self.radial(p(cx, cy), p(0.0, 0.0), rx, 3.5, &[(0.0, 0x000000), (1.0, 0x000000)])?;
        unsafe {
            b.SetOpacity(a as f32 / 255.0 * (1.0 - 0.45 * lift));
        }
        let e = D2D1_ELLIPSE { point: p(cx, cy), radiusX: rx, radiusY: 3.5 };
        unsafe { self.rt.FillEllipse(&e, &b) };
        Ok(())
    }
}

/// Dessine dans une zone W×H (coordonnées logiques).
/// `t` 0..1 : survol ; les écouteurs s'écartent et s'élèvent, le casque pivote.
pub fn draw(rt: &ID2D1RenderTarget, model: Model, light: bool, t: f32) -> Result<()> {
    let cx = Ctx { rt, light };
    match model {
        Model::Max => max(&cx, t),
        m => {
            cx.shadow(46.0, 42.5, 30.0, t)?;
            // Paire face à face, légèrement inclinée.
            bud(&cx, m, 34.0 - 4.0 * t, 13.0 - 3.0 * t, -1.0, -13.0 - 8.0 * t)?;
            bud(&cx, m, 58.0 + 4.0 * t, 13.0 - 3.0 * t, 1.0, 13.0 + 8.0 * t)?;
            Ok(())
        }
    }
}

fn set(rt: &ID2D1RenderTarget, x: f32, y: f32, sx: f32, deg: f32) {
    let (s, co) = deg.to_radians().sin_cos();
    let m = Matrix3x2 { M11: sx * co, M12: sx * s, M21: -s, M22: co, M31: x, M32: y };
    unsafe { rt.SetTransform(&m) };
}

/// Un écouteur : tête à l'origine, tige vers le bas. `sx = -1` pour le miroir.
fn bud(cx: &Ctx, model: Model, x: f32, y: f32, sx: f32, deg: f32) -> Result<()> {
    let rt = cx.rt;
    set(rt, x, y, sx, deg);
    let plastic_stem = [(0.0, 0xC9CDD3), (0.4, 0xFFFFFF), (0.75, 0xECEEF1), (1.0, 0xB4B9C1)];
    let plastic_head = [(0.0, 0xFFFFFF), (0.55, 0xF1F2F4), (1.0, 0xC2C6CC)];
    // Pro : silhouette des AirPods Pro 3, tige courte et large, coque plus ronde.
    let (stem_len, stem_w, head_rx, head_ry) = match model {
        Model::AirPods => (30.0, 3.5, 10.0, 9.0),
        Model::AirPods3 => (23.0, 3.4, 10.5, 9.5),
        _ => (18.0, 3.6, 11.0, 10.5),
    };

    // Embout silicone des Pro 3, plus grand, derrière la tête.
    if model == Model::Pro {
        let tip = cx.radial(p(-9.5, 1.5), p(-1.5, -2.0), 6.8, 7.8, &[(0.0, 0xEEF0F2), (0.7, 0xCFD3D8), (1.0, 0x9DA2AA)])?;
        cx.ellipse(-9.5, 1.5, 6.8, 7.8, &tip.into());
    }

    let stem = cx.linear(p(-stem_w, 0.0), p(stem_w, 0.0), &plastic_stem)?;
    cx.rrect(-stem_w, 3.0, stem_w, 3.0 + stem_len, stem_w, &stem.into());
    // Micro en bout de tige (AirPods classiques et 3/4).
    if model != Model::Pro {
        let mic = cx.linear(p(-stem_w, 0.0), p(stem_w, 0.0), &[(0.0, 0x8E949C), (0.5, 0xC4C8CE), (1.0, 0x80868E)])?;
        cx.rrect(-stem_w, stem_len, stem_w, 3.0 + stem_len, 1.6, &mic.into());
    } else {
        // Capteur de pression : petite ligne en creux.
        let groove = cx.solid(0x9AA0A8, 0.8)?;
        cx.rrect(-0.6, 8.0, 0.6, 14.0, 0.6, &groove.into());
    }
    // Reflet vertical sur la tige.
    let shine = cx.solid(0xFFFFFF, 0.55)?;
    cx.rrect(-1.6, 6.0, -0.8, stem_len - 1.0, 0.4, &shine.into());

    let head = cx.radial(p(0.0, 0.0), p(-3.5, -3.5), head_rx + 1.0, head_ry + 1.0, &plastic_head)?;
    cx.ellipse(0.0, 0.0, head_rx, head_ry, &head.into());
    // Grille du haut-parleur.
    let grille = cx.radial(p(-5.0, -0.5), p(0.0, 0.0), 3.0, 3.8, &[(0.0, 0x45484E), (1.0, 0x1C1E21)])?;
    let (gx, gy, grx, gry) = if model == Model::Pro { (2.5, -7.2, 3.0, 1.3) } else { (-5.0, -0.5, 2.5, 3.5) };
    cx.ellipse(gx, gy, grx, gry, &grille.into());
    // Capteur cardiaque des Pro 3, sur la face intérieure.
    if model == Model::Pro {
        let sensor = cx.solid(0x2A2C30, 0.9)?;
        cx.ellipse(-6.0, 4.5, 1.7, 1.3, &sensor.into());
    }
    // Point de lumière spéculaire.
    let spec = cx.radial(p(-3.0, -4.0), p(0.0, 0.0), 3.0, 2.2, &[(0.0, 0xFFFFFF), (1.0, 0xFFFFFF)])?;
    unsafe { spec.SetOpacity(0.8) };
    cx.ellipse(-3.0, -4.0, 2.2, 1.5, &spec.into());

    unsafe { rt.SetTransform(&Matrix3x2::identity()) };
    Ok(())
}

fn max(cx: &Ctx, t: f32) -> Result<()> {
    let rt = cx.rt;
    cx.shadow(46.0, 43.0, 32.0, t)?;
    // Survol : pivote de 6° autour de son centre.
    let (s, co) = (-6.0 * t).to_radians().sin_cos();
    let (ox, oy) = (46.0, 26.0);
    unsafe {
        rt.SetTransform(&Matrix3x2 { M11: co, M12: s, M21: -s, M22: co, M31: ox - co * ox + s * oy, M32: oy - s * ox - co * oy });
    }
    let r = max_body(cx);
    unsafe { rt.SetTransform(&Matrix3x2::identity()) };
    r
}

fn max_body(cx: &Ctx) -> Result<()> {
    let rt = cx.rt;
    // Arceau : arc épais façon maille.
    unsafe {
        let f = rt.GetFactory()?;

        let path = f.CreatePathGeometry()?;
        let s = path.Open()?;
        s.BeginFigure(p(24.0, 26.0), D2D1_FIGURE_BEGIN_HOLLOW);
        s.AddArc(&D2D1_ARC_SEGMENT {
            point: p(68.0, 26.0),
            size: D2D_SIZE_F { width: 22.0, height: 22.0 },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        s.EndFigure(D2D1_FIGURE_END_OPEN);
        s.Close()?;
        let band = cx.linear(p(0.0, 2.0), p(0.0, 14.0), &[(0.0, 0xF4F5F6), (1.0, 0xB4B8BE)])?;
        rt.DrawGeometry(&path, &band, 5.0, None);
    }
    let alu = [(0.0, 0xE9EAEC), (0.45, 0xB0B4BA), (1.0, 0xDDDFE2)];
    let cushion = cx.solid(0x2E3034, 1.0)?;
    let left = cx.linear(p(14.0, 0.0), p(34.0, 0.0), &alu)?;
    cx.rrect(14.0, 18.0, 33.0, 44.0, 8.0, &left.into());
    cx.rrect(30.0, 20.0, 36.0, 42.0, 3.0, &cushion.clone().into());
    let right = cx.linear(p(59.0, 0.0), p(78.0, 0.0), &alu)?;
    cx.rrect(59.0, 18.0, 78.0, 44.0, 8.0, &right.into());
    cx.rrect(56.0, 20.0, 62.0, 42.0, 3.0, &cushion.into());
    // Digital Crown.
    let crown = cx.linear(p(70.0, 0.0), p(74.0, 0.0), &[(0.0, 0xC8CBD0), (1.0, 0x9298A0)])?;
    cx.rrect(70.0, 14.5, 74.0, 18.5, 1.0, &crown.into());
    Ok(())
}
