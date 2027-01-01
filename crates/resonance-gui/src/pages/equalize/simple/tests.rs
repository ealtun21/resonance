//! The Simple page in a headless test window, on the sample session (no threads).

use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use resonance_ipc::Command;
use resonance_reference::download::{Catalog, DlEvent, ModelEntry};

use super::by_ear::{over_columns, tone_label};
use super::for_me::{HeroNote, tune_error_text};
use super::{Simple, Sound, chain_print, curve_x};
use crate::app::AppHandle;
use crate::model::actions::Switch;
use crate::model::event::AppEvent;
use crate::model::prefs::{Page, TuneTab, Tuned, UiMode};
use crate::model::reference::{OtherEntries, RefError, RefEvent, TuneError};
use crate::model::session::Session;
use crate::model::tone::{
    self, EditPhase, ListeningTest, StartingPoint, Step, TestProgress, ToneSlot, Variant,
};
use crate::model::worker::DaemonEvent;
use crate::pages::equalize::Equalize;
use crate::shell::Shell;
use crate::testing::{self, bounds, click, press, shown};
use crate::theme::ActiveTheme;

fn sample(tab: TuneTab) -> Session {
    let mut session = Session::sample();
    session.set_mode(UiMode::Simple);
    session.model.update_prefs(|prefs| prefs.tune_tab = tab);
    session
}

fn open(
    cx: &mut TestAppContext,
    tab: TuneTab,
) -> (AppHandle, Entity<Simple>, &mut VisualTestContext) {
    testing::open(cx, sample(tab), Simple::new)
}

fn round(app: &AppHandle, cx: &mut VisualTestContext) -> Option<TestProgress> {
    cx.read(|cx| app.read(cx).listening_test().map(ListeningTest::progress))
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
}

// ── Pure parts ───────────────────────────────────────────────────────────────

#[test]
fn the_print_of_a_tune_ignores_the_tone_sliders() {
    let mut session = Session::sample();
    let print = |session: &Session| chain_print(&session.model.state().unwrap().bands);
    let tuned = print(&session);
    session.set_tone(ToneSlot::Bass, 3.0, EditPhase::Commit);
    session.use_starting_point(StartingPoint::Bright);
    assert_eq!(print(&session), tuned);
    session.model.set_band_gain(0, 1.25);
    assert_ne!(print(&session), tuned);
}

#[test]
fn the_hero_line_says_the_most_pressing_thing() {
    let asking = Some(TestProgress::Round { round: 2, total: 8 });
    let note = HeroNote::of;
    assert_eq!(
        note(Sound::Offline, asking, Some("HD 600"), 4),
        HeroNote::Offline
    );
    assert_eq!(note(Sound::SwitchedOff, asking, None, 4), HeroNote::Testing);
    assert_eq!(
        note(Sound::Ready, Some(TestProgress::Finished), None, 4),
        HeroNote::TestResult
    );
    assert_eq!(
        note(Sound::SwitchedOff, None, Some("HD 600"), 4),
        HeroNote::SwitchedOff
    );
    assert_eq!(
        note(Sound::Ready, None, Some("HD 600"), 4),
        HeroNote::Tuned("HD 600")
    );
    assert_eq!(note(Sound::Ready, None, None, 0), HeroNote::Flat);
    assert_eq!(
        HeroNote::Tuned("HD 600").text(),
        "Tuned for HD 600 · matched from measurement"
    );
    assert_eq!(HeroNote::Custom(1).text(), "Custom tuning · 1 adjustment");
    assert_eq!(HeroNote::Custom(7).text(), "Custom tuning · 7 adjustments");
}

#[test]
fn a_failed_tune_is_told_in_plain_words() {
    let no_match = TuneError::NoMatch {
        query: "hd 9000".into(),
    };
    let text = tune_error_text(&no_match);
    assert!(text.contains("“hd 9000”") && text.contains("AutoEq / squig.link"));
    let download = |others| {
        tune_error_text(&TuneError::Download {
            model: "Sennheiser HD600".into(),
            detail: "fetch failed: Harpo has no file for this entry".into(),
            others,
        })
    };
    let text = download(OtherEntries::Listed);
    assert!(text.contains("could not be fetched: Harpo has no file for this entry."));
    assert!(text.contains("Pick another entry") && !text.contains("fetch failed"));
    let text = download(OtherEntries::NotListed);
    assert!(!text.contains("another entry") && text.contains("listening test"));
    let engine = TuneError::Reference(RefError::NotConnected);
    assert!(tune_error_text(&engine).contains("sound engine"));
}

