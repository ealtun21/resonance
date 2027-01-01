//! The frame in a headless test window, on a session without threads.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyBinding, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext,
    Window, actions, div, point, prelude::*, px, size,
};

use super::{Opened, Shell};
use crate::app::AppHandle;
use crate::kit::{Dialog, DialogAction, dialog};
use crate::model::browser::Purpose;
use crate::model::demo;
use crate::model::event::AppEvent;
use crate::model::library::Action;
use crate::model::prefs::{Page, UiMode, WindowSize};
use crate::model::service::{ServiceAction, ServiceEvent};
use crate::model::session::Session;
use crate::model::worker::{DaemonEvent, Op, OpOutput};
use crate::model::{Model, OutputSetup};
use crate::testing::{self, bounds, click, press, shown};
use crate::theme::ActiveTheme;
use resonance_ipc::{AbSlot, DaemonState};

fn shell(
    cx: &mut TestAppContext,
    session: Session,
) -> (AppHandle, Entity<Shell>, &mut VisualTestContext) {
    let app = testing::app(cx, session);
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(app.clone(), window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (app, shell, cx)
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
fn a_window_too_low_for_the_rail_scrolls_it_above_the_status_bar(cx: &mut TestAppContext) {
    let (_, _, cx) = shell(cx, Session::sample());
    cx.simulate_resize(size(px(720.0), px(340.0)));
    cx.run_until_parked();
    let status = bounds(cx, "status-bar").top();
    assert!(bounds(cx, "rail-setup").bottom() > status);
    let position = bounds(cx, "rail-equalize").center();
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-400.0))),
        ..gpui::ScrollEvent::default()
    });
    cx.run_until_parked();
    assert!(bounds(cx, "rail-setup").bottom() <= status);
    click(cx, "rail-setup");
    assert!(shown(cx, "page-setup"));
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

    // It has not moved: a second click in the same place is on the same option.
    assert_eq!(bounds(cx, "mode"), switch);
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
    // While connecting nothing in the page area or on the left of the bar takes the
    // keyboard: mode switch, profile, then the rail from the top.
    let (app, shell, cx) = shell(cx, Session::offline());
    cx.simulate_keystrokes("tab tab tab tab");
    press(cx, "enter");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Effects);
    assert!(!cx.update(|window, cx| shell.read(cx).focus.is_focused(window)));
    cx.simulate_keystrokes("tab");
    press(cx, "space");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Mixer);
}

#[gpui::test]
fn without_a_daemon_only_setup_is_shown(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::offline());
    assert!(shown(cx, "connecting") && !shown(cx, "page-equalize"));
    assert!(!shown(cx, "lamp"));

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
    assert!(shown(cx, "page-equalize") && shown(cx, "lamp"));
    assert!(page_has_focus(&shell, Page::Equalize, cx));
}

/// A first run in `mode` that is up before the daemon: nothing of the GUI's own may reach the
/// daemon's state without the user doing something to it.
fn starts_without_a_word(cx: &mut TestAppContext, mode: UiMode) {
    let mut session = Session::offline();
    session.set_mode(mode);
    let (app, _shell, cx) = shell(cx, session);
    let feed = |cx: &mut VisualTestContext, event: DaemonEvent| {
        cx.update(|_, cx| app.update(cx, |session| session.apply_event(AppEvent::Daemon(event))));
        cx.run_until_parked();
    };
    feed(cx, DaemonEvent::Disconnected);
    feed(cx, DaemonEvent::State(Box::new(demo::state())));
    let profiles = DaemonEvent::Profiles {
        names: demo::profiles(),
        saved: Some(demo::saved()),
    };
    feed(cx, profiles);
    feed(cx, DaemonEvent::Mappings(demo::mappings()));
    assert!(shown(cx, "page-equalize"));
    for page in ["rail-effects", "rail-mixer", "rail-presets", "rail-setup"] {
        click(cx, page);
    }
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.tick();
            assert_eq!(session.model.current_profile(), Some("Reference"));
            assert!(!session.model.is_dirty());
            assert!(session.asked_nothing());
            // The probe does see what a user action sends.
            session.model.set_preamp(-1.0);
            assert!(!session.asked_nothing());
        });
    });
}

#[gpui::test]
fn a_first_run_in_simple_mode_asks_nothing_of_the_daemon(cx: &mut TestAppContext) {
    starts_without_a_word(cx, UiMode::Simple);
}

#[gpui::test]
fn a_first_run_in_advanced_mode_asks_nothing_of_the_daemon(cx: &mut TestAppContext) {
    starts_without_a_word(cx, UiMode::Advanced);
}

