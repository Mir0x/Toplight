// Pictogramme de Toplight : un écran avec son encoche.
// Partagé entre build.rs (icône de l'exe) et l'app (icône de la zone de notification).

/// Pixels ARGB (alpha non prémultiplié), ligne du haut en premier.
/// `bg` : fond en carré arrondi (icône d'application) ; sans fond, le dessin occupe toute l'icône.
pub fn notch_icon(size: u32, fg: (u8, u8, u8), bg: Option<(u8, u8, u8)>) -> Vec<u32> {
    fn rr(x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32) -> bool {
        if x < l || x > r || y < t || y > b {
            return false;
        }
        let cx = x.clamp(l + rad, r - rad);
        let cy = y.clamp(t + rad, b - rad);
        (x - cx).powi(2) + (y - cy).powi(2) <= rad * rad
    }
    // Dessin sur une grille de 32 ; avec fond, le pictogramme est réduit et centré.
    let k = if bg.is_some() { 0.66 } else { 1.0 };
    let shape = |x: f32, y: f32| -> bool {
        let x = 16.0 + (x - 16.0) / k;
        let y = 16.0 + (y - 16.0) / k;
        let outer = rr(x, y, 2.0, 5.0, 30.0, 27.0, 5.0);
        let inner = rr(x, y, 4.5, 7.5, 27.5, 24.5, 2.5);
        let notch = rr(x, y, 11.0, 5.0, 21.0, 11.5, 3.0);
        (outer && !inner) || notch
    };
    let s = 32.0 / size as f32;
    let mut out = vec![0u32; (size * size) as usize];
    for py in 0..size {
        for px in 0..size {
            let (mut f, mut b) = (0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (px as f32 + (sx as f32 + 0.5) / 4.0) * s;
                    let y = (py as f32 + (sy as f32 + 0.5) / 4.0) * s;
                    if shape(x, y) {
                        f += 1;
                    }
                    if rr(x, y, 0.5, 0.5, 31.5, 31.5, 7.0) {
                        b += 1;
                    }
                }
            }
            let px_val = match bg {
                None => {
                    let a = f * 255 / 16;
                    (a << 24) | ((fg.0 as u32) << 16) | ((fg.1 as u32) << 8) | fg.2 as u32
                }
                Some(bc) => {
                    let a = b * 255 / 16;
                    let t = f as f32 / 16.0;
                    let mix = |c1: u8, c2: u8| (c1 as f32 + (c2 as f32 - c1 as f32) * t).round() as u32;
                    (a << 24) | (mix(bc.0, fg.0) << 16) | (mix(bc.1, fg.1) << 8) | mix(bc.2, fg.2)
                }
            };
            out[(py * size + px) as usize] = px_val;
        }
    }
    out
}
