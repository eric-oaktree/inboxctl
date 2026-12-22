//! What a scripted press or click leaves on screen.
//!
//! A recording of a mail client is watched: without a mark, the selection
//! moving down a list and a composer opening look like the window doing
//! things on its own. Each press is written into a plate at
//! the foot of the window and each click leaves a ring where the pointer
//! was, both fading out over about a second.
//!
//! Nothing here is compiled outside a demo build, and nothing in the
//! interface reaches it: only the control socket puts marks here.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::gui::draw::{Canvas, Color, Rect};
use crate::gui::font::TextRenderer;
use crate::gui::widgets::UiMetrics;

/// How long a key plate stays up.
const KEY_LIFE: Duration = Duration::from_millis(1400);

/// The part of that life spent fading.
const KEY_FADE: Duration = Duration::from_millis(450);

/// How long a click ring lasts. A click is over in an instant, so its mark
/// is shorter than a key's and grows while it goes.
const CLICK_LIFE: Duration = Duration::from_millis(650);

/// How many presses are shown at once. A chord typed quickly should read
/// as the sequence it was, and a longer run than this is a burst nobody
/// reads key by key.
const KEYS_SHOWN: usize = 6;

/// The ring a click ends at, in points.
const CLICK_RADIUS: f64 = 34.0;

/// While a mark is alive the window is repainted at about this rate.
const FRAME: Duration = Duration::from_millis(16);

struct KeyMark {
    label: String,
    at: Instant,
}

struct ClickMark {
    x: f64,
    y: f64,
    at: Instant,
}

/// The marks currently on screen.
#[derive(Default)]
pub struct Overlay {
    keys: VecDeque<KeyMark>,
    clicks: Vec<ClickMark>,
    /// What an action that names no overlay of its own gets, as last set
    /// by `overlay on` and `overlay off`.
    pub standing: bool,
}

impl Overlay {
    pub fn press(&mut self, label: String, at: Instant) {
        self.keys.push_back(KeyMark { label, at });
        while self.keys.len() > KEYS_SHOWN {
            self.keys.pop_front();
        }
    }

    pub fn click(&mut self, x: f64, y: f64, at: Instant) {
        self.clicks.push(ClickMark { x, y, at });
    }

    /// Drops the marks whose time is up. Returns when the window wants its
    /// next frame, or `None` once nothing is left to animate.
    pub fn next_frame(&mut self, now: Instant) -> Option<Instant> {
        let had_marks = !self.keys.is_empty() || !self.clicks.is_empty();
        self.keys.retain(|mark| now.duration_since(mark.at) < KEY_LIFE);
        self.clicks.retain(|mark| now.duration_since(mark.at) < CLICK_LIFE);
        // Repaint once after the last mark expires to clear its pixels.
        had_marks.then(|| now + FRAME)
    }

    /// Draws every live mark over the frame.
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        window: Rect,
        now: Instant,
    ) {
        for mark in &self.clicks {
            draw_click(canvas, mark, m, window, now);
        }
        self.draw_keys(canvas, text, m, window, now);
    }

    fn draw_keys(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        window: Rect,
        now: Instant,
    ) {
        if self.keys.is_empty() {
            return;
        }
        let size = (m.font_size * 1.6).round();
        let pad = (10.0 * m.scale).round();
        let gap = (6.0 * m.scale).round();
        let height = (size as f64 * 2.0).round();

        let plates: Vec<(f64, u8, &KeyMark)> = self
            .keys
            .iter()
            .map(|mark| {
                let width = text.measure(&mark.label, size).max(size as f64) + pad * 2.0;
                (width, fade(now.duration_since(mark.at), KEY_LIFE, KEY_FADE), mark)
            })
            .collect();
        let total: f64 = plates.iter().map(|(width, _, _)| width + gap).sum::<f64>() - gap;

        let mut x = window.x + (window.w - total) / 2.0;
        // A hand's width up from the bottom edge, so the plates lie over
        // the window instead of against its rim.
        let y = window.bottom() - height - (28.0 * m.scale).round();
        for (width, alpha, mark) in plates {
            if alpha == 0 {
                x += width + gap;
                continue;
            }
            let plate = Rect { x, y, w: width, h: height };
            canvas.blend_rect(plate, Color::rgb(12, 12, 16), alpha.saturating_sub(alpha / 5));
            canvas.blend_rect(
                Rect { h: (1.0 * m.scale).max(1.0), ..plate },
                Color::rgb(255, 255, 255),
                alpha / 3,
            );
            let baseline = y + (height - size as f64 * 0.72) / 2.0 + size as f64 * 0.72;
            text.draw_text(
                canvas,
                &mark.label,
                x + pad,
                baseline,
                size,
                ink(Color::rgb(245, 245, 250), alpha),
                plate,
            );
            x += width + gap;
        }
    }
}

