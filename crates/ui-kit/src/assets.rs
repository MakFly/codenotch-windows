//! Bundled UI assets: the Inter typeface and the icons the windows draw (Lucide, plus one
//! Tabler icon).
//!
//! * Inter (variable, SIL Open Font License 1.1, `assets/fonts/OFL.txt`) is registered with
//!   GPUI's text system by [`register_fonts`]; every window's text uses it (family
//!   [`INTER`]), with Segoe UI as the fallback when registration fails.
//! * Lucide icons (ISC License, `assets/icons/LICENSE-LUCIDE`), only the ones drawn, served
//!   under [`ICON_PREFIX`] by [`load_icon`] (the app's asset source calls it first).
//! * One Tabler icon (MIT License, `assets/icons/LICENSE-TABLER`): `grip-vertical`, the drag
//!   handle of the account rows, served the same way. Its six dots are filled 2-unit circles
//!   instead of Tabler's 1-unit circles stroked 2 wide (the same discs, drawn evenly at 12 px).

use std::borrow::Cow;

/// Family name DirectWrite gives the bundled Inter variable font (its text optical size).
pub const INTER: &str = "Inter Variable Text";

/// Asset path prefix of the bundled icons: `icons/<name>.svg`.
pub const ICON_PREFIX: &str = "icons/";

const INTER_TTF: &[u8] = include_bytes!("../assets/fonts/InterVariable.ttf");

/// Bundled icons, by file name: Lucide 1.43.0, except `grip-vertical` (Tabler Icons 3.64.0,
/// outline, dots filled instead of stroked).
const ICONS: &[(&str, &[u8])] = &[
    ("activity", include_bytes!("../assets/icons/activity.svg")),
    (
        "app-window",
        include_bytes!("../assets/icons/app-window.svg"),
    ),
    ("arrow-up", include_bytes!("../assets/icons/arrow-up.svg")),
    ("bell", include_bytes!("../assets/icons/bell.svg")),
    (
        "chart-column",
        include_bytes!("../assets/icons/chart-column.svg"),
    ),
    ("check", include_bytes!("../assets/icons/check.svg")),
    (
        "chevron-down",
        include_bytes!("../assets/icons/chevron-down.svg"),
    ),
    (
        "chevron-up",
        include_bytes!("../assets/icons/chevron-up.svg"),
    ),
    (
        "circle-alert",
        include_bytes!("../assets/icons/circle-alert.svg"),
    ),
    ("download", include_bytes!("../assets/icons/download.svg")),
    ("ellipsis", include_bytes!("../assets/icons/ellipsis.svg")),
    (
        "grip-vertical",
        include_bytes!("../assets/icons/grip-vertical.svg"),
    ),
    ("palette", include_bytes!("../assets/icons/palette.svg")),
    (
        "panel-left",
        include_bytes!("../assets/icons/panel-left.svg"),
    ),
    ("power", include_bytes!("../assets/icons/power.svg")),
    (
        "refresh-cw",
        include_bytes!("../assets/icons/refresh-cw.svg"),
    ),
    (
        "settings-2",
        include_bytes!("../assets/icons/settings-2.svg"),
    ),
    (
        "user-round",
        include_bytes!("../assets/icons/user-round.svg"),
    ),
    ("users", include_bytes!("../assets/icons/users.svg")),
];

/// Register Inter with the text system. Returns whether it is usable.
pub fn register_fonts(cx: &gpui::App) -> bool {
    match cx.text_system().add_fonts(vec![Cow::Borrowed(INTER_TTF)]) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("Inter could not be registered, falling back to Segoe UI: {err}");
            false
        }
    }
}

