//! The file browser: pick a preset, an impulse response or a curve file, or a place
//! to export to. The model has the listing and the preview (`Model::open_dialog`,
//! `Model::file_dialog`); the session routes the picked file. Placeholder until the `presets` package lands.

use gpui::{App, AppContext, Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Dialog, DialogAction, EmptyState, dialog};
use crate::model::browser::Purpose;

/// Open the file browser for `purpose`.
pub(crate) fn open(app: &AppHandle, purpose: Purpose, window: &mut Window, cx: &mut App) {
    let title = purpose.title();
    let content = cx.new(|cx| FileBrowser::new(app.clone(), purpose, window, cx));
    let dialog = Dialog::new(title)
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

pub(crate) struct FileBrowser {
    app: AppHandle,
    purpose: Purpose,
}

impl FileBrowser {
    pub(crate) fn new(
        app: AppHandle,
        purpose: Purpose,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self { app, purpose }
    }
}

impl Render for FileBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.app.model(cx).connection().is_connected();
        div().debug_selector(|| "dialog-file-browser".into()).child(
            EmptyState::new(Icon::FolderOpen, self.purpose.title())
                .hint(format!("Not built yet · daemon connected: {connected}")),
        )
    }
}
