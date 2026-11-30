//! Engine host abstraction.
//!
//! - `webkitgtk_host` / WebKitGTK: production embed (feature `wry-backend`)
//! - `sim`: deterministic test double (always available)
//! - `cef_host`: P10 CEF scaffold (feature `cef-backend`; see `docs/cef_spike.md`)

mod host;
pub mod sim;

#[cfg(feature = "wry-backend")]
pub mod webkitgtk_host;

#[cfg(feature = "cef-backend")]
pub mod cef_host;

#[cfg(feature = "wry-backend")]
#[doc(hidden)]
pub mod wry_host {
    pub use crate::webkitgtk_host::*;
}

pub use host::{EngineError, EngineHost};
#[cfg(feature = "debug-hooks")]
pub use host::EngineDebugHooks;
pub use sim::{SimEngineHost, SimProcessInfo, SimProcessRole};

#[cfg(feature = "wry-backend")]
pub use webkitgtk_host::{EventWake, WebKitGtkHost};

#[cfg(feature = "wry-backend")]
pub type WryEngineHost = WebKitGtkHost;

#[cfg(feature = "cef-backend")]
pub use cef_host::CefHost;