#[gpui::test]
fn the_start_card_starts_the_daemon_and_says_why_it_did_not_come(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::offline());
    let feed = |cx: &mut VisualTestContext, event: AppEvent| {
        cx.update(|_, cx| app.update(cx, |session| session.apply_event(event)));
        cx.run_until_parked();
    };
    feed(cx, AppEvent::Daemon(DaemonEvent::Disconnected));
    assert!(shown(cx, "start-daemon") && !shown(cx, "start-error"));
    // The one thing to do here is the large button.
    let large = cx.read(|cx| cx.theme().height.input_large);
    assert_eq!(bounds(cx, "start-daemon").size.height, large);

    click(cx, "start-daemon");
    assert_eq!(
        cx.read(|cx| app.model(cx).service_busy()),
        Some(ServiceAction::Start)
    );
    let failed = ServiceEvent::Finished {
        action: ServiceAction::Start,
        result: Err(std::io::Error::other("no such unit")),
    };
    feed(cx, AppEvent::Service(failed));
    assert!(shown(cx, "start-error"));
    assert_eq!(cx.read(|cx| app.model(cx).service_busy()), None);

    feed(
        cx,
        AppEvent::Daemon(DaemonEvent::State(Box::new(demo::state()))),
    );
    assert!(shown(cx, "page-equalize") && !shown(cx, "start-daemon"));
}

#[gpui::test]
fn the_power_button_and_the_history_shortcuts_reach_the_model(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let on = |cx: &mut VisualTestContext| {
        cx.read(|cx| app.model(cx).state().is_some_and(|state| state.enabled))
    };
    let was = on(cx);
    click(cx, "power");
    assert_eq!(on(cx), !was);
    // The button keeps the keyboard, like every control that is clicked.
    assert!(!page_has_focus(&shell, Page::Equalize, cx));
    press(cx, "space");
    assert_eq!(on(cx), was);
    press(cx, "space");
    assert!(shown(cx, "unsaved"));

    cx.simulate_keystrokes(with_modifier!("z"));
    assert_eq!(on(cx), was);
    cx.simulate_keystrokes(with_modifier!("y"));
    assert_eq!(on(cx), !was);
    cx.simulate_keystrokes(with_modifier!("shift-z"));
    assert_eq!(on(cx), !was, "nothing is left to redo");
    cx.simulate_keystrokes(with_modifier!("z"));
    assert_eq!(on(cx), was);
}

#[gpui::test]
fn a_clicked_preamp_slider_answers_the_arrow_keys(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let preamp = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            app.model(cx)
                .state()
                .map_or(f64::NAN, |state| state.preamp_db)
        })
    };
    let field = bounds(cx, "preamp");
    // Left of the 76 px of the number field, on the track of the slider.
    let track = point(field.right() - gpui::px(140.0), field.center().y);
    cx.simulate_click(track, Modifiers::none());
    let clicked = preamp(cx);
    cx.simulate_keystrokes("right");
    assert!((preamp(cx) - clicked - 0.1).abs() < 1e-6);
    // The fine step is no smaller than what the field shows.
    cx.simulate_keystrokes("shift-right");
    assert!((preamp(cx) - clicked - 0.2).abs() < 1e-6);
}

#[gpui::test]
fn the_preamp_keeps_its_width_when_the_value_gets_longer(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let mut at = |db: f64| {
        cx.update(|_, cx| app.update(cx, |session| session.model.set_preamp(db)));
        cx.run_until_parked();
        let shown = cx.read(|cx| app.model(cx).state().map(|state| state.preamp_db));
        assert_eq!(shown, Some(db));
        bounds(cx, "preamp").size.width
    };
    // "-1.0 dB" and "-20.0 dB": the parts to the right must not move during a drag.
    assert_eq!(at(-1.0), at(-20.0));
}

#[gpui::test]
fn the_page_shortcuts_switch_pages_but_not_behind_a_dialog(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let page = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).page());
    for (keys, wanted) in [
        (with_modifier!("2"), Page::Effects),
        (with_modifier!("3"), Page::Mixer),
        (with_modifier!("4"), Page::Presets),
        (with_modifier!("5"), Page::Setup),
        (with_modifier!("1"), Page::Equalize),
    ] {
        cx.simulate_keystrokes(keys);
        assert_eq!(page(cx), wanted);
    }
    click(cx, "rail-help");
    cx.simulate_keystrokes(with_modifier!("3"));
    assert_eq!(page(cx), Page::Equalize);
}

#[gpui::test]
fn f1_and_the_question_mark_open_and_close_the_help(cx: &mut TestAppContext) {
    let (_app, shell, cx) = shell(cx, Session::sample());
    for key in ["f1", "?"] {
        cx.simulate_keystrokes(key);
        assert!(shown(cx, "dialog-help"), "{key} did not open the help");
        cx.simulate_keystrokes(key);
        assert!(!shown(cx, "dialog-help"), "{key} did not close the help");
    }
    // Any other dialog waits behind the help and is there again after it.
    shell.update_in(cx, |shell, window, cx| {
        shell.open(Opened::Customize, window, cx);
    });
    for close in ["f1", "escape"] {
        cx.simulate_keystrokes("f1");
        assert!(shown(cx, "dialog-customize") && shown(cx, "dialog-help"));
        cx.simulate_keystrokes(close);
        assert!(shown(cx, "dialog-customize") && !shown(cx, "dialog-help"));
    }
    cx.simulate_keystrokes("escape");

    // While typing, F1 is the help and the question mark is text.
    click(cx, "rail-presets");
    click(cx, "save-current");
    cx.simulate_keystrokes("?");
    assert!(shown(cx, "save-field") && !shown(cx, "dialog-help"));
    cx.simulate_keystrokes("f1");
    assert!(shown(cx, "dialog-help"));
}

