//! What version this is. The number comes from the package manifest, so a
//! release bumps one place.

/// This build's version, as the manifest spells it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
