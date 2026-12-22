//! Reusable vertical scrollbar: a thumb overlaid along the right edge of a
//! scrollable view, invisible while the content fits. The thumb drags, and
//! a press on the track jumps there and keeps dragging.
//!
//! The thumb shows itself while the view scrolls and fades away once it
//! stops: a list that barely overflows would otherwise stand a
//! full-height slab beside it, reading as part of the frame instead of as
//! a scrollbar.
//!
//! The scrollbar owns no scroll state — callers pass their offset and
//! content height in. [`Scrollbar::press`] and [`Scrollbar::drag`] move a
//! caller's offset for it; [`Scrollbar::mouse_down`] and
//! [`Scrollbar::drag_to`] hand the offset back for a caller with more to do.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::super::draw::{Canvas, Rect};
use super::style::style;

/// Logical-pixel dimensions, scaled by the display factor at use.
const WIDTH: f64 = 7.0;
const MARGIN: f64 = 3.0;
const MIN_THUMB: f64 = 24.0;

/// How long the thumb stands at full strength after the last scroll, and
/// how long it then takes to fade out.
const HOLD: Duration = Duration::from_millis(700);
const FADE: Duration = Duration::from_millis(350);
/// Frame spacing while a fade runs.
const FRAME: Duration = Duration::from_millis(16);

/// When a fading thumb wants its next frame. A fade has no events behind
/// it, since the scroll that started it is over, so the frame that draws
/// one leaves the deadline here and the event loop wakes for it.
static NEXT_FRAME: Mutex<Option<Instant>> = Mutex::new(None);

/// The moment some fading thumb needs redrawing, clearing it.
pub fn next_frame() -> Option<Instant> {
    NEXT_FRAME.lock().unwrap_or_else(|held| held.into_inner()).take()
}

fn ask_frame(at: Instant) {
    let mut next = NEXT_FRAME.lock().unwrap_or_else(|held| held.into_inner());
    *next = Some(match *next {
        Some(due) => due.min(at),
        None => at,
    });
}

struct Geometry {
    track: Rect,
    thumb: Rect,
    max_scroll: f64,
}

pub struct Scrollbar {
    /// While dragging: the cursor's offset from the thumb's top edge.
    grab: Option<f64>,
    /// The offset the last frame drew. A frame that finds a different one
    /// knows the view scrolled, so no caller has to announce it.
    drawn: Option<f64>,
    /// When the thumb was last shown; it fades from there.
    shown: Option<Instant>,
}

impl Default for Scrollbar {
    fn default() -> Self {
        Self::new()
    }
}

impl Scrollbar {
    pub fn new() -> Self {
        Scrollbar { grab: None, drawn: None, shown: None }
    }

    fn geometry(view: Rect, scroll: f64, content_height: f64, scale: f64) -> Option<Geometry> {
        let max_scroll = content_height - view.h;
        if max_scroll <= 0.0 {
            return None;
        }
        let width = (WIDTH * scale).round();
        let margin = (MARGIN * scale).round();
        // The thumb sits against the view's right edge: a selected row is
        // painted the full width under it, and a margin there would strand
        // a sliver of that highlight past the thumb.
        let track = Rect {
            x: view.right() - width,
            y: view.y + margin,
            w: width,
            h: (view.h - margin * 2.0).max(0.0),
        };
        let thumb_h = (view.h / content_height * track.h)
            .max((MIN_THUMB * scale).min(track.h));
        let range = track.h - thumb_h;
        let along = if range > 0.0 {
            (scroll / max_scroll).clamp(0.0, 1.0) * range
        } else {
            0.0
        };
        let thumb = Rect { x: track.x, y: track.y + along, w: width, h: thumb_h };
        Some(Geometry { track, thumb, max_scroll })
    }

    /// Horizontal space the bar occupies at the view's right edge, so callers
    /// can keep right-aligned content clear of it. Zero while the content fits.
    pub fn reserved_width(view: Rect, content_height: f64, scale: f64) -> f64 {
        if content_height - view.h <= 0.0 {
            0.0
        } else {
            ((WIDTH + MARGIN) * scale).round()
        }
    }

    /// How strongly the thumb draws at `now`: full while it is dragged or
    /// within the hold after a scroll, tailing off over the fade, and gone
    /// after that.
    fn alpha(&self, now: Instant) -> u8 {
        if self.grab.is_some() {
            return u8::MAX;
        }
        let Some(shown) = self.shown else { return 0 };
        let since = now.saturating_duration_since(shown);
        let Some(fading) = since.checked_sub(HOLD) else { return u8::MAX };
        if fading >= FADE {
            return 0;
        }
        (f64::from(u8::MAX) * (1.0 - fading.as_secs_f64() / FADE.as_secs_f64())) as u8
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        view: Rect,
        scroll: f64,
        content_height: f64,
        scale: f64,
    ) {
        let Some(g) = Self::geometry(view, scroll, content_height, scale) else {
            self.drawn = None;
            self.shown = None;
            return;
        };
        let now = Instant::now();
        if self.drawn.is_some_and(|drawn| drawn != scroll) {
            self.shown = Some(now);
        }
        self.drawn = Some(scroll);
        let alpha = self.alpha(now);
        if alpha == 0 {
            self.shown = None;
            return;
        }
        let color = if self.grab.is_some() {
            style().scrollbar_thumb_drag
        } else {
            style().scrollbar_thumb
        };
        canvas.blend_rect(g.thumb, color, alpha);
        if let Some(shown) = self.shown.filter(|_| self.grab.is_none()) {
            let hold = shown + HOLD;
            ask_frame(if now < hold { hold } else { now + FRAME });
        }
    }

