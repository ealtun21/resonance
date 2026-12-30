//! For gpui tests of pages and dialogs: a headless window with one view and the dialog
//! layer above it, on a session without threads, and the usual ways to poke at it.

use gpui::{
    AppContext, Bounds, Context, Entity, IntoElement, KeyUpEvent, Keystroke, Modifiers, Pixels,
    Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
};

use crate::app::AppHandle;
use crate::kit::{self, DialogLayer};
use crate::model::session::Session;
use crate::theme::{self, ActiveTheme, TextRole, TextStyleExt, Theme};

struct Host<V> {
    view: Entity<V>,
    dialogs: Entity<DialogLayer>,
}

impl<V: Render> Render for Host<V> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .relative()
            .size_full()
            .bg(t.bg)
            .text_spec(t.role(TextRole::Body))
            .child(self.view.clone())
            .child(self.dialogs.clone())
    }
}

/// The theme, the kit bindings and a handle on `session`.
pub(crate) fn app(cx: &mut TestAppContext, session: Session) -> AppHandle {
    cx.update(|cx| {
        theme::init(Theme::default(), cx).expect("fonts");
        kit::init(cx);
        AppHandle::test(session, cx)
    })
}

/// A test window that shows the view `build` makes: `testing::open(cx, session, Mixer::new)`.
pub(crate) fn open<V: Render>(
    cx: &mut TestAppContext,
    session: Session,
    build: impl FnOnce(AppHandle, &mut Window, &mut Context<V>) -> V,
) -> (AppHandle, Entity<V>, &mut VisualTestContext) {
    let app = app(cx, session);
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        view: cx.new(|cx| build(app.clone(), window, cx)),
        dialogs: cx.new(DialogLayer::new),
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let view = host.read_with(cx, |host, _| host.view.clone());
    (app, view, cx)
}

/// Where the element marked `.debug_selector(|| selector.into())` was drawn.
pub(crate) fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element marked {selector}"))
}

pub(crate) fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

pub(crate) fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
}

/// A full key press: gpui clicks a focused control on the release of Enter or Space.
pub(crate) fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("keystroke"),
    });
}
