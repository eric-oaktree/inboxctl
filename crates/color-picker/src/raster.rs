//! The gradient fills of the square and the strips, written straight into
//! an RGBA8 framebuffer. Every function writes only inside `clip` and the
//! frame, so a panel pushed partly off screen draws what is left of it.

use crate::color::Hsv;
use crate::color::Rgb;
use crate::color::hsv_to_rgb;
use crate::layout::Rect;

/// A row-major RGBA8 framebuffer, four bytes a pixel.
pub struct Surface<'a> {
    pub pixels: &'a mut [u8],
    pub width: u32,
    pub height: u32,
}

impl Surface<'_> {
    pub fn bounds(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    fn offset(&self, x: i64, y: i64, clip: Rect) -> Option<usize> {
        let inside = |rect: Rect| {
            x >= i64::from(rect.x)
                && y >= i64::from(rect.y)
                && x < rect.right()
                && y < rect.bottom()
        };
        (inside(clip) && inside(self.bounds()))
            .then(|| ((y as usize) * self.width as usize + x as usize) * 4)
    }

    pub fn put(&mut self, x: i64, y: i64, color: [u8; 4], clip: Rect) {
        if let Some(offset) = self.offset(x, y, clip) {
            self.pixels[offset..offset + 4].copy_from_slice(&color);
        }
    }

    /// Lays `color` at opacity `alpha` over what is already there.
    pub fn blend(&mut self, x: i64, y: i64, color: Rgb, alpha: u8, clip: Rect) {
        let Some(offset) = self.offset(x, y, clip) else {
            return;
        };
        let inverse = u16::from(255 - alpha);
        let pixel = &mut self.pixels[offset..offset + 4];
        for (channel, source) in pixel.iter_mut().zip([color.r, color.g, color.b]) {
            *channel = ((u16::from(source) * u16::from(alpha) + u16::from(*channel) * inverse)
                / 255) as u8;
        }
        pixel[3] = 255;
    }
}

/// Saturation grows to the right and value to the top, at hue `hue`.
pub fn fill_saturation_value_square(surface: &mut Surface, rect: Rect, hue: f32, clip: Rect) {
    let width = rect.width.max(1) as f32;
    let height = rect.height.max(1) as f32;
    for row in 0..rect.height {
        for column in 0..rect.width {
            let color = hsv_to_rgb(Hsv {
                h: hue,
                s: column as f32 / width,
                v: 1.0 - row as f32 / height,
            });
            surface.put(
                i64::from(rect.x) + i64::from(column),
                i64::from(rect.y) + i64::from(row),
                color.rgba(),
                clip,
            );
        }
    }
}

/// The whole hue wheel, left to right, at full saturation and value.
pub fn fill_hue_strip(surface: &mut Surface, rect: Rect, clip: Rect) {
    let width = rect.width.max(1) as f32;
    for column in 0..rect.width {
        let color = hsv_to_rgb(Hsv {
            h: column as f32 / width * 360.0,
            s: 1.0,
            v: 1.0,
        })
        .rgba();
        for row in 0..rect.height {
            surface.put(
                i64::from(rect.x) + i64::from(column),
                i64::from(rect.y) + i64::from(row),
                color,
                clip,
            );
        }
    }
}

/// The two-tone checks that show through a color that is not opaque,
/// `square` pixels a check.
pub fn fill_checkerboard(
    surface: &mut Surface,
    rect: Rect,
    square: u32,
    colors: [[u8; 4]; 2],
    clip: Rect,
) {
    let square = square.max(1);
    for row in 0..rect.height {
        for column in 0..rect.width {
            surface.put(
                i64::from(rect.x) + i64::from(column),
                i64::from(rect.y) + i64::from(row),
                colors[((row / square + column / square) % 2) as usize],
                clip,
            );
        }
    }
}