#[test]
fn tone_values_read_like_the_mockup() {
    assert_eq!(tone_label(0.0), "0 dB");
    assert_eq!(tone_label(-0.0), "0 dB");
    assert_eq!(tone_label(2.0), "+2 dB");
    assert_eq!(tone_label(-1.0), "\u{2212}1 dB");
    assert_eq!(tone_label(-1.5), "\u{2212}1.5 dB");
}

#[test]
fn every_slider_sits_under_its_part_of_the_curve() {
    for (index, slot) in ToneSlot::ALL.into_iter().enumerate() {
        let middle = (index as f32 + 0.5) / 8.0;
        assert!((over_columns(curve_x(slot.freq())) - middle).abs() < 1e-5);
    }
    assert!(over_columns(0.0).abs() < 1e-6 && (over_columns(1.0) - 1.0).abs() < 1e-6);
    let xs: Vec<f32> = (0..=100).map(|i| over_columns(i as f32 / 100.0)).collect();
    assert!(xs.windows(2).all(|pair| pair[0] <= pair[1]));
}

// ── The page ─────────────────────────────────────────────────────────────────

#[gpui::test]
fn the_tabs_switch_and_are_remembered(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    assert!(shown(cx, "hero-note") && shown(cx, "test-start") && !shown(cx, "tone-up-0"));

    let tabs = bounds(cx, "tune-tabs");
    let segment = |part: f32| point(tabs.left() + tabs.size.width * part, tabs.center().y);
    cx.simulate_click(segment(0.75), Modifiers::none());
    assert_eq!(cx.read(|cx| app.model(cx).prefs().tune_tab), TuneTab::ByEar);
    assert!(shown(cx, "tone-up-0") && !shown(cx, "hero-note"));

    cx.simulate_click(segment(0.25), Modifiers::none());
    assert_eq!(cx.read(|cx| app.model(cx).prefs().tune_tab), TuneTab::ForMe);
    assert!(shown(cx, "hero-note"));
}

/// The catalogue arrives with `names` in it.
fn hear_catalogue(app: &AppHandle, names: &[&str], cx: &mut VisualTestContext) {
    let model = |name: &&str| ModelEntry {
        source: "Lab".to_owned(),
        display: (*name).to_owned(),
        file: (*name).to_owned(),
        base_url: "https://example.invalid/".to_owned(),
        kind: "Headphones".to_owned(),
    };
    let catalogue = Catalog {
        models: names.iter().map(model).collect(),
        ..Catalog::default()
    };
    cx.update(|_, cx| {
        app.update(cx, |session| {
            let event = RefEvent::Download(DlEvent::Catalog(catalogue));
            session.apply_event(AppEvent::Reference(event));
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_cancelled_tune_leaves_no_name_in_the_search_field(cx: &mut TestAppContext) {
    let mut session = sample(TuneTab::ForMe);
    let _requests = session.reference_mut().fake_downloader();
    let (app, view, cx) = testing::open(cx, session, Simple::new);
    hear_catalogue(&app, &["Acme One"], cx);
    let text = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.search.read(cx).text().to_string())
    };
    click(cx, "headphone-search");
    cx.simulate_input("acme");
    press(cx, "enter");
    assert_eq!(text(cx), "Acme One");
    assert!(shown(cx, "tune-progress"));
    click(cx, "tune-cancel");
    assert!(!shown(cx, "tune-progress"));
    assert_eq!(text(cx), "");
}

#[gpui::test]
fn the_search_says_beforehand_that_a_pick_replaces_the_tuning(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    assert!(shown(cx, "search-help") && shown(cx, "replaces-tuning"));
    // Without a tuning there is nothing to lose.
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.connect(resonance_ipc::DaemonState {
                bands: Vec::new(),
                ..crate::model::demo::state()
            });
        });
    });
    cx.run_until_parked();
    assert!(shown(cx, "search-help") && !shown(cx, "replaces-tuning"));
}

