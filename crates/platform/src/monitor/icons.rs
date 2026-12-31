//! A program's icon from its executable, for the System page's app and port rows.
//!
//! `PrivateExtractIconsW` reads the first icon group of the file's resources at 64 px (no shell,
//! no COM, no shell extension, no elevation); `GetIconInfo` gives its bitmaps and `GetDIBits`
//! copies them into a top-down 32-bit DIB. Icons without an alpha channel (old 24-bit or
//! paletted ones) take their transparency from the icon's mask. Every icon, bitmap and device
//! context is released on every path by a guard, errors included.
//!
//! Only local drive paths (`C:\…`) are read: a UNC path (`\\server\share`) or a device path
//! (`\\?\`, `\\.\`) is skipped, so a dead network share can never block the sampler.
//!
//! An exe that embeds no icon but belongs to a packaged app (Microsoft Store, `SystemApps`) gets
//! its package's logo instead (`store_logo`).
//!
//! The result is straight (not premultiplied) BGRA, as [`IconPixels`] documents. Nothing is
//! logged: not a path, not a name.

use crate::win::wide_os;
use codenotch_core::monitor::IconPixels;
use std::path::Path;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

/// The size icons are extracted at, before the page scales them to its own.
pub const EXTRACT_SIZE: u32 = 64;

/// Destroys an icon on drop.
struct IconGuard(HICON);
impl Drop for IconGuard {
    fn drop(&mut self) {
        // SAFETY: an icon returned by PrivateExtractIconsW, destroyed exactly once.
        unsafe { DestroyIcon(self.0) };
    }
}

/// Deletes a bitmap on drop (null: nothing to delete).
struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a bitmap GetIconInfo created for us, not selected into any DC.
            unsafe { DeleteObject(self.0) };
        }
    }
}

/// Deletes a memory device context on drop.
struct DcGuard(HDC);
impl Drop for DcGuard {
    fn drop(&mut self) {
        // SAFETY: a DC created by CreateCompatibleDC, deleted exactly once.
        unsafe { DeleteDC(self.0) };
    }
}

