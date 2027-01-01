//! The band table in a headless window on the sample session.

use gpui::{
    Bounds, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, point, px, size,
};
use resonance_ipc::{ChannelMask, DaemonState};

use super::*;
use crate::model::demo;
use crate::model::prefs::UiMode;
use crate::model::session::Session;
use crate::testing::{self, bounds, click, press, shown};

/// The table where the page puts it: in a column as wide as the panel and as high as the window.
struct Panel(Entity<BandTable>);

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .w(cx.theme().size.panel_w)
            .h_full()
            // An underline has the colour of its text: the tests read the tints from it.
            .underline()
            .child(self.0.clone())
    }
}

fn open_with(
    cx: &mut TestAppContext,
    mut session: Session,
) -> (AppHandle, Entity<BandTable>, &mut VisualTestContext) {
    session.set_mode(UiMode::Advanced);
    let (app, panel, cx) = testing::open(cx, session, |app, _, cx| {
        Panel(cx.new(|cx| BandTable::new(app, cx)))
    });
    let table = panel.read_with(cx, |panel, _| panel.0.clone());
    (app, table, cx)
}

fn open(cx: &mut TestAppContext) -> (AppHandle, Entity<BandTable>, &mut VisualTestContext) {
    open_with(cx, Session::sample())
}

fn band(app: &AppHandle, index: usize, cx: &mut VisualTestContext) -> BandState {
    cx.read(|cx| app.model(cx).state().expect("connected").bands[index].clone())
}

fn selected(app: &AppHandle, cx: &mut VisualTestContext) -> Option<usize> {
    cx.read(|cx| app.model(cx).selected_band().map(|(index, _)| index))
}

fn count(app: &AppHandle, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| app.model(cx).state().map_or(0, |state| state.bands.len()))
}

fn select(app: &AppHandle, index: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| app.update(cx, |session| session.model.select_band(index)));
    cx.run_until_parked();
}

/// The number of a row: the part of it that is no control.
fn number_of(row: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
    let row = bounds(cx, row);
    point(row.left() + px(16.0), row.center().y)
}