#[gpui::test]
fn every_match_can_be_reached(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let names: Vec<String> = (1..=9).map(|number| format!("Acme {number}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    hear_catalogue(&app, &names, cx);
    click(cx, "headphone-search");
    cx.simulate_input("acme");
    assert!(shown(cx, "suggestion-5") && shown(cx, "more-suggestions"));
    let list = bounds(cx, "suggestions");
    let in_sight = |cx: &mut VisualTestContext, row: &'static str| {
        shown(cx, row) && list.contains(&bounds(cx, row).center())
    };
    assert!(in_sight(cx, "suggestion-0") && !in_sight(cx, "suggestion-8"));
    cx.simulate_keystrokes("down down down down down down down down");
    assert!(in_sight(cx, "suggestion-8") && !in_sight(cx, "suggestion-0"));
    cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(500.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
    assert!(in_sight(cx, "suggestion-0"));
    cx.simulate_input(" 3");
    assert!(shown(cx, "suggestion-0") && !shown(cx, "more-suggestions"));
}

#[gpui::test]
fn the_shortcut_buttons_lead_to_their_pages(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    click(cx, "import-preset");
    assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Presets);
}

#[gpui::test]
fn plus_and_minus_move_a_slider_by_whole_decibels(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ByEar);
    let bass = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).tone().get(ToneSlot::Bass));
    let others = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let bands = &app.model(cx).state().unwrap().bands;
            chain_print(bands)
        })
    };
    let (start, rest) = (bass(cx), others(cx));
    let up = tone::stepped(start, Step::Up);

    click(cx, "tone-up-1");
    assert!((bass(cx) - up).abs() < 1e-9);
    click(cx, "tone-up-1");
    assert!((bass(cx) - tone::stepped(up, Step::Up)).abs() < 1e-9);
    click(cx, "tone-down-1");
    assert!((bass(cx) - up).abs() < 1e-9);
    assert_eq!(others(cx), rest, "the other bands stay as they were");

    // Presses in quick succession are one undo step.
    cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
    assert!((bass(cx) - start).abs() < 1e-9);
}

#[gpui::test]
fn a_starting_point_looks_selected_while_the_values_match(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ByEar);
    click(cx, "start-1");
    let tone = cx.read(|cx| app.read(cx).tone());
    assert_eq!(StartingPoint::matching(&tone), Some(StartingPoint::Warm));
    let warm = bounds(cx, "start-1").center();
    assert!(bounds(cx, "start-selected").contains(&warm));

    click(cx, "tone-up-0");
    assert!(!shown(cx, "start-selected"));
    click(cx, "start-0");
    let flat = bounds(cx, "start-0").center();
    assert!(bounds(cx, "start-selected").contains(&flat));
}

#[gpui::test]
fn the_listening_test_runs_through_its_three_states(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let before = cx.read(|cx| app.read(cx).tone());
    let playing = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).playing());

    click(cx, "test-start");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 1, total: 8 })
    );
    assert!(shown(cx, "answer-a") && shown(cx, "answer-b") && !shown(cx, "test-start"));
    assert_eq!(playing(cx), Some(Variant::A));

    // Pointing at a card plays it; choosing it keeps it playing in the next round.
    hover(cx, "answer-b");
    assert_eq!(playing(cx), Some(Variant::B));
    click(cx, "answer-b");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 2, total: 8 })
    );
    assert_eq!(playing(cx), Some(Variant::B));
    hover(cx, "answer-a");
    assert_eq!(playing(cx), Some(Variant::A));

    click(cx, "test-same");
    for _ in 3..=8 {
        click(cx, "answer-a");
    }
    assert_eq!(round(&app, cx), Some(TestProgress::Finished));
    assert!(shown(cx, "test-summary") && shown(cx, "test-use") && !shown(cx, "answer-a"));

    let result = cx.read(|cx| app.read(cx).listening_test().unwrap().result());
    assert_ne!(result, before);
    click(cx, "test-use");
    assert_eq!(round(&app, cx), None);
    assert!(shown(cx, "test-start"));
    assert_eq!(cx.read(|cx| app.read(cx).tone()), result);

    // The whole test is one undo step.
    cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
    assert_eq!(cx.read(|cx| app.read(cx).tone()), before);
}