#[gpui::test]
fn the_help_starts_the_tour_or_says_what_is_in_the_way(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let toasts =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts());
    let take_tour = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("f1 tab");
        press(cx, "enter");
        cx.run_until_parked();
        assert!(!shown(cx, "dialog-help"));
    };
    cx.simulate_resize(size(px(720.0), px(480.0)));
    click(cx, "rail-presets");
    take_tour(cx);
    assert!(shown(cx, "page-presets") && toasts(cx) == 1);

    cx.simulate_resize(size(px(1400.0), px(900.0)));
    shell.update_in(cx, |shell, window, cx| {
        shell.open(Opened::Customize, window, cx);
    });
    take_tour(cx);
    assert!(shown(cx, "page-presets") && toasts(cx) == 2);
    cx.simulate_keystrokes("escape");

    // From another page and in Simple mode.
    assert_eq!(cx.read(|cx| app.read(cx).mode()), UiMode::Simple);
    take_tour(cx);
    assert!(shown(cx, "tour-card") && toasts(cx) == 2);
    cx.simulate_keystrokes("escape");
    assert!(!shown(cx, "tour-card"));
    assert!(page_has_focus(&shell, Page::Equalize, cx));
    assert_eq!(cx.read(|cx| app.read(cx).mode()), UiMode::Simple);
}

#[gpui::test]
fn the_quit_question_is_asked_once_with_the_help_in_front_of_it(cx: &mut TestAppContext) {
    let (_app, shell, cx) = shell(cx, Session::sample());
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
    click(cx, "power");
    assert!(!cx.simulate_close());
    cx.simulate_keystrokes("f1");
    assert_eq!(dialogs(cx), 2);
    // Asked again: the help makes room for the question.
    assert!(!cx.simulate_close());
    assert_eq!(dialogs(cx), 1);
    assert!(shown(cx, "profile-name") && !shown(cx, "dialog-help"));
}

#[gpui::test]
fn closing_with_unsaved_changes_asks_first(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
    assert!(cx.simulate_close(), "nothing to save, and still it asks");
    click(cx, "power");
    assert!(cx.read(|cx| app.model(cx).is_dirty()));

    assert!(
        !cx.simulate_close(),
        "the window closed over unsaved changes"
    );
    assert!(shown(cx, "profile-name"));
    // Asked again, the question stays the one it is.
    assert!(!cx.simulate_close());
    assert_eq!(dialogs(cx), 1);
    cx.simulate_keystrokes("escape");
    assert_eq!(dialogs(cx), 0);

    // Our own close button asks the same way.
    cx.dispatch_action(crate::kit::chrome::CloseWindow);
    assert_eq!(dialogs(cx), 1);
}

#[gpui::test]
fn save_asks_for_a_name_when_no_profile_is_loaded(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::offline());
    cx.update(|_, cx| app.update(cx, |session| session.connect(demo::state())));
    cx.run_until_parked();
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());

    cx.simulate_keystrokes(with_modifier!("s"));
    assert!(shown(cx, "profile-name"));
    // Without a name the dialog stays, and says why above itself.
    press(cx, "enter");
    cx.run_until_parked();
    assert_eq!(dialogs(cx), 1);
    assert_eq!(cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts()), 1);
    // A shortcut key typed into the name is a letter of the name.
    cx.simulate_input("Evening");
    cx.simulate_keystrokes("?");
    assert!(!shown(cx, "dialog-help"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(dialogs(cx), 0);
}

#[gpui::test]
fn save_writes_over_the_loaded_profile_without_asking(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    assert!(cx.read(|cx| app.model(cx).current_profile().is_some()));
    cx.simulate_keystrokes(with_modifier!("s"));
    assert_eq!(
        cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs()),
        0
    );
    // The sample session refuses, which shows that the model was asked.
    assert_eq!(
        cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
            .as_deref(),
        Some("Demo mode: nothing is saved or loaded")
    );
}

#[gpui::test]
fn an_error_is_shown_as_a_toast_once(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let toasts =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts());
    let say = |cx: &mut VisualTestContext, error: bool| {
        cx.update(|_, cx| {
            app.update(cx, |session| {
                if error {
                    session.model.say_error("Could not do it");
                } else {
                    session.model.say("Done");
                }
            });
        });
        cx.run_until_parked();
    };
    say(cx, false);
    assert_eq!(toasts(cx), 0);
    say(cx, true);
    say(cx, true);
    assert_eq!(toasts(cx), 1);
    // Above the status bar, which shows the same message and the lamp.
    assert!(bounds(cx, "toasts").bottom() < bounds(cx, "status-bar").top());
    // Once is enough: the status bar takes over when the toast has gone.
    assert!(!shown(cx, "status"));
    let lifetime = cx.update(|_, cx| cx.theme().motion.toast);
    cx.executor()
        .advance_clock(lifetime + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(toasts(cx), 0);
    assert!(shown(cx, "status"));
    // The same thing failing again is news again.
    say(cx, true);
    assert_eq!(toasts(cx), 1);
    // Another error while a toast is up is a toast of its own; news is not held back.
    say(cx, false);
    assert!(shown(cx, "status"));
}

