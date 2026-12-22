//! How a `dot` or `count` action asks to be drawn: the color, corner and
//! size of a mark on the application icon, and how a sidebar counter
//! paints its number. The words after the action name are read here.

use super::super::color::{parse_color, Rgb};

/// Which corner of the icon a mark sits on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

/// A mark's height, as a fraction of the icon's edge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MarkSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl MarkSize {
    /// Height as a fraction of the icon's edge.
    pub fn fraction(self) -> f64 {
        match self {
            MarkSize::Small => 0.24,
            MarkSize::Medium => 0.30,
            MarkSize::Large => 0.36,
        }
    }
}

/// The macOS notification red, the default when a rule names no color.
const NOTIFICATION_RED: Rgb = (0xff, 0x3b, 0x30);

/// How a mark looks and where it sits, as a rule asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MarkStyle {
    pub color: Rgb,
    pub corner: Corner,
    pub size: MarkSize,
    /// The ring drawn around the mark, in the color a rule named for it;
    /// `None` leaves the mark bare.
    pub border: Option<Rgb>,
}

impl Default for MarkStyle {
    fn default() -> MarkStyle {
        MarkStyle {
            color: NOTIFICATION_RED,
            corner: Corner::default(),
            size: MarkSize::default(),
            border: None,
        }
    }
}

impl MarkStyle {
    /// `[<color>] [<corner>] [<size>] [border <color>]` — modifiers in any
    /// order, each optional, a repeat of one kind replacing the earlier
    /// value. `border` is the one that takes an argument, the color of the
    /// ring; a mark that names no border is drawn without one.
    pub fn from_modifiers<'a>(
        words: impl IntoIterator<Item = &'a str>,
    ) -> Result<MarkStyle, String> {
        let mut style = MarkStyle::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            match word.to_lowercase().as_str() {
                "border" => style.border = Some(next_color(&mut words, "border")?),
                "topleft" => style.corner = Corner::TopLeft,
                "topright" => style.corner = Corner::TopRight,
                "bottomleft" => style.corner = Corner::BottomLeft,
                "bottomright" => style.corner = Corner::BottomRight,
                "small" => style.size = MarkSize::Small,
                "medium" => style.size = MarkSize::Medium,
                "large" => style.size = MarkSize::Large,
                _ => {
                    style.color = parse_color(word).map_err(|_| {
                        format!(
                            "unknown modifier `{word}` (expected a color, \
                             topleft/topright/bottomleft/bottomright, \
                             small/medium/large, or `border <color>`)"
                        )
                    })?;
                }
            }
        }
        Ok(style)
    }
}

/// Reads the color argument of a modifier that takes one, off the words
/// following it.
fn next_color<'a>(
    words: &mut impl Iterator<Item = &'a str>,
    name: &str,
) -> Result<Rgb, String> {
    let word = words.next().ok_or_else(|| format!("`{name}` is missing a color"))?;
    parse_color(word).map_err(|_| format!("`{name}` expected a color, got `{word}`"))
}

/// Where a `count` rule puts its number. `icon` is the Dock mark `dot`
/// also draws; `folder` is the counter beside each sidebar folder holding
/// matching messages — or, when the rule wrote `folder:<path>`, beside that
/// one folder wherever the messages themselves sit. Naming neither surface
/// asks for both.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CountStyle {
    pub style: MarkStyle,
    pub icon: bool,
    pub folder: bool,
    /// The folder the number lands on, when the rule named one; `None`
    /// counts every match beside the folders holding it.
    pub path: Option<String>,
    /// How the sidebar draws this counter's number.
    pub paint: CountPaint,
}

impl Default for CountStyle {
    fn default() -> CountStyle {
        CountStyle {
            style: MarkStyle::default(),
            icon: true,
            folder: true,
            path: None,
            paint: CountPaint::default(),
        }
    }
}

/// How a sidebar counter draws its number: `color` paints the digits,
/// `background` fills the pill behind them. Either left `None` takes the
/// tree's own, which is a plain number on the pane.
///
/// Two counters differing here are two numbers, drawn side by side; the
/// sidebar adds up only the counters that agree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CountPaint {
    pub color: Option<Rgb>,
    pub background: Option<Rgb>,
}

impl CountStyle {
    /// `[icon|folder|folder:<path>] [color <color>] [background <color>]
    /// [<color>] [<corner>] [<size>] [border <color>]`. The surface words
    /// pick where the number goes, `color` and `background` paint the
    /// sidebar's number, and the rest style the icon mark.
    pub fn from_modifiers<'a>(
        words: impl IntoIterator<Item = &'a str>,
    ) -> Result<CountStyle, String> {
        let mut icon = false;
        let mut folder = false;
        let mut path = None;
        let mut paint = CountPaint::default();
        let mut rest = Vec::new();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            // Only `folder` takes a `:<path>`; anything else carrying one
            // reaches the modifier reader and is named there as unknown.
            let (head, target) = match word.split_once(':') {
                Some((head, target)) => (head.to_lowercase(), Some(target)),
                None => (word.to_lowercase(), None),
            };
            match (head.as_str(), target) {
                ("icon", None) => icon = true,
                ("folder", None) => folder = true,
                ("folder", Some("")) => {
                    return Err("`folder:` is missing a folder path".to_string());
                }
                ("folder", Some(target)) => {
                    folder = true;
                    path = Some(target.to_string());
                }
                // `text` is what this modifier was called before it took
                // the name `color` carries everywhere else; rules files
                // written then still read.
                ("color" | "text", None) => {
                    paint.color = Some(next_color(&mut words, &head)?);
                }
                ("background" | "bg", None) => {
                    paint.background = Some(next_color(&mut words, "background")?);
                }
                _ => rest.push(word),
            }
        }
        let style = MarkStyle::from_modifiers(rest)?;
        // Neither named: the count goes everywhere it can.
        if !icon && !folder {
            (icon, folder) = (true, true);
        }
        Ok(CountStyle { style, icon, folder, path, paint })
    }
}