fn click_row(row: &'static str, cx: &mut VisualTestContext) {
    let at = number_of(row, cx);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn double_click(cx: &mut VisualTestContext, selector: &'static str) {
    let position = bounds(cx, selector).center();
    for click_count in 1..=2 {
        cx.simulate_event(gpui::MouseDownEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    cx.run_until_parked();
}

/// Whether `inner` lies in `outer`, their edges included.
fn holds(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    outer.left() <= inner.left()
        && inner.right() <= outer.right()
        && outer.top() <= inner.top()
        && inner.bottom() <= outer.bottom()
}

// ── Pure parts ─────────────────────────────────────────────────────────────

#[test]
fn steps_follow_what_the_field_shows() {
    assert!((freq_range(41.0).step() - 1.0).abs() < 1e-9);
    assert!((freq_range(1000.0).step() - 10.0).abs() < 1e-9);
    assert!((q_range(0.55).step() - 0.01).abs() < 1e-9);
    assert!((q_range(2.0).step() - 0.05).abs() < 1e-9);
    assert!((q_range(40.0).step() - 0.5).abs() < 1e-9);
}

#[test]
fn dynamics_parameters_read_back_what_they_set() {
    let mut dynamics = BandDynamics::DEFAULT;
    for (param, value) in DynamicsParam::ALL
        .into_iter()
        .zip([-42.0, 3.5, 12.0, 300.0])
    {
        param.set(&mut dynamics, value);
        assert!((param.get(&dynamics) - value).abs() < 1e-9, "{param:?}");
    }
    assert_eq!(
        dynamics,
        BandDynamics {
            threshold_db: -42.0,
            range_db: 3.5,
            attack_ms: 12.0,
            release_ms: 300.0,
        }
    );
}

#[test]
fn solo_and_listen_have_their_own_icons() {
    assert_ne!(
        audition_icon(AuditionMode::Solo),
        audition_icon(AuditionMode::Listen)
    );
}

#[test]
fn every_figure_has_room_in_its_column() {
    assert_eq!(
        (q_text(0.71), q_text(12.5)),
        ("0.71".into(), "12.50".into())
    );
    // Every value there can be has room in its column.
    for hz in [*FREQ_HZ.start(), 999.4, 1000.0, 14_216.0, *FREQ_HZ.end()] {
        let text = format::freq(hz);
        assert!(text.chars().count() <= usize::from(FREQ_CHARS), "{text}");
    }
    for db in [*GAIN_DB.start(), -0.04, 4.7, *GAIN_DB.end()] {
        let text = format::gain(db);
        assert!(text.chars().count() <= usize::from(GAIN_CHARS), "{text}");
    }
    for q in [*Q.start(), 0.71, 9.99, 10.0, *Q.end()] {
        let text = q_text(q);
        assert!(text.chars().count() <= usize::from(Q_CHARS), "{text}");
    }
}

#[test]
fn the_columns_leave_the_type_its_name_in_the_panel() {
    let t = Tokens::default();
    let columns = Columns::of(&t);
    let taken = columns.number + columns.switch + columns.freq + columns.gain + columns.q;
    let between = t.space.s4 * 5.0 + t.space.s12 * 2.0;
    // "High Shelf" and its caret need about this much.
    assert!(t.size.panel_w - taken - between >= px(104.0));
}

// ── In a window ────────────────────────────────────────────────────────────

#[gpui::test]
fn a_typed_frequency_is_one_undo_step_and_escape_drops_it(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let before = band(&app, 0, cx).freq;
    double_click(cx, "band-freq");
    cx.simulate_input("1.5k");
    press(cx, "enter");
    cx.run_until_parked();
    assert!((band(&app, 0, cx).freq - 1500.0).abs() < 1e-9);

    double_click(cx, "band-freq");
    cx.simulate_input("333");
    press(cx, "escape");
    cx.run_until_parked();
    assert!((band(&app, 0, cx).freq - 1500.0).abs() < 1e-9);

    cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
    assert!((band(&app, 0, cx).freq - before).abs() < 1e-9);
    assert!(!cx.read(|cx| app.model(cx).can_undo()));
}

#[gpui::test]
fn typing_never_lands_on_a_band_selected_meanwhile(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let other = band(&app, 2, cx).freq;
    double_click(cx, "band-freq");
    cx.simulate_input("333");
    cx.update(|window, cx| {
        window.blur(cx);
        app.update(cx, |session| session.model.select_band(2));
    });
    cx.run_until_parked();
    assert!((band(&app, 2, cx).freq - other).abs() < 1e-9);
}

#[gpui::test]
fn the_switch_and_the_remove_button_act_on_the_selected_band(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    select(&app, 1, cx);
    click(cx, "band-enabled");
    assert!(!band(&app, 1, cx).enabled);
    assert!(band(&app, 0, cx).enabled);

    let third = band(&app, 2, cx);
    click(cx, "band-remove");
    assert_eq!(band(&app, 1, cx), third);
}

#[gpui::test]
fn every_row_is_edited_where_it_stands(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    assert_eq!(selected(&app, cx), Some(0));
    // The cells of the selected row tell where those of another are.
    let cell = |selector: &'static str, row: &'static str, cx: &mut VisualTestContext| {
        point(bounds(cx, selector).center().x, bounds(cx, row).center().y)
    };

    // The switch of another row acts on that row's band, and selects it.
    let switch = cell("band-enabled", "band-chip-3", cx);
    cx.simulate_click(switch, Modifiers::none());
    cx.run_until_parked();
    assert!(!band(&app, 3, cx).enabled && band(&app, 0, cx).enabled);
    assert_eq!(selected(&app, cx), Some(3));

    // So does a value typed into one.
    let gain = cell("band-gain", "band-chip-1", cx);
    for click_count in 1..=2 {
        cx.simulate_event(gpui::MouseDownEvent {
            position: gain,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: gain,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    cx.run_until_parked();
    cx.simulate_input("-2.5");
    press(cx, "enter");
    cx.run_until_parked();
    assert!((band(&app, 1, cx).gain_db + 2.5).abs() < 1e-9);
    assert_eq!(selected(&app, cx), Some(1));
}

#[gpui::test]
fn gain_is_locked_for_types_without_gain(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.model.set_band_type(0, BandType::Notch);
        });
    });
    cx.run_until_parked();
    let before = band(&app, 0, cx).gain_db;
    double_click(cx, "band-gain");
    cx.simulate_input("9");
    press(cx, "enter");
    assert!((band(&app, 0, cx).gain_db - before).abs() < 1e-9);
}

#[gpui::test]
fn removing_every_band_leaves_the_empty_state(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    assert!(!shown(cx, "bands-empty"));
    for _ in 0..count(&app, cx) {
        click(cx, "band-remove");
        cx.run_until_parked();
    }
    // The text stands where the rows were, and the tools of a band have nothing to act on.
    let (text, table) = (bounds(cx, "bands-empty"), bounds(cx, "equalize-band-strip"));
    assert!(holds(table, text), "{table:?} {text:?}");
    for tool in ["band-solo", "band-listen", "band-remove"] {
        click(cx, tool);
        cx.run_until_parked();
    }
    assert_eq!(count(&app, cx), 0);
    assert!(!cx.read(|cx| app.model(cx).can_redo()));

    click(cx, "band-add");
    cx.run_until_parked();
    assert!(!shown(cx, "bands-empty") && shown(cx, "band-chip-0"));
    assert_eq!(band(&app, 0, cx).band_type, BandType::Peaking);
    assert_eq!(selected(&app, cx), Some(0));
}

#[gpui::test]
fn the_hint_names_what_is_hidden_on_this_band(cx: &mut TestAppContext) {
    let app = testing::app(cx, Session::sample());
    cx.update(|cx| {
        app.update(cx, |session| {
            session.set_mode(UiMode::Advanced);
            session.model.set_band_channels(0, ChannelMask::ALL);
            session.model.set_band_slope(0, 24);
            session.model.set_band_scope(0, BandScope::Side);
        });
    });
    let hint = |index| cx.read(|cx| app.model(cx).band_hint(index));
    assert_eq!(hint(0).as_deref(), Some("adv: slope scope"));
    assert_eq!(hint(1), None);
    cx.update(|cx| {
        app.update(cx, |session| {
            session.model.update_prefs(|prefs| prefs.show_slope = true);
        });
    });
    let hint = cx.read(|cx| app.model(cx).band_hint(0));
    assert_eq!(hint.as_deref(), Some("adv: scope"));
}

#[gpui::test]
fn the_switches_in_setup_bring_and_take_their_controls(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let set = |cx: &mut VisualTestContext, change: fn(&mut crate::model::prefs::Prefs)| {
        cx.update(|_, cx| app.update(cx, |session| session.model.update_prefs(change)));
        cx.run_until_parked();
    };
    // Nothing of them is there, not even their line, until one is switched on.
    set(cx, |prefs| prefs.per_channel_eq = false);
    let controls = ["band-slope", "band-scope", "band-dynamics", "band-channels"];
    for control in controls.into_iter().chain(["band-optional"]) {
        assert!(!shown(cx, control), "{control}");
    }
    set(cx, |prefs| prefs.show_slope = true);
    assert!(shown(cx, "band-slope") && !shown(cx, "band-scope"));
    set(cx, |prefs| prefs.show_scope = true);
    set(cx, |prefs| prefs.show_dynamics = true);
    set(cx, |prefs| prefs.per_channel_eq = true);
    let (line, tools) = (
        bounds(cx, "band-optional"),
        bounds(cx, "equalize-band-editor"),
    );
    for control in controls {
        let control = bounds(cx, control);
        assert!(holds(line, control) && holds(tools, line), "{control:?}");
    }
    set(cx, |prefs| prefs.show_slope = false);
    assert!(!shown(cx, "band-slope") && shown(cx, "band-scope"));

    // A hidden control that is in use on the band leaves a word in the line.
    set(cx, |prefs| {
        (prefs.show_scope, prefs.show_dynamics, prefs.per_channel_eq) = (false, false, false);
    });
    assert!(!shown(cx, "band-optional"));
    cx.update(|_, cx| app.update(cx, |session| session.model.set_band_slope(0, 24)));
    cx.run_until_parked();
    assert!(shown(cx, "band-optional") && !shown(cx, "band-slope"));
}

#[gpui::test]
fn the_frequency_is_tinted_by_its_pitch(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let drawn = cx.update(|window, _| window.painted_underlines());
    for index in 0..count(&app, cx) {
        // A bypassed row is dimmed as a whole.
        let band = band(&app, index, cx);
        let tint = cx.read(|cx| cx.theme().pitch_color(band.freq));
        assert!(
            !band.enabled || drawn.iter().any(|line| line.color == tint),
            "{index}"
        );
    }
}

#[gpui::test]
fn a_click_selects_and_the_keys_move_and_remove(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let bands = count(&app, cx);
    click_row("band-chip-2", cx);
    assert_eq!(selected(&app, cx), Some(2));

    for (key, now) in [
        ("down", 3),
        ("up", 2),
        ("left", 1),
        ("end", bands - 1),
        ("home", 0),
        ("right", 1),
        ("down", 2),
    ] {
        press(cx, key);
        cx.run_until_parked();
        assert_eq!(selected(&app, cx), Some(now), "{key}");
    }
    press(cx, "delete");
    cx.run_until_parked();
    assert_eq!((count(&app, cx), selected(&app, cx)), (bands - 1, Some(2)));

    // Delete at the end selects the new last band, down to none.
    for left in (0..bands - 1).rev() {
        press(cx, "delete");
        cx.run_until_parked();
        assert_eq!(count(&app, cx), left);
    }
    assert_eq!(selected(&app, cx), None);
}

#[gpui::test]
fn the_arrows_in_a_cell_are_the_cells(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    select(&app, 2, cx);
    let before = band(&app, 2, cx);
    // One click puts the keyboard on the gain: the arrows step it, and no row is left for another.
    click(cx, "band-gain");
    cx.run_until_parked();
    press(cx, "up");
    cx.run_until_parked();
    assert_eq!(selected(&app, cx), Some(2));
    assert!(band(&app, 2, cx).gain_db > before.gain_db);
    press(cx, "down");
    press(cx, "down");
    cx.run_until_parked();
    assert_eq!(selected(&app, cx), Some(2));
    assert!(band(&app, 2, cx).gain_db < before.gain_db);
}

#[gpui::test]
fn all_bands_go_in_one_step_with_a_name_of_its_own(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    let chain = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let state = app.model(cx).state().expect("connected");
            (state.bands.clone(), state.preamp_db, state.effects.clone())
        })
    };
    let before = chain(cx);
    click(cx, "bands-remove-all");
    cx.run_until_parked();
    let after = chain(cx);
    assert!(after.0.is_empty());
    assert_eq!((after.1, &after.2), (before.1, &before.2));
    assert!(!shown(cx, "bands-remove-all"));
    let said = cx.read(|cx| app.model(cx).status().map(|s| s.text.clone()));
    let expected = format!("Removed all bands: {MODIFIER}+Z brings them back");
    assert_eq!(said, Some(expected));

    cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
    cx.run_until_parked();
    assert_eq!(chain(cx), before);
    let said = cx.read(|cx| app.model(cx).status().map(|s| s.text.clone()));
    assert_eq!(said.as_deref(), Some("Undone: removed all bands"));
    assert!(!cx.read(|cx| app.model(cx).can_undo()));
}

