//! The reference controls in the head of the graph card. Placeholder until the
//! `reference` package lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::kit::Tag;
use crate::model::event::Changes;

pub(crate) struct ReferenceBar {
    app: AppHandle,
}

impl ReferenceBar {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::REFERENCE, cx);
        Self { app }
    }
}

impl Render for ReferenceBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measurement = self.app.read(cx).reference().measurement_name();
        div()
            .debug_selector(|| "equalize-reference".into())
            .child(Tag::new(format!(
                "Reference: not built yet · {}",
                measurement.unwrap_or("no measurement")
            )))
    }
}
