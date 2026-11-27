//! Optional usage badge composed over the application artwork (straight RGBA, top-down rows).
//! The dark badge keeps its coloured digits readable on light and dark taskbars.

use codenotch_core::format::{grade, Grade};
use codenotch_core::Snapshot;

/// Sizes Windows asks for at 100/125/150/200 % scale.
pub const SIZES: [u32; 4] = [16, 20, 24, 32];

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconSpec {
    /// Percentage drawn as digits (0–100); `None` = the plain mark.
    pub figure: Option<u8>,
    pub grade: Grade,
}

impl IconSpec {
    pub const MARK: IconSpec = IconSpec {
        figure: None,
        grade: Grade::Unknown,
    };
}

/// Icon for a snapshot: the worst headline percentage when `trayShowsUsage` is on.
pub fn icon_spec(snapshot: &Snapshot) -> IconSpec {
    let s = snapshot.settings();
    if !s.tray_shows_usage {
        return IconSpec::MARK;
    }
    let Some(p) = snapshot.worst_percent().filter(|p| p.is_finite()) else {
        return IconSpec::MARK;
    };
    let p = p.clamp(0.0, 100.0);
    // Never show 100 before the limit is really reached.
    let shown = if p < 100.0 {
        p.round().min(99.0)
    } else {
        100.0
    };
    IconSpec {
        figure: Some(shown as u8),
        grade: grade(Some(p), s.warn_percent(), s.critical_percent()),
    }
}

/// Snap a system small-icon size to one we draw.
pub fn snap_size(px: i32) -> u32 {
    let px = px.max(1) as u32;
    SIZES
        .iter()
        .copied()
        .min_by_key(|s| s.abs_diff(px))
        .unwrap_or(16)
}

type Rgba = [u8; 4];

const PLATE: Rgba = [0x14, 0x14, 0x14, 0xFF];
const GREEN: Rgba = [0x00, 0xFF, 0x88, 0xFF];
const YELLOW: Rgba = [0xF2, 0xFF, 0x00, 0xFF];
const RED: Rgba = [0xFF, 0x3F, 0x00, 0xFF];
const GREY: Rgba = [0xC7, 0xC7, 0xCC, 0xFF];

/// Grade colour (dark-theme palette: the plate is always dark).
pub fn grade_rgba(g: Grade) -> Rgba {
    match g {
        Grade::Ok => GREEN,
        Grade::Warn => YELLOW,
        Grade::Critical => RED,
        Grade::Unknown => GREY,
    }
}

