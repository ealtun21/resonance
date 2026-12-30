//! The help dialog: every shortcut and graph gesture. Placeholder until the `setup` package lands.

use gpui::{App, AppContext, Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Dialog, DialogAction, EmptyState, dialog};
use crate::model::prefs::UiMode;

/// Open the help dialog.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| Help::new(app.clone(), window, cx));
    let dialog = Dialog::new("Help")
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

pub(crate) struct Help {
    app: AppHandle,
}

impl Help {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { app }
    }
}

impl Render for Help {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = match self.app.read(cx).mode() {
            UiMode::Simple => "Simple mode",
            UiMode::Advanced => "Advanced mode",
        };
        div()
            .debug_selector(|| "dialog-help".into())
            .child(EmptyState::new(Icon::Question, "Help").hint(format!("Not built yet · {mode}")))
    }
}
