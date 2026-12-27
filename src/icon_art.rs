//! The app icon, drawn from numbers: four designs (R1, R2, R4, R5) over a two-tone
//! tile, rasterised with signed distance fields at 512 px and reduced by `image`
//! for everything smaller. `brand.rs` feeds the same module to the studio's tiles
//! and to `app_icon.rs` (window + tray HICONs), so switching design or colour at
//! runtime repaints every place the app shows itself. `tools/make_icon.py` holds
//! the same geometry for the shipped PNG/ICO/SVG files and a test pins the two
//! together (the default master must match `assets-logo/png/mark-512.png`).

/// The tile square the geometry is written in.
pub const ART: u32 = 512;

/// The shipped icon design.
pub const DEFAULT_DESIGN: &str = "r5";
/// The shipped tile colour (the bottom stop of the gradient; 0 = the same).
pub const DEFAULT_COLOR: u32 = 0x3F8FE8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconDesign {
    R1,
    R2,
    R4,
    R5,
}

impl IconDesign {
    pub const ALL: [IconDesign; 4] = [IconDesign::R1, IconDesign::R2, IconDesign::R4, IconDesign::R5];

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "r1" => IconDesign::R1,
            "r2" => IconDesign::R2,
            "r4" => IconDesign::R4,
            _ => IconDesign::R5,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            IconDesign::R1 => "r1",
            IconDesign::R2 => "r2",
            IconDesign::R4 => "r4",
            IconDesign::R5 => "r5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IconDesign::R1 => "Cog frame",
            IconDesign::R2 => "Offset frames",
            IconDesign::R4 => "Play cog",
            IconDesign::R5 => "Split cog",
        }
    }
}

/// Colour presets the icon card offers, as (label, bottom hand-off colour).
pub const PALETTE_CHOICES: [(&str, u32); 6] = [
    ("Blue", 0x3F8FE8),
    ("Cyan", 0x0A86D6),
    ("Teal", 0x0F8F86),
    ("Coral", 0xF2545B),
    ("Honey", 0xFFB020),
    ("Deep", 0x0B1F24),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconPalette {
    pub top: [f32; 3],
    pub bottom: [f32; 3],
    pub ink: [f32; 3],
}

const fn rgb(v: u32) -> [f32; 3] {
    [
        ((v >> 16) & 0xFF) as f32,
        ((v >> 8) & 0xFF) as f32,
        (v & 0xFF) as f32,
    ]
}

/// Top, bottom and ink for a tile colour. The six presets keep their hand-picked
/// pairs; any other hex is lightened 40% toward white for the top and picks a
/// white or dark ink by luminance.
pub fn palette_for(colour: Option<u32>) -> IconPalette {
    let c = colour.unwrap_or(DEFAULT_COLOR) & 0xFF_FFFF;
    let preset: Option<([f32; 3], [f32; 3], [f32; 3])> = match c {
        0x3F8FE8 => Some((rgb(0x8BD3FF), rgb(0x3F8FE8), rgb(0xFFFFFF))),
        0x0A86D6 => Some((rgb(0x22C7FF), rgb(0x0A86D6), rgb(0xFFFFFF))),
        0x0F8F86 => Some((rgb(0x2DD4BF), rgb(0x0F8F86), rgb(0xFFFFFF))),
        0xF2545B => Some((rgb(0xFFA36B), rgb(0xF2545B), rgb(0xFFFFFF))),
        0xFFB020 => Some((rgb(0xFFD771), rgb(0xFFB020), rgb(0x4A2C12))),
        0x0B1F24 => Some((rgb(0x12343B), rgb(0x0B1F24), rgb(0x5EEAD4))),
        _ => None,
    };
    if let Some((top, bottom, ink)) = preset {
        return IconPalette { top, bottom, ink };
    }
    let bottom = rgb(c);
    let top = [
        (bottom[0] + (255.0 - bottom[0]) * 0.40).round(),
        (bottom[1] + (255.0 - bottom[1]) * 0.40).round(),
        (bottom[2] + (255.0 - bottom[2]) * 0.40).round(),
    ];
    let lum = (0.2126 * bottom[0] + 0.7152 * bottom[1] + 0.0722 * bottom[2]) / 255.0;
    let ink = if lum > 0.62 { [31.0, 26.0, 23.0] } else { [255.0, 255.0, 255.0] };
    IconPalette { top, bottom, ink }
}

// ---- signed distance fields (pixel centre coordinates, y down) ----

fn sd_round_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let r = r.min(hx).min(hy);
    let dx = (px - cx).abs() - (hx - r);
    let dy = (py - cy).abs() - (hy - r);
    let outside = dx.max(0.0).hypot(dy.max(0.0));
    let inside = dx.max(dy).min(0.0);
    outside + inside - r
}

