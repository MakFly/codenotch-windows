# GPUI 0.2.2, vendored for CodeNotch

Upstream: the `gpui` 0.2.2 crate from crates.io (Zed Industries, Apache-2.0, `LICENSE-APACHE`
here). CodeNotch stays on 0.2.2 because `gpui-component` 0.5.0 is pinned to it. The workspace
uses this copy through `[patch.crates-io]` and excludes it from its members, so `cargo fmt` and
`cargo clippy` do not judge upstream code.

Trimmed from the published crate: `examples/`, `docs/`, `tests/`, `Cargo.lock`,
`Cargo.toml.orig`, and the `[[example]]` / `[[test]]` entries of `Cargo.toml`. Everything else
is the published source. Every changed spot carries a `CodeNotch:` comment.

ClearType parts follow gpui-pre-windows 0.3.15 (Zed's own later Windows renderer, Apache-2.0):
the dual-source blend state, the three-channel alpha correction and the subpixel fragment
shader. The rest is written for this copy.

## Changes

1. **ClearType text on opaque windows** (Windows only).
   - `text_system.rs`: `RenderGlyphParams::subpixel_rendering` (hashed: ClearType and grayscale
     bitmaps are separate atlas entries).
   - `platform.rs`: a ClearType glyph lives in a `Polychrome` (B8G8R8A8) atlas texture.
   - `window.rs`: `Window` remembers whether its background is opaque
     (`opaque_background`, set at creation and by `set_background_appearance`);
     `paint_glyph` asks for ClearType when the window is opaque and the system smooths text
     with ClearType (`should_use_subpixel_rendering`). Transparent windows (the notch, its
     cards, toasts) keep grayscale.
   - `platform/windows/direct_write.rs`: `DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE` analysis,
     `DWRITE_TEXTURE_CLEARTYPE_3x1` bounds and coverage, laid out as BGRA for the panel's
     subpixel order (`cleartype_to_bgra`); `system_text_settings` reads
     `SPI_GETFONTSMOOTHING`, `SPI_GETFONTSMOOTHINGTYPE` and `SPI_GETFONTSMOOTHINGORIENTATION`
     once at start-up.
   - `platform/windows/directx_renderer.rs`: a `subpixel_sprites` pipeline (same vertex shader
     as monochrome sprites, dual-source blending, alpha left untouched), used for a monochrome
     sprite batch whose texture is BGRA; `subpixel_enhanced_contrast` from DirectWrite's
     rendering parameters, in the global constant buffer where the padding was.
   - `platform/windows/shaders.hlsl`, `alpha_correction.hlsl`: `subpixel_sprite_vertex`,
     `subpixel_sprite_fragment` and the three-channel contrast / gamma correction.
   - `build.rs`: compiles the `subpixel_sprite` shaders for release builds.
2. **Grayscale text on whole pixels** (`window.rs`, `paint_glyph`): at scale factor 1 a
   grayscale glyph starts on a whole pixel instead of a quarter pixel, so its stems land on
   pixel columns. ClearType keeps quarter-pixel positions.
3. **SVGs at their exact device size** (`window.rs`, `paint_svg`): an unrotated SVG is rendered
   at its rounded device size (not at 2x and resampled) and drawn at a whole-pixel origin.
   Rotated SVGs keep the upstream path.
4. **Windowless self-checks** for CodeNotch's tests (`direct_write.rs`, re-exported at the
   crate root, `#[doc(hidden)]`): `codenotch_cleartype_probe` rasterises a glyph through the
   ClearType path without a window or GPU; `codenotch_font_weights` reports which weight and
   `wght` axis value DirectWrite picks from an in-memory font, as `add_fonts` builds it.
5. **Toolchain warning** (`taffy.rs`): explicit `f32` literals where the pinned compiler warns
   about the `f64` fallback.
6. **Truncated text measured again** (`elements/text.rs`, `TextLayout::layout`): a text that
   does not wrap (`whitespace_nowrap`, `truncate()`) has no wrap width, so upstream kept its
   first measurement for the whole layout; when that first pass offered about 0 px, the text
   stayed truncated to "…" whatever width it got in the end. `TextLayoutInner` now remembers
   the width it truncated to (`truncate_width`) and measures again when the width differs, each
   time from the original text and a fresh copy of the runs (`truncate_line` rewrites them).
   Text without `text_overflow` measures as before.

## Updating

Re-copy the new upstream crate, trim it the same way, and re-apply the spots marked
`CodeNotch:` (search for the word). Moving to a GPUI release that has ClearType of its own
(gpui-pre 0.3.x and later) makes items 1 and 4 unnecessary.