#[gpui::test]
fn the_keyboard_follows_a_selection_made_elsewhere(cx: &mut TestAppContext) {
    let (app, table, cx) = open(cx);
    let on_row = |cx: &mut VisualTestContext, index: usize| {
        cx.update(|window, cx| table.read(cx).rows[index].is_focused(window))
    };
    // Not when it is somewhere else.
    select(&app, 1, cx);
    assert!(!on_row(cx, 1));
    click_row("band-chip-2", cx);
    assert!(on_row(cx, 2));
    select(&app, 4, cx);
    assert!(on_row(cx, 4));
}

#[gpui::test]
fn the_table_scrolls_to_a_band_selected_elsewhere(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    cx.simulate_resize(size(px(1240.0), px(400.0)));
    cx.update(|_, cx| {
        app.update(cx, |session| {
            for _ in 0..20 {
                session.model.add_default_band();
            }
        });
    });
    cx.run_until_parked();
    // The newest band is the selected one; the head of the table and its foot stay.
    let table = bounds(cx, "equalize-band-strip");
    let window = cx.update(|window, _| window.viewport_size());
    assert!(table.bottom() <= window.height && bounds(cx, "band-add").top() >= px(0.0));
    assert!(holds(table, bounds(cx, "band-chip-25")));
    assert!(bounds(cx, "band-chip-0").bottom() <= table.top() + px(24.0));
    assert!(bounds(cx, "bands-remove-all").top() >= table.bottom());

    select(&app, 0, cx);
    let first = bounds(cx, "band-chip-0");
    assert!(holds(table, first) && first.top() >= table.top() + px(24.0));

    // A lower window keeps the selected row in sight.
    select(&app, 25, cx);
    cx.simulate_resize(size(px(1240.0), px(320.0)));
    cx.run_until_parked();
    let (table, last) = (
        bounds(cx, "equalize-band-strip"),
        bounds(cx, "band-chip-25"),
    );
    assert!(holds(table, last), "{table:?} {last:?}");
}

#[gpui::test]
fn enter_and_f2_open_the_frequency_field_for_typing(cx: &mut TestAppContext) {
    let (app, _table, cx) = open(cx);
    for (key, typed, hz) in [("enter", "440", 440.0), ("f2", "1.5k", 1500.0)] {
        click_row("band-chip-1", cx);
        press(cx, key);
        cx.run_until_parked();
        cx.simulate_input(typed);
        press(cx, "enter");
        cx.run_until_parked();
        let freq = band(&app, 1, cx).freq;
        assert!((freq - hz).abs() < 1e-9, "{key}: {freq}");
    }
}

#[gpui::test]
fn a_band_that_is_listened_to_shows_it_in_its_row(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.connect(DaemonState {
        audition: Some(BandAudition {
            band: 2,
            mode: AuditionMode::Listen,
        }),
        ..demo::state()
    });
    let (_, _table, cx) = open_with(cx, session);
    let (mark, row) = (bounds(cx, "band-heard"), bounds(cx, "band-chip-2"));
    assert!(holds(row, mark), "{row:?} {mark:?}");
}
