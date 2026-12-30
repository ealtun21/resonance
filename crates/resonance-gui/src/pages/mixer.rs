//! The Mixer page. Placeholder until the `effects-mixer` package lands.

use gpui::{App, Context, FocusHandle, Focusable, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::EmptyState;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;

pub(crate) struct Mixer {
    app: AppHandle,
    focus: FocusHandle,
}

impl Mixer {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::PREFS, cx);
        Self {
            app,
            focus: cx.focus_handle(),
        }
    }
}

impl Focusable for Mixer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Mixer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = match self.app.read(cx).mode() {
            UiMode::Simple => "Simple mode",
            UiMode::Advanced => "Advanced mode",
        };
        div()
            .track_focus(&self.focus)
            .key_context("Mixer")
            .debug_selector(|| "page-mixer".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(EmptyState::new(Icon::Faders, "Mixer").hint(format!("Not built yet · {mode}")))
    }
}