#[gpui::test]
fn an_error_of_many_lines_fits_the_status_bar(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session
                .model
                .say_error("Bad file: line 1\n  |\n1 | [\n  | ^");
        });
    });
    cx.run_until_parked();
    let lifetime = cx.update(|_, cx| cx.theme().motion.toast);
    cx.executor()
        .advance_clock(lifetime + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    let (bar, status) = (bounds(cx, "status-bar"), bounds(cx, "status"));
    assert!(bar.top() <= status.top() && status.bottom() <= bar.bottom());
}

#[gpui::test]
fn the_window_size_is_remembered(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    shell.update_in(cx, |_, window, cx| Shell::remember_size(window, cx));
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(700.0)));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| app.model(cx).prefs().window_size),
        Some(WindowSize {
            width: 900.0,
            height: 700.0
        })
    );
}

#[gpui::test]
fn simple_mode_has_the_history_buttons_but_no_levels(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    assert!(shown(cx, "history") && shown(cx, "lamp") && !shown(cx, "levels"));
    cx.update(|_, cx| app.update(cx, |session| session.model.set_dither(Some(16))));
    cx.run_until_parked();
    assert!(cx.read(|cx| app.model(cx).advanced_hint()).is_some());
    // The switches it points at are not there.
    assert!(!shown(cx, "adv-hint"));
    cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Advanced)));
    cx.run_until_parked();
    assert!(shown(cx, "history") && shown(cx, "levels") && shown(cx, "adv-hint"));
}

/// The sample state, as a session that has just been connected to a daemon.
fn connected(cx: &mut TestAppContext) -> (AppHandle, Entity<Shell>, &mut VisualTestContext) {
    let (app, shell, cx) = shell(cx, Session::offline());
    cx.update(|_, cx| app.update(cx, |session| session.connect(demo::state())));
    cx.run_until_parked();
    (app, shell, cx)
}

#[gpui::test]
fn the_lamp_and_the_levels_go_with_the_connection(cx: &mut TestAppContext) {
    let (app, _shell, cx) = connected(cx);
    cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Advanced)));
    cx.run_until_parked();
    assert!(shown(cx, "lamp") && shown(cx, "levels"));
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.apply_event(AppEvent::Daemon(DaemonEvent::Reconnecting));
        });
    });
    cx.run_until_parked();
    // The page stays for the seconds of a restart, but nothing says that all is well.
    assert!(shown(cx, "page-equalize"));
    assert!(!shown(cx, "lamp") && !shown(cx, "levels"));

    // Nothing asks for a name that cannot be saved.
    cx.simulate_keystrokes(with_modifier!("s"));
    assert!(!shown(cx, "profile-name"));
    // The list of profiles has nothing that works now, so it does not open.
    click(cx, "profile");
    cx.run_until_parked();
    assert!(!shown(cx, "open-menu"));
    cx.simulate_keystrokes("enter down enter");
    cx.run_until_parked();
    assert!(!shown(cx, "open-menu") && !shown(cx, "profile-name"));

    cx.update(|_, cx| app.update(cx, |session| session.connect(demo::state())));
    cx.run_until_parked();
    click(cx, "profile");
    cx.run_until_parked();
    assert!(shown(cx, "open-menu"));
}

#[gpui::test]
fn an_output_without_the_equalizer_gets_a_hint_with_the_way_out(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    assert!(!shown(cx, "setup-hint"));
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.model.output_probe = |_| Some("{0f1e}".to_owned());
            session.model.wait(std::time::Duration::from_secs(2));
            session.tick();
            // It comes before the clip hint: nothing of this sound reaches the output yet.
            session.model.set_preamp(6.0);
        });
    });
    cx.run_until_parked();
    assert!(shown(cx, "setup-hint") && !shown(cx, "clip-hint"));
    // Pointed at once, above the hint.
    assert_eq!(cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts()), 1);
    assert_eq!(
        bounds(cx, "set-up-output").size.height,
        bounds(cx, "status-bar").size.height
    );
    click(cx, "set-up-output");
    assert_eq!(
        cx.read(|cx| app.model(cx).output_setup()),
        Some(OutputSetup::Asked)
    );
    assert!(shown(cx, "setup-hint"), "until Windows has done it");
    assert_eq!(cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts()), 1);
}

#[gpui::test]
fn a_sound_that_can_clip_gets_a_hint_with_the_way_out(cx: &mut TestAppContext) {
    let (app, _, cx) = shell(cx, Session::sample());
    for mode in [UiMode::Advanced, UiMode::Simple] {
        cx.update(|_, cx| app.update(cx, |session| session.set_mode(mode)));
        cx.run_until_parked();
        assert!(!shown(cx, "clip-hint"));
        cx.update(|_, cx| app.update(cx, |session| session.model.set_preamp(6.0)));
        cx.run_until_parked();
        assert!(shown(cx, "clip-hint") && shown(cx, "lamp"));
        // The way out is as high as the bar: easy to hit.
        assert_eq!(
            bounds(cx, "fit-preamp").size.height,
            bounds(cx, "status-bar").size.height
        );
        click(cx, "fit-preamp");
        assert!(!shown(cx, "clip-hint"));
        assert!(cx.read(|cx| app.model(cx).state().unwrap().preamp_db) < 0.0);
    }
}

