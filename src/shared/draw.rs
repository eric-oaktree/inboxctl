//! CPU framebuffer and drawing primitives.
//!
//! The GUI is software-rendered: every frame is painted into one tightly
//! packed RGBA byte buffer that the presenter blits to the window. Bytes
//! are display-ready sRGB; blending happens in that space.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b }
    }

    /// WCAG relative luminance, 0.0 (black) to 1.0 (white).
    pub fn luminance(self) -> f64 {
        let channel = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// The WCAG contrast ratio against another color, 1:1 (the same color)
    /// to 21:1 (black on white).
    pub fn contrast(self, other: Color) -> f64 {
        let (first, second) = (self.luminance(), other.luminance());
        let (lighter, darker) = if first > second { (first, second) } else { (second, first) };
        (lighter + 0.05) / (darker + 0.05)
    }

    /// The same color, deepened or lit until it reads on a surface it
    /// would otherwise sink into.
    ///
    /// A theme's named colors are lit for the panes that theme draws, so a
    /// color that already clears 3:1 is left exactly as the theme wrote
    /// it. What it cannot be written for is a surface it does not own. The
    /// message list's selected row is one such surface, and it is not the
    /// same one twice: card stock under one theme, near-white, where a
    /// rule's `red` disappears, and the icon's own purple under another,
    /// dark and saturated enough that the same red stands only 2.6:1 off
    /// it. The move is toward whichever end the surface is not, black
    /// under a light row and white under a dark one. Hue survives both
    /// mixes, so the color arrives at 4.5:1 still recognizably the one the
    /// rule asked for.
    pub fn readable_on(self, surface: Color) -> Color {
        if self.contrast(surface) >= 3.0 {
            return self;
        }
        // A light row is escaped downward, a dark row upward.
        let end = if surface.luminance() > self.luminance() { 0.0 } else { 255.0 };
        let mix = |t: f64| {
            let channel = |value: u8| {
                let value = f64::from(value);
                (value + (end - value) * t).round() as u8
            };
            Color::rgb(channel(self.r), channel(self.g), channel(self.b))
        };
        // Sixty-four steps to that end: fine enough that the step the
        // search stops on is a shade, not a jump.
        (0..=64)
            .map(|step| mix(f64::from(step) / 64.0))
            .find(|shifted| shifted.contrast(surface) >= 4.5)
            .unwrap_or_else(|| mix(1.0))
    }
}

/// Theme files spell their colors the way the rule files do: `#rrggbb` or
/// a name from the shared palette.
impl<'de> serde::Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let (r, g, b) = super::color::parse_color(&value).map_err(serde::de::Error::custom)?;
        Ok(Color { r, g, b })
    }
}

/// A rectangle in physical pixels, `y` growing downward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

pub struct Canvas {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

impl Canvas {
    /// Writes what the canvas holds to a PNG.
    ///
    /// The window has no other way to be photographed on a machine whose
    /// screen is locked or which has no window server at all — and a
    /// screenshot taken from outside is of the display, while this is of
    /// the frame, which is the thing under measurement. What it leaves out
    /// is what AppKit composites over the frame: the menu bar, and the
    /// WebKit view an HTML body is rendered into.
    pub fn save_png(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_png(path, &self.pixels, self.width as u32, self.height as u32)
    }

    pub fn new(width: usize, height: usize) -> Self {
        Canvas { pixels: vec![0; width * height * 4], width, height }
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        // Grow-only, and no zeroing: every frame paints all pixels, and
        // zero-filling 15 MB per live-resize tick is pure stall.
        let len = width * height * 4;
        if self.pixels.len() < len {
            self.pixels.resize(len, 0);
        } else {
            self.pixels.truncate(len);
        }
    }

