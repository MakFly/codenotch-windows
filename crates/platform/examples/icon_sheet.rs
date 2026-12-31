//! Contact sheet of the icons the System page would show: one icon per program running now
//! (grouped by path, as the page groups them), scaled to 20 px and 40 px, drawn over a dark half
//! and a light half of an uncompressed 32-bit BMP. Prints counts and timings only, never a
//! program name or path.
//!
//! `cargo run --example icon_sheet -p codenotch-platform -- <out.bmp>`

use codenotch_core::monitor::{group_apps, IconPixels, MonitorSession, MonitorSource};
use codenotch_platform::monitor::{WinMonitor, WinSession};
use std::time::Instant;

const COLS: usize = 16;
const PAD: usize = 12;
const DARK: [u8; 3] = [0x1a, 0x1a, 0x1a];
const LIGHT: [u8; 3] = [0xf7, 0xf7, 0xf7];

fn main() {
    let Some(out) = std::env::args().nth(1) else {
        eprintln!("usage: icon_sheet <out.bmp>");
        std::process::exit(2);
    };
    let sample = match WinSession::new().sample() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("sample failed: {e}");
            std::process::exit(1);
        }
    };
    let paths: Vec<_> = group_apps(&sample.processes, std::process::id())
        .into_iter()
        .filter_map(|g| g.path)
        .collect();
    let start = Instant::now();
    let mut small = Vec::new();
    let mut large = Vec::new();
    let mut missing = 0;
    for p in &paths {
        match (WinMonitor.icon(p, 20), WinMonitor.icon(p, 40)) {
            (Some(a), Some(b)) => {
                small.push(a);
                large.push(b);
            }
            _ => missing += 1,
        }
    }
    let took = start.elapsed();
    let rows = small.len().div_ceil(COLS).max(1);
    let (cell_s, cell_l) = (20 + PAD, 40 + PAD);
    let half_w = COLS * cell_l + PAD;
    let height = PAD + rows * cell_s + PAD + rows * cell_l + PAD;
    let width = 2 * half_w;
    let mut canvas = vec![0u8; width * height * 4];
    for (half, bg) in [DARK, LIGHT].into_iter().enumerate() {
        for y in 0..height {
            for x in half * half_w..(half + 1) * half_w {
                let i = (y * width + x) * 4;
                canvas[i..i + 4].copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
            }
        }
        let ox = half * half_w + PAD;
        for (n, icon) in small.iter().enumerate() {
            let (c, r) = (n % COLS, n / COLS);
            blend(&mut canvas, width, icon, ox + c * cell_l, PAD + r * cell_s);
        }
        let top = PAD + rows * cell_s + PAD;
        for (n, icon) in large.iter().enumerate() {
            let (c, r) = (n % COLS, n / COLS);
            blend(&mut canvas, width, icon, ox + c * cell_l, top + r * cell_l);
        }
    }
    if let Err(e) = std::fs::write(&out, bmp(&canvas, width, height)) {
        eprintln!("cannot write the sheet: {e}");
        std::process::exit(1);
    }
    let per = took.as_secs_f64() * 1000.0 / (2 * paths.len()).max(1) as f64;
    println!(
        "programs with a path: {}, with an icon: {}, without: {missing}",
        paths.len(),
        small.len()
    );
    println!(
        "extraction: {:.0} ms in all, {per:.2} ms per icon (two sizes each)",
        took.as_secs_f64() * 1000.0
    );
}

/// Draw `icon` (straight BGRA) over the canvas at (x, y).
fn blend(canvas: &mut [u8], width: usize, icon: &IconPixels, x: usize, y: usize) {
    let n = icon.size as usize;
    for iy in 0..n {
        for ix in 0..n {
            let s = (iy * n + ix) * 4;
            let d = ((y + iy) * width + x + ix) * 4;
            let a = u32::from(icon.bgra[s + 3]);
            for c in 0..3 {
                let v =
                    (u32::from(icon.bgra[s + c]) * a + u32::from(canvas[d + c]) * (255 - a)) / 255;
                canvas[d + c] = v as u8;
            }
        }
    }
}

/// An uncompressed 32-bit BMP (bottom-up rows) of a top-down BGRA canvas.
fn bmp(canvas: &[u8], width: usize, height: usize) -> Vec<u8> {
    let data = width * height * 4;
    let mut out = Vec::with_capacity(54 + data);
    let u32le = |v: usize| (v as u32).to_le_bytes();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&u32le(54 + data));
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&u32le(54));
    out.extend_from_slice(&u32le(40));
    out.extend_from_slice(&u32le(width));
    out.extend_from_slice(&u32le(height));
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // BI_RGB
    out.extend_from_slice(&u32le(data));
    out.extend_from_slice(&u32le(2835));
    out.extend_from_slice(&u32le(2835));
    out.extend_from_slice(&[0; 8]);
    for y in (0..height).rev() {
        out.extend_from_slice(&canvas[y * width * 4..(y + 1) * width * 4]);
    }
    out
}