    /// Answers a press. `Some(offset)` means the press was on the bar (the
    /// caller adopts the offset and routes drags here until release);
    /// `None` means the press was elsewhere in the view.
    pub fn mouse_down(
        &mut self,
        x: f64,
        y: f64,
        view: Rect,
        scroll: f64,
        content_height: f64,
        scale: f64,
    ) -> Option<f64> {
        let g = Self::geometry(view, scroll, content_height, scale)?;
        // A slightly widened hit zone; the visible bar is thin.
        let slack = (MARGIN * scale).round();
        let hit = Rect { x: g.track.x - slack, w: g.track.w + slack * 2.0, ..g.track };
        if !hit.contains(x, y) {
            return None;
        }
        self.shown = Some(Instant::now());
        if y >= g.thumb.y && y < g.thumb.bottom() {
            self.grab = Some(y - g.thumb.y);
            return Some(scroll);
        }
        // Track press: center the thumb on the cursor and drag from there.
        self.grab = Some(g.thumb.h / 2.0);
        self.drag_to(y, view, content_height, scale)
    }

    /// The scroll offset for the cursor's `y` mid-drag; `None` when no drag
    /// is active.
    pub fn drag_to(&self, y: f64, view: Rect, content_height: f64, scale: f64) -> Option<f64> {
        let grab = self.grab?;
        let g = Self::geometry(view, 0.0, content_height, scale)?;
        let range = g.track.h - g.thumb.h;
        if range <= 0.0 {
            return Some(0.0);
        }
        let along = (y - grab - g.track.y).clamp(0.0, range);
        Some(along / range * g.max_scroll)
    }

    /// A press that moves the caller's offset itself. True when it landed
    /// on the bar, and the caller routes drags to [`Scrollbar::drag`] until
    /// release.
    pub fn press(
        &mut self,
        offset: &mut f64,
        x: f64,
        y: f64,
        view: Rect,
        content_height: f64,
        scale: f64,
    ) -> bool {
        match self.mouse_down(x, y, view, *offset, content_height, scale) {
            Some(scroll) => {
                *offset = scroll;
                true
            }
            None => false,
        }
    }

    /// Mid-drag: moves the caller's offset to follow the cursor. True when
    /// a drag is under way.
    pub fn drag(&self, offset: &mut f64, y: f64, view: Rect, content_height: f64, scale: f64) -> bool {
        match self.drag_to(y, view, content_height, scale) {
            Some(scroll) => {
                *offset = scroll;
                true
            }
            None => false,
        }
    }

    pub fn release(&mut self) {
        self.grab = None;
        // The thumb fades from the release, so it does not vanish under
        // the pointer that held it.
        self.shown = Some(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 100.0 };

    #[test]
    fn the_thumb_stands_against_the_views_right_edge() {
        // Nothing of a selected row's highlight is left showing past it.
        let g = Scrollbar::geometry(VIEW, 0.0, 400.0, 1.0).expect("content overflows");
        assert_eq!(g.thumb.right(), VIEW.right());
        assert_eq!(g.thumb.w, WIDTH);
    }

    #[test]
    fn a_scroll_shows_the_thumb_and_the_wait_after_it_fades_it_away() {
        let mut bar = Scrollbar::new();
        let now = Instant::now();
        // Nothing is drawn until a first frame has an offset to compare to.
        assert_eq!(bar.alpha(now), 0);
        bar.drawn = Some(0.0);
        bar.shown = Some(now);
        assert_eq!(bar.alpha(now), u8::MAX);
        assert_eq!(bar.alpha(now + HOLD), u8::MAX);
        assert!((1..u8::MAX).contains(&bar.alpha(now + HOLD + FADE / 2)));
        assert_eq!(bar.alpha(now + HOLD + FADE), 0);
    }

    #[test]
    fn a_press_on_the_track_moves_the_offset_and_a_drag_carries_it_on() {
        let mut bar = Scrollbar::new();
        let mut offset = 0.0;
        // Off the bar: the press is the view's, and the offset stays.
        assert!(!bar.press(&mut offset, 50.0, 90.0, VIEW, 400.0, 1.0));
        assert_eq!(offset, 0.0);
        assert!(!bar.drag(&mut offset, 90.0, VIEW, 400.0, 1.0));
        // On the track below the thumb: the view jumps down to it.
        assert!(bar.press(&mut offset, VIEW.right() - 2.0, 90.0, VIEW, 400.0, 1.0));
        let jumped = offset;
        assert!(jumped > 0.0);
        assert!(bar.drag(&mut offset, 20.0, VIEW, 400.0, 1.0));
        assert!(offset < jumped);
        bar.release();
        assert!(!bar.drag(&mut offset, 90.0, VIEW, 400.0, 1.0));
    }

    #[test]
    fn a_dragged_thumb_stays_shown() {
        let mut bar = Scrollbar::new();
        bar.grab = Some(0.0);
        assert_eq!(bar.alpha(Instant::now() + HOLD + FADE), u8::MAX);
    }
}