/// The SVG bytes of a bundled icon path (`icons/<name>.svg`), `None` for any other path.
pub fn load_icon(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix(ICON_PREFIX)?.strip_suffix(".svg")?;
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// Asset path of a bundled icon.
pub fn icon_path(name: &str) -> gpui::SharedString {
    format!("{ICON_PREFIX}{name}.svg").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Icon size in the windows (px), drawn from the icons' 24-unit grid.
    const ICON_PX: f32 = 16.0;

    #[test]
    fn every_icon_loads_parses_and_lands_on_whole_pixels() {
        for (name, bytes) in ICONS {
            assert_eq!(load_icon(&icon_path(name)), Some(*bytes), "{name}");
            let tree = usvg::Tree::from_data(bytes, &usvg::Options::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            // 24-unit grid (Lucide and Tabler), drawn into a whole-pixel 16 px box at a
            // whole-pixel origin.
            assert_eq!(
                (tree.size().width(), tree.size().height()),
                (24.0, 24.0),
                "{name}"
            );
            let scale = ICON_PX / tree.size().width();
            assert_eq!((tree.size().width() * scale).fract(), 0.0);
            assert!(tree.root().has_children(), "{name} draws nothing");
        }
        assert_eq!(load_icon("icons/missing.svg"), None);
        assert_eq!(load_icon("codenotch-glyphs/claude.svg"), None);
    }

    /// The drag handle at its drawn size (12 px, shadcn's `size-3`), rasterised the way GPUI's
    /// SVG renderer does: six equal 2 px dots, centres at x 4.5 | 7.5 and y 2.5 | 6 | 9.5, the
    /// two columns and the top / bottom rows identical, nothing else drawn (Tabler's transparent
    /// `M0 0h24v24H0z` frame stays invisible). Tabler draws each dot as a 1-unit circle stroked
    /// 2 units wide; tiny-skia rasterises that lopsided at 12 px (one side 128, the other 82),
    /// hence the bundled copy fills 2-unit circles: the same discs.
    #[test]
    fn grip_vertical_draws_six_equal_dots_at_12_px() {
        const PX: u32 = 12;
        let bytes = load_icon(&icon_path("grip-vertical")).expect("bundled");
        let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(PX, PX).unwrap();
        let scale = PX as f32 / tree.size().width();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let a = |x: usize, y: usize| pixmap.pixels()[y * PX as usize + x].alpha();

        // Nothing outside the dots: the outer frame, the band between rows, the corners.
        let ink_cols = 3..=8;
        let ink_rows = [1, 2, 3, 5, 6, 8, 9, 10];
        for y in 0..PX as usize {
            for x in 0..PX as usize {
                if !ink_cols.contains(&x) || !ink_rows.contains(&y) {
                    assert_eq!(a(x, y), 0, "ink at ({x}, {y})");
                }
            }
        }
        // Columns identical (the right one is the left one 3 px over), top and bottom rows
        // identical (7 px apart); each also mirrors the other within one alpha level (the 4x
        // supersampling of tiny-skia's anti-aliasing rounds the two halves of a disc apart).
        for y in 0..PX as usize {
            for x in 3..=5 {
                assert_eq!(a(x, y), a(x + 3, y), "columns differ at ({x}, {y})");
                assert!(
                    a(x, y).abs_diff(a(11 - x, y)) <= 1,
                    "not mirrored at ({x}, {y})"
                );
            }
        }
        for y in 1..=3 {
            for x in 0..PX as usize {
                assert_eq!(a(x, y), a(x, y + 7), "rows differ at ({x}, {y})");
                assert!(
                    a(x, y).abs_diff(a(x, 11 - y)) <= 1,
                    "not mirrored at ({x}, {y})"
                );
            }
        }
        // Six dots of the same ink (a 2 px disc each) at the expected centres.
        let dots = [
            (4.5, 2.5),
            (7.5, 2.5),
            (4.5, 6.0),
            (7.5, 6.0),
            (4.5, 9.5),
            (7.5, 9.5),
        ];
        let disc = std::f32::consts::PI * 255.0;
        for (cx, cy) in dots {
            let (mut ink, mut mx, mut my) = (0.0_f32, 0.0_f32, 0.0_f32);
            for y in 0..PX as usize {
                for x in 0..PX as usize {
                    let (px_cx, px_cy) = (x as f32 + 0.5, y as f32 + 0.5);
                    if (px_cx - cx).abs() < 1.6 && (px_cy - cy).abs() < 1.6 {
                        let v = f32::from(a(x, y));
                        ink += v;
                        mx += v * px_cx;
                        my += v * px_cy;
                    }
                }
            }
            assert!(
                (ink / disc - 1.0).abs() < 0.05,
                "dot ({cx}, {cy}) ink {ink}"
            );
            assert!(
                (mx / ink - cx).abs() < 0.05,
                "dot ({cx}, {cy}) x {}",
                mx / ink
            );
            assert!(
                (my / ink - cy).abs() < 0.05,
                "dot ({cx}, {cy}) y {}",
                my / ink
            );
        }
    }

    #[test]
    fn inter_is_the_variable_font_under_the_ofl() {
        assert!(INTER_TTF.windows(4).any(|w| w == b"fvar"));
        let ofl: Vec<u8> = "SIL Open Font License"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        assert!(INTER_TTF.windows(ofl.len()).any(|w| w == ofl.as_slice()));
    }

    /// The weights the windows use resolve to Inter's own named instances (no synthesis), the
    /// way GPUI's text system builds its font set from the bundled bytes.
    #[cfg(windows)]
    #[test]
    fn inter_weights_400_500_600_resolve_from_the_variable_font() {
        let got = gpui::codenotch_font_weights(INTER_TTF, INTER, &[400, 500, 600]).unwrap();
        assert_eq!(
            got.iter().map(|(w, _)| *w).collect::<Vec<_>>(),
            [400, 500, 600],
            "{got:?}"
        );
        for ((_, axis), want) in got.iter().zip([400.0, 500.0, 600.0]) {
            assert_eq!(*axis, want, "wght axis of the picked instance: {got:?}");
        }
    }

    /// ClearType through DirectWrite, without a window: the atlas bitmap of a glyph carries
    /// three different channels on its edges (a grayscale raster would have r = g = b).
    #[cfg(windows)]
    #[test]
    fn directwrite_cleartype_gives_three_channel_coverage() {
        let (w, h, bgra) = gpui::codenotch_cleartype_probe("Segoe UI", 'W', 14.0).unwrap();
        assert_eq!(bgra.len(), (w * h * 4) as usize);
        let coloured = bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0].abs_diff(p[2]) > 24 || p[0].abs_diff(p[1]) > 24)
            .count();
        let inked = bgra.as_chunks::<4>().0.iter().filter(|p| p[1] > 0).count();
        assert!(inked > 0, "nothing rasterised");
        assert!(
            coloured * 5 >= inked,
            "{coloured} of {inked} inked pixels have distinct channels"
        );
        assert!(
            bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 0),
            "alpha is unused"
        );
    }
}