/// `color` from fully transparent at the left edge to opaque at the right,
/// over the checks.
pub fn fill_alpha_strip(
    surface: &mut Surface,
    rect: Rect,
    color: Rgb,
    checks: [[u8; 4]; 2],
    clip: Rect,
) {
    fill_checkerboard(surface, rect, rect.height / 2, checks, clip);
    let span = rect.width.saturating_sub(1).max(1);
    for column in 0..rect.width {
        let alpha = (column * 255 / span).min(255) as u8;
        for row in 0..rect.height {
            surface.blend(
                i64::from(rect.x) + i64::from(column),
                i64::from(rect.y) + i64::from(row),
                color,
                alpha,
                clip,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_to_hsv;

    const SIZE: u32 = 40;

    fn frame() -> Vec<u8> {
        vec![0; (SIZE * SIZE * 4) as usize]
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * SIZE + x) * 4) as usize;
        pixels[offset..offset + 4].try_into().unwrap()
    }

    fn rgb(quad: [u8; 4]) -> Rgb {
        Rgb::new(quad[0], quad[1], quad[2])
    }

    #[test]
    fn writes_stay_inside_the_clip_and_the_frame() {
        let mut pixels = frame();
        let mut surface = Surface {
            pixels: &mut pixels,
            width: SIZE,
            height: SIZE,
        };
        let clip = Rect {
            x: 10,
            y: 10,
            width: 10,
            height: 10,
        };
        // Wider than the frame and the clip, starting off its left edge.
        let rect = Rect {
            x: -5,
            y: -5,
            width: 100,
            height: 100,
        };
        fill_saturation_value_square(&mut surface, rect, 120.0, clip);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let inside = (10..20).contains(&x) && (10..20).contains(&y);
                assert_eq!(pixel(&pixels, x, y)[3] == 255, inside, "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_square_runs_from_white_to_the_full_hue() {
        let mut pixels = frame();
        let mut surface = Surface {
            pixels: &mut pixels,
            width: SIZE,
            height: SIZE,
        };
        let rect = Rect {
            x: 0,
            y: 0,
            width: SIZE,
            height: SIZE,
        };
        let clip = surface.bounds();
        fill_saturation_value_square(&mut surface, rect, 240.0, clip);
        assert_eq!(
            rgb(pixel(&pixels, 0, 0)),
            Rgb::new(255, 255, 255),
            "top left"
        );
        let corner = rgb_to_hsv(rgb(pixel(&pixels, SIZE - 1, 0)));
        assert!(
            (corner.h - 240.0).abs() < 2.0 && corner.s > 0.9,
            "top right is the hue: {corner:?}"
        );
        let bottom = rgb_to_hsv(rgb(pixel(&pixels, SIZE / 2, SIZE - 1)));
        assert!(bottom.v < 0.1, "the bottom row is near black: {bottom:?}");
    }

    #[test]
    fn the_hue_strip_walks_the_wheel_left_to_right() {
        let mut pixels = frame();
        let mut surface = Surface {
            pixels: &mut pixels,
            width: SIZE,
            height: SIZE,
        };
        let rect = Rect {
            x: 0,
            y: 0,
            width: SIZE,
            height: 4,
        };
        let clip = surface.bounds();
        fill_hue_strip(&mut surface, rect, clip);
        let hues: Vec<f32> = (0..SIZE)
            .map(|x| rgb_to_hsv(rgb(pixel(&pixels, x, 2))).h)
            .collect();
        assert!(
            hues.windows(2).all(|pair| pair[1] >= pair[0] - 0.5),
            "{hues:?}"
        );
        assert!(hues[0] < 10.0 && *hues.last().unwrap() > 340.0);
    }

    #[test]
    fn the_alpha_strip_fades_from_the_checks_to_the_color() {
        let mut pixels = frame();
        let mut surface = Surface {
            pixels: &mut pixels,
            width: SIZE,
            height: SIZE,
        };
        let rect = Rect {
            x: 0,
            y: 0,
            width: SIZE,
            height: 8,
        };
        let color = Rgb::new(0x20, 0xc0, 0x60);
        let checks = [[10, 10, 10, 255], [200, 200, 200, 255]];
        let clip = surface.bounds();
        fill_alpha_strip(&mut surface, rect, color, checks, clip);
        assert!(
            checks.contains(&pixel(&pixels, 0, 0)),
            "the left edge shows the checks"
        );
        assert_eq!(
            rgb(pixel(&pixels, SIZE - 1, 0)),
            color,
            "the right edge is opaque"
        );
    }
}