/// Only a local drive path: `X:\…`. UNC and device paths are refused.
fn is_local_drive_path(path: &Path) -> bool {
    let s = path.as_os_str().to_string_lossy();
    let b = s.as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// The icon of the executable at `path`, straight BGRA: its own at [`EXTRACT_SIZE`] px square,
/// else its package's logo (a square of any size, see `store_logo`); `None` when the path is not
/// a local drive path, the file is missing or neither exists.
pub fn extract(path: &Path) -> Option<IconPixels> {
    if !is_local_drive_path(path) {
        return None;
    }
    let wpath = wide_os(path.as_os_str());
    let size = EXTRACT_SIZE as i32;
    let mut icon: HICON = std::ptr::null_mut();
    let mut id = 0u32;
    // SAFETY: NUL-terminated path that outlives the call; room for exactly one icon and its id.
    let n =
        unsafe { PrivateExtractIconsW(wpath.as_ptr(), 0, size, size, &mut icon, &mut id, 1, 0) };
    if n == 0 || n == u32::MAX || icon.is_null() {
        // No icon of its own: a packaged app's exe has its logo in its package.
        return super::store_logo::logo(path);
    }
    let icon = IconGuard(icon);
    let mut info = ICONINFO::default();
    // SAFETY: a valid icon and an out-structure; the bitmaps it creates are ours to delete.
    if unsafe { GetIconInfo(icon.0, &mut info) } == 0 {
        return None;
    }
    let color = BitmapGuard(info.hbmColor);
    let mask = BitmapGuard(info.hbmMask);
    if color.0.is_null() {
        return None; // A monochrome icon: none of the programs the page lists.
    }
    // SAFETY: null asks for a DC compatible with the screen.
    let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
    if dc.is_null() {
        return None;
    }
    let dc = DcGuard(dc);
    let (w, h) = bitmap_size(color.0)?;
    let mut bgra = read_32bpp(dc.0, color.0, w, h)?;
    if bgra.chunks(4).all(|p| p[3] == 0) {
        // No alpha channel: the mask says what is transparent (white = transparent).
        let m = read_32bpp(dc.0, mask.0, w, h)?;
        for (px, mp) in bgra.chunks_mut(4).zip(m.chunks(4)) {
            px[3] = if mp[0] == 0 { 255 } else { 0 };
        }
    }
    drop(dc);
    drop((color, mask, icon));
    let pixels = IconPixels {
        size: w.max(h),
        bgra: square(bgra, w, h),
    };
    Some(if pixels.size == EXTRACT_SIZE {
        pixels
    } else {
        codenotch_core::monitor::downscale_icon(&pixels, EXTRACT_SIZE)
    })
}

/// Width and height of a bitmap.
fn bitmap_size(bitmap: HBITMAP) -> Option<(u32, u32)> {
    // SAFETY: BITMAP is plain data; all zeros is a valid value.
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    // SAFETY: a valid bitmap and a BITMAP-sized out-buffer.
    let got = unsafe {
        GetObjectW(
            bitmap,
            std::mem::size_of::<BITMAP>() as i32,
            (&mut bm as *mut BITMAP).cast(),
        )
    };
    let (w, h) = (
        u32::try_from(bm.bmWidth).ok()?,
        u32::try_from(bm.bmHeight).ok()?,
    );
    (got != 0 && w > 0 && h > 0 && w <= 256 && h <= 512).then_some((w, h))
}

/// The top `h` rows of a bitmap as top-down 32-bit BGRA.
fn read_32bpp(dc: HDC, bitmap: HBITMAP, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    // SAFETY: `buf` holds `h` rows of `w` 32-bit pixels; the bitmap is not selected into `dc`.
    let rows = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            h,
            buf.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    (rows == h as i32).then_some(buf)
}

/// A `w` × `h` image centred on a transparent square.
fn square(bgra: Vec<u8>, w: u32, h: u32) -> Vec<u8> {
    if w == h {
        return bgra;
    }
    let n = w.max(h) as usize;
    let (w, h) = (w as usize, h as usize);
    let (ox, oy) = ((n - w) / 2, (n - h) / 2);
    let mut out = vec![0u8; n * n * 4];
    for y in 0..h {
        let src = &bgra[y * w * 4..(y + 1) * w * 4];
        let o = ((y + oy) * n + ox) * 4;
        out[o..o + w * 4].copy_from_slice(src);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
    };

    #[test]
    fn explorer_has_an_icon_with_opaque_pixels() {
        let icon = extract(Path::new(r"C:\Windows\explorer.exe")).expect("explorer icon");
        assert_eq!(icon.size, EXTRACT_SIZE);
        assert_eq!(icon.bgra.len(), (EXTRACT_SIZE * EXTRACT_SIZE * 4) as usize);
        let opaque = icon.bgra.chunks(4).filter(|p| p[3] == 255).count();
        assert!(opaque > 100, "{opaque} opaque pixels");
        assert!(
            icon.bgra.chunks(4).any(|p| p[3] == 0),
            "a transparent margin"
        );
    }

    #[test]
    fn missing_unc_and_device_paths_give_none() {
        assert!(extract(Path::new(r"C:\definitely\not\here\nothing.exe")).is_none());
        assert!(extract(Path::new(r"\\no-such-server-codenotch\share\app.exe")).is_none());
        assert!(extract(Path::new(r"\\?\C:\Windows\explorer.exe")).is_none());
        assert!(extract(Path::new(r"\\.\C:\Windows\explorer.exe")).is_none());
        assert!(extract(Path::new("relative.exe")).is_none());
        assert!(is_local_drive_path(Path::new(r"C:\Windows\explorer.exe")));
        assert!(!is_local_drive_path(Path::new(r"C:")));
    }

    #[test]
    fn squares_a_wide_image_on_a_transparent_background() {
        let out = square(vec![9; 8], 2, 1);
        assert_eq!(out.len(), 2 * 2 * 4);
        assert_eq!(
            &out[..8],
            &[9; 8],
            "the row sits at the top (centring rounds down)"
        );
        assert_eq!(&out[8..], &[0; 8]);
    }

    /// Two hundred extractions leave no GDI or USER object behind.
    #[test]
    fn repeated_extraction_leaks_no_handles() {
        let path = Path::new(r"C:\Windows\explorer.exe");
        let counts = || {
            // SAFETY: the pseudo handle of this process, which needs no closing.
            let p = unsafe { GetCurrentProcess() };
            unsafe {
                (
                    GetGuiResources(p, GR_GDIOBJECTS),
                    GetGuiResources(p, GR_USEROBJECTS),
                )
            }
        };
        // Warm up (first use loads resources once).
        let _ = extract(path);
        let before = counts();
        for _ in 0..200 {
            let _ = extract(path);
            let _ = extract(Path::new(r"C:\definitely\not\here\nothing.exe"));
        }
        let after = counts();
        assert!(after.0 <= before.0 + 2, "GDI {before:?} -> {after:?}");
        assert!(after.1 <= before.1 + 2, "USER {before:?} -> {after:?}");
    }
}