#[gpui::test]
fn a_lost_connection_covers_every_page_and_takes_no_edits(cx: &mut TestAppContext) {
    let feed = |app: &AppHandle, event: DaemonEvent, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            app.update(cx, |session| session.apply_event(AppEvent::Daemon(event)));
        });
        cx.run_until_parked();
    };
    let (app, shell, cx) = connected(cx);
    let playing = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            app.model(cx)
                .state()
                .map(|state| (state.enabled, state.apps[1].volume))
        })
    };
    let was = playing(cx);
    for (rail, page) in [
        ("rail-equalize", Page::Equalize),
        ("rail-effects", Page::Effects),
        ("rail-presets", Page::Presets),
        ("rail-mixer", Page::Mixer),
    ] {
        feed(&app, DaemonEvent::State(Box::new(demo::state())), cx);
        click(cx, rail);
        assert!(!shown(cx, "reconnecting"));
        feed(&app, DaemonEvent::Reconnecting, cx);
        assert!(shown(cx, "reconnecting"), "{page:?} looks live");
        // Neither Tab nor the pointer gets to what is under the cover.
        for _ in 0..30 {
            cx.simulate_keystrokes("tab");
            let covered = cx.update(|window, cx| {
                let focus = shell.read(cx).page_focus(page, cx);
                focus.contains_focused(window, cx)
            });
            assert!(!covered, "the keyboard is on {page:?}");
        }
        click(cx, "power");
    }
    click(cx, "volume-spotify.88");
    assert_eq!(playing(cx), was);
    // The daemon can be started from here.
    click(cx, "rail-setup");
    assert!(shown(cx, "page-setup") && !shown(cx, "reconnecting"));

    click(cx, "rail-mixer");
    feed(&app, DaemonEvent::Disconnected, cx);
    assert!(shown(cx, "disconnected") && !shown(cx, "reconnecting"));
    feed(&app, DaemonEvent::State(Box::new(demo::state())), cx);
    assert!(shown(cx, "page-mixer") && !shown(cx, "disconnected"));
    assert!(page_has_focus(&shell, Page::Mixer, cx));
    click(cx, "volume-spotify.88");
    assert_ne!(playing(cx), was);
}

#[gpui::test]
fn tab_goes_from_the_top_bar_over_the_rail_to_the_page(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let on_page = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let page = shell.read(cx).body_focus(cx);
            page.contains_focused(window, cx)
        })
    };
    // The page has the keyboard for its shortcuts, and still the first stop is the power.
    assert!(on_page(cx));
    let was = cx.read(|cx| app.model(cx).state().is_some_and(|state| state.enabled));
    cx.simulate_keystrokes("tab");
    press(cx, "space");
    let is = cx.read(|cx| app.model(cx).state().is_some_and(|state| state.enabled));
    assert_ne!(is, was);
    let mut stops = 1;
    while !on_page(cx) {
        cx.simulate_keystrokes("tab");
        stops += 1;
        assert!(stops < 40, "the page is never reached");
    }
    // One back is the end of the rail.
    cx.simulate_keystrokes("shift-tab");
    press(cx, "enter");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Setup);
}

#[gpui::test]
fn shift_tab_starts_at_the_end_and_a_page_shortcut_starts_in_the_page(cx: &mut TestAppContext) {
    let (_app, shell, cx) = shell(cx, Session::sample());
    let on_page = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let page = shell.read(cx).body_focus(cx);
            page.contains_focused(window, cx) && !page.is_focused(window)
        })
    };
    cx.simulate_keystrokes("shift-tab");
    assert!(on_page(cx));
    cx.simulate_keystrokes(with_modifier!("2"));
    cx.simulate_keystrokes("tab");
    assert!(on_page(cx));
}

#[gpui::test]
fn the_bar_keeps_the_names_or_their_icons(cx: &mut TestAppContext) {
    let (_app, _shell, cx) = shell(cx, Session::sample());
    let mut at = |width: f32| {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(700.0)));
        cx.run_until_parked();
        let bar = ["preamp", "output", "mode", "history", "profile"].map(|part| bounds(cx, part));
        for pair in bar.windows(2) {
            assert!(pair[0].right() <= pair[1].left(), "overlap at {width}");
        }
        assert!(bar[4].right() <= gpui::px(width), "cut off at {width}");
        [bar[1].size.width, bar[4].size.width].map(f32::from)
    };
    // Room for ten letters or none: a box in between shows a lone ellipsis.
    let whole = |width: f32, least: f32| width >= least || width < 80.0;
    // The window buttons of the Mac take their room from the bar: 68 and a gap.
    let chrome = if cfg!(target_os = "macos") { 82.0 } else { 0.0 };
    for width in [1400.0, 1077.0, 900.0, 760.0, 720.0, 600.0] {
        let [device, profile] = at(width + chrome);
        assert!(whole(device, 169.0), "device {device} at {width}");
        assert!(whole(profile, 123.0), "profile {profile} at {width}");
        if width >= 900.0 {
            assert!(device > 160.0 && profile > 120.0, "no name at {width}");
        }
    }
}