#[gpui::test]
fn stop_and_discard_put_the_sound_back(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let chain = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let state = app.model(cx).state().unwrap();
            (state.bands.clone(), state.preamp_db)
        })
    };
    let before = chain(cx);

    click(cx, "test-start");
    click(cx, "answer-a");
    click(cx, "test-stop");
    assert_eq!(round(&app, cx), None);
    assert_eq!(chain(cx), before);

    click(cx, "test-start");
    for _ in 1..=8 {
        click(cx, "answer-a");
    }
    click(cx, "test-redo");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 1, total: 8 })
    );
    for _ in 1..=8 {
        click(cx, "answer-b");
    }
    click(cx, "test-discard");
    assert_eq!(round(&app, cx), None);
    assert_eq!(chain(cx), before);
    assert!(!cx.read(|cx| app.model(cx).can_undo()));
}

#[gpui::test]
fn the_test_has_keys_and_ends_when_the_page_is_left(cx: &mut TestAppContext) {
    // Through the page root, which carries the key context the shortcuts need.
    let (app, _, cx) = testing::open(cx, sample(TuneTab::ForMe), Equalize::new);
    let playing = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).playing());

    click(cx, "test-start");
    cx.simulate_keystrokes("b");
    assert_eq!(playing(cx), Some(Variant::B));
    cx.simulate_keystrokes("a");
    assert_eq!(playing(cx), Some(Variant::A));
    cx.simulate_keystrokes("right");
    assert_eq!(playing(cx), Some(Variant::B));
    press(cx, "enter");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 2, total: 8 })
    );
    cx.simulate_keystrokes("s");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 3, total: 8 })
    );

    cx.update(|_, cx| {
        app.update(cx, |session| {
            session
                .model
                .update_prefs(|prefs| prefs.tune_tab = TuneTab::ByEar);
        });
    });
    cx.run_until_parked();
    assert_eq!(round(&app, cx), None, "leaving the tab stops the test");

    cx.update(|_, cx| {
        app.update(cx, |session| {
            session
                .model
                .update_prefs(|prefs| prefs.tune_tab = TuneTab::ForMe);
        });
    });
    click(cx, "test-start");
    cx.update(|_, cx| app.update(cx, |session| session.go_to(Page::Effects)));
    cx.run_until_parked();
    assert_eq!(round(&app, cx), None, "leaving the page stops the test");
}

#[gpui::test]
fn the_result_is_still_there_after_a_look_elsewhere(cx: &mut TestAppContext) {
    let (app, _, cx) = testing::open(cx, sample(TuneTab::ForMe), Equalize::new);
    let playing = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).playing());
    let change = |cx: &mut VisualTestContext, change: fn(&mut Session)| {
        cx.update(|_, cx| app.update(cx, change));
        cx.run_until_parked();
    };
    click(cx, "test-start");
    for _ in 1..=8 {
        click(cx, "answer-a");
    }
    let ways: [[fn(&mut Session); 2]; 3] = [
        [
            |session| session.go_to(Page::Effects),
            |session| session.go_to(Page::Equalize),
        ],
        [
            |session| session.set_mode(UiMode::Advanced),
            |session| session.set_mode(UiMode::Simple),
        ],
        [
            |session| {
                session
                    .model
                    .update_prefs(|prefs| prefs.tune_tab = TuneTab::ByEar);
            },
            |session| {
                session
                    .model
                    .update_prefs(|prefs| prefs.tune_tab = TuneTab::ForMe);
            },
        ],
    ];
    for [leave, back] in ways {
        change(cx, leave);
        assert_eq!(playing(cx), None, "the sound from before is back");
        change(cx, back);
        assert_eq!(round(&app, cx), Some(TestProgress::Finished));
        assert!(playing(cx).is_some() && shown(cx, "test-summary"));
    }
    click(cx, "test-use");
    assert_eq!(round(&app, cx), None);
    assert!(cx.read(|cx| app.model(cx).can_undo()));
}

