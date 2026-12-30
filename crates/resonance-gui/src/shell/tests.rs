//! The frame in a headless test window, on a session without threads.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Entity, Focusable, KeyBinding, KeyUpEvent, Keystroke, Modifiers, Pixels,
    TestAppContext, VisualTestContext, actions, point,
};

use super::{Opened, Shell};
use crate::app::AppHandle;
use crate::dialogs;
use crate::kit;
use crate::model::browser::Purpose;
use crate::model::demo;
use crate::model::event::AppEvent;
use crate::model::prefs::{Page, UiMode};
use crate::model::session::Session;
use crate::model::worker::DaemonEvent;
use crate::theme::{self, Theme};

fn shell(
    cx: &mut TestAppContext,
    session: Session,
) -> (AppHandle, Entity<Shell>, &mut VisualTestContext) {
    let app = cx.update(|cx| {
        theme::init(Theme::default(), cx).expect("fonts");
        kit::init(cx);
        AppHandle::test(session, cx)
    });
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(app.clone(), window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (app, shell, cx)
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element marked {selector}"))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
}

/// A full key press: gpui clicks a focused control on the release of Enter or Space.
fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("keystroke"),
    });
}

fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

/// Whether the keyboard is on `page`, so that its shortcuts work.
fn page_has_focus(shell: &Entity<Shell>, page: Page, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let shell = shell.read(cx);
        let focus = match page {
            Page::Equalize => shell.equalize.focus_handle(cx),
            Page::Effects => shell.effects.focus_handle(cx),
            Page::Mixer => shell.mixer.focus_handle(cx),
            Page::Presets => shell.presets.focus_handle(cx),
            Page::Setup => shell.setup.focus_handle(cx),
        };
        focus.is_focused(window)
    })
}

#[gpui::test]
fn the_rail_switches_pages(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    assert!(shown(cx, "page-equalize"));
    assert!(page_has_focus(&shell, Page::Equalize, cx));

    for (item, page, marker) in [
        ("rail-effects", Page::Effects, "page-effects"),
        ("rail-mixer", Page::Mixer, "page-mixer"),
        ("rail-presets", Page::Presets, "page-presets"),
        ("rail-setup", Page::Setup, "page-setup"),
        ("rail-equalize", Page::Equalize, "page-equalize"),
    ] {
        click(cx, item);
        assert_eq!(cx.read(|cx| app.read(cx).page()), page);
        assert!(shown(cx, marker), "{marker} is not on screen");
        assert!(page_has_focus(&shell, page, cx), "{marker} has no focus");
    }
    assert!(!shown(cx, "page-setup"));
}

#[gpui::test]
fn the_mode_switch_changes_the_page_and_the_setting(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    assert_eq!(cx.read(|cx| app.read(cx).mode()), UiMode::Simple);
    assert!(shown(cx, "equalize-simple") && !shown(cx, "equalize-graph"));

    let switch = bounds(cx, "mode");
    let advanced = point(switch.right() - switch.size.width / 4.0, switch.center().y);
    cx.simulate_click(advanced, Modifiers::none());
    assert_eq!(
        cx.read(|cx| app.model(cx).prefs().ui_mode),
        UiMode::Advanced
    );
    assert!(!shown(cx, "equalize-simple"));
    for part in [
        "equalize-graph",
        "equalize-reference",
        "equalize-band-editor",
        "equalize-band-strip",
    ] {
        assert!(shown(cx, part), "{part} is not on screen");
    }
    // The switch does not keep the keyboard: page shortcuts go on working.
    assert!(page_has_focus(&shell, Page::Equalize, cx));

    let simple = point(switch.left() + switch.size.width / 4.0, switch.center().y);
    cx.simulate_click(simple, Modifiers::none());
    assert_eq!(cx.read(|cx| app.read(cx).mode()), UiMode::Simple);
    assert!(shown(cx, "equalize-simple"));
}

#[gpui::test]
fn every_dialog_opens_and_escape_closes_it(cx: &mut TestAppContext) {
    let (_app, shell, cx) = shell(cx, Session::sample());
    for (what, marker) in [
        (Opened::Help, "dialog-help"),
        (Opened::ManageTargets, "dialog-manage-targets"),
        (Opened::Squig, "dialog-squig"),
        (Opened::Customize, "dialog-customize"),
        (Opened::Files(Purpose::LoadPreset), "dialog-file-browser"),
    ] {
        shell.update_in(cx, |shell, window, cx| shell.open(what, window, cx));
        assert!(shown(cx, marker), "{marker} did not open");
        cx.simulate_keystrokes("escape");
        assert!(!shown(cx, marker), "{marker} did not close");
        assert!(page_has_focus(&shell, Page::Equalize, cx));
    }

    click(cx, "rail-help");
    assert!(shown(cx, "dialog-help"));
    // A dialog is modal: the rail behind it does not answer.
    click(cx, "rail-mixer");
    assert!(shown(cx, "page-equalize"));
    cx.simulate_keystrokes("escape");
    assert!(!shown(cx, "dialog-help"));
    assert!(page_has_focus(&shell, Page::Equalize, cx));
}

#[gpui::test]
fn the_keyboard_works_the_rail_and_stays_on_it(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    // From the page: mode switch, then the rail from the top.
    cx.simulate_keystrokes("tab tab tab");
    press(cx, "enter");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Effects);
    assert!(shown(cx, "page-effects"));
    assert!(!page_has_focus(&shell, Page::Effects, cx));
    cx.simulate_keystrokes("tab");
    press(cx, "space");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Mixer);
}

#[gpui::test]
fn a_question_runs_on_yes_only(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let action = app.model(cx).delete_profile("Rock");
            dialogs::confirm::resolve(&app, action, window, cx);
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
    assert!(shown(cx, "status"));
}

#[gpui::test]
fn without_a_daemon_only_setup_is_shown(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::offline());
    assert!(shown(cx, "connecting") && !shown(cx, "page-equalize"));
    assert!(!shown(cx, "levels"));

    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.apply_event(AppEvent::Daemon(DaemonEvent::Disconnected));
        });
    });
    cx.run_until_parked();
    assert!(shown(cx, "disconnected"));

    click(cx, "rail-setup");
    assert!(shown(cx, "page-setup"));
    click(cx, "rail-equalize");
    assert!(shown(cx, "disconnected"));

    cx.update(|_, cx| app.update(cx, |session| session.connect(demo::state())));
    cx.run_until_parked();
    assert!(shown(cx, "page-equalize") && shown(cx, "levels"));
    assert!(page_has_focus(&shell, Page::Equalize, cx));
}

actions!(shell_tests, [Probe]);

#[gpui::test]
fn page_shortcuts_work_while_their_page_is_on_screen(cx: &mut TestAppContext) {
    let (_app, _shell, cx) = shell(cx, Session::sample());
    let fired = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new("x", Probe, Some("Equalize && !TextInput"))]);
        let fired = fired.clone();
        cx.on_action(move |_: &Probe, _| fired.set(fired.get() + 1));
    });
    let mut fires = |cx: &mut VisualTestContext| {
        let before = fired.get();
        cx.simulate_keystrokes("x");
        fired.get() > before
    };

    assert!(fires(cx));
    click(cx, "rail-mixer");
    assert!(!fires(cx));
    click(cx, "rail-equalize");
    assert!(fires(cx));
    // A click on the bars does not take the keyboard away from the page.
    click(cx, "mode");
    assert!(fires(cx));
    // A dialog does.
    click(cx, "rail-help");
    assert!(!fires(cx));
    cx.simulate_keystrokes("escape");
    assert!(fires(cx));
}
