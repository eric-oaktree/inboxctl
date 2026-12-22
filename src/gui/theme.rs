//! The colors the UI draws with, as a theme file rather than constants.
//!
//! Four themes are embedded in the binary: `inboxctl`, the dark surfaces
//! carried toward the app icon's purple and accented in it, `dark`,
//! `purple`, the icon's purple as the field every pane is drawn on and its
//! white as the ink and the selection, and `violet`, a slate ground whose
//! chrome carries the hue while the message list keeps a neutral ink.
//! `[ui] theme` in the settings names one of them, or a file the reader
//! wrote at `<config dir>/inboxctl/themes/<name>.toml`; every embedded
//! definition is written to that directory as `<name>.default.toml` on
//! every startup, so a theme of one's own starts as a copy.
//!
//! The active theme is global rather than threaded through every draw call:
//! a widget asks for [`style`] where it used to name a constant. Saving a
//! settings file that names another theme swaps it in place.

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use serde::Deserialize;

use super::draw::Color;
use crate::shared::widgets::style::WidgetStyle;

/// The theme `[ui] theme` starts at.
pub const DEFAULT: &str = "inboxctl";

/// The themes shipped in the binary, in the order they are offered.
pub const BUILT_IN: &[(&str, &str)] = &[
    ("inboxctl", include_str!("../../themes/inboxctl.toml")),
    ("dark", include_str!("../../themes/dark.toml")),
    ("purple", include_str!("../../themes/purple.toml")),
    ("violet", include_str!("../../themes/violet.toml")),
];

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub ui: Style,
    pub paper: Paper,
    pub palette: PaletteColors,
    pub syntax: Syntax,
}

/// The names a rules file writes instead of a hex triple — `-> color red`.
/// They are the theme's to define: what reads as red on one field is
/// washed out on another. Theme files spell these in hex; a theme that
/// named a color here would be asking the palette to define itself.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteColors {
    pub red: Color,
    pub green: Color,
    pub yellow: Color,
    pub orange: Color,
    pub blue: Color,
    /// `purple` and `magenta` both resolve here.
    pub purple: Color,
    pub cyan: Color,
    pub pink: Color,
    pub white: Color,
    pub black: Color,
    /// `gray` and `grey` both resolve here.
    pub gray: Color,
}

impl PaletteColors {
    fn to_palette(self) -> crate::color::Palette {
        let rgb = |color: Color| (color.r, color.g, color.b);
        crate::color::Palette {
            red: rgb(self.red),
            green: rgb(self.green),
            yellow: rgb(self.yellow),
            orange: rgb(self.orange),
            blue: rgb(self.blue),
            purple: rgb(self.purple),
            cyan: rgb(self.cyan),
            pink: rgb(self.pink),
            white: rgb(self.white),
            black: rgb(self.black),
            gray: rgb(self.gray),
        }
    }
}