#[gpui::test]
fn enter_takes_the_card_that_is_heard(cx: &mut TestAppContext) {
    let (app, _, cx) = testing::open(cx, sample(TuneTab::ForMe), Equalize::new);
    let playing = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).playing());
    let heard = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let session = app.read(cx);
            let test = session.listening_test().unwrap();
            let Command::ApplyState { bands, .. } = test.variant_state(session.playing().unwrap())
            else {
                panic!("not a whole chain");
            };
            tone::ToneValues::read(&bands)
        })
    };
    let found =
        |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).listening_test().unwrap().result());
    let marked = |cx: &mut VisualTestContext, card: &'static str| {
        let mark = bounds(cx, "enter-takes").center();
        assert!(bounds(cx, card).contains(&mark));
    };

    // The keys last named A, the pointer is on B.
    click(cx, "test-start");
    marked(cx, "answer-a");
    cx.simulate_keystrokes("b a");
    hover(cx, "answer-b");
    assert_eq!(playing(cx), Some(Variant::B));
    marked(cx, "answer-b");
    let wanted = heard(cx);
    press(cx, "enter");
    assert_eq!(found(cx), wanted);

    // The other way round, and with the focus on a button in between.
    click(cx, "test-same");
    hover(cx, "answer-b");
    cx.simulate_keystrokes("a");
    marked(cx, "answer-a");
    let wanted = heard(cx);
    press(cx, "enter");
    assert_eq!(found(cx), wanted);
}

#[gpui::test]
fn the_keyboard_alone_ends_the_test(cx: &mut TestAppContext) {
    let (app, _, cx) = testing::open(cx, sample(TuneTab::ForMe), Equalize::new);
    click(cx, "test-start");
    for _ in 1..=8 {
        press(cx, "enter");
    }
    assert_eq!(round(&app, cx), Some(TestProgress::Finished));
    press(cx, "enter");
    assert_eq!(round(&app, cx), None);
    assert!(cx.read(|cx| app.model(cx).can_undo()));
    let said = cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()));
    // The answers decide whether the preamp had to go down, which adds a sentence.
    assert!(
        said.as_deref().is_some_and(
            |said| said.starts_with("Your listening test result is now part of your sound")
        ),
        "{said:?}"
    );
}

#[gpui::test]
fn the_search_names_a_headphone_only_while_the_sound_is_tuned_for_it(cx: &mut TestAppContext) {
    let (app, view, cx) = open(cx, TuneTab::ForMe);
    let text = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| view.search.read(cx).text().to_string())
    };
    let change = |cx: &mut VisualTestContext, change: fn(&mut Session)| {
        cx.update(|_, cx| app.update(cx, change));
        cx.run_until_parked();
    };
    change(cx, |session| {
        let print = chain_print(&session.model.state().unwrap().bands);
        let model = "Acme One".to_owned();
        session
            .model
            .update_prefs(|prefs| prefs.tuned = Some(Tuned { model, print }));
    });
    assert_eq!(text(cx), "Acme One");
    change(cx, |session| session.model.set_band_gain(0, 1.25));
    assert_eq!(text(cx), "");
    change(cx, |session| session.model.undo());
    assert_eq!(text(cx), "Acme One");
}

#[gpui::test]
fn the_test_waits_while_the_sound_engine_is_off_or_away(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let power = |cx: &mut VisualTestContext, switch: Switch| {
        cx.update(|_, cx| app.update(cx, |session| session.model.set_power(switch)));
        cx.run_until_parked();
    };
    let lose_connection = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session.apply_event(AppEvent::Daemon(DaemonEvent::Reconnecting));
            });
        });
        cx.run_until_parked();
    };

    // Starting would switch the equalizer on and leave it on.
    power(cx, Switch::Off);
    click(cx, "test-start");
    assert_eq!(round(&app, cx), None);
    power(cx, Switch::On);

    click(cx, "test-start");
    click(cx, "answer-a");
    let second = Some(TestProgress::Round { round: 2, total: 8 });
    assert_eq!(round(&app, cx), second);
    lose_connection(cx);
    click(cx, "answer-b");
    click(cx, "test-same");
    cx.simulate_keystrokes("s");
    click(cx, "test-stop");
    assert_eq!(round(&app, cx), second, "nothing is answered or stopped");
}

#[gpui::test]
fn the_result_waits_while_the_connection_is_away(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    click(cx, "test-start");
    for _ in 1..=8 {
        click(cx, "answer-a");
    }
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.apply_event(AppEvent::Daemon(DaemonEvent::Reconnecting));
        });
    });
    cx.run_until_parked();
    for control in ["test-use", "test-redo", "test-discard"] {
        click(cx, control);
        assert_eq!(round(&app, cx), Some(TestProgress::Finished));
    }
}