fn sd_frame(px: f32, py: f32, half: f32, r: f32, sw: f32) -> f32 {
    sd_round_box(px, py, 256.0, 256.0, half, half, r).abs() - sw * 0.5
}

fn sd_polygon(px: f32, py: f32, verts: &[(f32, f32)]) -> f32 {
    let mut d = (px - verts[0].0).powi(2) + (py - verts[0].1).powi(2);
    let mut s = 1.0f32;
    let n = verts.len();
    for i in 0..n {
        let (vx, vy) = verts[i];
        let (wx, wy) = verts[(i + 1) % n];
        let (ex, ey) = (wx - vx, wy - vy);
        let t = (((px - vx) * ex + (py - vy) * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (dx, dy) = (px - (vx + ex * t), py - (vy + ey * t));
        d = d.min(dx * dx + dy * dy);
        let c1 = py >= vy;
        let c2 = py < wy;
        let c3 = ex * (py - vy) > ey * (px - vx);
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) {
            s = -s;
        }
    }
    s * d.sqrt()
}

struct Cog {
    r_out: f32,
    r_root: f32,
    r_in: f32,
    teeth: u32,
    tooth_w: f32,
    tooth_r: f32,
    start: f32,
}

fn sd_cog(px: f32, py: f32, c: &Cog) -> f32 {
    let (dx, dy) = (px - 256.0, py - 256.0);
    let ring = (dx.hypot(dy) - (c.r_root + c.r_in) * 0.5).abs() - (c.r_root - c.r_in) * 0.5;
    let mut d = ring;
    let th = c.r_out - c.r_root + 12.0;
    let hh = th * 0.5;
    let cy_local = -(c.r_out + c.r_root - 12.0) * 0.5;
    for k in 0..c.teeth {
        let ang = (c.start + k as f32 * 360.0 / c.teeth as f32).to_radians();
        let (cs, sn) = (ang.cos(), ang.sin());
        let rx = cs * dx + sn * dy;
        let ry = -sn * dx + cs * dy;
        d = d.min(sd_round_box(rx, ry, 0.0, cy_local, c.tooth_w * 0.5, hh, c.tooth_r));
    }
    d
}

const fn cog(r_out: f32, r_root: f32, r_in: f32, teeth: u32, tooth_w: f32, tooth_r: f32) -> Cog {
    Cog { r_out, r_root, r_in, teeth, tooth_w, tooth_r, start: 22.5 }
}

fn cov(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn over(c: &mut [f32; 4], rgb: [f32; 3], alpha: f32, tile_cov: f32) {
    let sa = alpha.clamp(0.0, 1.0) * tile_cov;
    if sa <= 0.0 {
        return;
    }
    let da = c[3];
    let oa = sa + da * (1.0 - sa);
    if oa <= 1e-6 {
        return;
    }
    for i in 0..3 {
        c[i] = (rgb[i] * sa + c[i] * da * (1.0 - sa)) / oa;
    }
    c[3] = oa;
}

/// RGBA8 master (512x512) for a design and tile colour.
pub fn render_rgba(design: IconDesign, colour: Option<u32>) -> Vec<u8> {
    let pal = palette_for(colour);
    let mut out = vec![0u8; (ART * ART * 4) as usize];
    let tri = [(246.0f32, 232.0f32), (246.0, 280.0), (286.0, 256.0)];
    for y in 0..ART {
        for x in 0..ART {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let tile_cov = cov(sd_round_box(px, py, 256.0, 256.0, 256.0, 256.0, 116.0));
            let t = (py / 512.0).clamp(0.0, 1.0);
            let bg = [
                pal.top[0] * (1.0 - t) + pal.bottom[0] * t,
                pal.top[1] * (1.0 - t) + pal.bottom[1] * t,
                pal.top[2] * (1.0 - t) + pal.bottom[2] * t,
            ];
            let mut c = [0.0f32; 4];
            over(&mut c, bg, tile_cov, 1.0);
            let ink = pal.ink;
            match design {
                IconDesign::R1 => {
                    over(&mut c, ink, cov(sd_frame(px, py, 172.0, 92.0, 34.0)), tile_cov);
                    over(&mut c, ink, cov(sd_cog(px, py, &cog(124.0, 92.0, 44.0, 8, 48.0, 12.0))), tile_cov);
                }
                IconDesign::R2 => {
                    over(&mut c, ink, 0.55 * cov(sd_frame(px, py, 166.0, 88.0, 34.0)), tile_cov);
                    over(&mut c, bg, cov(sd_frame(px, py, 172.0, 92.0, 62.0)), tile_cov);
                    over(&mut c, ink, cov(sd_frame(px, py, 172.0, 92.0, 34.0)), tile_cov);
                    over(&mut c, ink, cov(sd_cog(px, py, &cog(106.0, 78.0, 38.0, 8, 40.0, 10.0))), tile_cov);
                }
                IconDesign::R4 => {
                    over(&mut c, ink, cov(sd_frame(px, py, 152.0, 82.0, 32.0)), tile_cov);
                    over(&mut c, ink, cov(sd_cog(px, py, &cog(112.0, 84.0, 44.0, 8, 44.0, 11.0))), tile_cov);
                    over(&mut c, ink, cov(sd_polygon(px, py, &tri) - 6.0), tile_cov);
                }
                IconDesign::R5 => {
                    over(&mut c, ink, cov(sd_frame(px, py, 172.0, 92.0, 34.0)), tile_cov);
                    let cog_d = cov(sd_cog(px, py, &cog(118.0, 88.0, 42.0, 8, 46.0, 11.0)));
                    over(&mut c, ink, cog_d, tile_cov);
                    let tint = [
                        pal.top[0] * 0.55 + ink[0] * 0.45,
                        pal.top[1] * 0.55 + ink[1] * 0.45,
                        pal.top[2] * 0.55 + ink[2] * 0.45,
                    ];
                    let right = (px - 256.0 + 0.5).clamp(0.0, 1.0);
                    over(&mut c, tint, cog_d * right, tile_cov);
                }
            }
            let o = ((y * ART + x) * 4) as usize;
            for i in 0..3 {
                out[o + i] = (c[i] + 0.5).clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = (c[3] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_master_matches_the_shipped_png() {
        let shipped = image::load_from_memory(include_bytes!("../assets-logo/png/mark-512.png"))
            .expect("shipped master decodes")
            .into_rgba8();
        let mine = render_rgba(IconDesign::parse(DEFAULT_DESIGN), Some(DEFAULT_COLOR));
        assert_eq!(shipped.dimensions(), (ART, ART));
        let mut total = 0u64;
        let mut worst = 0u64;
        for (a, b) in shipped.as_raw().chunks_exact(4).zip(mine.chunks_exact(4)) {
            for i in 0..4 {
                let d = a[i].abs_diff(b[i]) as u64;
                total += d;
                worst = worst.max(d);
            }
        }
        let mean = total as f64 / (ART as f64 * ART as f64 * 4.0);
        assert!(mean < 3.0, "mean channel difference {mean:.2} is too large");
        assert!(worst <= 80, "worst pixel channel off by {worst}");
    }

    #[test]
    fn designs_and_colours_produce_different_masters() {
        let r5 = render_rgba(IconDesign::R5, None);
        let r1 = render_rgba(IconDesign::R1, None);
        assert_ne!(r5, r1);
        let teal = render_rgba(IconDesign::R5, Some(0x0F8F86));
        assert_ne!(r5, teal);
        let custom = render_rgba(IconDesign::R5, Some(0x7A3FD1));
        assert_ne!(r5, custom);
    }

    #[test]
    fn palette_presets_and_custom_derivation() {
        let blue = palette_for(None);
        assert_eq!(blue.bottom, [63.0, 143.0, 232.0]);
        let honey = palette_for(Some(0xFFB020));
        assert!(honey.ink[0] < 100.0, "honey uses dark ink");
        let purple = palette_for(Some(0x7A3FD1));
        assert_eq!(purple.ink, [255.0, 255.0, 255.0]);
        let pink = palette_for(Some(0xFF9AB0));
        assert!(pink.ink[0] < 100.0, "pale colours use dark ink");
    }
}