#[gpui::test]
fn a_high_load_gets_the_warning_sign_and_a_fine_one_none(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let load = |cx: &mut VisualTestContext, dsp_load: f32| {
        let mut state = demo::state();
        state.meters.dsp_load = dsp_load;
        let event = AppEvent::Daemon(DaemonEvent::State(Box::new(state)));
        cx.update(|_, cx| app.update(cx, |session| session.apply_event(event)));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        shown(cx, "load-high")
    };
    cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Advanced)));
    cx.run_until_parked();
    assert!(!load(cx, 0.14));
    assert!(load(cx, 0.6));
    // Too much is said in the colour of a fault, like a level that clips.
    assert!(!load(cx, 0.9));
}

#[gpui::test]
fn meters_redraw_the_status_bar_only_when_it_shows_them(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    // Feeds a meter frame and says how often the bar has been drawn so far.
    let level = |cx: &mut VisualTestContext, in_peak: f32| {
        let mut state = demo::state();
        state.meters.in_peak = in_peak;
        let event = AppEvent::Daemon(DaemonEvent::State(Box::new(state)));
        cx.update(|_, cx| app.update(cx, |session| session.apply_event(event)));
        cx.run_until_parked();
        shell.read_with(cx, |shell, cx| shell.status.read(cx).draws)
    };
    // Simple mode shows the lamp only.
    let before = level(cx, 0.1);
    assert_eq!(level(cx, 0.2), before);

    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.set_mode(UiMode::Advanced);
            // A page without meters of its own, which would redraw the window.
            session.go_to(Page::Presets);
        });
    });
    cx.run_until_parked();
    let settle = |cx: &mut VisualTestContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        shell.read_with(cx, |shell, cx| shell.status.read(cx).draws)
    };
    settle(cx);
    let before = level(cx, 0.3);
    // Figures that follow at once wait for each other, and the last one is shown.
    assert_eq!(level(cx, 0.4), before);
    assert_eq!(level(cx, 0.6), before);
    assert_eq!(settle(cx), before + 1);
    settle(cx);
    assert_eq!(settle(cx), before + 1);
    assert_eq!(level(cx, 0.6), before + 1);
}

#[gpui::test]
fn the_zoom_keys_work_everywhere_and_stop_at_the_limits(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let press = |cx: &mut VisualTestContext, key: &'static str| {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        let percent = cx.read(|cx| app.model(cx).prefs().zoom.percent());
        assert_eq!(cx.read(|cx| cx.theme().scale), f32::from(percent) / 100.0);
        percent
    };
    let (larger, smaller) = (with_modifier!("="), with_modifier!("-"));
    let reset = with_modifier!("0");
    let rail = bounds(cx, "rail-mixer").size;
    assert_eq!(press(cx, larger), 110);
    assert_eq!(
        cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
            .as_deref(),
        Some("Interface size 110 %")
    );
    assert_eq!(press(cx, with_modifier!("+")), 120);
    assert!(bounds(cx, "rail-mixer").size.width > rail.width * 1.15);
    for _ in 0..12 {
        press(cx, larger);
    }
    assert_eq!(press(cx, larger), 200);
    assert_eq!(press(cx, reset), 100);
    for _ in 0..5 {
        press(cx, smaller);
    }
    assert_eq!(press(cx, smaller), 70);
    assert_eq!(press(cx, reset), 100);

    // In a dialog, which grows too, and while typing a name in one.
    shell.update_in(cx, |shell, window, cx| shell.open(Opened::Help, window, cx));
    cx.run_until_parked();
    let before = bounds(cx, "dialog-help").size.width;
    assert_eq!(press(cx, smaller), 90);
    assert!(bounds(cx, "dialog-help").size.width < before * 0.92);
    cx.simulate_keystrokes("escape");
    let offered = app.clone();
    cx.update(|window, cx| super::save::ask_for_name(&offered, window, cx));
    cx.run_until_parked();
    assert!(shown(cx, "profile-name"));
    assert_eq!(press(cx, larger), 100);
    assert_eq!(press(cx, larger), 110);
    assert_eq!(press(cx, reset), 100);
}

actions!(shell_tests, [Probe]);

#[gpui::test]
fn page_shortcuts_work_while_their_page_is_on_screen(cx: &mut TestAppContext) {
    let (_app, _shell, cx) = shell(cx, Session::sample());
    let count = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new("x", Probe, Some("Equalize && !TextInput"))]);
        let count = Rc::clone(&count);
        cx.on_action(move |_: &Probe, _| count.set(count.get() + 1));
    });
    let reaches_page = |cx: &mut VisualTestContext| {
        let before = count.get();
        cx.simulate_keystrokes("x");
        count.get() > before
    };

    assert!(reaches_page(cx));
    click(cx, "rail-mixer");
    assert!(!reaches_page(cx));
    click(cx, "rail-equalize");
    assert!(reaches_page(cx));
    // A click on the bars does not take the keyboard away from the page.
    click(cx, "mode");
    assert!(reaches_page(cx));
    // A dialog does.
    click(cx, "rail-help");
    assert!(!reaches_page(cx));
    cx.simulate_keystrokes("escape");
    assert!(reaches_page(cx));
}

