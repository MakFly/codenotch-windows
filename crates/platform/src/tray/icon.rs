//! Optional usage bar drawn along the bottom of the application artwork (straight RGBA).

use codenotch_core::format::{grade, Grade};
use codenotch_core::Snapshot;

/// Sizes Windows asks for at 100/125/150/200 % scale.
pub const SIZES: [u32; 4] = [16, 20, 24, 32];

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconSpec {
    /// Percentage shown by the bar (0–100). `None` shows the plain mark.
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
    // Keep the bar short of full until the limit is reached.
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

// The notch's dark grade fills (emerald / amber / red 500), on a track light enough to show the
// empty part over the near-black tile, so the tray bar reads like the rings and the meters.
const TRACK: Rgba = [0x4A, 0x4A, 0x4A, 0xFF];
const GREEN: Rgba = [0x00, 0xBC, 0x7D, 0xFF];
const YELLOW: Rgba = [0xFE, 0x9A, 0x00, 0xFF];
const RED: Rgba = [0xFB, 0x2C, 0x36, 0xFF];
const GREY: Rgba = [0xA1, 0xA1, 0xA1, 0xFF];

/// Grade colour against the dark track.
pub fn grade_rgba(g: Grade) -> Rgba {
    match g {
        Grade::Ok => GREEN,
        Grade::Warn => YELLOW,
        Grade::Critical => RED,
        Grade::Unknown => GREY,
    }
}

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

/// Confine the indicator to the bottom of the frame so the logo stays recognizable at 16 px.
pub(super) fn draw_usage_bar(img: &mut [u8], spec: &IconSpec, size: u32) {
    let Some(value) = spec.figure else { return };
    let unit = size as f32 / 16.0;
    let left = 2.0 * unit;
    let right = 14.0 * unit;
    let top = 13.0 * unit;
    let bottom = 15.0 * unit;
    let radius = unit;
    let fill = left + (right - left) * f32::from(value.min(100)) / 100.0;
    let inside = |x: f32, y: f32| {
        let dx = x - x.clamp(left + radius, right - radius);
        let dy = y - (top + radius);
        dx * dx + dy * dy <= radius * radius
    };
    let color = grade_rgba(spec.grade);
    for y in top.floor() as u32..bottom.ceil() as u32 {
        for x in left.floor() as u32..right.ceil() as u32 {
            blend(img, size, x, y, TRACK, coverage(x, y, inside));
            let amount = coverage(x, y, |px, py| px < fill && inside(px, py));
            blend(img, size, x, y, color, amount);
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
    fn bar_preserves_the_artwork_above_it() {
        for size in SIZES {
            let base = [0xe7, 0x4d, 0x25, 0xff].repeat((size * size) as usize);
            let mut rgba = base.clone();
            draw_usage_bar(&mut rgba, &IconSpec::MARK, size);
            assert_eq!(rgba, base);

            let spec = IconSpec {
                figure: Some(99),
                grade: Grade::Critical,
            };
            draw_usage_bar(&mut rgba, &spec, size);
            let above_bar = (13 * size / 16 * size * 4) as usize;
            assert_eq!(&rgba[..above_bar], &base[..above_bar]);
            assert!(rgba.as_chunks::<4>().0.contains(&RED));
            assert_eq!(
                px(&rgba, size, size - 1, size - 1),
                [0xe7, 0x4d, 0x25, 0xff]
            );
        }
    }

    #[test]
    fn bar_shows_empty_half_and_full_usage_at_16_pixels() {
        let size = 16;
        let mut img = vec![0; (size * size * 4) as usize];
        for (figure, grade, first, last) in [
            (0, Grade::Ok, TRACK, TRACK),
            (50, Grade::Warn, YELLOW, TRACK),
            (100, Grade::Critical, RED, RED),
        ] {
            img.fill(0);
            draw_usage_bar(
                &mut img,
                &IconSpec {
                    figure: Some(figure),
                    grade,
                },
                size,
            );
            assert_eq!(px(&img, size, 7, 13), first);
            assert_eq!(px(&img, size, 8, 13), last);
            assert_eq!(px(&img, size, 15, 15)[3], 0);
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
