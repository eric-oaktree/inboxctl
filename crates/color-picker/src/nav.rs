//! The keyboard model. Tab walks the panel's sections, the arrows move
//! inside the focused one, so clearing the color is one step down from the
//! swatches rather than a trip to the buttons.

use crate::palette::PALETTE;
use crate::palette::PALETTE_COLUMNS;
use crate::palette::palette_row_count;
use crate::state::ColorPicker;

/// Every control in the panel that a pointer can hit or the keyboard can
/// focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    /// The way out of the panel, on its title row.
    Back,
    Swatch(usize),
    /// The "None" row closing the palette: the swatch that clears the color.
    Clear,
    SaturationValue,
    Hue,
    Alpha,
    Cancel,
    Apply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// The keyboard-navigable sections of the picker, in Tab order. Tab starts
/// at the palette because picking a ready-made swatch is the common case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Palette,
    Square,
    Hue,
    Alpha,
    Buttons,
    Back,
}

pub const SECTION_ORDER: &[Section] = &[
    Section::Palette,
    Section::Square,
    Section::Hue,
    Section::Alpha,
    Section::Buttons,
    Section::Back,
];

/// The buttons along the bottom of the picker, left to right on screen.
/// "None" is not among them: it is the palette's last row.
pub const BUTTON_ORDER: &[Control] = &[Control::Cancel, Control::Apply];

/// The controls a host may leave out of the panel. A picker opened from a
/// menu has a way back, can clear a color, and may tint with an opacity; a
/// picker over a color written in text has none of the three.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Parts {
    /// The back arrow on a title row.
    pub back: bool,
    /// The "None" row that clears the color.
    pub clear: bool,
    /// The opacity strip.
    pub alpha: bool,
}

impl Parts {
    pub const ALL: Self = Self {
        back: true,
        clear: true,
        alpha: true,
    };

    /// Whether the panel shows `control`.
    pub fn has(self, control: Control) -> bool {
        match control {
            Control::Back => self.back,
            Control::Clear => self.clear,
            Control::Alpha => self.alpha,
            _ => true,
        }
    }

    /// Whether Tab can reach `section`. The palette stays without its "None"
    /// row: the swatches are still there.
    pub fn has_section(self, section: Section) -> bool {
        match section {
            Section::Back => self.back,
            Section::Alpha => self.alpha,
            _ => true,
        }
    }