/// The message list's own surface and the ink on it. The list is where the
/// rows are scanned and where a display rule's colors land, so a theme that
/// paints the rest of the window in a strong color can still keep this one
/// pane calm — in the inboxctl theme it is the white card on the purple
/// field, the way the icon's envelope sits on its background.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paper {
    pub bg: Color,
    pub text: Color,
    pub dim_text: Color,
    pub selected_bg: Color,
    pub selected_text: Color,
    /// `dim_text` for a row the highlight is under: the date column reads
    /// against `selected_bg` there, not against the pane.
    pub selected_dim_text: Color,
    /// Space-marked rows, and the bar down their left edge.
    pub marked_bg: Color,
    pub marked_accent: Color,
    /// Reply-tree guide lines in the threaded list.
    pub thread_guide: Color,
    /// The rule between the list's columns.
    pub column_rule: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    pub window_bg: Color,
    pub pane_bg: Color,
    /// What the pane a message is read in is drawn on. The reading pane is
    /// the one surface a person stays on, and a theme can lift it off the
    /// list beside it so the two read as separate places; read through
    /// [`Style::body_bg`], which hands back `pane_bg` for a theme file
    /// that does not name one.
    #[serde(default)]
    body_bg: Option<Color>,
    /// Pane title bars and the window's other chrome. A theme is free to
    /// make this loud — nothing long is read on it, only titles drawn in
    /// `header_text`.
    pub header_bg: Color,
    pub header_text: Color,
    /// The badge set against the right end of a title bar: the clock the
    /// Folders pane carries, the message list saying it is threaded. It
    /// names a standing property of the pane, not the pane itself, so it
    /// is read through [`Style::header_badge`], which hands back
    /// `header_text` for a theme file written before the badge had an ink
    /// of its own.
    #[serde(default)]
    header_badge: Option<Color>,
    /// What a text input and the composer's form rows sit on: a surface
    /// that reads as somewhere to type, and that `text` has to be legible
    /// against, which is why it is its own color rather than `header_bg`.
    pub field_bg: Color,
    pub text: Color,
    pub dim_text: Color,
    /// Fainter than `dim_text`: a control that is there to be taken up or
    /// left alone, like the composer's "Header" row.
    pub faint_text: Color,
    pub selected_bg: Color,
    pub selected_text: Color,
    /// Links in plain-text message bodies.
    pub link: Color,
    /// Block cursor cell; the glyph under it is drawn in `cursor_text`.
    pub cursor_bg: Color,
    pub cursor_text: Color,
    /// Space-marked message rows.
    pub marked_bg: Color,
    pub marked_accent: Color,
    /// Reply-tree guide lines in the threaded message list.
    pub thread_guide: Color,
    pub splitter: Color,
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_drag: Color,
    /// Rendered Markdown in the help browser. The UI font comes in one
    /// weight, so what bold and italic would carry is carried by color:
    /// headings and strong text brighten, emphasis cools, code warms.
    pub doc_heading: Color,
    pub doc_strong: Color,
    pub doc_emphasis: Color,
    pub doc_code: Color,
    pub doc_code_bg: Color,
    /// The bullet or number a list item leads with.
    pub doc_marker: Color,
    pub doc_quote_bar: Color,
    /// Horizontal rules, heading underlines and table dividers.
    pub doc_rule: Color,
}

impl Style {
    /// The ink a title bar's badge is written in.
    pub fn header_badge(self) -> Color {
        self.header_badge.unwrap_or(self.header_text)
    }

    /// The surface the message being read is drawn on.
    pub fn body_bg(self) -> Color {
        self.body_bg.unwrap_or(self.pane_bg)
    }
}

/// What the editor windows highlight their two languages with.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Syntax {
    pub rules: RulesColors,
    pub toml: TomlColors,
}

/// The rule and query language (dev/rule-language.md).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RulesColors {
    pub field: Color,
    pub string: Color,
    pub regex: Color,
    pub operator: Color,
    pub action: Color,
    pub template: Color,
}

/// TOML, in the Settings editor.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TomlColors {
    pub key: Color,
    pub section: Color,
    pub string: Color,
    pub number: Color,
    pub boolean: Color,
    pub operator: Color,
}

fn active() -> &'static RwLock<Theme> {
    static ACTIVE: OnceLock<RwLock<Theme>> = OnceLock::new();
    ACTIVE.get_or_init(|| {
        RwLock::new(parse(DEFAULT).expect("the embedded default theme parses"))
    })
}

/// The active theme's UI colors.
pub fn style() -> Style {
    active().read().expect("theme lock").ui
}

/// The active theme's colors for the shared pane widgets: the editor, its
/// color picker, the scrollbar and a pane's title bar.
pub fn widget_style() -> WidgetStyle {
    let theme = active().read().expect("theme lock");
    let s = theme.ui;
    WidgetStyle {
        pane_bg: s.pane_bg,
        header_bg: s.header_bg,
        header_text: s.header_text,
        header_badge: s.header_badge(),
        field_bg: s.field_bg,
        text: s.text,
        dim_text: s.dim_text,
        selected_bg: s.selected_bg,
        selected_text: s.selected_text,
        cursor_bg: s.cursor_bg,
        cursor_text: s.cursor_text,
        marked_bg: s.marked_bg,
        marked_accent: s.marked_accent,
        splitter: s.splitter,
        scrollbar_thumb: s.scrollbar_thumb,
        scrollbar_thumb_drag: s.scrollbar_thumb_drag,
        error: theme.palette.red,
    }
}

