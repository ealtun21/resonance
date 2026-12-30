//! The target library: download, import and remove target curves. Placeholder until the `reference` package lands.

use gpui::{App, AppContext, Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Dialog, DialogAction, EmptyState, dialog};

/// Open the target library.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| ManageTargets::new(app.clone(), window, cx));
    let dialog = Dialog::new("Manage targets")
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

pub(crate) struct ManageTargets {
    app: AppHandle,
}

impl ManageTargets {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { app }
    }
}

impl Render for ManageTargets {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let targets = self.app.read(cx).reference().target_options().len();
        div()
            .debug_selector(|| "dialog-manage-targets".into())
            .child(
                EmptyState::new(Icon::Target, "Manage targets")
                    .hint(format!("Not built yet · {targets} targets to choose from")),
            )
    }
}
