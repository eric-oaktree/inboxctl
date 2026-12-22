//! Core email entities.

use serde::Deserialize;
/// How many numbered flags there are. Six of them ride the `$MailFlagBit`
/// encoding other clients read; the last three have no color there and show
/// as a plain flag.
pub use crate::shared::flags::FLAG_COLORS;

mod account;
mod server;
mod message;
mod flags;
mod extract;

pub use account::*;
pub use server::*;
pub use message::*;
pub use flags::*;
pub use extract::*;
