//! The Equalize page in Simple mode: "Tune for me" and "Tune by ear". Placeholder until the `simple` package lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::EmptyState;
use crate::model::event::Changes;

pub(crate) struct Simple {
    app: AppHandle,
}

impl Simple {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE, cx);
        Self { app }
    }
}

impl Render for Simple {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tone = self.app.read(cx).tone();
        let bass = tone.get(crate::model::tone::ToneSlot::Bass);
        div()
            .debug_selector(|| "equalize-simple".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyState::new(Icon::Ear, "Tune for me · Tune by ear")
                    .hint(format!("Not built yet · bass {bass:+.1} dB")),
            )
    }
}
