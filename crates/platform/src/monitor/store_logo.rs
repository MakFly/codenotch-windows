//! The logo of a packaged (Microsoft Store or system) app, for an executable that embeds no
//! icon: `WhatsApp.Root.exe`, `PhoneExperienceHost.exe` and the like.
//!
//! For an exe under `<drive>:\…\WindowsApps\<package>\` or `\SystemApps\<package>\`: the
//! package's `AppxManifest.xml` (readable without elevation, at most 4 MiB) names, for the
//! `<Application>` whose `Executable` is this exe, a `Square44x44Logo`. The file on disk carries
//! qualifiers (`AppList.targetsize-256_altform-unplated.png`, `AppIcon.scale-200.png`): the best
//! one is chosen from the folder's listing ([`choose_logo`]), decoded with size limits, refused
//! when it is a one-colour white or black glyph that would vanish on one theme
//! ([`is_mono_glyph`]), and trimmed of the wide transparent margin tiles often carry
//! ([`trim_to_content`]). The logo path must stay inside the package.
//!
//! Nothing is logged or written. Called from the page's background batch only.

use codenotch_core::monitor::IconPixels;
use std::path::{Component, Path, PathBuf};

/// The manifest is read only up to this size (the system packages' manifests are large).
const MANIFEST_MAX: u64 = 4 * 1024 * 1024;
/// A logo file is read only up to this size, and decoded only up to this side.
const LOGO_MAX_BYTES: u64 = 4 * 1024 * 1024;
const LOGO_MAX_SIDE: u32 = 1024;
/// The size a target-size logo should reach before a smaller one is preferred.
const WANTED: u32 = 64;

/// The logo of the packaged app `exe` belongs to, as a square of straight BGRA (any size);
/// `None` when `exe` is not in a package, the manifest names no logo for it, the logo leaves
/// the package, is missing, cannot be decoded or is a one-colour glyph.
pub(super) fn logo(exe: &Path) -> Option<IconPixels> {
    let (root, rel_exe) = package_of(exe)?;
    let manifest = root.join("AppxManifest.xml");
    let bytes = read_capped(&manifest, MANIFEST_MAX)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let rel_logo = safe_relative(&manifest_logo(text, &rel_exe)?)?;
    let stem = rel_logo.file_stem()?.to_str()?.to_string();
    let dir = root.join(rel_logo.parent().unwrap_or(Path::new("")));
    let names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let chosen = choose_logo(&stem, &names)?;
    let icon = decode_png(&dir.join(chosen))?;
    if is_mono_glyph(&icon) {
        return None;
    }
    Some(trim_to_content(icon))
}

/// The package folder `exe` sits in (`…\WindowsApps\<package>` or `…\SystemApps\<package>`)
/// and the exe's path inside it.
fn package_of(exe: &Path) -> Option<(PathBuf, String)> {
    let parts: Vec<Component> = exe.components().collect();
    let at = parts.iter().position(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.eq_ignore_ascii_case("WindowsApps") || s.eq_ignore_ascii_case("SystemApps")
    })?;
    let package = at + 1;
    if package + 1 >= parts.len() {
        return None;
    }
    let root: PathBuf = parts[..=package].iter().collect();
    let rel: Vec<String> = parts[package + 1..]
        .iter()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some((root, rel.join("\\")))
}

/// A file's bytes, `None` when it is missing, unreadable or larger than `max`.
fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

/// A path inside a package, compared the way Windows does: any case, `/` as `\`, no leading
/// `.\`.
fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().replace('/', "\\").to_lowercase();
        s.strip_prefix(".\\").map(str::to_string).unwrap_or(s)
    };
    norm(a) == norm(b)
}

/// The `Square44x44Logo` of the manifest's first `<Application>` whose `Executable` is
/// `rel_exe` and that has one. Namespace prefixes (`uap:VisualElements`) do not matter; a BOM
/// and XML entities are handled by the parser.
pub(super) fn manifest_logo(xml: &str, rel_exe: &str) -> Option<String> {
    let xml = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let doc = roxmltree::Document::parse(xml).ok()?;
    doc.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Application")
        .filter(|app| {
            app.attributes()
                .find(|a| a.name() == "Executable")
                .is_some_and(|a| same_path(a.value(), rel_exe))
        })
        .find_map(|app| {
            app.descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "VisualElements")
                .find_map(|v| {
                    v.attributes()
                        .find(|a| a.name() == "Square44x44Logo")
                        .map(|a| a.value().trim().to_string())
                        .filter(|s| !s.is_empty())
                })
        })
}