#[gpui::test]
fn the_keyboard_stays_in_the_dialog_when_its_control_lets_go(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
    let page = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).page());

    // The search field has the focus, and any button outside takes it away.
    for button in [MouseButton::Right, MouseButton::Middle, MouseButton::Left] {
        shell.update_in(cx, |shell, window, cx| {
            shell.open(Opened::ManageTargets, window, cx);
        });
        cx.run_until_parked();
        let scrim = point(gpui::px(5.0), gpui::px(5.0));
        cx.simulate_mouse_down(scrim, button, Modifiers::none());
        cx.simulate_mouse_up(scrim, button, Modifiers::none());
        cx.simulate_keystrokes(with_modifier!("3"));
        assert_eq!(page(cx), Page::Equalize, "{button:?}: a page shortcut ran");
        cx.simulate_keystrokes("escape");
        assert_eq!(dialogs(cx), 0, "{button:?}: Escape did not close");
        assert!(page_has_focus(&shell, Page::Equalize, cx));
    }

    // The focused control is gone at the next draw.
    let gone = Rc::new(Cell::new(false));
    cx.update(|window, cx| {
        let content = cx.new(|cx| Vanishing {
            focus: cx.focus_handle(),
            gone: Rc::clone(&gone),
        });
        let focus = content.read(cx).focus.clone();
        dialog::open(Dialog::new("Rows").content(content), window, cx);
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    gone.set(true);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_keystrokes(with_modifier!("3"));
    assert_eq!(page(cx), Page::Equalize);
    cx.simulate_keystrokes("escape");
    assert_eq!(dialogs(cx), 0);
}

/// A dialog body whose only control can be taken away.
struct Vanishing {
    focus: FocusHandle,
    gone: Rc<Cell<bool>>,
}

impl Render for Vanishing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().when(!self.gone.get(), |body| {
            body.child(div().track_focus(&self.focus).child("row"))
        })
    }
}

#[gpui::test]
fn undo_is_not_for_a_text_field(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let on = |cx: &mut VisualTestContext| {
        cx.read(|cx| app.model(cx).state().is_some_and(|state| state.enabled))
    };
    let was = on(cx);
    click(cx, "power");
    click(cx, "rail-presets");
    click(cx, "save-current");
    assert!(shown(cx, "save-field"));
    cx.simulate_keystrokes(with_modifier!("z"));
    assert_eq!(on(cx), !was, "undo ran while typing");

    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes(with_modifier!("z"));
    assert_eq!(on(cx), was);
    click(cx, "save-current");
    cx.simulate_keystrokes(with_modifier!("y"));
    cx.simulate_keystrokes(with_modifier!("shift-z"));
    assert_eq!(on(cx), was, "redo ran while typing");
}

#[gpui::test]
fn a_held_enter_never_answers_the_dialog_it_opened(cx: &mut TestAppContext) {
    let (_app, shell, cx) = shell(cx, Session::sample());
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
    let saved = Rc::new(Cell::new(0));
    cx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new("f9", Probe, None)]);
        let saved = Rc::clone(&saved);
        cx.on_action(move |_: &Probe, cx| {
            let saved = Rc::clone(&saved);
            cx.defer(move |cx| {
                let window = cx.windows().first().copied().unwrap();
                window
                    .update(cx, |_, window, cx| {
                        let save = DialogAction::confirm("Save")
                            .on_click(move |_, _| saved.set(saved.get() + 1));
                        dialog::open(Dialog::new("Save?").action(save), window, cx);
                    })
                    .unwrap();
            });
        });
    });
    // Enter goes down on the page, the dialog opens meanwhile, and the key repeats. X11
    // reports a repeat as one more press.
    cx.simulate_keystrokes("enter f9 enter enter");
    assert_eq!((dialogs(cx), saved.get()), (1, 0));
    // Let go and pressed again, it is an answer.
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("keystroke"),
    });
    assert_eq!((dialogs(cx), saved.get()), (1, 0));
    press(cx, "enter");
    assert_eq!((dialogs(cx), saved.get()), (0, 1));

    // Wayland marks a repeat.
    cx.simulate_keystrokes("f9");
    cx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("enter").expect("keystroke"),
        is_held: true,
        prefer_character_input: false,
    });
    assert_eq!((dialogs(cx), saved.get()), (1, 1));
}

