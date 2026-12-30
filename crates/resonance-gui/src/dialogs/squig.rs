//! The squig.link browser: find a headphone measurement and load it. Placeholder until the `reference` package lands.

use gpui::{App, AppContext, Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Dialog, DialogAction, EmptyState, dialog};

/// Open the measurement browser.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| SquigBrowser::new(app.clone(), window, cx));
    let dialog = Dialog::new("Browse measurements")
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

pub(crate) struct SquigBrowser {
    app: AppHandle,
}

impl SquigBrowser {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { app }
    }
}

impl Render for SquigBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.app.read(cx).reference().measurement_name();
        div().debug_selector(|| "dialog-squig".into()).child(
            EmptyState::new(Icon::Headphones, "Browse measurements").hint(format!(
                "Not built yet · loaded: {}",
                loaded.unwrap_or("none")
            )),
        )
    }
}