/// The active theme's message-list surface.
pub fn paper() -> Paper {
    active().read().expect("theme lock").paper
}

/// The active theme's named colors — the palette a rules file's color
/// names resolve through, and the reds and greens the UI draws with.
pub fn palette() -> PaletteColors {
    active().read().expect("theme lock").palette
}

/// The active theme's colors for the rule and query language.
pub fn rules_colors() -> RulesColors {
    active().read().expect("theme lock").syntax.rules
}

/// The active theme's colors for TOML.
pub fn toml_colors() -> TomlColors {
    active().read().expect("theme lock").syntax.toml
}

/// Puts the named theme into effect for every window drawn from here on,
/// and its palette behind every color name a rules file uses from here on.
pub fn set(name: &str) -> Result<(), Box<dyn Error>> {
    let theme = parse(name)?;
    *active().write().expect("theme lock") = theme;
    crate::color::set_palette(theme.palette.to_palette());
    Ok(())
}

/// The named theme: the reader's file for that name when there is one,
/// otherwise the embedded definition.
fn parse(name: &str) -> Result<Theme, Box<dyn Error>> {
    if let Some(text) = user_theme(name) {
        return Ok(toml::from_str(&text).map_err(|error| format!("theme `{name}`: {error}"))?);
    }
    let text = BUILT_IN
        .iter()
        .find(|(built_in, _)| *built_in == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| {
            let names: Vec<&str> = BUILT_IN.iter().map(|(name, _)| *name).collect();
            format!("unknown theme `{name}` (built in: {})", names.join(", "))
        })?;
    Ok(toml::from_str(text).map_err(|error| format!("theme `{name}`: {error}"))?)
}

/// The reader's own theme file for `name`, if they wrote one.
fn user_theme(name: &str) -> Option<String> {
    fs::read_to_string(themes_dir().ok()?.join(format!("{name}.toml"))).ok()
}

/// Where reader-written themes live, and where the embedded ones are
/// written for reference.
pub fn themes_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("themes"))
}

