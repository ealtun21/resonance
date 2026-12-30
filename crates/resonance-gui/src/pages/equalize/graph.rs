//! The response graph of the Equalize page. Placeholder until the `graph` package lands.

use gpui::{Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::EmptyState;
use crate::model::event::Changes;

pub(crate) struct Graph {
    app: AppHandle,
}

impl Graph {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE, cx);
        Self { app }
    }
}

impl Render for Graph {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bands = self
            .app
            .model(cx)
            .state()
            .map_or(0, |state| state.bands.len());
        div()
            .debug_selector(|| "equalize-graph".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyState::new(Icon::ChartLine, "Graph")
                    .hint(format!("Not built yet · {bands} bands")),
            )
    }
}
