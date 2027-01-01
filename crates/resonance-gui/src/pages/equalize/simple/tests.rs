//! The Simple page in a headless test window, on the sample session (no threads).

use gpui::{
    Entity, Modifiers, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    px, size,
};
use resonance_ipc::Command;
use resonance_reference::download::{Catalog, DlEvent, ModelEntry};

use super::by_ear::{over_columns, tone_label};
use super::for_me::{HeroNote, tune_error_text};
use super::{Simple, Sound, chain_print, curve_x};
use crate::app::AppHandle;
use crate::model::actions::Switch;
use crate::model::demo;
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
use crate::theme::{ActiveTheme, ControlSize, Tokens};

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

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

fn tokens(cx: &mut VisualTestContext) -> Tokens {
    cx.read(|cx| cx.theme().clone())
}

fn show_tab(app: &AppHandle, tab: TuneTab, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.model.update_prefs(|prefs| prefs.tune_tab = tab);
        });
    });
    cx.run_until_parked();
}

/// A click on one half of a switch of two.
fn click_half(cx: &mut VisualTestContext, selector: &'static str, half: usize) {
    let switch = bounds(cx, selector);
    let part = (half as f32).mul_add(0.5, 0.25);
    let at = point(switch.left() + switch.size.width * part, switch.center().y);
    cx.simulate_click(at, Modifiers::none());
}

fn close(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(0.51)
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
fn a_list_that_did_not_come_is_not_a_model_that_is_missing(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    click(cx, "headphone-search");
    cx.simulate_input("acme");
    assert!(shown(cx, "suggestions") && shown(cx, "list-not-loaded"));
    hear_catalogue(&app, &["Nova Open 7"], cx);
    assert!(shown(cx, "suggestions") && !shown(cx, "list-not-loaded"));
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
    // Rows of the panel beside the sliders, and chips under them in a narrow window.
    for (width, height) in [(1240.0, 760.0), (900.0, 600.0)] {
        resize(cx, width, height);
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
}

#[gpui::test]
fn the_starting_points_stand_beside_the_sliders_or_under_them(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ByEar);
    let t = tokens(cx);
    resize(cx, 1240.0, 760.0);
    let (panel, sliders) = (bounds(cx, "simple-panel"), bounds(cx, "tone-curve"));
    assert_eq!(panel.size.width, t.size.panel_w);
    assert_eq!(panel.left() - sliders.right(), t.space.gutter);
    let rows =
        [0, 1, 2, 3].map(|row| bounds(cx, ["start-0", "start-1", "start-2", "start-3"][row]));
    for pair in rows.windows(2) {
        assert_eq!(pair[0].left(), panel.left());
        assert_eq!(pair[1].top(), pair[0].bottom(), "rows, one under the other");
    }

    resize(cx, 900.0, 600.0);
    assert!(!shown(cx, "simple-panel"));
    let names = bounds(cx, "tone-name-0");
    let chips = [bounds(cx, "start-0"), bounds(cx, "start-3")];
    assert!(chips[0].top() > names.bottom() && chips[0].right() < chips[1].left());
    assert_eq!(chips[0].center().y, chips[1].center().y, "chips in one row");
}

#[gpui::test]
fn every_slider_stands_under_its_part_of_the_curve_in_the_window(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ByEar);
    let t = tokens(cx);
    for (width, height) in [(900.0, 600.0), (1240.0, 760.0), (1920.0, 1040.0)] {
        resize(cx, width, height);
        let curve = bounds(cx, "tone-curve");
        let buttons = [
            "tone-up-0",
            "tone-up-1",
            "tone-up-2",
            "tone-up-3",
            "tone-up-4",
            "tone-up-5",
            "tone-up-6",
            "tone-up-7",
        ];
        for (index, button) in buttons.into_iter().enumerate() {
            let middle = curve.left() + curve.size.width * ((index as f32 + 0.5) / 8.0);
            let at = bounds(cx, button).center().x;
            assert!(
                close(at, middle),
                "slider {index} at {width}: {at} for {middle}"
            );
        }
    }
    // The block stops growing, and stands in the middle together with the panel.
    let (curve, panel) = (bounds(cx, "tone-curve"), bounds(cx, "simple-panel"));
    assert!(curve.size.width < px(1920.0) - t.size.panel_w - t.space.gutter - t.space.page * 2.0);
    assert!(close(curve.left(), px(1920.0) - panel.right()));
}

