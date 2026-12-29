//! The desktop icon, its Settings PNG, and the small frames shared with the notification area.
//!
//! The mark: a near-black rounded tile with a grey hairline (the card surface of the dark
//! theme) holding one white open ring — a quota gauge and the C of CodeNotch — whose missing
//! segment on the right is a small blue capsule, the notch. The test draws every frame from the
//! geometry below (small frames get their own geometry on the pixel grid instead of a blind
//! downscale), and checks the committed `codenotch.ico`, `codenotch-settings-logo.png` and the
//! master `codenotch-logo.svg` against it.

use codenotch_core::{Error, Result};
use codenotch_ui_settings::SIDEBAR_LOGO_ASSET;
use std::borrow::Cow;

pub(crate) struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok((path == SIDEBAR_LOGO_ASSET)
            .then(|| Cow::Borrowed(&include_bytes!("../assets/codenotch-settings-logo.png")[..])))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        Ok(SIDEBAR_LOGO_ASSET
            .starts_with(path)
            .then(|| gpui::SharedString::from(SIDEBAR_LOGO_ASSET))
            .into_iter()
            .collect())
    }
}

/// Decode the matching PNG frame from the app's own ICO for the notification area.
pub(crate) fn tray_artwork(size: u32) -> Result<Vec<u8>> {
    let ico = include_bytes!("../assets/codenotch.ico");
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let frame = ico
        .get(6..6 + count * 16)
        .and_then(|entries| {
            entries
                .as_chunks::<16>()
                .0
                .iter()
                .find(|e| u32::from(e[0]) == size && u32::from(e[1]) == size)
        })
        .and_then(|entry| {
            let length = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
            let start = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
            ico.get(start..start.checked_add(length)?)
        })
        .ok_or_else(|| Error::other(format!("application icon has no {size} px tray frame")))?;
    let png_error =
        |err: png::DecodingError| Error::other(format!("cannot read tray artwork: {err}"));
    let mut reader = png::Decoder::new(frame).read_info().map_err(png_error)?;
    let mut rgba = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut rgba).map_err(png_error)?;
    if info.width != size
        || info.height != size
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
    {
        return Err(Error::other("unexpected tray artwork format"));
    }
    rgba.truncate(info.buffer_size());
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
    /// Tile, its hairline, the ring and the notch.
    const TILE: [u8; 3] = [0x11, 0x11, 0x11];
    const HAIRLINE: [u8; 3] = [0x3A, 0x3A, 0x3A];
    const RING: [u8; 3] = [0xF5, 0xF5, 0xF5];
    const NOTCH: [u8; 3] = [0x4D, 0x82, 0xFF];
    /// Centre of the box, the tile and the ring.
    const C: f64 = 128.0;

    /// Geometry of one frame class, in units of a 256 px box.
    #[derive(Clone, Copy)]
    struct Geo {
        /// Transparent margin around the tile, the tile's corner radius and its hairline.
        margin: f64,
        radius: f64,
        line: f64,
        /// Ring: outer and inner radius, and the half-angle at which its round ends are
        /// centred (degrees from the rightward direction).
        outer: f64,
        inner: f64,
        gap_deg: f64,
        /// Notch capsule: as wide as the ring's stroke and lying on it; its height.
        cap_h: f64,
    }

    /// Large frames (48 px and up) and the master SVG.
    const LARGE: Geo = Geo {
        margin: 8.0,
        radius: 56.0,
        line: 4.0,
        outer: 84.0,
        inner: 58.0,
        gap_deg: 46.0,
        cap_h: 58.0,
    };
    /// 32–40 px: full bleed, on the 32 px grid (hairline 1 px, stroke 3 px, notch 3 × 8 px).
    const MEDIUM: Geo = Geo {
        margin: 0.0,
        radius: 56.0,
        line: 8.0,
        outer: 88.0,
        inner: 64.0,
        gap_deg: 48.0,
        cap_h: 64.0,
    };
    /// 16–24 px: on the 16 px grid (hairline 1 px, stroke 2 px, notch 2 × 4 px).
    const SMALL: Geo = Geo {
        margin: 0.0,
        radius: 56.0,
        line: 16.0,
        outer: 96.0,
        inner: 64.0,
        gap_deg: 52.0,
        cap_h: 64.0,
    };

    impl Geo {
        fn stroke(&self) -> f64 {
            self.outer - self.inner
        }
        /// Radius of the ring's centre line.
        fn mid(&self) -> f64 {
            (self.outer + self.inner) / 2.0
        }
        /// Centre of the ring's lower round end (the upper one mirrors it).
        fn end(&self) -> (f64, f64) {
            let (sin, cos) = self.gap_deg.to_radians().sin_cos();
            (C + self.mid() * cos, C + self.mid() * sin)
        }
    }

    fn geo_for(size: u32) -> Geo {
        match size {
            0..=24 => SMALL,
            25..=40 => MEDIUM,
            _ => LARGE,
        }
    }

    /// Inside the tile shrunk by `inset`.
    fn in_tile(g: &Geo, inset: f64, x: f64, y: f64) -> bool {
        let (lo, hi) = (g.margin + inset, 256.0 - g.margin - inset);
        let r = g.radius - inset;
        let qx = x.clamp(lo + r, hi - r);
        let qy = y.clamp(lo + r, hi - r);
        (x - qx).powi(2) + (y - qy).powi(2) <= r * r
    }

    fn in_ring(g: &Geo, x: f64, y: f64) -> bool {
        // Symmetric about the horizontal axis: work in the lower half.
        let (dx, dy) = (x - C, (y - C).abs());
        let d2 = dx * dx + dy * dy;
        let band = d2 <= g.outer * g.outer
            && d2 >= g.inner * g.inner
            && dy.atan2(dx) >= g.gap_deg.to_radians();
        let (ex, ey) = g.end();
        band || (x - ex).powi(2) + (C + dy - ey).powi(2) <= (g.stroke() / 2.0).powi(2)
    }

    fn in_notch(g: &Geo, x: f64, y: f64) -> bool {
        let half = g.stroke() / 2.0;
        let straight = g.cap_h / 2.0 - half;
        let qy = (y - C).clamp(-straight, straight);
        (x - C - g.mid()).powi(2) + (y - C - qy).powi(2) <= half * half
    }

    /// Colour of the artwork at a point, `None` outside the tile.
    fn colour(g: &Geo, x: f64, y: f64) -> Option<[u8; 3]> {
        in_tile(g, 0.0, x, y).then(|| {
            if in_ring(g, x, y) {
                RING
            } else if in_notch(g, x, y) {
                NOTCH
            } else if in_tile(g, g.line, x, y) {
                TILE
            } else {
                HAIRLINE
            }
        })
    }

    /// One frame: 8 × 8 samples per pixel, premultiplied average, straight RGBA out.
    fn frame(size: u32) -> Vec<u8> {
        const N: u32 = 8;
        let g = geo_for(size);
        let scale = 256.0 / f64::from(size);
        let mut out = Vec::with_capacity((size * size * 4) as usize);
        for py in 0..size {
            for px in 0..size {
                let (mut a, mut rgb) = (0u32, [0u32; 3]);
                for sy in 0..N {
                    for sx in 0..N {
                        let x = (f64::from(px) + (f64::from(sx) + 0.5) / f64::from(N)) * scale;
                        let y = (f64::from(py) + (f64::from(sy) + 0.5) / f64::from(N)) * scale;
                        let Some(c) = colour(&g, x, y) else {
                            continue;
                        };
                        a += 1;
                        for (sum, v) in rgb.iter_mut().zip(c) {
                            *sum += u32::from(v);
                        }
                    }
                }
                out.extend(rgb.map(|sum| ((sum + a / 2) / a.max(1)) as u8));
                out.push(((a * 255 + N * N / 2) / (N * N)) as u8);
            }
        }
        out
    }

    /// The master SVG of the large geometry (the same shapes the frames are drawn from).
    fn master_svg() -> String {
        let g = LARGE;
        let hex = |c: [u8; 3]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        let (ex, ey) = g.end();
        // The hairline is a stroke centred half its width inside the tile's edge.
        let inset = g.margin + g.line / 2.0;
        format!(
            concat!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"256\" height=\"256\" viewBox=\"0 0 256 256\">\n",
                "  <title>CodeNotch</title>\n",
                "  <!-- Generated by crates/app/src/icon.rs (CODENOTCH_WRITE_ICON=1): edit the geometry there. -->\n",
                "  <rect x=\"{inset}\" y=\"{inset}\" width=\"{side}\" height=\"{side}\" rx=\"{r}\" fill=\"{tile}\" stroke=\"{hairline}\" stroke-width=\"{line}\"/>\n",
                "  <path d=\"M{ex:.2} {ey:.2} A{mid} {mid} 0 1 1 {ex:.2} {top:.2}\" fill=\"none\" stroke=\"{ring}\" stroke-width=\"{stroke}\" stroke-linecap=\"round\"/>\n",
                "  <rect x=\"{capx}\" y=\"{capy}\" width=\"{stroke}\" height=\"{caph}\" rx=\"{capr}\" fill=\"{notch}\"/>\n",
                "</svg>\n"
            ),
            inset = inset,
            side = 256.0 - 2.0 * inset,
            r = g.radius - g.line / 2.0,
            tile = hex(TILE),
            hairline = hex(HAIRLINE),
            line = g.line,
            ex = ex,
            ey = ey,
            top = 2.0 * C - ey,
            mid = g.mid(),
            ring = hex(RING),
            stroke = g.stroke(),
            capx = C + g.inner,
            capy = C - g.cap_h / 2.0,
            caph = g.cap_h,
            capr = g.stroke() / 2.0,
            notch = hex(NOTCH),
        )
    }

    fn png(rgba: &[u8], size: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, size, size);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Best);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(rgba).unwrap();
        }
        out
    }

    fn artwork_sizes() -> Vec<(u32, Vec<u8>)> {
        SIZES.iter().map(|&s| (s, png(&frame(s), s))).collect()
    }

    /// ICO container with one PNG image per size (Vista+ format).
    fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0, 0, 1, 0]);
        out.extend_from_slice(&(images.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * images.len() as u32;
        for (size, data) in images {
            let dim = if *size >= 256 { 0 } else { *size as u8 };
            out.extend_from_slice(&[dim, dim, 0, 0]);
            out.extend_from_slice(&1u16.to_le_bytes()); // planes
            out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += data.len() as u32;
        }
        for (_, data) in images {
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn committed_icon_matches_the_artwork() {
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets");
        let images = artwork_sizes();
        let fresh = ico(&images);
        assert_eq!(&fresh[..4], &[0, 0, 1, 0]);
        let logo = &images.iter().find(|(size, _)| *size == 64).unwrap().1;
        let svg = master_svg().into_bytes();
        for (name, expected) in [
            ("codenotch.ico", &fresh),
            ("codenotch-settings-logo.png", logo),
            ("codenotch-logo.svg", &svg),
        ] {
            let path = assets.join(name);
            if std::env::var("CODENOTCH_WRITE_ICON").as_deref() == Ok("1") {
                std::fs::write(&path, expected).unwrap();
            }
            let committed = std::fs::read(path).unwrap();
            assert!(
                committed == *expected,
                "{name} is stale: run the test with CODENOTCH_WRITE_ICON=1"
            );
        }
    }

    #[test]
    fn every_frame_keeps_the_ring_the_opening_and_the_notch() {
        for size in SIZES {
            let rgba = frame(size);
            let at = |x: u32, y: u32| {
                let i = ((y * size + x) * 4) as usize;
                [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
            };
            let g = geo_for(size);
            let to_px = |v: f64| ((v / 256.0) * f64::from(size)).floor() as u32;
            let mid = to_px(C);
            let near = |p: [u8; 4], c: [u8; 3]| {
                p[3] == 255 && p.iter().zip(c).all(|(a, b)| a.abs_diff(b) < 48)
            };
            let left = at(to_px(C - g.mid()), mid);
            assert!(near(left, RING), "{size}: left of the ring {left:?}");
            assert!(near(at(mid, mid), TILE), "{size}: hollow");
            let notch = at(to_px(C + g.mid()), mid);
            assert!(near(notch, NOTCH), "{size}: notch {notch:?}");
            // The notch stays apart from the ring's ends: dark somewhere between the two.
            let (_, end) = g.end();
            let gap = (to_px(C + g.cap_h / 2.0)..=to_px(end - g.stroke() / 2.0))
                .map(|y| at(to_px(C + g.mid()), y)[0])
                .min();
            assert!(gap.is_some_and(|r| r < 0x60), "{size}: gap {gap:?}");
        }
    }

    #[test]
    fn tray_artwork_decodes_the_small_desktop_frames() {
        for size in codenotch_platform::tray::icon::SIZES {
            let rgba = super::tray_artwork(size).unwrap();
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            // The small frames are full bleed: the corner is the tile's rounded edge.
            assert!(rgba[3] < 255);
            let has = |c: [u8; 3]| {
                let mut pixels = rgba.as_chunks::<4>().0.iter();
                pixels.any(|p| p[3] == 255 && p.iter().zip(c).all(|(a, b)| a.abs_diff(b) < 24))
            };
            assert!(has(RING) && has(NOTCH), "{size}");
        }
    }
}
