//! The strip of band chips under the graph card. Placeholder until the `bands` package lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::kit::Tag;
use crate::model::event::Changes;
use crate::theme::ActiveTheme;

pub(crate) struct BandStrip {
    app: AppHandle,
}

impl BandStrip {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE, cx);
        Self { app }
    }
}

impl Render for BandStrip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bands = self
            .app
            .model(cx)
            .state()
            .map_or(0, |state| state.bands.len());
        let t = cx.theme();
        div()
            .debug_selector(|| "equalize-band-strip".into())
            .flex()
            .items_center()
            .h(t.height.head)
            .px(t.space.s2)
            .child(Tag::new(format!(
                "Band chips: not built yet · {bands} bands"
            )))
    }
}
