//! Engine host abstraction.
//!
//! Default backend embeds OS WebView via wry (WebKitGTK on Linux).
//! The `cef` module provides a Chromium-process-shaped host that can be
//! swapped in without changing Browser / UI call sites.

mod host;
pub mod cef;

#[cfg(feature = "wry-backend")]
pub mod wry_host;

pub use host::{EngineError, EngineHost, EngineListener, NullListener};

#[cfg(feature = "wry-backend")]
pub use wry_host::WryEngineHost;

pub use cef::{CefEngineHost, CefProcessInfo, CefProcessRole};
