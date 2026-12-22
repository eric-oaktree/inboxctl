//! Font loading, shaping, fallback, and text rasterization.
//!
//! `cosmic-text` shapes complete runs rather than individual Unicode scalar
//! values. This is important for emoji: it selects a platform fallback face,
//! keeps variation selectors and joined sequences together, and rasterizes
//! color glyphs when the font provides them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;

use ab_glyph::{Font as _, FontVec, PxScale, ScaleFont as _};
use cosmic_text::{
    Attrs, Buffer, Color as TextColor, Family, FontSystem, Metrics as TextMetrics, Shaping,
    SwashCache, Weight, Wrap,
};

use super::draw::{Canvas, Color, Rect};

pub struct Metrics {
    pub ascent: f64,
    /// How far the deepest glyph reaches below the baseline, as a positive
    /// distance. `ascent + descent` is the band the ink of a line occupies,
    /// which is what a row centres text on; `line_height` is that band plus
    /// the face's line gap, which is leading and belongs between lines.
    pub descent: f64,
    pub line_height: f64,
}

pub struct TextRenderer {
    /// The primary face is retained for stable UI metrics. Text itself is
    /// shaped through `font_system`, which can select fallback faces.
    primary_face: FontVec,
    primary_family: String,
    font_system: RefCell<FontSystem>,
    swash_cache: RefCell<SwashCache>,
    /// Shaped layouts keyed by (text, size bits, bold). Shaping dominates
    /// text drawing cost and the UI redraws the same strings every frame,
    /// so this is what makes per-keystroke repaints cheap. Weight is part
    /// of the key because a bold run shapes to different advances, and a
    /// pane title drawn bold would otherwise measure as the light one.
    layout_cache: RefCell<HashMap<(String, u32, bool), Buffer>>,
    /// What the frame being painted has drawn so far, in draw order. Every
    /// string the window shows passes through `draw_text`, so recording it
    /// here is what makes all of it selectable — no widget has to opt in.
    drawn: Vec<DrawnText>,
    /// How many of `drawn` this frame has filled. The rest are last frame's,
    /// kept for their allocations: a frame redraws much the same strings,
    /// and this way it reuses the same `String`s to hold them.
    drawn_len: usize,
    /// Recording is off until a window asks for it, so the benchmarks and
    /// anything else that draws without a selection pay nothing.
    capturing: bool,
}

/// One run of text a frame drew, and where it landed. `top`/`height` are
/// the band the pane's clip left visible — text scrolled out of its pane is
/// not recorded at all — while `line_top`/`line_height` are the line box it
/// was drawn from, clipped or not. The two are separate because a row cut
/// in half by a pane edge is *drawn* as a sliver but is still its own row:
/// grouping by the drawn band would file it with the row below it.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnText {
    pub text: String,
    pub x: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub line_top: f64,
    pub line_height: f64,
    pub size: f32,
}

/// Layout cache entries are cleared wholesale past this point; at ~1 KB a
/// shaped line this bounds the cache to a few megabytes.
const LAYOUT_CACHE_LIMIT: usize = 4096;

impl TextRenderer {
    /// Loads the first installed family from `families`, falling back to
    /// the platform monospace face, then to its sans-serif. Missing glyphs
    /// are resolved per shaped run through the platform fallback list.
    pub fn load(families: &[String]) -> Result<Self, Box<dyn Error>> {
        Self::load_with(families, &[fontdb::Family::Monospace, fontdb::Family::SansSerif])
    }

