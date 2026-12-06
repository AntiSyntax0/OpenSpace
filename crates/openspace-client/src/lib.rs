//! OpenSpace native client library.
//!
//! The pure parts (`iso`, `sprites`, `econ`) build without a GPU or window and
//! are shared with `xtask`. The full game lives behind the `app` feature.

#![allow(clippy::collapsible_if, clippy::too_many_arguments)]

pub mod econ;
pub mod iso;
pub mod sprites;

#[cfg(feature = "app")]
pub mod app;
