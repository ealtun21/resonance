//! What the page area shows while no daemon answers: why, and a way to start one.

use gpui::{Context, IntoElement, div, prelude::*};
use resonance_ipc::service;

use super::Shell;
use crate::icons::Icon;
use crate::kit::{self, Button, Checkbox, EmptyState};
use crate::model::service::{ServiceAction, ServiceManager};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

impl Shell {
    fn run_service(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        self.app
            .update(cx, |session| session.model.run_service(action));
    }

    pub(super) fn start_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let model = self.app.model(cx);
        let busy = model.service_busy();
        let error = model.start_failure().map(|failure| {
            let error = div()
                .id("start-error")
                .debug_selector(|| "start-error".into())
                .max_w(t.size.toast_w)
                .text_spec(t.role(TextRole::Help))
                .text_color(t.cut)
                .text_center()
                .child(failure.text());
            kit::with_tooltip(error, failure.detail.clone().map(Into::into), cx)
        });
        // Not asked yet counts as there: the button then says what is wrong.
        let (hint, autostart) = match model.service().map(|service| service.daemon) {
            Some(ServiceManager::Missing) => (service::manager_unavailable_message(), None),
            Some(ServiceManager::Available(status)) => (HINT, Some(status.enabled)),
            None => (HINT, Some(false)),
        };
        let controls = autostart.map(|enabled| {
            let starting = matches!(
                busy,
                Some(ServiceAction::Start | ServiceAction::EnableAutostart)
            );
            let start = Button::new(
                "start-daemon",
                if starting {
                    "Starting…"
                } else {
                    "Start daemon"
                },
            )
            .primary()
            .icon(Icon::Play)
            .when(busy.is_some(), Button::disabled)
            .on_click(cx.listener(|this, _, _, cx| {
                this.run_service(ServiceAction::Start, cx);
            }));
            let at_login = Checkbox::new("start-at-login", "Start automatically at login", enabled)
                .when(busy.is_some(), Checkbox::disabled)
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    let action = if *on {
                        ServiceAction::EnableAutostart
                    } else {
                        ServiceAction::DisableAutostart
                    };
                    this.run_service(action, cx);
                }));
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(t.space.s12)
                .child(div().debug_selector(|| "start-daemon".into()).child(start))
                .child(at_login)
        });
        EmptyState::new(Icon::Plugs, "Resonance is not running")
            .hint(hint)
            .action(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(t.space.s12)
                    .children(error)
                    .children(controls),
            )
    }
}

const HINT: &str = "The audio engine is stopped, so there is nothing to adjust yet.";