    /// [`load`](Self::load) with the platform's own last resort: the faces
    /// a program names for the system it runs on, tried after `families`
    /// and before the generic ones.
    pub fn load_with(
        families: &[String],
        fallback: &[fontdb::Family<'static>],
    ) -> Result<Self, Box<dyn Error>> {
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        let mut candidates: Vec<fontdb::Family> = families
            .iter()
            .map(|name| fontdb::Family::Name(name))
            .collect();
        candidates.extend_from_slice(fallback);
        candidates.push(fontdb::Family::Monospace);
        candidates.push(fontdb::Family::SansSerif);
        let id = database
            .query(&fontdb::Query {
                families: &candidates,
                weight: fontdb::Weight::NORMAL,
                stretch: fontdb::Stretch::Normal,
                style: fontdb::Style::Normal,
            })
            // A minimal installation may have none of the named families.
            .or_else(|| {
                database
                    .faces()
                    .find(|face| face.monospaced)
                    .map(|face| face.id)
            })
            .or_else(|| {
                database.query(&fontdb::Query {
                    families: &[fontdb::Family::SansSerif],
                    ..fontdb::Query::default()
                })
            })
            .ok_or("no usable font found on this system")?;
        let primary_family = database
            .face(id)
            .and_then(|face| face.families.first())
            .map(|(name, _)| name.clone())
            .ok_or("font face has no family name")?;
        let (data, index) = database
            .with_face_data(id, |data, index| (data.to_vec(), index))
            .ok_or("font face data could not be read")?;
        let primary_face = FontVec::try_from_vec_and_index(data, index)?;
        let font_system = FontSystem::new();

        Ok(TextRenderer {
            primary_face,
            primary_family,
            font_system: RefCell::new(font_system),
            swash_cache: RefCell::new(SwashCache::new()),
            layout_cache: RefCell::new(HashMap::new()),
            drawn: Vec::new(),
            drawn_len: 0,
            capturing: false,
        })
    }

    /// Starts recording what is drawn, dropping the frame recorded before.
    /// A window calls this as it begins painting; what it then draws is
    /// what its selection can reach.
    pub fn begin_capture(&mut self) {
        self.capturing = true;
        self.drawn_len = 0;
    }

    /// Hands the finished frame's runs to the window that drew them and
    /// stops recording. The window keeps them until it paints again, so a
    /// Cmd-C in one window copies from that window rather than from
    /// whichever one painted last. The buffers are swapped rather than
    /// copied, so each window goes on reusing its own allocations.
    pub fn take_capture(&mut self, into: &mut Vec<DrawnText>) {
        std::mem::swap(&mut self.drawn, into);
        into.truncate(self.drawn_len);
        self.drawn_len = 0;
        self.capturing = false;
    }

    /// Records one drawn run, if the clip left any of it on screen.
    #[allow(clippy::too_many_arguments)]
    fn record(&mut self, text: &str, x: f64, top: f64, width: f64, height: f64, size: f32, clip: Rect) {
        if !self.capturing {
            return;
        }
        let Some(run) = clipped_run(text, x, top, width, height, size, clip) else { return };
        match self.drawn.get_mut(self.drawn_len) {
            Some(slot) => {
                slot.text.clear();
                slot.text.push_str(text);
                let text = std::mem::take(&mut slot.text);
                *slot = DrawnText { text, ..run };
            }
            None => self.drawn.push(run),
        }
        self.drawn_len += 1;
    }

    /// A font size here means pixels per em; `PxScale` instead measures the
    /// face's ascent-to-descent height, so asking for one directly renders
    /// every glyph short by the ratio between the two.
    fn px_scale(&self, size: f32) -> PxScale {
        let units_per_em = self.primary_face.units_per_em().unwrap_or(1000.0);
        PxScale::from(size * self.primary_face.height_unscaled() / units_per_em)
    }

    pub fn metrics(&self, size: f32) -> Metrics {
        let scaled = self.primary_face.as_scaled(self.px_scale(size));
        Metrics {
            ascent: scaled.ascent() as f64,
            descent: -scaled.descent() as f64,
            line_height: (scaled.height() + scaled.line_gap()) as f64,
        }
    }

    fn layout(&self, text: &str, size: f32, bold: bool) -> Buffer {
        let line_height = self.metrics(size).line_height as f32;
        let mut font_system = self.font_system.borrow_mut();
        let mut buffer = Buffer::new(&mut font_system, TextMetrics::new(size, line_height));
        buffer.set_size(&mut font_system, None, Some(line_height));
        buffer.set_wrap(&mut font_system, Wrap::None);
        // The bold face is whatever the platform lists for this family at
        // that weight; a family with no bold shapes at its own weight and
        // the run comes out looking like the rest, which is the right
        // answer for a font that has nothing heavier to offer.
        let base = Attrs::new().family(Family::Name(&self.primary_family));
        if bold {
            // A weight the primary family cannot serve is a weight the
            // fallback has to match too, and asking a fallback for bold
            // walks past the color emoji faces, which ship in one weight
            // only: a selected row drew its emoji as a thin monochrome
            // glyph. So bold is asked for over the characters this family
            // actually has, and everything heading for a fallback face is
            // shaped at the weight that face comes in.
            let spans: Vec<_> = self
                .weighted_spans(text)
                .map(|(span, heavy)| {
                    let weight = if heavy { Weight::BOLD } else { Weight::NORMAL };
                    (span, Attrs::new().family(Family::Name(&self.primary_family)).weight(weight))
                })
                .collect();
            buffer.set_rich_text(&mut font_system, spans, &base, Shaping::Advanced, None);
        } else {
            buffer.set_text(&mut font_system, text, &base, Shaping::Advanced, None);
        }
        buffer.shape_until_scroll(&mut font_system, true);
        buffer
    }

    /// Splits `text` where the primary family stops covering it: each span
    /// comes back paired with whether it may be drawn bold. Coverage is
    /// read from the family's own face, so a run of ordinary words stays
    /// whole and only the characters heading for a fallback face are cut
    /// out of it.
    fn weighted_spans<'a>(&'a self, text: &'a str) -> impl Iterator<Item = (&'a str, bool)> + 'a {
        let mut rest = text;
        std::iter::from_fn(move || {
            let first = rest.chars().next()?;
            let heavy = self.primary_face.glyph_id(first).0 != 0;
            let end = rest
                .char_indices()
                .find(|(_, c)| (self.primary_face.glyph_id(*c).0 != 0) != heavy)
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            let (span, tail) = rest.split_at(end);
            rest = tail;
            Some((span, heavy))
        })
    }

    /// Runs `f` over the shaped layout for `text`, shaping only on a
    /// cache miss.
    fn with_layout<R>(
        &self,
        text: &str,
        size: f32,
        bold: bool,
        f: impl FnOnce(&Buffer) -> R,
    ) -> R {
        let key = (text.to_string(), size.to_bits(), bold);
        let mut cache = self.layout_cache.borrow_mut();
        if !cache.contains_key(&key) {
            if cache.len() >= LAYOUT_CACHE_LIMIT {
                cache.clear();
            }
            let buffer = self.layout(text, size, bold);
            cache.insert(key.clone(), buffer);
        }
        f(&cache[&key])
    }

    pub fn measure(&self, text: &str, size: f32) -> f64 {
        self.measure_weighted(text, size, false)
    }

    /// [`measure`](Self::measure) for a run drawn at the bold weight. A
    /// bold face is wider, so a caller that draws bold and measures light
    /// lays its text out short.
    pub fn measure_weighted(&self, text: &str, size: f32, bold: bool) -> f64 {
        self.with_layout(text, size, bold, |buffer| {
            buffer
                .layout_runs()
                .map(|run| run.line_w as f64)
                .fold(0.0, f64::max)
        })
    }

    /// Draws `text` with its baseline at `(x, baseline_y)`, clipped to
    /// `clip`. Returns the pen position after the shaped run. Color emoji
    /// retain their embedded colors; monochrome glyphs use `color`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        x: f64,
        baseline_y: f64,
        size: f32,
        color: Color,
        clip: Rect,
    ) -> f64 {
        self.draw_text_weighted(canvas, text, x, baseline_y, size, color, clip, false)
    }

    /// [`draw_text`](Self::draw_text) at a chosen weight. The line box is
    /// the light face's either way, so a bold run sits on the same
    /// baseline and in the same row as the text around it.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_weighted(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        x: f64,
        baseline_y: f64,
        size: f32,
        color: Color,
        clip: Rect,
        bold: bool,
    ) -> f64 {
        if self.capturing {
            let metrics = self.metrics(size);
            let width = self.measure_weighted(text, size, bold);
            self.record(
                text,
                x,
                baseline_y - metrics.ascent,
                width,
                metrics.line_height,
                size,
                clip,
            );
        }
        self.with_layout(text, size, bold, |buffer| {
            let Some(run) = buffer.layout_runs().next() else {
                return x;
            };
            let width = run.line_w as f64;
            let x_offset = x.round() as i32;
            let y_offset = baseline_y.round() as i32 - run.line_y.round() as i32;
            let text_color = TextColor::rgb(color.r, color.g, color.b);
            let mut font_system = self.font_system.borrow_mut();
            let mut swash_cache = self.swash_cache.borrow_mut();
            buffer.draw(
                &mut font_system,
                &mut swash_cache,
                text_color,
                |pixel_x, pixel_y, pixel_width, pixel_height, pixel_color| {
                    for dy in 0..pixel_height {
                        for dx in 0..pixel_width {
                            canvas.blend_rgba_pixel(
                                (x_offset + pixel_x + dx as i32) as i64,
                                (y_offset + pixel_y + dy as i32) as i64,
                                pixel_color.as_rgba(),
                                clip,
                            );
                        }
                    }
                },
            );
            x + width
        })
    }
}

