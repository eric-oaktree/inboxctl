//! The Links pane: every address the open message points at, one to a
//! row, in place of the message. Each of the first nine rows carries the
//! number that opens it from the keyboard; every row opens on a click.
//!
//! Where the links are read from follows what the pane was showing. An
//! HTML body has its `<a>` tags read, so a row is named the way the
//! message named it; a text body has its URLs found in the text, and there
//! the address is its own name.
//!
//! A row is as wide as it needs to be: an address too long for the pane
//! wraps, before the `?` that opens its query and before each `&` that
//! divides one, so a break falls where the address is already read as
//! parts.

use crate::store::ShownMessage;

use super::super::draw::{Canvas, Rect};
use super::super::font::TextRenderer;
use super::body::find_links;
use super::editor::Measure;
use super::scrollbar::Scrollbar;
use crate::shared::widgets::wrap::{wrap_each, BreakRule};
use crate::labels::panes as lb;
use super::{clamp_scroll, draw_pane_frame, pane_content, style, CharWidths, UiMetrics};

/// The pane title, and what stands in the content when a message points
/// nowhere.
const TITLE: &str = lb::LINKS_TITLE;
const NONE_FOUND: &str = lb::NO_LINKS;

/// How many rows a number key reaches: 1 through 9. The rows past them
/// are still opened by a click.
pub const NUMBERED: usize = 9;

/// Logical width of the number column, wide enough for a digit in its
/// button with the row's text clear of it.
const NUMBER_WIDTH: f64 = 20.0;

/// The schemes a row is allowed to carry. A message's markup also links to
/// its own parts (`cid:`), to script (`javascript:`) and to places inside
/// the page (`#top`); none of them is an address the browser can be handed.
const SCHEMES: [&str; 3] = ["http://", "https://", "mailto:"];

/// One row of the pane: what the message calls the link, and where it
/// points. The label is the address itself for a link found in text, where
/// the message gave it no other name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub label: String,
    pub url: String,
}

/// One drawn line: the row it belongs to, its own text, whether it is one
/// of the address lines under the row's name, and where it sits below the
/// top of the content.
struct Line {
    row: usize,
    text: String,
    address: bool,
    top: f64,
}

pub struct LinksView {
    links: Vec<Link>,
    scroll: f64,
    scrollbar: Scrollbar,
    /// The row the press landed on; a release on the same row opens it.
    pressed: Option<usize>,
    /// The rows wrapped into lines, and the (wrap width, font size) they
    /// were wrapped for.
    lines: Vec<Line>,
    laid_out_for: Option<(u64, u32)>,
    /// What the lines add up to, so the scroll has something to clamp to.
    height: f64,
}

impl LinksView {
    pub fn new(links: Vec<Link>) -> Self {
        LinksView {
            links,
            scroll: 0.0,
            scrollbar: Scrollbar::new(),
            pressed: None,
            lines: Vec::new(),
            laid_out_for: None,
            height: 0.0,
        }
    }

    /// Where the row a number key names points. `digit` is as pressed, so
    /// 1 is the first row; 0 names none.
    pub fn numbered(&self, digit: u8) -> Option<&str> {
        let index = usize::from(digit).checked_sub(1)?;
        if index >= NUMBERED {
            return None;
        }
        Some(self.links.get(index)?.url.as_str())
    }

    /// The rows, read by the tests that check which of them a key reaches.
    #[cfg(test)]
    pub fn links(&self) -> &[Link] {
        &self.links
    }

    /// Where the text of a row starts: past the number column.
    fn text_x(&self, content: Rect, m: &UiMetrics) -> f64 {
        content.x + m.pad + (NUMBER_WIDTH * m.scale).round() + m.pad
    }

    /// How wide a line may be before it wraps.
    fn wrap_width(&self, rect: Rect, m: &UiMetrics) -> f64 {
        let content = pane_content(rect, m);
        (content.right() - m.pad - self.text_x(content, m)).max(m.font_size as f64)
    }

    /// Wraps the rows for the pane they are drawn in. The wrap is what the
    /// pane's height, its hit testing and its drawing all read, so every
    /// one of them asks for it first; a pane whose width and font are the
    /// ones already wrapped for pays nothing.
    fn ensure_lines(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let width = self.wrap_width(rect, m);
        let key = (width.to_bits(), m.font_size.to_bits());
        if self.laid_out_for == Some(key) {
            return;
        }
        self.lines.clear();
        let gap = (m.row_height - m.line_height).max(0.0);
        let mut widths = CharWidths::new(text, m.font_size);
        let mut top = 0.0;
        for (row, link) in self.links.iter().enumerate() {
            if row > 0 {
                top += gap;
            }
            for line in wrap(&link.label, width, &mut widths) {
                self.lines.push(Line { row, text: line, address: false, top });
                top += m.line_height;
            }
            // A row the message gave a name of its own says where it goes
            // underneath that name.
            if link.label != link.url {
                for line in wrap(&link.url, width, &mut widths) {
                    self.lines.push(Line { row, text: line, address: true, top });
                    top += m.line_height;
                }
            }
        }
        self.height = top;
        self.laid_out_for = Some(key);
    }

