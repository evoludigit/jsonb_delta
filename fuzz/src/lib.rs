//! The parts of `jsonb_delta` that do not need `PostgreSQL`, compiled from the
//! files that ship, and generators of input for them.
//!
//! The extension itself cannot be linked into a fuzz target: it refers to
//! symbols that only a running server provides.

// Reason: the extension uses items that no target reaches.
#[allow(dead_code)]
#[path = "../../src/changeset.rs"]
pub mod changeset;
// Reason: as above.
#[allow(dead_code)]
#[path = "../../src/depth.rs"]
pub mod depth;
#[path = "../../src/number.rs"]
pub mod number;
#[path = "../../src/path.rs"]
pub mod path;
#[path = "../../src/value.rs"]
pub mod value;

pub mod generate;
