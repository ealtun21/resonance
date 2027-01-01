//! The two dialogs that ask for a profile name: "Save profile", and the question before
//! the window closes with unsaved changes.

use gpui::{App, AppContext, Context, Entity, IntoElement, Render, Window, div, prelude::*};

use crate::app::AppHandle;
use crate::dialogs::confirm;
use crate::kit::{Dialog, DialogAction, TextInput, TextInputState, dialog};
use crate::model::Model;
use crate::model::library::{Action, slot_name};
use crate::model::profiles::ProfileName;
use resonance_ipc::AbSlot;

struct NameField {
    name: Entity<TextInputState>,
}

impl Render for NameField {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "profile-name".into()).child(
            TextInput::new(&self.name)
                .placeholder("Profile name")
                .label("Profile name"),
        )
    }
}

/// Save under `name` with `save`. Writing over the profile that is loaded is what saving
/// means, so that goes without the question another existing name gets, unless it is in doubt
/// whether the sound belongs to that profile.
pub(super) fn save_as(
    model: &mut Model,
    name: &str,
    save: impl Fn(&mut Model, &str) -> Action,
) -> Action {
    match save(model, name) {
        Action::Confirm(overwrite)
            if model.current_profile() == Some(name.trim()) && model.trusts_profile() =>
        {
            model.confirm(overwrite)
        }
        action @ (Action::Started | Action::Refused | Action::Confirm(_)) => action,
    }
}

/// Show `dialog` with a name field holding `suggested`, ready to be typed over, and the
/// button `save_button` that hands the name to `save`. A name the model refuses keeps the
/// dialog open to be corrected.
fn ask(
    dialog: Dialog,
    save_button: impl FnOnce(&Entity<TextInputState>) -> DialogAction,
    suggested: &str,
    app: &AppHandle,
    save: impl Fn(&mut Model, &str) -> Action + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let name = cx.new(|cx| TextInputState::new(window, cx).with_text(suggested.to_owned()));
    let field = cx.new(|_| NameField { name: name.clone() });
    let confirm = save_button(&name).keep_open().on_click({
        let (app, name) = (app.clone(), name.clone());
        move |window, cx| {
            let typed = name.read(cx).text();
            let action = app.update(cx, |session| save_as(&mut session.model, &typed, &save));
            if action != Action::Refused {
                dialog::close(window, cx);
                confirm::resolve(&app, action, window, cx);
            }
        }
    });
    dialog::open(dialog.content(field).action(confirm), window, cx);
    name.update(cx, TextInputState::select_all);
    let field = name.read(cx).focus_handle().clone();
    window.focus(&field, cx);
}

/// Ask under which name to save the current sound.
pub(super) fn ask_for_name(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let suggested = app
        .model(cx)
        .current_profile()
        .unwrap_or_default()
        .to_owned();
    let dialog = Dialog::new("Save profile")
        .message("Save the current sound as a profile under this name.")
        .action(DialogAction::cancel("Cancel"));
    ask(
        dialog,
        |_| DialogAction::confirm("Save"),
        &suggested,
        app,
        Model::save_profile,
        window,
        cx,
    );
}

/// The window is closing with unsaved changes: save them, drop them, or stay. Those in
/// `other_slot` are not part of that save.
pub(super) fn ask_before_quit(
    app: &AppHandle,
    suggested: &str,
    other_slot: Option<AbSlot>,
    window: &mut Window,
    cx: &mut App,
) {
    let other = other_slot.map(slot_name).map_or_else(String::new, |slot| {
        format!(
            " {slot} holds other unsaved changes, which this does not save: to keep them, \
             cancel and switch to {slot}."
        )
    });
    let dialog = Dialog::new("Unsaved changes")
        .message(format!(
            "You have unsaved changes. Save them as a profile before quitting?{other}"
        ))
        .action(DialogAction::cancel("Cancel").tooltip("Keep the window open"))
        // Closing never stops the daemon or the tray: only this window goes.
        .action(
            DialogAction::new("Discard and quit")
                .tooltip("Close without saving: the unsaved tuning is lost")
                .on_click(|_, cx| cx.quit()),
        );
    ask(
        dialog,
        |name| {
            let name = name.clone();
            DialogAction::confirm("Save and quit")
                .tooltip("Save the current sound as this profile, then close")
                .disabled_when(move |cx| ProfileName::parse(&name.read(cx).text()).is_err())
        },
        suggested,
        app,
        Model::save_and_quit,
        window,
        cx,
    );
}

/// The window is closing while only the other A/B slot holds unsaved changes: go there to
/// save them, drop them, or stay.
pub(super) fn ask_about_slot(app: &AppHandle, slot: AbSlot, window: &mut Window, cx: &mut App) {
    let name = slot_name(slot);
    let switch = DialogAction::confirm(format!("Switch to {name}"))
        .tooltip(format!(
            "Keep the window open and go on in {name}, where they can be saved"
        ))
        .on_click({
            let app = app.clone();
            move |window, cx| {
                let action = app.update(cx, |session| session.model.switch_slot(slot));
                confirm::resolve(&app, action, window, cx);
            }
        });
    let dialog = Dialog::new(format!("Unsaved changes in {name}"))
        .message(format!(
            "{name} holds unsaved changes. They are kept only until Resonance or the computer \
             restarts. Switch to {name} to save them as a profile?"
        ))
        .action(DialogAction::cancel("Cancel").tooltip("Keep the window open"))
        .action(
            DialogAction::new("Discard and quit")
                .tooltip(format!("Close without saving what {name} holds"))
                .on_click(|_, cx| cx.quit()),
        )
        .action(switch);
    dialog::open(dialog, window, cx);
}