/// One drawn run as the selection sees it, or None when nothing of it is
/// on screen: blank text, no width, or a clip that left no room. Text
/// scrolled out of its pane must not be selectable, and a run the pane cut
/// in half is recorded at the height that survived the cut.
fn clipped_run(
    text: &str,
    x: f64,
    top: f64,
    width: f64,
    height: f64,
    size: f32,
    clip: Rect,
) -> Option<DrawnText> {
    if text.trim().is_empty() || width <= 0.0 {
        return None;
    }
    let visible_top = top.max(clip.y);
    let visible_bottom = (top + height).min(clip.bottom());
    if visible_bottom <= visible_top || x >= clip.right() || x + width <= clip.x {
        return None;
    }
    Some(DrawnText {
        text: text.to_string(),
        x,
        top: visible_top,
        width,
        height: visible_bottom - visible_top,
        line_top: top,
        line_height: height,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANE: Rect = Rect { x: 0.0, y: 20.0, w: 200.0, h: 100.0 };

    fn run(x: f64, top: f64) -> Option<DrawnText> {
        clipped_run("row", x, top, 24.0, 16.0, 14.0, PANE)
    }

    #[test]
    fn only_what_the_pane_shows_is_recorded() {
        // Inside the pane, whole.
        let inside = run(8.0, 40.0).expect("inside the pane");
        assert_eq!((inside.top, inside.height), (40.0, 16.0));

        // Scrolled off the top and off the bottom: not recorded at all.
        assert_eq!(run(8.0, 0.0), None);
        assert_eq!(run(8.0, 130.0), None);

        // Half-scrolled under the pane's top edge: the visible band only,
        // and the line box it came from, which is what still puts it on a
        // row of its own.
        let cut = run(8.0, 12.0).expect("partly visible");
        assert_eq!((cut.top, cut.height), (20.0, 8.0));
        assert_eq!((cut.line_top, cut.line_height), (12.0, 16.0));

        // Past the right edge of the pane.
        assert_eq!(run(220.0, 40.0), None);
    }

    /// Weight is part of what a shaped run is, so the layout cache has to
    /// keep the two apart. A cache that ignored it would hand a title
    /// drawn bold the light face's width, and the badge measured against
    /// that width would land on the end of the name.
    #[test]
    fn a_run_is_measured_at_the_weight_it_is_drawn_in() {
        let Ok(text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let light = text.measure("Folders", 14.0);
        let bold = text.measure_weighted("Folders", 14.0, true);
        assert!(bold > 0.0 && light > 0.0);
        // A bold face is never narrower than the light one it belongs to.
        assert!(bold >= light, "bold {bold} is narrower than light {light}");
        // Asking again for the light width hands back the light width:
        // the bold layout took its own place in the cache and did not
        // replace the one measured first.
        assert_eq!(text.measure("Folders", 14.0), light);
    }

    /// With no configured family installed, the face the UI falls back to
    /// is a monospace one: every row is a set of columns, and a
    /// proportional face pulls the fields on one row out of line with the
    /// row above it. A narrow glyph and a wide one therefore advance the
    /// pen by the same distance.
    #[test]
    fn the_fallback_face_is_monospaced() {
        let Ok(text) = TextRenderer::load(&["no such family here".to_string()]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let narrow = text.measure("iiiiiiii", 14.0);
        let wide = text.measure("WWWWWWWW", 14.0);
        assert!(narrow > 0.0, "the fallback face shaped nothing");
        assert_eq!(narrow, wide, "the fallback face is proportional");
    }

    /// A bold row is bold words, not bold everything: the weight belongs
    /// to the face the family offers, and a character the family has never
    /// heard of keeps whatever face the platform hands back for it. Color
    /// emoji come in one weight, so a run that demanded bold of them got a
    /// monochrome stand-in — which is what a selected message row showed
    /// where its rule prefix should have been.
    #[test]
    fn an_emoji_keeps_its_colors_in_a_bold_run() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        // How many of the pixels a run inked carry a hue of their own
        // rather than the ink color the run was drawn in.
        let colored = |text: &mut TextRenderer, bold: bool| {
            let mut canvas = Canvas::new(64, 48);
            let clip = Rect { x: 0.0, y: 0.0, w: 64.0, h: 48.0 };
            text.draw_text_weighted(
                &mut canvas,
                "\u{274C}",
                4.0,
                32.0,
                20.0,
                Color::rgb(255, 255, 255),
                clip,
                bold,
            );
            canvas
                .pixels
                .as_chunks::<4>().0.iter()
                .filter(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2])
                .count()
        };

        if colored(&mut text, false) == 0 {
            // No color emoji face installed: there are no colors to keep.
            return;
        }
        assert!(colored(&mut text, true) > 0, "the bold run lost the color face");
    }

    /// The capture is what makes any drawn text selectable, so it is worth
    /// one test through the real renderer: what a frame draws is what comes
    /// back out of it.
    #[test]
    fn a_frame_hands_back_what_it_drew() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let mut canvas = Canvas::new(200, 100);
        let clip = Rect { x: 0.0, y: 0.0, w: 200.0, h: 100.0 };
        let ink = Color::rgb(0, 0, 0);

        // Nothing is recorded until a window asks for it.
        text.draw_text(&mut canvas, "before", 8.0, 20.0, 14.0, ink, clip);
        let mut runs = Vec::new();
        text.take_capture(&mut runs);
        assert!(runs.is_empty());

        text.begin_capture();
        text.draw_text(&mut canvas, "From", 8.0, 20.0, 14.0, ink, clip);
        text.draw_text(&mut canvas, "ann@example.com", 60.0, 20.0, 14.0, ink, clip);
        // Drawn outside its pane: scrolled out of sight, and out of reach.
        let pane = Rect { x: 0.0, y: 0.0, w: 200.0, h: 40.0 };
        text.draw_text(&mut canvas, "scrolled away", 8.0, 90.0, 14.0, ink, pane);
        text.take_capture(&mut runs);

        let drawn: Vec<&str> = runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(drawn, ["From", "ann@example.com"]);
        assert_eq!(runs[0].x, 8.0);
        assert!(runs[0].width > 0.0);
        // Both were drawn from one baseline, so they share a row.
        assert_eq!(runs[0].top, runs[1].top);

        // The capture ends with the frame.
        text.draw_text(&mut canvas, "after", 8.0, 60.0, 14.0, ink, clip);
        text.take_capture(&mut runs);
        assert!(runs.is_empty());
    }

    #[test]
    fn blank_runs_are_not_selectable() {
        assert_eq!(clipped_run("   ", 8.0, 40.0, 24.0, 16.0, 14.0, PANE), None);
        assert_eq!(clipped_run("row", 8.0, 40.0, 0.0, 16.0, 14.0, PANE), None);
    }
}

