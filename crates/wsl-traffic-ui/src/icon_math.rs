//! Pure pixel-math helpers for rendering the dynamic tray speed icon.

/// Download glyph colour as (R, G, B).
pub const ICON_DOWN_RGB: (u32, u32, u32) = (0x00, 0xDC, 0xFF);
/// Upload glyph colour as (R, G, B).
pub const ICON_UP_RGB: (u32, u32, u32) = (0xFF, 0xD0, 0x00);

/// Turn white-on-transparent glyph coverage into premultiplied coloured pixels.
///
/// Brightness of the rendered pixel is the antialiased coverage of the glyph, which
/// becomes the alpha value. The shell composites tray icons with `AlphaBlend`, so the
/// colour channels are premultiplied by that alpha.
#[allow(dead_code)]
pub fn colourise_coverage(pixels: &mut [u32], width: usize, height: usize) {
    for y in 0..height {
        let (r, g, b) = if y < height / 2 {
            ICON_DOWN_RGB
        } else {
            ICON_UP_RGB
        };

        for x in 0..width {
            let idx = y * width + x;
            let Some(&px) = pixels.get(idx) else {
                continue;
            };
            // Top-down BI_RGB pixels are 0x00RRGGBB until we write alpha.
            let coverage = ((px >> 16) & 0xFF).max((px >> 8) & 0xFF).max(px & 0xFF);

            pixels[idx] = if coverage == 0 {
                0
            } else {
                let pm = |c: u32| (c * coverage) / 255;
                (coverage << 24) | (pm(r) << 16) | (pm(g) << 8) | pm(b)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_colourise_coverage_alpha_and_premultiplication() {
        // 2x2 image: top row download, bottom row upload
        let mut pixels = vec![
            0x0000_0000, // transparent
            0x00FF_FFFF, // full white coverage (download)
            0x0000_0000, // transparent
            0x0080_8080, // ~50% coverage (upload)
        ];

        colourise_coverage(&mut pixels, 2, 2);

        assert_eq!(pixels[0], 0);
        // Full coverage download: alpha=255, RGB=(0x00, 0xDC, 0xFF)
        assert_eq!(pixels[1], 0xFF00_DCFF);
        assert_eq!(pixels[2], 0);
        // Partial coverage upload: alpha=0x80 (128), premultiplied RGB
        let expected_r = (ICON_UP_RGB.0 * 0x80) / 255;
        let expected_g = (ICON_UP_RGB.1 * 0x80) / 255;
        let expected_b = (ICON_UP_RGB.2 * 0x80) / 255;
        assert_eq!(
            pixels[3],
            (0x80 << 24) | (expected_r << 16) | (expected_g << 8) | expected_b
        );
    }
}