#[gpui::test]
fn the_curve_waits_for_the_tracks_and_takes_what_they_leave(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ByEar);
    let t = tokens(cx);
    let curve = |cx: &mut VisualTestContext| bounds(cx, "tone-curve").size.height;
    // The slider between its two buttons, less the knob that reaches past both ends.
    let track = |cx: &mut VisualTestContext| {
        let between = bounds(cx, "tone-down-0").top() - bounds(cx, "tone-up-0").bottom();
        between - t.space.s6 * 2.0 - t.size.vknob
    };

    // Short tracks: the curve keeps to its least.
    resize(cx, 900.0, 580.0);
    assert_eq!(curve(cx), t.size.simple_tone_plot);
    assert!(track(cx) >= t.size.vtrack_h && track(cx) < px(200.0));

    // More height goes to both, half and half.
    resize(cx, 1240.0, 700.0);
    let (curve_before, track_before) = (curve(cx), track(cx));
    assert!(curve_before > t.size.simple_tone_plot && track_before > px(200.0));
    resize(cx, 1240.0, 760.0);
    assert!(close(curve(cx) - curve_before, px(30.0)) && close(track(cx) - track_before, px(30.0)));

    // The tracks end at their longest; the rest is the curve's.
    resize(cx, 1240.0, 1200.0);
    let curve_before = curve(cx);
    assert!(close(track(cx), t.size.vtrack_max_h));
    resize(cx, 1240.0, 1300.0);
    assert!(close(track(cx), t.size.vtrack_max_h) && close(curve(cx) - curve_before, px(100.0)));
}

#[gpui::test]
fn headphones_or_speakers_is_one_switch(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ForMe);
    assert!(shown(cx, "headphone-search") && !shown(cx, "speakers-help"));
    click_half(cx, "listening-on", 1);
    assert!(shown(cx, "speakers-help") && !shown(cx, "headphone-search"));
    // Speakers are tuned by the test, which stays where it was.
    assert!(shown(cx, "test-start"));
    click_half(cx, "listening-on", 0);
    assert!(shown(cx, "headphone-search") && !shown(cx, "speakers-help"));
}

#[gpui::test]
fn the_curve_and_the_panel_keep_their_places_between_tabs_and_modes(cx: &mut TestAppContext) {
    let mut session = sample(TuneTab::ForMe);
    session.set_mode(UiMode::Advanced);
    let (app, _, cx) = testing::open(cx, session, Equalize::new);
    let t = tokens(cx);
    // (Wider still, the sliders stop growing and stand in the middle: another test.)
    for (width, height) in [(1240.0, 760.0), (1440.0, 900.0)] {
        cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Advanced)));
        resize(cx, width, height);
        let graph = bounds(cx, "equalize-graph");
        let panel = graph.right() + t.space.gutter;

        cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Simple)));
        show_tab(&app, TuneTab::ForMe, cx);
        let hero = bounds(cx, "hero-curve");
        assert_eq!((hero.origin, hero.right()), (graph.origin, graph.right()));
        assert_eq!(bounds(cx, "simple-panel").left(), panel);
        assert_eq!(bounds(cx, "simple-panel").size.width, t.size.panel_w);

        show_tab(&app, TuneTab::ByEar, cx);
        let tone = bounds(cx, "tone-curve");
        assert_eq!((tone.origin, tone.right()), (graph.origin, graph.right()));
        assert_eq!(bounds(cx, "simple-panel").left(), panel);
    }
}

#[gpui::test]
fn the_top_row_is_one_line_and_cuts_a_long_name_before_the_button(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    cx.update(|_, cx| {
        app.update(cx, |session| {
            let long = "n".repeat(200);
            session.apply_event(AppEvent::Daemon(DaemonEvent::Profiles {
                names: vec![long.clone()],
                saved: None,
            }));
            let mut state = demo::state();
            state.current_preset = Some(long);
            session.connect(state);
        });
    });
    let t = tokens(cx);
    for (width, height) in [(720.0, 480.0), (1240.0, 760.0)] {
        resize(cx, width, height);
        let (tabs, name, effects) = (
            bounds(cx, "tune-tabs"),
            bounds(cx, "sounding-like"),
            bounds(cx, "to-effects"),
        );
        assert_eq!(tabs.size.height, ControlSize::H32.height(&t));
        assert_eq!(
            (tabs.top(), tabs.bottom()),
            (effects.top(), effects.bottom())
        );
        assert!(name.left() > tabs.right() && name.right() < effects.left());
        assert!(name.size.width > px(100.0));
        assert!(
            close(px(width) - effects.right(), tabs.left()),
            "the same margin at both ends"
        );
    }
}

