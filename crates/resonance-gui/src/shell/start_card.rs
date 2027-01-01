//! What the page area shows while no daemon answers: first that the connection is lost,
//! then why, and a way to start one.

use gpui::{Context, Div, IntoElement, div, prelude::*};
use resonance_ipc::service;

use super::Shell;
use crate::icons::Icon;
use crate::kit::{self, Button, Checkbox, EmptyState, Spinner};
use crate::model::service::{ServiceAction, ServiceManager};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

impl Shell {
    fn run_service(&mut self, action: ServiceAction, cx: &mut Context<Self>) {
        self.app
            .update(cx, |session| session.model.run_service(action));
    }

    /// Lies over the page for the seconds in which the daemon may come back, and keeps the
    /// pointer from it.
    pub(super) fn reconnecting_cover(t: &Tokens) -> Div {
        let notice = div()
            .debug_selector(|| "reconnecting".into())
            .flex()
            .items_center()
            .gap(t.space.s12)
            .px(t.space.card_x)
            .py(t.space.card_y)
            .rounded(t.radius.card)
            .border(t.size.border)
            .border_color(Tint::Outline.of(t.warn))
            .bg(t.popover)
            .shadow(t.shadow_popover())
            .child(Spinner::new())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s2)
                    .child(
                        div()
                            .text_spec(t.role(TextRole::RowTitle))
                            .child("Connection lost, reconnecting…"),
                    )
                    .child(
                        div()
                            .text_spec(t.role(TextRole::Help))
                            .child("Nothing can be changed until the sound engine answers."),
                    ),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(notice)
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
                    "Start the sound engine"
                },
            )
            .primary()
            .size(ControlSize::H36)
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
        EmptyState::new(Icon::Plugs, "The sound engine is not running")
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

const HINT: &str = "There is nothing to adjust until it is started.";
