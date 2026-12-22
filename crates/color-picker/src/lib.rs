//! A color picker panel: a tag-style palette closed by a "None" row, a
//! saturation/value square, a hue strip, an opacity strip, a hex field, and
//! Cancel/OK buttons.
//!
//! The crate owns everything about the panel that does not depend on how the
//! host draws text or styles its menus:
//!
//! - [`color`]: RGB, HSV, and colors with an opacity ([`Accent`]).
//! - [`state`]: what the picker shows and how input changes it.
//! - [`palette`]: the default swatches and the ready-made palettes.
//! - [`nav`]: the keyboard model, Tab between sections and arrows inside one.
//! - [`layout`]: where every control sits, in pixels.
//! - [`raster`]: the gradient fills of the square and the strips.
//!
//! The back arrow, the "None" row and the opacity strip are optional
//! ([`Parts`]); a picker and its layout leave out what the host turns off.
//!
//! The host draws the text (title, "None", the hex digits, button labels),
//! the knobs and focus rings, and maps [`Control`] onto its own hit type.

pub mod color;
pub mod layout;
pub mod nav;
pub mod palette;
pub mod raster;
pub mod state;

pub use color::Accent;
pub use color::Hsv;
pub use color::Rgb;
pub use color::hsv_to_rgb;
pub use color::rgb_to_hsv;
pub use layout::Layout;
pub use layout::Metrics;
pub use layout::Rect;
pub use nav::Control;
pub use nav::Direction;
pub use nav::Parts;
pub use nav::Section;
pub use state::ColorPicker;
pub use state::Drag;
