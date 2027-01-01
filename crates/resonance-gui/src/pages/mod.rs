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

use gpui::{App, Window};

use crate::theme::ActiveTheme;

/// How many card columns fit the page area: as many as keep each card at its narrowest width.
pub(crate) fn card_columns(window: &Window, cx: &App) -> u16 {
    let t = cx.theme();
    let page = window.viewport_size().width - t.height.rail - t.space.page * 2.0;
    let fit = (page + t.space.card_gap) / (t.size.column_min_w + t.space.card_gap);
    fit.max(1.0) as u16
}
