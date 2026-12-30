//! The target customizer: tilt, bass, treble and ear gain on top of the selected
//! target. `Customizer` is the view; [`open`] shows it in a dialog, a popover can hold it
//! as well. Placeholder until the `reference` package lands.

use gpui::{App, AppContext, Context, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{Dialog, DialogAction, EmptyState, dialog};

/// Open the target customizer.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| Customizer::new(app.clone(), window, cx));
    let dialog = Dialog::new("Customize target")
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

pub(crate) struct Customizer {
    app: AppHandle,
}

impl Customizer {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { app }
    }
}

impl Render for Customizer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let measured = self.app.read(cx).reference().measurement_name().is_some();
        div().debug_selector(|| "dialog-customize".into()).child(
            EmptyState::new(Icon::SlidersHorizontal, "Customize target")
                .hint(format!("Not built yet · measurement loaded: {measured}")),
        )
    }
}
