//! The four-step tour of the graph, drawn above the Equalize page. Placeholder until the
//! `graph` package lands: it shows nothing.

use gpui::{Context, Empty, IntoElement, Render, Window};

use crate::app::AppHandle;

pub(crate) struct Tour;

impl Tour {
    pub(crate) fn new(_app: AppHandle, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl Render for Tour {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}