fn draw_click(canvas: &mut Canvas, mark: &ClickMark, m: &UiMetrics, window: Rect, now: Instant) {
    let age = now.duration_since(mark.at);
    let progress = (age.as_secs_f64() / CLICK_LIFE.as_secs_f64()).clamp(0.0, 1.0);
    let alpha = fade(age, CLICK_LIFE, CLICK_LIFE);
    // The ring starts small and opens out, which reads as a tap rather
    // than as a spot that happens to be there.
    let radius = CLICK_RADIUS * m.scale * (0.35 + 0.65 * progress);
    let thickness = (3.0 * m.scale).max(1.0);
    ring(canvas, mark.x, mark.y, radius, thickness, Color::rgb(255, 255, 255), alpha, window);
    // A filled centre so the exact point is readable once the ring has
    // travelled away from it.
    ring(
        canvas,
        mark.x,
        mark.y,
        (5.0 * m.scale).max(2.0),
        (5.0 * m.scale).max(2.0),
        Color::rgb(255, 255, 255),
        alpha,
        window,
    );
}

/// A circle outline `thickness` wide, blended at `alpha`.
fn ring(
    canvas: &mut Canvas,
    cx: f64,
    cy: f64,
    radius: f64,
    thickness: f64,
    color: Color,
    alpha: u8,
    clip: Rect,
) {
    if alpha == 0 || radius <= 0.0 {
        return;
    }
    let outer = radius + thickness / 2.0;
    let inner = (radius - thickness / 2.0).max(0.0);
    let rgba = [color.r, color.g, color.b, 255];
    let x0 = (cx - outer).floor() as i64;
    let x1 = (cx + outer).ceil() as i64;
    let y0 = (cy - outer).floor() as i64;
    let y1 = (cy + outer).ceil() as i64;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance > outer || distance < inner {
                continue;
            }
            // One pixel of feathering at each edge, so the ring reads as a
            // curve instead of a staircase.
            let edge = (outer - distance).min(distance - inner).min(1.0).max(0.0);
            let blended = (f64::from(alpha) * edge).round() as u8;
            if blended == 0 {
                continue;
            }
            canvas.blend_rgba_pixel(x, y, [rgba[0], rgba[1], rgba[2], blended], clip);
        }
    }
}

/// How opaque a mark `age` old is: solid until the last `fade` of its
/// `life`, then out.
fn fade(age: Duration, life: Duration, fade: Duration) -> u8 {
    if age >= life {
        return 0;
    }
    let left = life - age;
    if left >= fade {
        return 255;
    }
    (255.0 * left.as_secs_f64() / fade.as_secs_f64()).round() as u8
}

/// `color` at `alpha`, over the dark plate the marks are drawn on.
fn ink(color: Color, alpha: u8) -> Color {
    let mix = |channel: u8| {
        (f64::from(channel) * f64::from(alpha) / 255.0
            + 14.0 * (1.0 - f64::from(alpha) / 255.0))
            .round() as u8
    };
    Color::rgb(mix(color.r), mix(color.g), mix(color.b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_solid_until_its_last_moments_and_then_goes() {
        assert_eq!(fade(Duration::ZERO, KEY_LIFE, KEY_FADE), 255);
        assert_eq!(fade(KEY_LIFE, KEY_LIFE, KEY_FADE), 0);
        let late = fade(KEY_LIFE - KEY_FADE / 2, KEY_LIFE, KEY_FADE);
        assert!(late > 0 && late < 255, "{late}");
    }

    #[test]
    fn marks_are_dropped_once_their_time_is_up_and_the_frames_stop_with_them() {
        let mut overlay = Overlay::default();
        let start = Instant::now();
        overlay.press("m".to_string(), start);
        overlay.click(10.0, 10.0, start);

        assert!(overlay.next_frame(start).is_some());

        // A click is over well before a key plate is.
        assert!(overlay.next_frame(start + CLICK_LIFE).is_some());
        assert!(overlay.clicks.is_empty());
        assert_eq!(overlay.keys.len(), 1);

        assert!(overlay.next_frame(start + KEY_LIFE).is_some());
        assert!(overlay.next_frame(start + KEY_LIFE + FRAME).is_none());
        assert!(overlay.keys.is_empty());
    }

    #[test]
    fn a_burst_of_presses_shows_the_latest_ones() {
        let mut overlay = Overlay::default();
        let start = Instant::now();
        for index in 0..KEYS_SHOWN + 4 {
            overlay.press(index.to_string(), start);
        }
        assert_eq!(overlay.keys.len(), KEYS_SHOWN);
        // The oldest presses are the ones that dropped off.
        assert_eq!(overlay.keys.front().expect("a mark").label, "4");
    }
}