    fn content_height(&self, m: &UiMetrics) -> f64 {
        if self.links.is_empty() {
            return m.row_height;
        }
        self.height + (m.row_height - m.line_height).max(0.0)
    }

    fn row_at(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> Option<usize> {
        let content = pane_content(rect, m);
        if !content.contains(x, y) {
            return None;
        }
        self.ensure_lines(rect, m, text);
        let at = y - content.y + self.scroll;
        self.lines
            .iter()
            .find(|line| at >= line.top && at < line.top + m.line_height)
            .map(|line| line.row)
    }

    /// Notes the row a press landed on. True when it landed on one, so the
    /// caller knows the press was the pane's.
    pub fn pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        self.pressed = self.row_at(x, y, rect, m, text);
        self.pressed.is_some()
    }

    /// Where the released row points, when the release came up on the row
    /// the press went down on.
    pub fn released(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<&str> {
        let pressed = self.pressed.take()?;
        if self.row_at(x, y, rect, m, text) != Some(pressed) {
            return None;
        }
        Some(self.links.get(pressed)?.url.as_str())
    }

    /// Whether the point rests on a row, for the pointing cursor.
    pub fn hover(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> bool {
        self.row_at(x, y, rect, m, text).is_some()
    }

    pub fn scrollbar_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        self.ensure_lines(rect, m, text);
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.press(&mut self.scroll, x, y, view, height, m.scale)
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        self.ensure_lines(rect, m, text);
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.drag(&mut self.scroll, y, view, height, m.scale);
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    pub fn scroll_by(&mut self, delta: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        self.ensure_lines(rect, m, text);
        let view = pane_content(rect, m).h;
        self.scroll = clamp_scroll(self.scroll - delta, self.content_height(m), view);
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) {
        let content = draw_pane_frame(canvas, text, m, rect, TITLE);
        if self.links.is_empty() {
            text.draw_text(
                canvas,
                NONE_FOUND,
                content.x + m.pad,
                m.baseline_in(content.y, m.row_height),
                m.font_size,
                style().dim_text,
                content,
            );
            return;
        }
        self.ensure_lines(rect, m, text);
        let number_width = (NUMBER_WIDTH * m.scale).round();
        let text_x = self.text_x(content, m);
        let top_of_text = m.baseline_in(content.y, m.row_height) - m.ascent;
        for (index, line) in self.lines.iter().enumerate() {
            let y = top_of_text + line.top - self.scroll;
            if y > content.bottom() {
                break;
            }
            if y + m.line_height < content.y {
                continue;
            }
            let band = Rect {
                x: content.x,
                y: y.max(content.y),
                w: content.w,
                h: ((y + m.line_height).min(content.bottom()) - y.max(content.y)).max(0.0),
            };
            let baseline = y + m.ascent;
            // The number stands against the row's first line, so a row
            // whose first line the scroll has taken shows none.
            let opens_row = index == 0 || self.lines[index - 1].row != line.row;
            if opens_row && line.row < NUMBERED {
                let digit = (line.row + 1).to_string();
                let inset = (2.0 * m.scale).round();
                let button = Rect {
                    x: content.x + m.pad,
                    y: y - inset,
                    w: number_width,
                    h: m.line_height + inset * 2.0,
                };
                let clipped = Rect {
                    y: button.y.max(content.y),
                    h: (button.bottom().min(content.bottom()) - button.y.max(content.y))
                        .max(0.0),
                    ..button
                };
                canvas.fill_rect(clipped, style().selected_bg);
                let width = text.measure(&digit, m.font_size);
                text.draw_text(
                    canvas,
                    &digit,
                    button.x + (button.w - width) / 2.0,
                    baseline,
                    m.font_size,
                    style().selected_text,
                    clipped,
                );
            }
            let ink = if line.address { style().dim_text } else { style().text };
            text.draw_text(
                canvas,
                &line.text,
                text_x,
                baseline,
                m.font_size,
                ink,
                Rect { x: text_x, y: band.y, w: (content.right() - text_x).max(0.0), h: band.h },
            );
        }
        self.scrollbar.draw(canvas, content, self.scroll, self.content_height(m), m.scale);
    }
}

/// Greedy wrap of one row's text to `width`: it breaks after whitespace,
/// before a `?` and before an `&`, and by characters when one piece of it
/// is wider than the pane on its own, so nothing runs past the edge.
/// Always at least one line, even for an empty string.
fn wrap(row: &str, width: f64, widths: &mut CharWidths) -> Vec<String> {
    let mut lines = Vec::new();
    // A break drops the whitespace it landed on: a line ends where its
    // last visible character does.
    wrap_each(row, width, widths, BreakRule::UrlParts, |range| {
        lines.push(row[range].trim_end().to_string());
    });
    // Whitespace the row ended on wraps to a line with nothing on it.
    if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The links of the message the pane holds. `html` says which alternative
/// the pane was rendering: its markup's own `<a>` tags, or the URLs
/// written in the text.
pub fn message_links(message: &ShownMessage, html: bool) -> Vec<Link> {
    let found = match message.body_html.as_deref().filter(|_| html) {
        Some(markup) => super::super::webview::anchor_links(markup)
            .into_iter()
            .map(|(url, label)| Link { label, url })
            .collect(),
        None => {
            let body = message.body_text.as_deref().unwrap_or_default();
            find_links(body)
                .into_iter()
                .map(|range| Link { label: String::new(), url: body[range].to_string() })
                .collect::<Vec<_>>()
        }
    };
    collect(found)
}

/// The rows a set of found links makes: the ones the browser can be handed,
/// each address once, named by the message where the message named it.
fn collect(found: Vec<Link>) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    for link in found {
        let url = addressable(&link.url);
        let Some(url) = url else { continue };
        if links.iter().any(|kept| kept.url == url) {
            continue;
        }
        let label = link.label.trim();
        let label = if label.is_empty() { url.clone() } else { label.to_string() };
        links.push(Link { label, url });
    }
    links
}

/// The address as the browser needs it, or `None` for a target that is not
/// one: a bare `www.` host gets the scheme the body left off, and anything
/// outside [`SCHEMES`] is dropped.
fn addressable(url: &str) -> Option<String> {
    let starts_with = |prefix: &str| {
        url.len() > prefix.len()
            && url.is_char_boundary(prefix.len())
            && url[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    if starts_with("www.") {
        return Some(format!("https://{url}"));
    }
    SCHEMES.iter().any(|scheme| starts_with(scheme)).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{compact_metrics as metrics, Mono};
    use super::*;

    /// A measurer with one width for every character, so a wrap can be
    /// asked for in characters.
    /// `columns` characters of [`Mono`].
    fn wrapped(row: &str, columns: usize) -> Vec<String> {
        let mut widths = CharWidths::new(&Mono, 12.0);
        wrap(row, columns as f64 * 8.0, &mut widths)
    }

    fn message(text: Option<&str>, html: Option<&str>) -> ShownMessage {
        ShownMessage {
            id: 1,
            account: "work".to_string(),
            imap_folder: None,
            date: 0,
            from_name: None,
            from_addr: "sender@example.test".to_string(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            subject: "Subject".to_string(),
            tags: Vec::new(),
            body_text: text.map(str::to_string),
            body_html: html.map(str::to_string),
            reply_to: None,
            message_id: None,
            in_reply_to: None,
            references: None,
            draft: false,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn a_text_body_names_each_link_by_its_address() {
        let message = message(Some("see https://a.example/one and www.b.example"), None);
        let links = message_links(&message, false);
        assert_eq!(
            links,
            [
                Link {
                    label: "https://a.example/one".to_string(),
                    url: "https://a.example/one".to_string()
                },
                // The scheme the body left off is part of the address, so
                // the row is named with it.
                Link {
                    label: "https://www.b.example".to_string(),
                    url: "https://www.b.example".to_string()
                },
            ]
        );
    }

    #[test]
    fn an_html_body_names_each_link_the_way_the_message_did() {
        let message = message(
            Some("the text alternative, with https://text.example on it"),
            Some("<p>Read <a href=\"https://a.example/one\">the <b>notes</b></a>.</p>"),
        );
        let links = message_links(&message, true);
        assert_eq!(
            links,
            [Link {
                label: "the notes".to_string(),
                url: "https://a.example/one".to_string()
            }]
        );
        // Reading the text alternative reads its links instead.
        assert_eq!(
            message_links(&message, false),
            [Link {
                label: "https://text.example".to_string(),
                url: "https://text.example".to_string()
            }]
        );
    }

    #[test]
    fn a_target_the_browser_cannot_be_handed_takes_no_row() {
        let message = message(
            None,
            Some(
                "<a href=\"#top\">up</a><a href=\"javascript:void(0)\">go</a>\
                 <a href=\"cid:part1\">picture</a><a href=\"mailto:me@example.test\">write</a>",
            ),
        );
        let links = message_links(&message, true);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, "mailto:me@example.test");
    }

    #[test]
    fn one_address_linked_twice_takes_one_row_under_its_first_name() {
        let message = message(
            None,
            Some(
                "<a href=\"https://a.example\">first name</a>\
                 <a href=\"https://a.example\">second name</a>",
            ),
        );
        let links = message_links(&message, true);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].label, "first name");
    }

    #[test]
    fn an_anchor_with_nothing_in_it_is_named_by_its_address() {
        let message =
            message(None, Some("<a href=\"https://a.example\"><img src=\"x.png\"></a>"));
        let links = message_links(&message, true);
        assert_eq!(links[0].label, "https://a.example");
    }

    #[test]
    fn an_address_breaks_before_its_query_and_before_each_part_of_it() {
        assert_eq!(wrapped("https://aaaaaa?xxxx=1", 14), ["https://aaaaaa", "?xxxx=1"]);
        // Room for one part at a time puts each on its own line.
        assert_eq!(
            wrapped("https://a?xxxx=1&yyyy=2", 10),
            ["https://a", "?xxxx=1", "&yyyy=2"]
        );
        // What fits stays on one line, wherever it could have broken.
        assert_eq!(wrapped("https://a?x=1&y=2", 40), ["https://a?x=1&y=2"]);
    }

    #[test]
    fn a_name_breaks_between_its_words_and_the_break_drops_the_space() {
        assert_eq!(wrapped("the notes from today", 10), ["the notes", "from today"]);
    }

    /// A host with nothing to break at is broken anyway: a row that ran
    /// past the pane would be cut off by the clip instead.
    #[test]
    fn a_run_wider_than_the_pane_breaks_by_characters() {
        assert_eq!(wrapped("aaaaaaaaaa", 4), ["aaaa", "aaaa", "aa"]);
    }

    #[test]
    fn a_row_the_message_named_puts_its_address_under_the_name() {
        let mut view = LinksView::new(vec![
            Link { label: "the notes".to_string(), url: "https://a?x=1".to_string() },
            Link { label: "https://b".to_string(), url: "https://b".to_string() },
        ]);
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 };
        view.ensure_lines(rect, &m, &Mono);
        let lines: Vec<(usize, &str, bool)> = view
            .lines
            .iter()
            .map(|line| (line.row, line.text.as_str(), line.address))
            .collect();
        assert_eq!(
            lines,
            [
                (0, "the notes", false),
                (0, "https://a?x=1", true),
                // A row named by its address says it once.
                (1, "https://b", false),
            ]
        );
        // The lines stack, and the pane is as tall as they make it.
        assert!(view.lines[1].top > view.lines[0].top);
        assert!(view.content_height(&m) > view.lines[2].top);
    }

    /// The wrap has the number column taken out of it, so a row breaks
    /// where its own text column ends.
    #[test]
    fn the_number_column_narrows_what_a_row_wraps_to() {
        let view = LinksView::new(Vec::new());
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 };
        let content = pane_content(rect, &m);
        assert_eq!(view.wrap_width(rect, &m), content.right() - m.pad - view.text_x(content, &m));
        assert!(view.wrap_width(rect, &m) < content.w);
    }

    /// A click is one press and one release on the same row, and it
    /// answers with the address the row points at: what the caller opens,
    /// and what tells it the pane has done its job and can close.
    #[test]
    fn a_press_and_release_on_one_row_gives_that_row_its_address() {
        let mut view = LinksView::new(vec![
            Link { label: "the notes".to_string(), url: "https://a.example".to_string() },
            Link { label: "the rest".to_string(), url: "https://b.example".to_string() },
        ]);
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 };
        view.ensure_lines(rect, &m, &Mono);
        let content = pane_content(rect, &m);
        let x = view.text_x(content, &m);
        let row_y = |row: usize| {
            let line = view.lines.iter().find(|line| line.row == row).expect("row is drawn");
            content.y + line.top + m.line_height / 2.0
        };
        let (first, second) = (row_y(0), row_y(1));

        assert!(view.pressed(x, second, rect, &m, &Mono));
        assert_eq!(view.released(x, second, rect, &m, &Mono), Some("https://b.example"));
        // The release is the whole of the click: nothing is left pressed
        // for a later release to open a second time.
        assert_eq!(view.released(x, second, rect, &m, &Mono), None);

        // A release that wandered off the pressed row opens nothing.
        assert!(view.pressed(x, first, rect, &m, &Mono));
        assert_eq!(view.released(x, second, rect, &m, &Mono), None);
    }

    #[test]
    fn the_number_keys_reach_the_first_nine_rows() {
        let links: Vec<Link> = (0..12)
            .map(|index| Link {
                label: format!("row {index}"),
                url: format!("https://a.example/{index}"),
            })
            .collect();
        let view = LinksView::new(links);
        assert_eq!(view.numbered(1), Some("https://a.example/0"));
        assert_eq!(view.numbered(9), Some("https://a.example/8"));
        assert_eq!(view.numbered(0), None);
        // The tenth row is there to click, and no key names it.
        assert_eq!(view.links().len(), 12);
        assert_eq!(view.numbered(10), None);
    }
}
