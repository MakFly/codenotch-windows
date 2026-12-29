//! Bundled UI assets: the Inter typeface and the Lucide icons the windows draw.
//!
//! * Inter (variable, SIL Open Font License 1.1, `assets/fonts/OFL.txt`) is registered with
//!   GPUI's text system by [`register_fonts`]; every window's text uses it (family
//!   [`INTER`]), with Segoe UI as the fallback when registration fails.
//! * Lucide icons (ISC License, `assets/icons/LICENSE-LUCIDE`), only the ones drawn, served
//!   under [`ICON_PREFIX`] by [`load_icon`] (the app's asset source calls it first).

use std::borrow::Cow;

/// Family name DirectWrite gives the bundled Inter variable font (its text optical size).
pub const INTER: &str = "Inter Variable Text";

/// Asset path prefix of the bundled icons: `icons/<name>.svg`.
pub const ICON_PREFIX: &str = "icons/";

const INTER_TTF: &[u8] = include_bytes!("../assets/fonts/InterVariable.ttf");

/// Lucide 1.43.0 icons, by file name.
const ICONS: &[(&str, &[u8])] = &[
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

    /// Icon size in the windows (px) and the Lucide grid it is drawn from.
    const ICON_PX: f32 = 16.0;

    #[test]
    fn every_icon_loads_parses_and_lands_on_whole_pixels() {
        for (name, bytes) in ICONS {
            assert_eq!(load_icon(&icon_path(name)), Some(*bytes), "{name}");
            let tree = usvg::Tree::from_data(bytes, &usvg::Options::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            // 24-unit Lucide grid, drawn into a whole-pixel 16 px box at a whole-pixel origin.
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