/// The logo path as a relative path that stays inside the package: no drive, no root, no `..`.
pub(super) fn safe_relative(logo: &str) -> Option<PathBuf> {
    let logo = logo.trim();
    if logo.is_empty() || logo.starts_with(['\\', '/']) || logo.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in logo.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => return None,
            p => out.push(p),
        }
    }
    (out.file_name().is_some()).then_some(out)
}

/// What a logo file's qualifiers say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `targetsize-N_altform-unplated`: drawn for the taskbar, no plate.
    Unplated(u32),
    /// `targetsize-N`.
    Target(u32),
    /// `scale-N`.
    Scale(u32),
    /// No qualifier.
    Plain,
}

/// The kind of `name` when it is a variant of `stem` (`<stem>.png` or `<stem>.<qualifiers>.png`,
/// any case); `None` for another file, a non-PNG, or a contrast, theme or light-taskbar variant.
fn kind_of(stem: &str, name: &str) -> Option<Kind> {
    let lower = name.to_lowercase();
    let base = lower.strip_suffix(".png")?;
    let stem = stem.to_lowercase();
    if base == stem {
        return Some(Kind::Plain);
    }
    let quals = base.strip_prefix(&stem)?.strip_prefix('.')?;
    let (mut target, mut scale, mut unplated) = (None, None, false);
    for q in quals.split(['_', '.']) {
        if let Some(n) = q.strip_prefix("targetsize-") {
            target = Some(n.parse().ok()?);
        } else if let Some(n) = q.strip_prefix("scale-") {
            scale = Some(n.parse().ok()?);
        } else if q == "altform-unplated" {
            unplated = true;
        } else {
            // contrast-*, theme-*, altform-lightunplated, lang-*…: not the plain logo.
            return None;
        }
    }
    match (target, scale, unplated) {
        (Some(t), _, true) => Some(Kind::Unplated(t)),
        (Some(t), _, false) => Some(Kind::Target(t)),
        (None, Some(s), false) => Some(Kind::Scale(s)),
        _ => None,
    }
}

/// The best file for the logo `stem` among a folder's file `names`: an unplated target size
/// (the smallest that is at least 64 px, else the largest), then a plain target size the same
/// way, then the largest scale, then the plain file.
pub(super) fn choose_logo(stem: &str, names: &[String]) -> Option<String> {
    let kinds: Vec<(&String, Kind)> = names
        .iter()
        .filter_map(|n| kind_of(stem, n).map(|k| (n, k)))
        .collect();
    let target_pick = |want: fn(Kind) -> Option<u32>| {
        let sizes: Vec<(&String, u32)> = kinds
            .iter()
            .filter_map(|(n, k)| want(*k).map(|s| (*n, s)))
            .collect();
        sizes
            .iter()
            .filter(|(_, s)| *s >= WANTED)
            .min_by_key(|(n, s)| (*s, n.to_lowercase()))
            .or_else(|| {
                sizes
                    .iter()
                    .max_by_key(|(n, s)| (*s, std::cmp::Reverse(n.to_lowercase())))
            })
            .map(|(n, _)| (*n).clone())
    };
    target_pick(|k| match k {
        Kind::Unplated(s) => Some(s),
        _ => None,
    })
    .or_else(|| {
        target_pick(|k| match k {
            Kind::Target(s) => Some(s),
            _ => None,
        })
    })
    .or_else(|| {
        kinds
            .iter()
            .filter_map(|(n, k)| match k {
                Kind::Scale(s) => Some((*n, *s)),
                _ => None,
            })
            .max_by_key(|(n, s)| (*s, std::cmp::Reverse(n.to_lowercase())))
            .map(|(n, _)| n.clone())
    })
    .or_else(|| {
        kinds
            .iter()
            .find(|(_, k)| *k == Kind::Plain)
            .map(|(n, _)| (*n).clone())
    })
}