#[gpui::test]
fn a_narrow_window_scrolls_until_the_whole_list_is_in_sight(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let names: Vec<String> = (1..=9).map(|number| format!("Acme {number}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    hear_catalogue(&app, &names, cx);
    click(cx, "headphone-search");
    // Every letter typed after Escape opens the list again.
    let sizes = [(720.0, 480.0), (900.0, 600.0), (1100.0, 480.0)];
    for ((width, height), typed) in sizes.into_iter().zip(["ac", "m", "e"]) {
        resize(cx, width, height);
        cx.simulate_input(typed);
        cx.run_until_parked();
        let (page, list, field) = (
            bounds(cx, "equalize-simple"),
            bounds(cx, "suggestions"),
            bounds(cx, "headphone-search"),
        );
        assert!(
            list.bottom() <= page.bottom() && field.top() >= bounds(cx, "tune-tabs").bottom(),
            "{width} x {height}: the list {list:?} in the page {page:?}"
        );
        assert!(shown(cx, "suggestion-5") && shown(cx, "more-suggestions"));
        press(cx, "escape");
        assert!(!shown(cx, "suggestions"));
    }
}

#[gpui::test]
fn the_listening_test_runs_through_its_three_states(cx: &mut TestAppContext) {
    let (app, _, cx) = open(cx, TuneTab::ForMe);
    let before = cx.read(|cx| app.read(cx).tone());
    let playing = |cx: &mut VisualTestContext| cx.read(|cx| app.read(cx).playing());

    assert!(shown(cx, "hero-caption"));
    click(cx, "test-start");
    assert_eq!(
        round(&app, cx),
        Some(TestProgress::Round { round: 1, total: 8 })
    );
    assert!(shown(cx, "answer-a") && shown(cx, "answer-b") && !shown(cx, "test-start"));
    assert_eq!(playing(cx), Some(Variant::A));
    // The curve is the sound from before now: nothing beside it may say "right now".
    assert!(shown(cx, "hero-note") && !shown(cx, "hero-caption"));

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
    assert!(!shown(cx, "hero-caption"), "the result is not kept yet");
    // The main action first, on a line of its own; the other two under it.
    let (keep, again) = (bounds(cx, "test-use"), bounds(cx, "test-redo"));
    assert_eq!(keep.size.height, ControlSize::H36.height(&tokens(cx)));
    assert!(keep.bottom() <= again.top() && again.right() <= bounds(cx, "test-discard").left());

    let result = cx.read(|cx| app.read(cx).listening_test().unwrap().result());
    assert_ne!(result, before);
    click(cx, "test-use");
    assert_eq!(round(&app, cx), None);
    assert!(shown(cx, "test-start") && shown(cx, "hero-caption"));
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
    // One line under the top row, as high as a control, with the way out at its end.
    let (notice, way_out) = (bounds(cx, "simple-notice"), bounds(cx, "switch-on"));
    assert_eq!(notice.size.height, ControlSize::H32.height(&tokens(cx)));
    assert!(notice.top() > bounds(cx, "tune-tabs").bottom() && notice.contains(&way_out.center()));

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
fn the_curve_takes_the_height_the_steps_leave(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx, TuneTab::ForMe);
    let t = tokens(cx);
    let least = t.scaled(px(120.0));
    let curve = |cx: &mut VisualTestContext| bounds(cx, "hero-curve");

    // Beside the panel: from under the top row down to its line, which ends level with the
    // import line at the lower margin of the page. No empty half below.
    for (width, height) in [(1240.0, 760.0), (1681.0, 1432.0)] {
        resize(cx, width, height);
        let (page, line) = (bounds(cx, "equalize-simple"), bounds(cx, "hero-note"));
        assert_eq!(
            curve(cx).top(),
            bounds(cx, "tune-tabs").bottom() + t.space.s12
        );
        assert_eq!(line.top(), curve(cx).bottom() + t.space.s8);
        assert_eq!(line.bottom(), page.bottom() - t.space.page);
        assert_eq!(bounds(cx, "import-line").bottom(), line.bottom());
        // All the width the panel leaves, too.
        let panel = bounds(cx, "simple-panel");
        assert_eq!(curve(cx).left(), page.left() + t.space.page);
        assert_eq!(panel.left() - curve(cx).right(), t.space.gutter);
        assert_eq!(panel.right(), page.right() - t.space.page);
    }

    // A narrow window with height to spare: the steps under the curve, side by side, and
    // the import line still at the lower margin.
    resize(cx, 900.0, 900.0);
    let (page, steps) = (bounds(cx, "equalize-simple"), bounds(cx, "test-start"));
    assert!(!shown(cx, "simple-panel") && curve(cx).size.height > least * 2.0);
    assert_eq!(
        curve(cx).size.width,
        page.size.width - t.space.page_compact * 2.0
    );
    assert!(steps.top() > bounds(cx, "hero-note").bottom());
    assert!(
        steps.left() > bounds(cx, "headphone-search").right(),
        "side by side"
    );
    assert_eq!(
        bounds(cx, "import-line").bottom(),
        page.bottom() - t.space.page_compact
    );

    // Where the steps need the height themselves, the curve keeps its least and the page
    // scrolls; at the narrowest the steps stand one under the other.
    for (width, height) in [(900.0, 480.0), (720.0, 480.0)] {
        resize(cx, width, height);
        assert_eq!(curve(cx).size.height, least, "{width} x {height}");
    }
    assert!(bounds(cx, "test-start").left() < bounds(cx, "headphone-search").right());
}