/// 3×5 pixel font, rows top to bottom, 3 bits per row (MSB = left).
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// Source-over blend of `c` with coverage `a` (0–1) into pixel (x, y).
fn blend(img: &mut [u8], size: u32, x: u32, y: u32, c: Rgba, a: f32) {
    if a <= 0.0 || x >= size || y >= size {
        return;
    }
    let i = ((y * size + x) * 4) as usize;
    let sa = (f32::from(c[3]) / 255.0) * a.min(1.0);
    let da = f32::from(img[i + 3]) / 255.0;
    let oa = sa + da * (1.0 - sa);
    if oa <= 0.0 {
        return;
    }
    for k in 0..3 {
        let sc = f32::from(c[k]);
        let dc = f32::from(img[i + k]);
        img[i + k] = ((sc * sa + dc * da * (1.0 - sa)) / oa)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    img[i + 3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// 4×4 supersampled coverage of a shape given as an inside test in pixel coordinates.
fn coverage(x: u32, y: u32, inside: impl Fn(f32, f32) -> bool) -> f32 {
    const N: u32 = 4;
    let mut hits = 0;
    for sy in 0..N {
        for sx in 0..N {
            let px = x as f32 + (sx as f32 + 0.5) / N as f32;
            let py = y as f32 + (sy as f32 + 0.5) / N as f32;
            if inside(px, py) {
                hits += 1;
            }
        }
    }
    hits as f32 / (N * N) as f32
}

/// Keep the upper half of the artwork clear. The 3×5 stencil fits all three digits of
/// 100 at 16 px, and scales continuously at 125% and 150%.
pub(super) fn draw_usage_badge(img: &mut [u8], spec: &IconSpec, size: u32) {
    let Some(value) = spec.figure else { return };
    let digits = value.to_string();
    let digits = digits.as_bytes();
    let unit = size as f32 / 16.0;
    let edge = size as f32 - unit;
    let left = edge - (4 * digits.len() + 1) as f32 * unit;
    let top = edge - 7.0 * unit;
    let radius = 1.5 * unit;
    let inside = |x: f32, y: f32| {
        let dx = x - x.clamp(left + radius, edge - radius);
        let dy = y - y.clamp(top + radius, edge - radius);
        dx * dx + dy * dy <= radius * radius
    };
    let ink = |x: f32, y: f32| {
        let u = (x - left) / unit - 1.0;
        let v = (y - top) / unit - 1.0;
        if u < 0.0 || !(0.0..5.0).contains(&v) {
            return false;
        }
        let col = u as usize;
        let bit = col % 4;
        bit < 3
            && digits
                .get(col / 4)
                .is_some_and(|ch| DIGITS[(ch - b'0') as usize][v as usize] & (0b100 >> bit) != 0)
    };
    let color = grade_rgba(spec.grade);
    for y in top.floor() as u32..edge.ceil() as u32 {
        for x in left.floor() as u32..edge.ceil() as u32 {
            blend(img, size, x, y, PLATE, coverage(x, y, inside));
            blend(img, size, x, y, color, coverage(x, y, ink));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &[u8], size: u32, x: u32, y: u32) -> Rgba {
        let i = ((y * size + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2], img[i + 3]]
    }

    #[test]
    fn badge_preserves_the_artwork_outside_its_rectangle() {
        for size in SIZES {
            let base = [0xe7, 0x4d, 0x25, 0xff].repeat((size * size) as usize);
            let mut rgba = base.clone();
            draw_usage_badge(&mut rgba, &IconSpec::MARK, size);
            assert_eq!(rgba, base);

            let spec = IconSpec {
                figure: Some(99),
                grade: Grade::Critical,
            };
            draw_usage_badge(&mut rgba, &spec, size);
            let top_half = (size * size * 2) as usize;
            assert_eq!(&rgba[..top_half], &base[..top_half]);
            assert!(rgba.chunks_exact(4).any(|p| p == RED));
            assert_eq!(
                px(&rgba, size, size - 1, size - 1),
                [0xe7, 0x4d, 0x25, 0xff]
            );
        }
    }

    #[test]
    fn badges_draw_two_or_three_digits_at_16_pixels() {
        let size = 16;
        let mut img = vec![0; (size * size * 4) as usize];
        draw_usage_badge(
            &mut img,
            &IconSpec {
                figure: Some(61),
                grade: Grade::Warn,
            },
            size,
        );
        assert_eq!(px(&img, size, 7, 9), YELLOW);
        assert_eq!(px(&img, size, 8, 10), PLATE);
        assert_eq!(px(&img, size, 12, 9), YELLOW);
        assert_eq!(px(&img, size, 15, 15)[3], 0);

        img.fill(0);
        draw_usage_badge(
            &mut img,
            &IconSpec {
                figure: Some(100),
                grade: Grade::Critical,
            },
            size,
        );
        for x in [4, 7, 11] {
            assert_eq!(px(&img, size, x, 9), RED);
        }
    }

    #[test]
    fn spec_from_snapshot() {
        let mut snap = Snapshot::demo_at(1_763_000_000);
        // Demo worst headline: Cursor 97% (rate limited, still shows figures).
        let spec = icon_spec(&snap);
        assert_eq!(spec.figure, Some(97));
        assert_eq!(spec.grade, Grade::Critical);
        snap.config.settings.tray_shows_usage = false;
        assert_eq!(icon_spec(&snap), IconSpec::MARK);
        let empty = Snapshot::from_config(Default::default(), 0);
        assert_eq!(icon_spec(&empty), IconSpec::MARK);
    }

    #[test]
    fn size_snapping() {
        assert_eq!(snap_size(16), 16);
        assert_eq!(snap_size(18), 16);
        assert_eq!(snap_size(20), 20);
        assert_eq!(snap_size(24), 24);
        assert_eq!(snap_size(30), 32);
        assert_eq!(snap_size(48), 32);
        assert_eq!(snap_size(0), 16);
    }
}