#[gpui::test]
fn a_sound_from_before_the_start_is_saved_over_the_profile_only_when_asked(
    cx: &mut TestAppContext,
) {
    let (app, shell, cx) = shell(cx, Session::offline());
    let feed = |cx: &mut VisualTestContext, event: DaemonEvent| {
        cx.update(|_, cx| app.update(cx, |s| s.apply_event(AppEvent::Daemon(event))));
        cx.run_until_parked();
    };
    let mut state = demo::state();
    state.preamp_db = -3.0;
    feed(cx, DaemonEvent::State(Box::new(state)));
    let profiles = DaemonEvent::Profiles {
        names: demo::profiles(),
        saved: Some(demo::saved()),
    };
    feed(cx, profiles);
    let save = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes(with_modifier!("s"));
        cx.run_until_parked();
        let saves = cx.update(|_, cx| app.update(cx, Session::sent_saves));
        let dialogs = cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
        (saves.len(), dialogs)
    };
    assert_eq!(save(cx), (0, 1));
    // Enter is no yes.
    press(cx, "enter");
    cx.simulate_keystrokes("escape");
    assert_eq!(save(cx), (0, 1));
    cx.simulate_keystrokes("tab tab");
    press(cx, "enter");
    cx.run_until_parked();
    let mut sent = cx.update(|_, cx| app.update(cx, Session::sent_saves));
    let (op, revision) = sent.pop().expect("saved on yes");
    let result = Ok(OpOutput::Done);
    feed(
        cx,
        DaemonEvent::OpDone {
            op,
            revision,
            result,
        },
    );
    assert_eq!(
        save(cx),
        (1, 0),
        "saved once, it is the profile's own sound"
    );
}

#[gpui::test]
fn save_and_quit_waits_for_a_name(cx: &mut TestAppContext) {
    let (app, _shell, cx) = shell(cx, Session::sample());
    let said = |cx: &mut VisualTestContext| {
        cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
    };
    click(cx, "power");
    assert!(!cx.simulate_close());
    cx.simulate_keystrokes("backspace");
    press(cx, "enter");
    cx.run_until_parked();
    assert!(shown(cx, "profile-name"));
    assert_eq!(said(cx), None, "it asked the model without a name");
    cx.simulate_input("Evening");
    press(cx, "enter");
    cx.run_until_parked();
    // The sample session refuses, which shows that the model was asked.
    assert_eq!(
        said(cx).as_deref(),
        Some("Demo mode: nothing is saved or loaded")
    );
}

#[gpui::test]
fn closing_asks_about_unsaved_changes_left_in_the_other_slot(cx: &mut TestAppContext) {
    let (app, shell, cx) = connected(cx);
    let feed = |cx: &mut VisualTestContext, event: DaemonEvent| {
        cx.update(|_, cx| {
            app.update(cx, |session| session.apply_event(AppEvent::Daemon(event)));
        });
        cx.run_until_parked();
    };
    // The daemon does what was asked of it and plays `sound` then.
    let serve = |cx: &mut VisualTestContext, sound: DaemonState| {
        loop {
            let ops = cx.update(|_, cx| app.update(cx, Session::sent_ops));
            if ops.is_empty() {
                break;
            }
            for (op, revision) in ops {
                let result = Ok(OpOutput::Done);
                feed(
                    cx,
                    DaemonEvent::OpDone {
                        op,
                        revision,
                        result,
                    },
                );
            }
        }
        feed(cx, DaemonEvent::State(Box::new(sound)));
    };
    let act = |cx: &mut VisualTestContext, act: fn(&mut Model) -> Action| {
        let action = cx.update(|_, cx| app.update(cx, |session| act(&mut session.model)));
        assert_eq!(action, Action::Started);
    };
    let dialogs =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).open_dialogs());
    feed(
        cx,
        DaemonEvent::Profiles {
            names: demo::profiles(),
            saved: Some(demo::saved()),
        },
    );

    // B keeps the saved sound, A gets an edit and is left for B.
    act(cx, Model::store_in_other_slot);
    serve(cx, demo::state());
    let edited = DaemonState {
        preamp_db: -2.0,
        ..demo::state()
    };
    cx.update(|_, cx| app.update(cx, |session| session.model.set_preamp(-2.0)));
    serve(cx, edited);
    act(cx, |model| model.switch_slot(AbSlot::B));
    serve(cx, demo::state());
    assert!(!cx.read(|cx| app.model(cx).is_dirty()));

    // There is nothing here to save under a name: the question is about A.
    assert!(!cx.simulate_close());
    cx.run_until_parked();
    assert!(dialogs(cx) == 1 && !shown(cx, "profile-name"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(dialogs(cx), 0);
    // Its yes goes to A and keeps the window.
    assert!(!cx.simulate_close());
    cx.run_until_parked();
    press(cx, "enter");
    cx.run_until_parked();
    let asked = cx.update(|_, cx| app.update(cx, Session::sent_ops));
    assert!(matches!(
        asked.as_slice(),
        [
            (
                Op::StoreSlot {
                    slot: AbSlot::B,
                    ..
                },
                _
            ),
            ..
        ]
    ));
    assert_eq!(dialogs(cx), 0);
}

#[gpui::test]
fn a_newer_result_takes_the_error_toast_away(cx: &mut TestAppContext) {
    let (app, shell, cx) = shell(cx, Session::sample());
    let toasts =
        |cx: &mut VisualTestContext| cx.read(|cx| shell.read(cx).dialogs.read(cx).toasts());
    cx.update(|_, cx| app.update(cx, |s| s.model.say_error("Enter a profile name")));
    cx.run_until_parked();
    assert_eq!(toasts(cx), 1);
    cx.update(|_, cx| app.update(cx, |s| s.model.say("Saved \u{201c}Evening\u{201d}")));
    cx.run_until_parked();
    assert_eq!(toasts(cx), 0);
}
