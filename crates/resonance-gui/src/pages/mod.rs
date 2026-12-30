//! The pages the rail switches between.
//!
//! One file (or folder) per page. A page is a view with the constructor
//! `new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>)` that implements
//! `Focusable`; the shell creates each page once and keeps it for the life of the window.

pub(crate) mod effects;
pub(crate) mod equalize;
pub(crate) mod mixer;
pub(crate) mod presets;
pub(crate) mod setup;
