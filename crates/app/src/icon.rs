//! The desktop icon, its Settings PNG, and the small frames shared with the notification area.
//! The test checks the assets against the paper-cut artwork.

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

    fn artwork() -> (Vec<u8>, usize) {
        let mut reader =
            png::Decoder::new(&include_bytes!("../assets/codenotch-paper-cut.png")[..])
                .read_info()
                .unwrap();
        let mut rgba = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert_eq!((info.width, info.height), (1254, 1254));
        let width = info.width as usize;

        // Clip stray edge pixels around the transparent squircle without touching the source.
        for (i, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i % width) as i32;
            let y = (i / width) as i32;
            let dx = x - x.clamp(257, 993);
            let dy = y - y.clamp(268, 1003);
            if dx * dx + dy * dy > 223 * 223 {
                pixel[3] = 0;
            }
        }
        (rgba, width)
    }

    /// Area filter with alpha-weighted RGB so transparent pixels don't tint the outline.
    fn downsample(source: &[u8], width: usize, size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 * size * size);
        let area = (width * width) as u64;
        for y in 0..size {
            let (top, bottom) = (y * width, (y + 1) * width);
            for x in 0..size {
                let (left, right) = (x * width, (x + 1) * width);
                let mut alpha = 0;
                let mut rgb = [0; 3];
                for sy in top / size..bottom.div_ceil(size) {
                    let h = bottom.min((sy + 1) * size) - top.max(sy * size);
                    for sx in left / size..right.div_ceil(size) {
                        let w = right.min((sx + 1) * size) - left.max(sx * size);
                        let start = (sy * width + sx) * 4;
                        let weight = (h * w) as u64 * u64::from(source[start + 3]);
                        alpha += weight;
                        for (channel, sum) in rgb.iter_mut().enumerate() {
                            *sum += weight * u64::from(source[start + channel]);
                        }
                    }
                }
                out.extend(rgb.map(|sum| ((sum + alpha / 2) / alpha.max(1)) as u8));
                out.push(((alpha + area / 2) / area) as u8);
            }
        }
        out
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
        let (source, width) = artwork();
        SIZES
            .iter()
            .map(|&s| (s, png(&downsample(&source, width, s as usize), s)))
            .collect()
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
        for (name, expected) in [
            ("codenotch.ico", &fresh),
            ("codenotch-settings-logo.png", logo),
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
    fn tray_artwork_decodes_the_small_desktop_frames() {
        for size in codenotch_platform::tray::icon::SIZES {
            let rgba = super::tray_artwork(size).unwrap();
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            assert_eq!(rgba[3], 0);
            assert!(rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 180 && p[1] < 110 && p[3] >= 240));
        }
    }
}