    /// The section Tab (`forward`) or Shift+Tab moves to from the focused
    /// control, passing over the sections left out. Nothing focused yet
    /// enters at either end of the order.
    pub fn section_step(self, focus: Option<Control>, forward: bool) -> Section {
        let order: Vec<Section> = SECTION_ORDER
            .iter()
            .copied()
            .filter(|section| self.has_section(*section))
            .collect();
        let count = order.len();
        let current = focus
            .map(section_of)
            .and_then(|section| order.iter().position(|item| *item == section));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % count,
            (Some(index), false) => (index + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        order[next]
    }

    /// Moves focus inside the palette block, wrapping on both axes. The
    /// "None" row spans every column, so a single step down from the bottom
    /// swatch row clears the color from anywhere in it; left and right stay
    /// on it because it is one cell wide. Without the row, up and down wrap
    /// between the top and bottom swatch rows.
    pub fn palette_neighbour(self, focus: Control, direction: Direction) -> Control {
        let columns = PALETTE_COLUMNS;
        let swatch_rows = palette_row_count();
        let swatch = |row: usize, column: usize| {
            Control::Swatch((row * columns + column).min(PALETTE.len() - 1))
        };
        let Control::Swatch(index) = focus else {
            // On the "None" row: vertical steps re-enter the grid at its
            // first column, horizontal ones have nowhere to go.
            return match direction {
                Direction::Up => swatch(swatch_rows - 1, 0),
                Direction::Down => swatch(0, 0),
                Direction::Left | Direction::Right => Control::Clear,
            };
        };
        let (row, column) = (index / columns, index % columns);
        match direction {
            Direction::Left => swatch(row, (column + columns - 1) % columns),
            Direction::Right => swatch(row, (column + 1) % columns),
            Direction::Up if row == 0 && self.clear => Control::Clear,
            Direction::Up => swatch((row + swatch_rows - 1) % swatch_rows, column),
            Direction::Down if row + 1 == swatch_rows && self.clear => Control::Clear,
            Direction::Down => swatch((row + 1) % swatch_rows, column),
        }
    }

    /// Where an arrow moves focus from `focus` when the arrow does not
    /// change the color. `None` means the arrow belongs to the focused
    /// control: the square and the strips take it as a nudge (see
    /// [`ColorPicker::nudge_hue`]).
    pub fn focus_step(self, focus: Control, direction: Direction) -> Option<Control> {
        match section_of(focus) {
            Section::Palette => Some(self.palette_neighbour(focus, direction)),
            Section::Buttons => Some(button_neighbour(focus, direction)),
            // The back arrow is a section of one; any arrow steps out of it.
            Section::Back => Some(Control::Swatch(0)),
            Section::Square | Section::Hue | Section::Alpha => None,
        }
    }
}

impl Default for Parts {
    fn default() -> Self {
        Self::ALL
    }
}

pub fn section_of(control: Control) -> Section {
    match control {
        Control::Swatch(_) | Control::Clear => Section::Palette,
        Control::SaturationValue => Section::Square,
        Control::Hue => Section::Hue,
        Control::Alpha => Section::Alpha,
        Control::Cancel | Control::Apply => Section::Buttons,
        Control::Back => Section::Back,
    }
}

/// [`Parts::section_step`] for a panel with every part.
pub fn section_step(focus: Option<Control>, forward: bool) -> Section {
    Parts::ALL.section_step(focus, forward)
}

/// Where focus lands when Tab enters `section`. The palette opens on
/// whatever the picker currently shows, a matching swatch or the "None"
/// row when the color is cleared, so Tab never loses the current choice.
/// Without a "None" row, a cleared color enters on the first swatch.
pub fn section_entry(section: Section, picker: &ColorPicker) -> Control {
    match section {
        Section::Palette => match picker.color {
            None if picker.parts.clear => Control::Clear,
            None => Control::Swatch(0),
            Some(accent) => Control::Swatch(picker.swatch_index_of(accent.color).unwrap_or(0)),
        },
        Section::Square => Control::SaturationValue,
        Section::Hue => Control::Hue,
        Section::Alpha => Control::Alpha,
        Section::Buttons => Control::Apply,
        Section::Back => Control::Back,
    }
}

/// Where the keyboard starts when the picker opens: on what it already
/// shows, so the first arrow steps away from the current choice. A color
/// with no palette slot was mixed in the square, a strip, or the hex field;
/// focus starts on the square rather than an unrelated swatch, so an
/// immediate Enter keeps that color.
pub fn initial_focus(picker: &ColorPicker) -> Control {
    match picker.color {
        Some(accent) if picker.swatch_index_of(accent.color).is_none() => Control::SaturationValue,
        _ => section_entry(Section::Palette, picker),
    }
}

/// [`Parts::palette_neighbour`] for a panel with every part.
pub fn palette_neighbour(focus: Control, direction: Direction) -> Control {
    Parts::ALL.palette_neighbour(focus, direction)
}

/// Moves focus along the button row, wrapping at both ends. Up and down
/// leave the row to Tab.
pub fn button_neighbour(focus: Control, direction: Direction) -> Control {
    let count = BUTTON_ORDER.len();
    let index = BUTTON_ORDER
        .iter()
        .position(|item| *item == focus)
        .unwrap_or(count - 1);
    match direction {
        Direction::Left => BUTTON_ORDER[(index + count - 1) % count],
        Direction::Right => BUTTON_ORDER[(index + 1) % count],
        Direction::Up | Direction::Down => focus,
    }
}

/// [`Parts::focus_step`] for a panel with every part.
pub fn focus_step(focus: Control, direction: Direction) -> Option<Control> {
    Parts::ALL.focus_step(focus, direction)
}

impl ColorPicker {
    /// Applies an arrow to the square or a strip that has focus. Returns
    /// false for any other control, which moves focus instead
    /// ([`focus_step`]).
    pub fn nudge(&mut self, focus: Control, direction: Direction, coarse: bool) -> bool {
        match focus {
            Control::SaturationValue => self.nudge_square(direction, coarse),
            Control::Hue => self.nudge_hue(direction, coarse),
            Control::Alpha => self.nudge_alpha(direction, coarse),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Accent;
    use crate::color::Rgb;
    use crate::palette::palette_color;

    const DIRECTIONS: [Direction; 4] = [
        Direction::Left,
        Direction::Right,
        Direction::Up,
        Direction::Down,
    ];

    fn picker(current: Option<Accent>) -> ColorPicker {
        ColorPicker::new(current, Rgb::new(0x8a, 0xad, 0xf4))
    }

    /// A representative control for each section, to feed back into stepping.
    fn probe(section: Section) -> Control {
        match section {
            Section::Palette => Control::Swatch(0),
            Section::Square => Control::SaturationValue,
            Section::Hue => Control::Hue,
            Section::Alpha => Control::Alpha,
            Section::Buttons => Control::Apply,
            Section::Back => Control::Back,
        }
    }

    #[test]
    fn sections_cycle_in_both_directions() {
        let mut section = section_step(None, true);
        assert_eq!(section, SECTION_ORDER[0]);
        let mut seen = vec![section];
        for _ in 1..SECTION_ORDER.len() {
            section = section_step(Some(probe(section)), true);
            seen.push(section);
        }
        assert_eq!(
            seen,
            SECTION_ORDER.to_vec(),
            "Tab visits every section once"
        );
        assert_eq!(
            section_step(Some(probe(section)), true),
            SECTION_ORDER[0],
            "Tab wraps back to the start"
        );
        for (index, section) in SECTION_ORDER.iter().enumerate() {
            let previous = SECTION_ORDER[(index + SECTION_ORDER.len() - 1) % SECTION_ORDER.len()];
            assert_eq!(section_step(Some(probe(*section)), false), previous);
        }
        assert_eq!(section_step(None, false), *SECTION_ORDER.last().unwrap());
    }

    #[test]
    fn every_control_belongs_to_the_section_it_enters_on() {
        let picker = picker(None);
        for section in SECTION_ORDER {
            assert_eq!(section_of(section_entry(*section, &picker)), *section);
        }
        assert_eq!(
            section_of(Control::Clear),
            Section::Palette,
            "None is a palette choice"
        );
    }

    #[test]
    fn the_palette_entry_keeps_the_current_swatch() {
        let mut picker = picker(None);
        assert_eq!(section_entry(Section::Palette, &picker), Control::Clear);
        picker.set_rgb(palette_color(5));
        assert_eq!(section_entry(Section::Palette, &picker), Control::Swatch(5));
        picker.set_rgb(Rgb::new(0x12, 0x34, 0x56));
        assert_eq!(
            section_entry(Section::Palette, &picker),
            Control::Swatch(0),
            "a color outside the palette falls back to the first swatch"
        );
    }

    #[test]
    fn the_picker_opens_on_what_it_shows() {
        assert_eq!(initial_focus(&picker(None)), Control::Clear);
        assert_eq!(
            initial_focus(&picker(Some(Accent::opaque(palette_color(6))))),
            Control::Swatch(6)
        );
        assert_eq!(
            initial_focus(&picker(Some(Accent::opaque(Rgb::new(0x12, 0x34, 0x56))))),
            Control::SaturationValue,
            "a mixed color has no swatch, so focus starts where it came from"
        );
    }

    #[test]
    fn focus_finds_the_color_in_the_pickers_own_palette() {
        for preset in crate::palette::PRESETS {
            for (index, color) in preset.colors.iter().enumerate() {
                let picker = picker(Some(Accent::opaque(*color))).with_palette(preset.colors);
                assert_eq!(initial_focus(&picker), Control::Swatch(index));
                assert_eq!(
                    section_entry(Section::Palette, &picker),
                    Control::Swatch(index)
                );
            }
        }
    }

    #[test]
    fn palette_navigation_wraps_on_both_axes() {
        let swatch = Control::Swatch;
        let last_column = PALETTE_COLUMNS - 1;
        assert_eq!(palette_neighbour(swatch(0), Direction::Right), swatch(1));
        assert_eq!(
            palette_neighbour(swatch(last_column), Direction::Right),
            swatch(0),
            "row wraps"
        );
        assert_eq!(
            palette_neighbour(swatch(0), Direction::Left),
            swatch(last_column)
        );
        assert_eq!(
            palette_neighbour(swatch(0), Direction::Down),
            swatch(PALETTE_COLUMNS)
        );
        for start in 0..PALETTE.len() {
            for direction in DIRECTIONS {
                let next = palette_neighbour(swatch(start), direction);
                assert!(
                    matches!(next, Control::Swatch(index) if index < PALETTE.len())
                        || next == Control::Clear,
                    "{start} + {direction:?} left the palette: {next:?}"
                );
            }
        }
    }

    #[test]
    fn the_none_row_closes_the_palette_grid() {
        let last_row = (palette_row_count() - 1) * PALETTE_COLUMNS;
        for column in 0..PALETTE_COLUMNS {
            assert_eq!(
                palette_neighbour(Control::Swatch(last_row + column), Direction::Down),
                Control::Clear
            );
            assert_eq!(
                palette_neighbour(Control::Swatch(column), Direction::Up),
                Control::Clear
            );
        }
        assert_eq!(
            palette_neighbour(Control::Clear, Direction::Down),
            Control::Swatch(0)
        );
        assert_eq!(
            palette_neighbour(Control::Clear, Direction::Up),
            Control::Swatch(last_row)
        );
        for direction in [Direction::Left, Direction::Right] {
            assert_eq!(
                palette_neighbour(Control::Clear, direction),
                Control::Clear,
                "the None row spans every column, so it has no side neighbour"
            );
        }
    }

    #[test]
    fn button_navigation_walks_the_row() {
        for (index, button) in BUTTON_ORDER.iter().enumerate() {
            let next = BUTTON_ORDER[(index + 1) % BUTTON_ORDER.len()];
            assert_eq!(button_neighbour(*button, Direction::Right), next);
            assert_eq!(button_neighbour(next, Direction::Left), *button);
            for direction in [Direction::Up, Direction::Down] {
                assert_eq!(
                    button_neighbour(*button, direction),
                    *button,
                    "up and down leave the row to Tab"
                );
            }
        }
    }

    #[test]
    fn arrows_nudge_only_the_square_and_the_strips() {
        let mut picker = picker(Some(Accent::opaque(Rgb::new(0x80, 0x40, 0x40))));
        for control in [Control::SaturationValue, Control::Hue, Control::Alpha] {
            assert_eq!(focus_step(control, Direction::Left), None);
            let before = picker.color;
            assert!(picker.nudge(control, Direction::Left, false));
            assert_ne!(picker.color, before, "{control:?} changes the color");
        }
        for control in [
            Control::Back,
            Control::Swatch(3),
            Control::Clear,
            Control::Cancel,
            Control::Apply,
        ] {
            assert!(!picker.nudge(control, Direction::Left, false));
            assert!(focus_step(control, Direction::Left).is_some());
        }
    }

    const TEXT_TOKEN: Parts = Parts {
        back: false,
        clear: false,
        alpha: false,
    };

    #[test]
    fn tab_skips_the_sections_a_panel_leaves_out() {
        let mut section = TEXT_TOKEN.section_step(None, true);
        let mut seen = vec![section];
        for _ in 0..SECTION_ORDER.len() {
            section = TEXT_TOKEN.section_step(Some(probe(section)), true);
            seen.push(section);
        }
        assert!(!seen.contains(&Section::Back) && !seen.contains(&Section::Alpha));
        assert_eq!(seen[0], seen[4], "Tab wraps after the four sections left");
        assert_eq!(
            TEXT_TOKEN.section_step(Some(Control::SaturationValue), false),
            Section::Palette
        );
    }

    #[test]
    fn without_a_none_row_the_palette_wraps_between_swatch_rows() {
        let last_row = (palette_row_count() - 1) * PALETTE_COLUMNS;
        for column in 0..PALETTE_COLUMNS {
            assert_eq!(
                TEXT_TOKEN.palette_neighbour(Control::Swatch(last_row + column), Direction::Down),
                Control::Swatch(column)
            );
            assert_eq!(
                TEXT_TOKEN.palette_neighbour(Control::Swatch(column), Direction::Up),
                Control::Swatch(last_row + column)
            );
        }
        for start in 0..PALETTE.len() {
            for direction in DIRECTIONS {
                assert_ne!(
                    TEXT_TOKEN.focus_step(Control::Swatch(start), direction),
                    Some(Control::Clear)
                );
            }
        }
    }

    #[test]
    fn a_cleared_color_without_a_none_row_enters_on_a_swatch() {
        let picker = picker(None).with_parts(TEXT_TOKEN);
        assert_eq!(initial_focus(&picker), Control::Swatch(0));
        for section in SECTION_ORDER {
            assert!(
                TEXT_TOKEN.has(section_entry(*section, &picker))
                    || !TEXT_TOKEN.has_section(*section)
            );
        }
    }

    #[test]
    fn without_the_opacity_strip_tab_steps_from_hue_to_the_buttons() {
        let opaque = Parts {
            alpha: false,
            ..Parts::ALL
        };
        assert_eq!(
            opaque.section_step(Some(Control::Hue), true),
            Section::Buttons
        );
        assert_eq!(
            opaque.section_step(Some(Control::Apply), false),
            Section::Hue
        );
    }
}
