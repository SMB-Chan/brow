//! Engine host abstraction.
//!
//! - `wry_host` / WebKitGTK: production embed (feature `wry-backend`)
//! - `sim`: deterministic test double (always available)
//! - `cef` (future): real CEF behind the same [`EngineHost`] trait

mod host;
pub mod sim;

#[cfg(feature = "wry-backend")]
pub mod wry_host;

pub use host::{EngineError, EngineHost};
pub use sim::{SimEngineHost, SimProcessInfo, SimProcessRole};

#[cfg(feature = "wry-backend")]
pub use wry_host::{EventWake, WryEngineHost};

/// Temporary aliases while call sites migrate off the CEF simulator name.
pub use sim::{CefEngineHost, CefProcessInfo, CefProcessRole};
