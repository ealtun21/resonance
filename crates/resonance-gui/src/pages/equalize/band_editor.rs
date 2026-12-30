//! The editor of the selected band, at the foot of the graph card. Placeholder until the `bands` package lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::kit::Tag;
use crate::model::event::Changes;
use crate::theme::ActiveTheme;

pub(crate) struct BandEditor {
    app: AppHandle,
}

impl BandEditor {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE, cx);
        Self { app }
    }
}

impl Render for BandEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let band = self
            .app
            .model(cx)
            .selected_band()
            .map_or(0, |(index, _)| index + 1);
        let t = cx.theme();
        div()
            .debug_selector(|| "equalize-band-editor".into())
            .flex()
            .items_center()
            .h(t.height.head)
            .px(t.space.s14)
            .child(Tag::new(format!(
                "Band editor: not built yet · band {band}"
            )))
    }
}