/// Writes the embedded definitions out as `<name>.default.toml`,
/// overwriting older copies the way `inboxctl.default.toml` is rewritten on
/// every startup. A reader's own `<name>.toml` there is never touched.
pub fn materialize() -> Result<(), Box<dyn Error>> {
    let dir = themes_dir()?;
    fs::create_dir_all(&dir)?;
    for (name, text) in BUILT_IN {
        fs::write(dir.join(format!("{name}.default.toml")), text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BUILT_IN, DEFAULT, Theme, style};

    /// The purple theme, which the tests below hold to what a saturated
    /// purple field asks of a color rather than to what a dark one does.
    fn purple() -> &'static str {
        BUILT_IN.iter().find(|(name, _)| *name == "purple").expect("purple theme").1
    }

    /// The violet theme, whose whole character is that the hue lives in
    /// the chrome and nowhere near the rows.
    fn violet() -> &'static str {
        BUILT_IN.iter().find(|(name, _)| *name == "violet").expect("violet theme").1
    }

    /// How much of a color is color and not light, 0.0 (a gray) to 1.0.
    /// Saturation the way the HSV wheel takes it.
    fn saturation(color: super::Color) -> f64 {
        let high = color.r.max(color.g).max(color.b);
        let low = color.r.min(color.g).min(color.b);
        if high == 0 { 0.0 } else { f64::from(high - low) / f64::from(high) }
    }

    #[test]
    fn every_embedded_theme_parses() {
        for (name, text) in BUILT_IN {
            toml::from_str::<Theme>(text).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }

    #[test]
    fn the_default_theme_is_embedded_and_is_what_the_ui_starts_with() {
        assert!(BUILT_IN.iter().any(|(name, _)| *name == DEFAULT));
        let default: Theme = toml::from_str(
            BUILT_IN.iter().find(|(name, _)| *name == DEFAULT).expect("default theme").1,
        )
        .expect("default theme parses");
        assert_eq!(style(), default.ui);
    }

    #[test]
    fn the_purple_theme_is_drawn_in_the_icons_two_colors() {
        let theme: Theme = toml::from_str(purple()).expect("purple theme");
        // The purple is the field every pane is drawn on, the list with
        // them, and the white is what sits on it: the ink and the
        // selected row.
        assert_eq!(theme.ui.header_bg, super::Color::rgb(0x60, 0x09, 0xfd));
        assert_eq!(theme.ui.header_text, super::Color::rgb(0xfd, 0xfc, 0xff));
        assert_eq!(theme.paper.bg, theme.ui.pane_bg);
        assert_eq!(theme.ui.selected_bg, super::Color::rgb(0xfd, 0xfc, 0xff));
        assert_eq!(theme.paper.selected_bg, super::Color::rgb(0xfd, 0xfc, 0xff));
    }

    /// Long text is read on panes and in form fields, never on the chrome,
    /// so `text` has to stand off both of those surfaces however loud a
    /// theme makes its chrome.
    #[test]
    fn every_theme_reads_its_text_against_the_surfaces_it_is_drawn_on() {
        for (name, source) in BUILT_IN {
            let theme: Theme = toml::from_str(source).expect("theme parses");
            for (surface, what) in
                [(theme.ui.pane_bg, "pane_bg"), (theme.ui.field_bg, "field_bg")]
            {
                let gap = theme.ui.text.contrast(surface);
                assert!(gap >= 4.5, "{name}: text on {what} is {gap:.1}:1");
            }
            let gap = theme.ui.header_text.contrast(theme.ui.header_bg);
            assert!(gap >= 4.5, "{name}: header_text on header_bg is {gap:.1}:1");
            // A badge is glanced at, not read, and is written behind the
            // title on purpose; it still has to be legible.
            let gap = theme.ui.header_badge().contrast(theme.ui.header_bg);
            assert!(gap >= 3.0, "{name}: header_badge on header_bg is {gap:.1}:1");
            let gap = theme.ui.selected_text.contrast(theme.ui.selected_bg);
            assert!(gap >= 4.5, "{name}: selected_text on selected_bg is {gap:.1}:1");
            // The message list brings its own surface, and the rows on it
            // are the densest reading in the app.
            for (ink, surface, what) in [
                (theme.paper.text, theme.paper.bg, "text on paper"),
                (theme.paper.dim_text, theme.paper.bg, "dim_text on paper"),
                (theme.paper.selected_text, theme.paper.selected_bg, "selected text on paper"),
                (theme.paper.text, theme.paper.marked_bg, "text on a marked row"),
            ] {
                let gap = ink.contrast(surface);
                assert!(gap >= 4.5, "{name}: {what} is {gap:.1}:1");
            }
            // The date under the highlight is held to the threshold a
            // secondary column is written to rather than to body text's:
            // dark has drawn it at 3.1:1 since before there were themes.
            let gap = theme.paper.selected_dim_text.contrast(theme.paper.selected_bg);
            assert!(gap >= 3.0, "{name}: the date on the selected row is {gap:.1}:1");
            // The splitter is a bar drawn in a gutter of window background.
            // How far it stands out is a theme's own business — dark keeps
            // its barely there — but the two being the same color is no
            // bar at all.
            assert_ne!(theme.ui.splitter, theme.ui.window_bg, "{name}: splitter is invisible");
        }
    }

    /// The help browser draws in one weight, so a keybind is told from the
    /// prose around it and from a link by color alone. That asks two things
    /// of `doc_code`: it has to read on the pane and on the slab a fenced
    /// block puts under it, and it has to sit far enough round the wheel
    /// from `link` that a key is never taken for something to click.
    #[test]
    fn every_theme_writes_a_keybind_in_an_ink_no_link_is_mistaken_for() {
        // Hue in degrees; a gray has no hue, and none of these inks are.
        let hue = |color: super::Color| {
            let (r, g, b) =
                (f64::from(color.r), f64::from(color.g), f64::from(color.b));
            let high = r.max(g).max(b);
            let low = r.min(g).min(b);
            let span = high - low;
            let degrees = if span == 0.0 {
                0.0
            } else if high == r {
                60.0 * (((g - b) / span) % 6.0)
            } else if high == g {
                60.0 * ((b - r) / span + 2.0)
            } else {
                60.0 * ((r - g) / span + 4.0)
            };
            degrees.rem_euclid(360.0)
        };
        for (name, source) in BUILT_IN {
            let theme: Theme = toml::from_str(source).expect("theme parses");
            for (surface, what) in
                [(theme.ui.pane_bg, "the pane"), (theme.ui.doc_code_bg, "a code block")]
            {
                let gap = theme.ui.doc_code.contrast(surface);
                assert!(gap >= 4.5, "{name}: doc_code on {what} is {gap:.1}:1");
            }
            let apart = (hue(theme.ui.doc_code) - hue(theme.ui.link)).abs();
            let apart = apart.min(360.0 - apart);
            assert!(apart >= 60.0, "{name}: doc_code is {apart:.0} degrees from link");
        }
    }

    /// A rules file's `red` is read on a pane, so a theme whose palette
    /// sinks into its own panes has named colors nobody can see. The row
    /// under it is not always the pane, either: it can be selected or
    /// marked, and the color is drawn through
    /// [`Color::readable_on`](super::Color::readable_on) for exactly that
    /// reason — a palette lit for a purple field has to survive the white
    /// card stock the selected row turns into.
    #[test]
    fn every_theme_names_colors_that_stand_off_every_row_they_can_land_on() {
        for (name, source) in BUILT_IN {
            let theme: Theme = toml::from_str(source).expect("theme parses");
            let palette = theme.palette;
            for (color, what) in [
                (palette.red, "red"),
                (palette.green, "green"),
                (palette.yellow, "yellow"),
                (palette.orange, "orange"),
                (palette.blue, "blue"),
                (palette.purple, "purple"),
                (palette.cyan, "cyan"),
                (palette.pink, "pink"),
                (palette.gray, "gray"),
            ] {
                for (surface, row) in [
                    (theme.paper.bg, "a row"),
                    (theme.paper.selected_bg, "the selected row"),
                    (theme.paper.marked_bg, "a marked row"),
                ] {
                    let gap = color.readable_on(surface).contrast(surface);
                    assert!(gap >= 3.0, "{name}: {what} on {row} is {gap:.1}:1");
                }
            }
        }
    }

    /// The purple theme's palette is mixed for its field: pale enough to
    /// be lit on it, and no paler. A pastel on a saturated purple reads as
    /// a tint of the purple rather than as a color the rule named, so each
    /// name carries most of its own saturation.
    #[test]
    fn the_purple_palette_is_saturated_rather_than_washed() {
        let theme: Theme = toml::from_str(purple()).expect("purple theme");
        let palette = theme.palette;
        for (color, what) in [
            (palette.red, "red"),
            (palette.green, "green"),
            (palette.yellow, "yellow"),
            (palette.orange, "orange"),
            (palette.blue, "blue"),
            (palette.cyan, "cyan"),
            (palette.pink, "pink"),
        ] {
            let (high, low) = (
                color.r.max(color.g).max(color.b),
                color.r.min(color.g).min(color.b),
            );
            let saturation = f64::from(high - low) / f64::from(high);
            assert!(saturation >= 0.5, "{what} is {saturation:.2} saturated");
        }
    }

    /// The dark theme is the app as it drew before themes, palette and all.
    #[test]
    fn the_dark_theme_names_the_colors_the_rules_files_always_meant() {
        let dark: Theme = toml::from_str(
            BUILT_IN.iter().find(|(name, _)| *name == "dark").expect("dark theme").1,
        )
        .expect("dark theme parses");
        assert_eq!(dark.palette.to_palette(), crate::color::DEFAULT_PALETTE);
    }

    /// A title bar can carry both a name and a badge, and they are read
    /// as two things only if they are written in two inks.
    #[test]
    fn every_theme_sets_its_badges_apart_from_the_titles_they_sit_beside() {
        for (name, source) in BUILT_IN {
            let theme: Theme = toml::from_str(source).expect("theme parses");
            assert_ne!(
                theme.ui.header_badge(),
                theme.ui.header_text,
                "{name}: the badge is written in the title's own ink"
            );
        }
    }

    /// The reading pane's surface arrived after themes did, and a theme
    /// file written before it keeps loading, drawing that pane on the same
    /// surface as every other one.
    #[test]
    fn a_theme_that_names_no_reading_surface_draws_it_on_the_pane() {
        let source = BUILT_IN
            .iter()
            .find(|(name, _)| *name == DEFAULT)
            .expect("default theme")
            .1
            .lines()
            .filter(|line| !line.trim_start().starts_with("body_bg"))
            .collect::<Vec<&str>>()
            .join("\n");
        let theme: Theme =
            toml::from_str(&source).expect("a theme with no reading surface still parses");
        assert_eq!(theme.ui.body_bg(), theme.ui.pane_bg);
    }

    /// Violet Ink separates the two places a person spends time: the list
    /// is scanned, the message is read, and the reading pane is lifted off
    /// the list so the eye knows which it is in. Nothing is ruled down the
    /// list's columns to break that scan.
    #[test]
    fn the_violet_theme_reads_a_message_on_a_surface_of_its_own() {
        let theme: Theme = toml::from_str(violet()).expect("violet theme");
        assert_ne!(theme.ui.body_bg(), theme.paper.bg);
        // Lifted, not sunk: the reading pane is the lighter of the two.
        assert!(theme.ui.body_bg().luminance() > theme.paper.bg.luminance());
        // Long text is read on it, so it owes the same 4.5:1 every other
        // reading surface does.
        let gap = theme.ui.text.contrast(theme.ui.body_bg());
        assert!(gap >= 4.5, "text on the reading pane is {gap:.1}:1");
        assert_eq!(theme.paper.column_rule, theme.paper.bg);
    }

    /// The badge ink arrived after themes did, and a theme file somebody
    /// wrote before it has to keep loading, with its badges falling back
    /// to the ink its titles are written in.
    #[test]
    fn a_theme_written_before_badges_had_an_ink_writes_them_in_the_title_ink() {
        let source = BUILT_IN
            .iter()
            .find(|(name, _)| *name == DEFAULT)
            .expect("default theme")
            .1
            .lines()
            .filter(|line| !line.trim_start().starts_with("header_badge"))
            .collect::<Vec<&str>>()
            .join("\n");
        let theme: Theme =
            toml::from_str(&source).expect("a theme with no badge ink still parses");
        assert_eq!(theme.ui.header_badge(), theme.ui.header_text);
    }

    /// The violet theme's whole character: the hue is in the chrome, the
    /// titles and the links and the mark, while the ink a thread is read in
    /// is a near-neutral gray, so a long list stays quiet.
    #[test]
    fn the_violet_theme_tints_its_chrome_and_leaves_the_message_ink_neutral() {
        let theme: Theme = toml::from_str(violet()).expect("violet theme");
        for (color, what) in [
            (theme.ui.header_text, "a pane title"),
            (theme.ui.link, "a link"),
            (theme.paper.marked_accent, "the mark"),
        ] {
            let amount = saturation(color);
            assert!(amount >= 0.35, "{what} is {amount:.2} saturated");
        }
        for (color, what) in [
            (theme.paper.text, "a message row"),
            (theme.paper.dim_text, "a date"),
            (theme.ui.text, "the message body"),
        ] {
            let amount = saturation(color);
            assert!(amount <= 0.25, "{what} is {amount:.2} saturated");
        }
        // The selected row is the violet laid into the ground, not a
        // lighter gray on it: it leans blue where the pane does not.
        let lift = |row: super::Color, pane: super::Color| {
            i32::from(row.b) - i32::from(pane.b) - (i32::from(row.g) - i32::from(pane.g))
        };
        assert!(lift(theme.paper.selected_bg, theme.paper.bg) > 0);
        assert!(lift(theme.paper.marked_bg, theme.paper.bg) > 0);
    }

    #[test]
    fn the_shipped_settings_name_an_embedded_theme() {
        let config = crate::settings::config::Config::from_user_toml("").expect("defaults");
        assert!(BUILT_IN.iter().any(|(name, _)| *name == config.ui.theme));
    }

    #[test]
    fn a_theme_missing_a_color_is_rejected() {
        assert!(toml::from_str::<Theme>("[ui]\ntext = \"#ffffff\"\n").is_err());
    }
}
