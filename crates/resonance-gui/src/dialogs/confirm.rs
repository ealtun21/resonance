//! The yes / no question before something is overwritten or deleted.

use gpui::{App, Window};

use crate::app::AppHandle;
use crate::kit::{Dialog, DialogAction, dialog};
use crate::model::library::{Action, Confirm};

/// Ask `confirm`; on yes the model carries it out.
pub(crate) fn open(app: &AppHandle, confirm: Confirm, window: &mut Window, cx: &mut App) {
    let label = confirm.action_label();
    let yes = match &confirm {
        Confirm::DeleteProfile { .. } => DialogAction::destroy(label),
        Confirm::OverwriteProfile { .. } | Confirm::OverwriteFile { .. } => {
            DialogAction::confirm(label)
        }
    };
    let dialog = Dialog::new(confirm.title())
        .message(confirm.body())
        .action(DialogAction::cancel("Cancel"))
        .action(yes.on_click({
            let app = app.clone();
            move |window, cx| {
                let action = app.update(cx, |session| session.model.confirm(confirm.clone()));
                resolve(&app, action, window, cx);
            }
        }));
    dialog::open(dialog, window, cx);
}

/// Follow up on what a model call returned: ask when it needs a yes first. Use it on
/// every [`Action`]: `confirm::resolve(&app, action, window, cx)`.
pub(crate) fn resolve(app: &AppHandle, action: Action, window: &mut Window, cx: &mut App) {
    match action {
        Action::Confirm(confirm) => open(app, confirm, window, cx),
        Action::Started | Action::Refused => {}
    }
}