#[gpui::test]
fn switched_off_the_tone_controls_wait_for_switch_on(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ByEar);
    assert!(!shown(cx, "simple-notice"));
    cx.update(|_, cx| app.update(cx, |session| session.model.set_power(Switch::Off)));
    cx.run_until_parked();
    assert!(shown(cx, "simple-notice"));

    let rumble =
        |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).tone().get(ToneSlot::Rumble));
    let before = rumble(cx);
    click(cx, "tone-up-0");
    click(cx, "start-3");
    assert!((rumble(cx) - before).abs() < 1e-9);

    click(cx, "switch-on");
    assert!(cx.read(|cx| app.model(cx).state().unwrap().enabled));
    assert!(!shown(cx, "simple-notice"));
    click(cx, "tone-up-0");
    assert!((rumble(cx) - tone::stepped(before, Step::Up)).abs() < 1e-9);
}

#[gpui::test]
fn without_a_daemon_the_page_explains_itself(cx: &mut TestAppContext) {
    let mut session = Session::offline();
    session.set_mode(UiMode::Simple);
    let (app, _, cx) = testing::open(cx, session, Simple::new);
    assert!(shown(cx, "simple-notice") && shown(cx, "hero-note"));
    click(cx, "test-start");
    assert_eq!(round(&app, cx), None);

    cx.update(|_, cx| {
        app.update(cx, |session| {
            session
                .model
                .update_prefs(|prefs| prefs.tune_tab = TuneTab::ByEar);
        });
    });
    cx.run_until_parked();
    click(cx, "tone-up-0");
    assert!(
        cx.read(|cx| app.read(cx).tone().get(ToneSlot::Rumble))
            .abs()
            < 1e-9
    );
}

#[gpui::test]
fn the_smallest_window_shows_the_names_of_the_tone_sliders(cx: &mut TestAppContext) {
    // In the whole frame: the bars around the page take their share of the height.
    let app = testing::app(cx, sample(TuneTab::ByEar));
    let (_shell, cx) = cx.add_window_view(|window, cx| Shell::new(app.clone(), window, cx));
    let curve = cx.read(|cx| cx.theme().size.simple_tone_plot);
    let above_the_sliders = |cx: &mut VisualTestContext| {
        bounds(cx, "tone-up-0").top() - bounds(cx, "equalize-simple").top()
    };

    cx.simulate_resize(size(px(720.0), px(480.0)));
    cx.run_until_parked();
    let page = bounds(cx, "equalize-simple");
    for name in ["tone-name-0", "tone-name-7"] {
        let name = bounds(cx, name);
        assert!(
            page.contains(&name.origin) && page.contains(&name.bottom_right()),
            "{name:?} is outside {page:?}"
        );
    }
    let without_curve = above_the_sliders(cx);

    // With room for it the curve is back.
    cx.simulate_resize(size(px(1100.0), px(760.0)));
    cx.run_until_parked();
    assert!(above_the_sliders(cx) - without_curve >= curve);
}

#[gpui::test]
fn a_tall_window_gives_its_height_to_the_curve(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ForMe);
    let (least, edge) = cx.read(|cx| {
        let t = cx.theme();
        (t.size.simple_hero_plot, t.space.card_y * 3.0)
    });
    let curve = |cx: &mut VisualTestContext| {
        bounds(cx, "hero-note").top() - bounds(cx, "tune-tabs").bottom()
    };

    cx.simulate_resize(size(px(1681.0), px(1432.0)));
    cx.run_until_parked();
    // The last card ends at the bottom of the page: no empty half below it.
    let (page, banner) = (bounds(cx, "equalize-simple"), bounds(cx, "import-preset"));
    assert!(page.bottom() - banner.bottom() < edge);
    assert!(curve(cx) > least * 4.0);

    // Where the cards need the height themselves, the curve keeps its least: what windows
    // of 900 by 700 and 720 by 480 leave the page.
    for (width, height) in [(836.0, 622.0), (656.0, 402.0)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        assert!(curve(cx) >= least && curve(cx) < least + edge);
    }
}
