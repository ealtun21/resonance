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

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::resolve;
    use crate::model::session::Session;
    use crate::pages::setup::Setup;
    use crate::testing;

    #[gpui::test]
    fn a_question_runs_on_yes_only(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        let ask = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let action = app.model(cx).delete_profile("Rock");
                resolve(&app, action, window, cx);
            });
        };
        let said = |cx: &mut VisualTestContext| {
            cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
        };

        ask(cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(said(cx), None);

        ask(cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        // The sample session refuses, which shows that the model was asked.
        assert_eq!(
            said(cx).as_deref(),
            Some("Demo mode: nothing is saved or loaded")
        );
    }
}