/// A PNG as a square of straight BGRA, within the size limits.
fn decode_png(path: &Path) -> Option<IconPixels> {
    let bytes = read_capped(path, LOGO_MAX_BYTES)?;
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(LOGO_MAX_SIDE);
    limits.max_image_height = Some(LOGO_MAX_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut px = rgba.into_raw();
    for p in px.chunks_mut(4) {
        p.swap(0, 2);
    }
    Some(square(px, w, h))
}

/// A `w` × `h` image centred on a transparent square.
fn square(bgra: Vec<u8>, w: u32, h: u32) -> IconPixels {
    let n = w.max(h);
    if w == h {
        return IconPixels { size: n, bgra };
    }
    let (n, w, h) = (n as usize, w as usize, h as usize);
    let (ox, oy) = ((n - w) / 2, (n - h) / 2);
    let mut out = vec![0u8; n * n * 4];
    for y in 0..h {
        let o = ((y + oy) * n + ox) * 4;
        out[o..o + w * 4].copy_from_slice(&bgra[y * w * 4..(y + 1) * w * 4]);
    }
    IconPixels {
        size: n as u32,
        bgra: out,
    }
}

/// A pixel counts as visible from this alpha.
const VISIBLE: u8 = 32;

/// Whether every visible pixel is nearly grey and nearly white, or nearly grey and nearly
/// black: a one-colour glyph made for a coloured plate, which would vanish on one of the two
/// themes. An icon with nothing visible counts as one too.
pub(super) fn is_mono_glyph(icon: &IconPixels) -> bool {
    let mut light = 0usize;
    let mut dark = 0usize;
    let mut visible = 0usize;
    for p in icon.bgra.chunks(4) {
        if p.len() < 4 || p[3] < VISIBLE {
            continue;
        }
        visible += 1;
        let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
        if hi - lo > 24 {
            return false; // a colour
        }
        if lo >= 220 {
            light += 1;
        } else if hi <= 40 {
            dark += 1;
        } else {
            return false; // a mid grey
        }
    }
    visible == 0 || light == visible || dark == visible
}

/// Trim a logo whose visible content covers clearly less than its canvas (the wide transparent
/// margin of a scale-N tile) to the content's bounding square plus a small margin, so it does
/// not look smaller than the other icons. Other logos are returned as they are.
pub(super) fn trim_to_content(icon: IconPixels) -> IconPixels {
    let n = icon.size as usize;
    if n == 0 || icon.bgra.len() < n * n * 4 {
        return icon;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (n, n, 0usize, 0usize);
    for y in 0..n {
        for x in 0..n {
            if icon.bgra[(y * n + x) * 4 + 3] >= VISIBLE {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 <= x0 || y1 <= y0 {
        return icon;
    }
    let content = (x1 - x0).max(y1 - y0);
    // Only when the content fills less than 80 % of the side.
    if content * 5 >= n * 4 {
        return icon;
    }
    let side = (content + (content / 16).max(1) * 2).min(n);
    let (cx, cy) = (x0 + x1, y0 + y1); // twice the centre
    let left = (cx as isize - side as isize) / 2;
    let top = (cy as isize - side as isize) / 2;
    let mut out = vec![0u8; side * side * 4];
    for y in 0..side {
        let sy = top + y as isize;
        if sy < 0 || sy >= n as isize {
            continue;
        }
        for x in 0..side {
            let sx = left + x as isize;
            if sx < 0 || sx >= n as isize {
                continue;
            }
            let s = (sy as usize * n + sx as usize) * 4;
            let d = (y * side + x) * 4;
            out[d..d + 4].copy_from_slice(&icon.bgra[s..s + 4]);
        }
    }
    IconPixels {
        size: side as u32,
        bgra: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn chooses_the_best_variant_from_real_name_lists() {
        // WhatsApp: AppList with unplated target sizes and scale tiles.
        let whatsapp = names(&[
            "AppList.scale-100.png",
            "AppList.scale-200.png",
            "AppList.targetsize-16_altform-unplated.png",
            "AppList.targetsize-24_altform-unplated.png",
            "AppList.targetsize-32_altform-unplated.png",
            "AppList.targetsize-48_altform-unplated.png",
            "AppList.targetsize-256_altform-unplated.png",
            "AppList.targetsize-16.png",
            "AppList.targetsize-256.png",
            "SplashScreen.scale-100.png",
            "StoreLogo.png",
        ]);
        assert_eq!(
            choose_logo("AppList", &whatsapp).as_deref(),
            Some("AppList.targetsize-256_altform-unplated.png")
        );
        // Phone Link: AppIcon, the smallest unplated size of 64 px or more.
        let phone = names(&[
            "AppIcon.scale-100.png",
            "AppIcon.scale-400.png",
            "AppIcon.targetsize-48_altform-unplated.png",
            "AppIcon.targetsize-64_altform-unplated.png",
            "AppIcon.targetsize-96_altform-unplated.png",
            "AppIcon.targetsize-64_altform-lightunplated.png",
        ]);
        assert_eq!(
            choose_logo("appicon", &phone).as_deref(),
            Some("AppIcon.targetsize-64_altform-unplated.png")
        );
        // Windows Terminal: contrast and light variants are left out.
        let terminal = names(&[
            "Square44x44Logo.contrast-black_scale-100.png",
            "Square44x44Logo.contrast-white_scale-100.png",
            "Square44x44Logo.contrast-white_targetsize-256.png",
            "Square44x44Logo.scale-100.png",
            "Square44x44Logo.scale-200.png",
            "Square44x44Logo.targetsize-48_altform-lightunplated.png",
            "Square44x44Logo.targetsize-48_altform-unplated.png",
            "Square44x44Logo.targetsize-32.png",
            "Square44x44Logo.targetsize-48.png",
        ]);
        assert_eq!(
            choose_logo("Square44x44Logo", &terminal).as_deref(),
            Some("Square44x44Logo.targetsize-48_altform-unplated.png"),
            "below 64 px: the largest unplated"
        );
        let plain_targets = names(&[
            "Square44x44Logo.targetsize-32.png",
            "Square44x44Logo.targetsize-48.png",
            "Square44x44Logo.scale-400.png",
        ]);
        assert_eq!(
            choose_logo("Square44x44Logo", &plain_targets).as_deref(),
            Some("Square44x44Logo.targetsize-48.png")
        );
        // Start menu host: one scale tile.
        let start = names(&[
            "SmallLogo.scale-100.png",
            "SmallLogo.contrast-white_scale-100.png",
        ]);
        assert_eq!(
            choose_logo("SmallLogo", &start).as_deref(),
            Some("SmallLogo.scale-100.png")
        );
        // Scale tiles: the largest; then the plain file; nothing else is taken.
        let scales = names(&["Logo.scale-100.png", "Logo.scale-200.png", "Logo.png"]);
        assert_eq!(
            choose_logo("Logo", &scales).as_deref(),
            Some("Logo.scale-200.png")
        );
        assert_eq!(
            choose_logo("Logo", &names(&["Logo.png"])).as_deref(),
            Some("Logo.png")
        );
        assert_eq!(
            choose_logo(
                "Logo",
                &names(&["Logo.jpg", "LogoBig.png", "Logo.theme-dark.png"])
            ),
            None
        );
    }

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Applications>
    <Application Id="Helper" Executable="helper\Helper.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Helper" Square150x150Logo="Assets\Tile.png" />
    </Application>
    <Application Id="Main" Executable="app/Main&amp;Co.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Main" Square44x44Logo="Assets\AppList.png" Square150x150Logo="Assets\Tile.png" />
    </Application>
  </Applications>
</Package>"#;

    #[test]
    fn reads_the_logo_of_the_matching_application() {
        let bom = format!("\u{feff}{MANIFEST}");
        assert_eq!(
            manifest_logo(&bom, r"APP\main&co.exe").as_deref(),
            Some(r"Assets\AppList.png"),
            "any case, / as \\, an entity, a BOM, a uap: prefix"
        );
        assert_eq!(
            manifest_logo(MANIFEST, r"helper\Helper.exe"),
            None,
            "no 44 px logo"
        );
        assert_eq!(manifest_logo(MANIFEST, "Other.exe"), None);
        assert_eq!(manifest_logo("<not xml", "a.exe"), None);
    }

    #[test]
    fn logo_paths_stay_inside_the_package() {
        assert_eq!(
            safe_relative(r"Assets\AppList.png"),
            Some(PathBuf::from("Assets").join("AppList.png"))
        );
        assert_eq!(
            safe_relative("./Assets/x.png"),
            Some(PathBuf::from("Assets").join("x.png"))
        );
        for bad in [
            r"..\x.png",
            r"Assets\..\..\x.png",
            r"C:\x.png",
            r"\x.png",
            "/x.png",
            "",
            ".",
        ] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
        let (root, rel) = package_of(Path::new(
            r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.0_x64__cv1g1gvanyjgm\WhatsApp.Root.exe",
        ))
        .unwrap();
        assert!(root.ends_with("5319275A.WhatsAppDesktop_2.0_x64__cv1g1gvanyjgm"));
        assert_eq!(rel, "WhatsApp.Root.exe");
        let (_, rel) = package_of(Path::new(
            r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\sub\Host.exe",
        ))
        .unwrap();
        assert_eq!(rel, r"sub\Host.exe");
        assert!(package_of(Path::new(r"C:\Program Files\App\app.exe")).is_none());
        assert!(package_of(Path::new(r"C:\Program Files\WindowsApps\Pkg")).is_none());
    }

    /// A `size` square of one colour, with `pad` transparent pixels around it.
    fn tile(size: usize, pad: usize, bgra: [u8; 4]) -> IconPixels {
        let mut px = vec![0u8; size * size * 4];
        for y in pad..size - pad {
            for x in pad..size - pad {
                px[(y * size + x) * 4..][..4].copy_from_slice(&bgra);
            }
        }
        IconPixels {
            size: size as u32,
            bgra: px,
        }
    }

    #[test]
    fn one_colour_glyphs_are_refused_coloured_icons_are_not() {
        assert!(
            is_mono_glyph(&tile(16, 2, [255, 255, 255, 255])),
            "white glyph"
        );
        assert!(
            is_mono_glyph(&tile(16, 2, [10, 10, 12, 255])),
            "black glyph"
        );
        assert!(is_mono_glyph(&tile(16, 8, [0; 4])), "nothing visible");
        // WhatsApp-like: a green disc with a white phone in it.
        let mut whatsapp = tile(16, 1, [0x66, 0xd3, 0x25, 255]);
        whatsapp.bgra[(8 * 16 + 8) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
        assert!(!is_mono_glyph(&whatsapp));
        // Phone Link-like: blue.
        assert!(!is_mono_glyph(&tile(16, 1, [0xd4, 0x78, 0x00, 255])));
        // A grey icon in mid tones, and a white icon with one coloured detail.
        assert!(!is_mono_glyph(&tile(16, 1, [128, 128, 128, 255])));
        let mut white = tile(16, 1, [250, 250, 250, 255]);
        white.bgra[(5 * 16 + 5) * 4..][..4].copy_from_slice(&[0, 0, 200, 255]);
        assert!(!is_mono_glyph(&white));
    }

    #[test]
    fn wide_margins_are_trimmed_full_icons_are_kept() {
        // 64 px canvas with 16 px of margin: trimmed around the 32 px content.
        let t = trim_to_content(tile(64, 16, [1, 2, 3, 255]));
        assert_eq!(t.size, 36, "32 px of content and 2 px of margin each side");
        assert_eq!(t.bgra.len(), 36 * 36 * 4);
        assert_eq!(t.pixel(0, 0)[3], 0, "the margin is clear");
        assert_eq!(t.pixel(18, 18), [1, 2, 3, 255]);
        // Content filling the canvas: untouched.
        let full = tile(64, 2, [1, 2, 3, 255]);
        assert_eq!(trim_to_content(full.clone()), full);
        // Nothing visible: untouched.
        let empty = tile(8, 4, [0; 4]);
        assert_eq!(trim_to_content(empty.clone()), empty);
    }

    /// A fake package in a temp folder: the manifest, an asset, the exe path (no exe file:
    /// nothing to extract, as with the Store apps).
    fn fake_package(logo_attr: &str, write_asset: bool) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir
            .path()
            .join("WindowsApps")
            .join("Fake.App_1.0.0.0_x64__abc");
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let manifest = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Applications><Application Id="App" Executable="Fake.exe"><uap:VisualElements Square44x44Logo="{logo_attr}" /></Application></Applications>
</Package>"#
        );
        std::fs::write(root.join("AppxManifest.xml"), manifest).unwrap();
        if write_asset {
            // A green 32 px square on a 96 px transparent canvas (a scale tile's margin).
            let mut img = image::RgbaImage::new(96, 96);
            for y in 32..64 {
                for x in 32..64 {
                    img.put_pixel(x, y, image::Rgba([0x25, 0xd3, 0x66, 255]));
                }
            }
            img.save(
                root.join("Assets")
                    .join("Logo.targetsize-96_altform-unplated.png"),
            )
            .unwrap();
            // A contrast variant that must not be taken.
            image::RgbaImage::new(8, 8)
                .save(
                    root.join("Assets")
                        .join("Logo.contrast-white_targetsize-64.png"),
                )
                .unwrap();
        }
        let exe = root.join("Fake.exe");
        (dir, exe)
    }

    #[test]
    fn a_packaged_app_gets_its_logo_end_to_end() {
        let (_dir, exe) = fake_package(r"Assets\Logo.png", true);
        let icon = super::super::icons::extract(&exe).expect("the package logo");
        // Trimmed to the 32 px square and its margin, straight BGRA, green.
        assert_eq!(icon.size, 36);
        assert_eq!(icon.pixel(18, 18), [0x66, 0xd3, 0x25, 255]);
        // `..` in the logo path, and a missing asset: nothing.
        let (_dir, exe) = fake_package(r"..\..\Assets\Logo.png", true);
        assert!(logo(&exe).is_none());
        let (_dir, exe) = fake_package(r"Assets\Logo.png", false);
        assert!(logo(&exe).is_none());
    }
}