    /// Rect clamped to the canvas as integer pixel bounds; `None` if empty.
    fn pixel_bounds(&self, rect: Rect) -> Option<(usize, usize, usize, usize)> {
        let x0 = rect.x.round().max(0.0) as usize;
        let y0 = rect.y.round().max(0.0) as usize;
        let x1 = (rect.right().round() as usize).min(self.width);
        let y1 = (rect.bottom().round() as usize).min(self.height);
        (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
    }

    pub fn fill(&mut self, color: Color) {
        self.fill_rect(
            Rect { x: 0.0, y: 0.0, w: self.width as f64, h: self.height as f64 },
            color,
        );
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        let Some((x0, y0, x1, y1)) = self.pixel_bounds(rect) else { return };
        let pattern = [color.r, color.g, color.b, 255];
        let row_len = (x1 - x0) * 4;
        // Paint the first row pixel by pixel, then replicate it with
        // row-to-row memcpys — those vectorize regardless of opt level,
        // where the per-pixel loop over the whole rect need not.
        let first_start = (y0 * self.width + x0) * 4;
        for pixel in self.pixels[first_start..first_start + row_len].as_chunks_mut::<4>().0.iter_mut() {
            pixel.copy_from_slice(&pattern);
        }
        for y in y0 + 1..y1 {
            let start = (y * self.width + x0) * 4;
            let (painted, rest) = self.pixels.split_at_mut(start);
            rest[..row_len].copy_from_slice(&painted[first_start..first_start + row_len]);
        }
    }

    /// Lays `color` over the rect at `alpha` (0-255) instead of replacing
    /// what is there. The screen selection is drawn after the text it
    /// covers — it has no way to get underneath text another pane already
    /// painted — so it has to let the glyphs through.
    pub fn blend_rect(&mut self, rect: Rect, color: Color, alpha: u8) {
        let Some((x0, y0, x1, y1)) = self.pixel_bounds(rect) else { return };
        if alpha == 0 {
            return;
        }
        let (a, na) = (alpha as u32, 255 - alpha as u32);
        let source = [color.r as u32 * a, color.g as u32 * a, color.b as u32 * a];
        for y in y0..y1 {
            let start = (y * self.width + x0) * 4;
            let row = &mut self.pixels[start..start + (x1 - x0) * 4];
            for pixel in row.as_chunks_mut::<4>().0.iter_mut() {
                pixel[0] = ((source[0] + pixel[0] as u32 * na) / 255) as u8;
                pixel[1] = ((source[1] + pixel[1] as u32 * na) / 255) as u8;
                pixel[2] = ((source[2] + pixel[2] as u32 * na) / 255) as u8;
            }
        }
    }

    /// Draws an RGBA image over `rect`, stretched to fill it. The source
    /// is taken as opaque: what it covers it replaces.
    ///
    /// A still of the HTML view is drawn this way while a modal holds the
    /// window — the live view has to come off the screen for the modal to
    /// be seen at all, and this puts the page it was showing back in its
    /// place. The image is captured at the pane's own size, so the common
    /// case is a row of memcpys; the scaling path is for the frames
    /// between a resize and the next capture.
    pub fn draw_rgba(&mut self, rect: Rect, pixels: &[u8], width: usize, height: usize) {
        let Some((x0, y0, x1, y1)) = self.pixel_bounds(rect) else { return };
        if width == 0 || height == 0 || pixels.len() < width * height * 4 {
            return;
        }
        let dest_w = (rect.w.round() as usize).max(1);
        let dest_h = (rect.h.round() as usize).max(1);
        let ox = rect.x.round().max(0.0) as usize;
        let oy = rect.y.round().max(0.0) as usize;
        let span = x1 - x0;
        let one_to_one =
            dest_w == width && dest_h == height && x1 - ox <= width && y1 - oy <= height;
        for y in y0..y1 {
            let source_y = if one_to_one {
                y - oy
            } else {
                (((y - oy) * height) / dest_h).min(height - 1)
            };
            let source_row = &pixels[source_y * width * 4..][..width * 4];
            let start = (y * self.width + x0) * 4;
            let row = &mut self.pixels[start..start + span * 4];
            if one_to_one {
                let from = (x0 - ox) * 4;
                row.copy_from_slice(&source_row[from..from + span * 4]);
                continue;
            }
            for (step, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let source_x = (((x0 + step - ox) * width) / dest_w).min(width - 1);
                pixel.copy_from_slice(&source_row[source_x * 4..source_x * 4 + 4]);
            }
        }
    }

    /// Blends one RGBA source pixel, clipped to `clip` and the canvas.
    /// Used for shaped color glyphs such as emoji.
    pub fn blend_rgba_pixel(&mut self, x: i64, y: i64, rgba: [u8; 4], clip: Rect) {
        let Some((cx0, cy0, cx1, cy1)) = self.pixel_bounds(clip) else { return };
        if x < cx0 as i64 || x >= cx1 as i64 || y < cy0 as i64 || y >= cy1 as i64 {
            return;
        }
        let pixel = &mut self.pixels[(y as usize * self.width + x as usize) * 4..][..4];
        let alpha = rgba[3];
        match alpha {
            0 => {}
            255 => pixel.copy_from_slice(&rgba),
            alpha => {
                let a = alpha as u32;
                let na = 255 - a;
                pixel[0] = ((rgba[0] as u32 * a + pixel[0] as u32 * na) / 255) as u8;
                pixel[1] = ((rgba[1] as u32 * a + pixel[1] as u32 * na) / 255) as u8;
                pixel[2] = ((rgba[2] as u32 * a + pixel[2] as u32 * na) / 255) as u8;
                pixel[3] = 255;
            }
        }
    }
}

/// Writes RGBA pixels as a PNG.
///
/// The deflate stream is stored, not compressed — the encoder is thirty
/// lines that way, and nothing here writes enough frames to care about the
/// difference.
pub fn write_png(
    path: &std::path::Path,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(rgba.len() + rgba.len() / 1000 + 1024);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);

    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32_continue(crc32_continue(0xffff_ffff, kind), data);
        out.extend_from_slice(&(crc ^ 0xffff_ffff).to_be_bytes());
    };

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // 8 bits per channel, truecolor with alpha, no interlacing.
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);

    // Every row carries filter 0 in front of it: nothing to undo on read.
    let stride = width as usize * 4;
    let mut raw = Vec::with_capacity(height as usize * (stride + 1));
    for row in rgba.chunks_exact(stride).take(height as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }

    let mut zlib = vec![0x78, 0x01];
    for (index, block) in raw.chunks(65_535).enumerate() {
        let last = (index + 1) * 65_535 >= raw.len();
        zlib.push(u8::from(last));
        zlib.extend_from_slice(&(block.len() as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}

/// The PNG CRC, fed one slice at a time. The caller starts it at all ones
/// and finishes it by inverting.
fn crc32_continue(start: u32, data: &[u8]) -> u32 {
    let mut crc = start;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1_u32, 0_u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod png_tests {
    use super::*;

    /// Unpacks a PNG the encoder wrote: the chunks in order, each one's CRC
    /// checked, and the image data put back together out of the stored
    /// deflate blocks. A file this reads is a file a decoder reads.
    fn decode(png: &[u8]) -> ((u32, u32), Vec<u8>) {
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let mut at = 8;
        let mut size = (0, 0);
        let mut zlib = Vec::new();
        let mut ended = false;
        while at < png.len() {
            let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let kind = &png[at + 4..at + 8];
            let data = &png[at + 8..at + 8 + length];
            let crc = u32::from_be_bytes(png[at + 8 + length..at + 12 + length].try_into().unwrap());
            assert_eq!(
                crc,
                crc32_continue(crc32_continue(0xffff_ffff, kind), data)
                    ^ 0xffff_ffff,
                "chunk {} has a bad CRC",
                String::from_utf8_lossy(kind)
            );
            match kind {
                b"IHDR" => {
                    size = (
                        u32::from_be_bytes(data[0..4].try_into().unwrap()),
                        u32::from_be_bytes(data[4..8].try_into().unwrap()),
                    );
                    assert_eq!(&data[8..], &[8, 6, 0, 0, 0], "8-bit RGBA, not interlaced");
                }
                b"IDAT" => zlib.extend_from_slice(data),
                b"IEND" => ended = true,
                _ => {}
            }
            at += 12 + length;
        }
        assert!(ended, "no IEND");

        assert_eq!(&zlib[..2], &[0x78, 0x01], "zlib header");
        let mut raw = Vec::new();
        let mut at = 2;
        loop {
            let last = zlib[at] & 1 == 1;
            let length =
                u16::from_le_bytes(zlib[at + 1..at + 3].try_into().unwrap()) as usize;
            let inverted = u16::from_le_bytes(zlib[at + 3..at + 5].try_into().unwrap());
            assert_eq!(inverted, !(length as u16), "block length and its complement");
            raw.extend_from_slice(&zlib[at + 5..at + 5 + length]);
            at += 5 + length;
            if last {
                break;
            }
        }
        assert_eq!(
            u32::from_be_bytes(zlib[at..at + 4].try_into().unwrap()),
            adler32(&raw),
            "adler checksum"
        );

        let stride = size.0 as usize * 4;
        let mut pixels = Vec::with_capacity(raw.len());
        for row in raw.chunks(stride + 1) {
            assert_eq!(row[0], 0, "filter 0 on every row");
            pixels.extend_from_slice(&row[1..]);
        }
        (size, pixels)
    }

    #[test]
    fn a_saved_frame_reads_back_pixel_for_pixel() {
        let mut canvas = Canvas::new(37, 11);
        for (index, byte) in canvas.pixels.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        let path = std::env::temp_dir().join("inboxctl-frame-test.png");
        canvas.save_png(&path).expect("write the frame");
        let ((width, height), pixels) = decode(&std::fs::read(&path).expect("read it back"));
        assert_eq!((width, height), (37, 11));
        assert_eq!(pixels, canvas.pixels);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_frame_wider_than_one_deflate_block_survives_the_split() {
        // Stored blocks cap at 65535 bytes; this canvas is several of them,
        // and the last-block flag has to land on the last one.
        let canvas = Canvas::new(400, 60);
        let path = std::env::temp_dir().join("inboxctl-frame-test-big.png");
        canvas.save_png(&path).expect("write the frame");
        let ((width, height), pixels) = decode(&std::fs::read(&path).expect("read it back"));
        assert_eq!((width, height), (400, 60));
        assert_eq!(pixels.len(), 400 * 60 * 4);
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod still_tests {
    use super::*;

    /// An image whose pixels each carry their own coordinates, so where a
    /// pixel lands is readable from what it holds.
    fn coded_image(width: usize, height: usize) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.extend_from_slice(&[x as u8, y as u8, 0, 0]);
            }
        }
        pixels
    }

    fn pixel_at(canvas: &Canvas, x: usize, y: usize) -> [u8; 4] {
        let start = (y * canvas.width + x) * 4;
        canvas.pixels[start..start + 4].try_into().expect("four bytes")
    }

    #[test]
    fn a_still_lands_where_the_rect_puts_it() {
        let mut canvas = Canvas::new(20, 12);
        canvas.fill(Color { r: 9, g: 9, b: 9 });
        let (width, height) = (6, 4);
        canvas.draw_rgba(
            Rect { x: 5.0, y: 3.0, w: width as f64, h: height as f64 },
            &coded_image(width, height),
            width,
            height,
        );
        for y in 0..height {
            for x in 0..width {
                let drawn = pixel_at(&canvas, 5 + x, 3 + y);
                assert_eq!([drawn[0], drawn[1]], [x as u8, y as u8]);
            }
        }
        // The pixels around it are the ones that were already there.
        assert_eq!(pixel_at(&canvas, 4, 3)[..3], [9, 9, 9]);
        assert_eq!(pixel_at(&canvas, 11, 3)[..3], [9, 9, 9]);
        assert_eq!(pixel_at(&canvas, 5, 2)[..3], [9, 9, 9]);
        assert_eq!(pixel_at(&canvas, 5, 7)[..3], [9, 9, 9]);
    }

    #[test]
    fn a_still_drawn_over_a_larger_rect_keeps_its_corners() {
        let mut canvas = Canvas::new(16, 16);
        let (width, height) = (4, 2);
        let rect = Rect { x: 0.0, y: 0.0, w: 12.0, h: 8.0 };
        canvas.draw_rgba(rect, &coded_image(width, height), width, height);
        let first = pixel_at(&canvas, 0, 0);
        let last = pixel_at(&canvas, 11, 7);
        assert_eq!([first[0], first[1]], [0, 0]);
        assert_eq!([last[0], last[1]], [width as u8 - 1, height as u8 - 1]);
    }

    #[test]
    fn a_still_hanging_off_the_canvas_is_clipped_to_it() {
        let mut canvas = Canvas::new(8, 8);
        let (width, height) = (10, 10);
        canvas.draw_rgba(
            Rect { x: 4.0, y: 4.0, w: width as f64, h: height as f64 },
            &coded_image(width, height),
            width,
            height,
        );
        let corner = pixel_at(&canvas, 7, 7);
        assert_eq!([corner[0], corner[1]], [3, 3]);
    }

    #[test]
    fn a_still_shorter_than_its_own_size_is_left_alone() {
        let mut canvas = Canvas::new(4, 4);
        canvas.fill(Color { r: 7, g: 7, b: 7 });
        canvas.draw_rgba(Rect { x: 0.0, y: 0.0, w: 4.0, h: 4.0 }, &[0, 0, 0, 0], 4, 4);
        assert_eq!(pixel_at(&canvas, 0, 0)[..3], [7, 7, 7]);
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;

    /// The way out of a row depends on which side of it the color starts.
    /// A light row is left downward and a dark one upward, and either way
    /// the color that comes back clears 4.5:1 on the row it was measured
    /// against.
    #[test]
    fn a_color_that_sinks_into_a_row_is_moved_away_from_it() {
        for (color, row) in [
            (Color::rgb(0xff, 0x6f, 0x6a), Color::rgb(0xfd, 0xfc, 0xff)),
            (Color::rgb(0xff, 0x6f, 0x6a), Color::rgb(0x60, 0x09, 0xfd)),
        ] {
            let read = color.readable_on(row);
            assert!(
                read.contrast(row) >= 4.5,
                "{read:?} on {row:?} is {:.1}:1",
                read.contrast(row)
            );
            assert_eq!(
                read.luminance() < color.luminance(),
                row.luminance() > color.luminance(),
                "{read:?} moved the wrong way off {row:?}"
            );
        }
    }

    /// A color the theme already wrote for its row is handed back as the
    /// theme wrote it, so a palette mixed for a pane keeps its own shades.
    #[test]
    fn a_color_that_already_stands_off_a_row_is_left_as_it_is() {
        let row = Color::rgb(0x1b, 0x10, 0x33);
        let color = Color::rgb(0xff, 0x6f, 0x6a);
        assert!(color.contrast(row) >= 3.0);
        assert_eq!(color.readable_on(row), color);
    }
}
