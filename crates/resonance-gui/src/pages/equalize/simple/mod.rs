//! The Equalize page in Simple mode: "Tune for me" and "Tune by ear".

mod by_ear;
mod for_me;
#[cfg(test)]
mod tests;

use std::ops::Range;

use gpui::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, HighlightStyle, Hsla, IntoElement,
    KeyBinding, Render, StyledText, Subscription, UniformListScrollHandle, Window, actions, div,
    prelude::*,
};
use resonance_ipc::BandState;

use crate::app::AppHandle;
use crate::curve::{Response, ViewRange, log_freq};
use crate::icons::{Icon, icon};
use crate::kit::{Button, ScrollArea, Segmented, Tag, TagTone, TextInputState};
use crate::model::actions::Switch;
use crate::model::event::Changes;
use crate::model::prefs::{Page, TuneTab, Tuned, UiMode};
use crate::model::reference::TuneStage;
use crate::model::session::Session;
use crate::model::tone::{Choice, TestProgress, ToneSlot, Variant};
use crate::pages::{HeightClass, WidthClass, WindowClass};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

actions!(simple, [ListenA, ListenB, SoundTheSame]);

/// Where the single-key shortcuts of the listening test work.
const TEST_KEYS: &str = "Equalize && !TextInput";
/// Points along a drawn curve.
const CURVE_POINTS: usize = 160;
/// What this page shows of the session.
const WATCHED: Changes = Changes::STATE
    .union(Changes::PROFILES)
    .union(Changes::CONNECTION)
    .union(Changes::PREFS)
    .union(Changes::REFERENCE);

/// The answer to "What are you listening on?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListeningOn {
    Headphones,
    Speakers,
}

/// Whether the controls can do anything right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sound {
    Ready,
    /// The equalizer is bypassed: a tone change would not be heard.
    SwitchedOff,
    /// No daemon, or it stopped answering.
    Offline,
}

/// A shortcut of the listening test.
#[derive(Debug, Clone, Copy)]
enum TestKey {
    Listen(Variant),
    Same,
}

pub(crate) struct Simple {
    app: AppHandle,
    search: Entity<TextInputState>,
    listening_on: ListeningOn,
    /// The highlighted row while the list under the search field is open.
    suggesting: Option<usize>,
    suggestions_scroll: UniformListScrollHandle,
    /// The list just opened: the page scrolls once, until all of it is in sight.
    reveal_list: bool,
    /// Focus of the A and the B card.
    answers: [FocusHandle; 2],
    /// The text of the result, from which the focus moves on to "Use it".
    result: FocusHandle,
    /// The hero curve from before a running test: the live one would give the variants away.
    before_test: Option<Vec<(f32, f32)>>,
    _subscriptions: [Subscription; 3],
}

impl Simple {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let answers = [Variant::A, Variant::B].map(|_| cx.focus_handle().tab_stop(true));
        let [a, b] = &answers;
        let subscriptions = [
            app.subscribe_in(window, cx, Self::on_changes),
            cx.on_focus(a, window, |this, _, cx| this.listen(Variant::A, cx)),
            cx.on_focus(b, window, |this, _, cx| this.listen(Variant::B, cx)),
        ];
        Self::bind_test_keys(window.window_handle(), cx);
        Self {
            app,
            search: cx.new(|cx| TextInputState::new(window, cx)),
            listening_on: ListeningOn::Headphones,
            suggesting: None,
            suggestions_scroll: UniformListScrollHandle::new(),
            reveal_list: false,
            answers,
            result: cx.focus_handle(),
            before_test: None,
            _subscriptions: subscriptions,
        }
    }

    /// A, B and S while a round is asked. The handlers are global because focus usually rests
    /// on the page root, above this view; outside a round they pass the key on.
    fn bind_test_keys(window: AnyWindowHandle, cx: &mut Context<Self>) {
        cx.bind_keys([
            KeyBinding::new("a", ListenA, Some(TEST_KEYS)),
            KeyBinding::new("b", ListenB, Some(TEST_KEYS)),
            KeyBinding::new("s", SoundTheSame, Some(TEST_KEYS)),
        ]);
        let view = cx.weak_entity();
        let on_key = move |key: TestKey, cx: &mut App| {
            let Some(view) = view.upgrade().filter(|view| view.read(cx).asking(cx)) else {
                cx.propagate();
                return;
            };
            // The window is busy while it dispatches a key.
            cx.defer(move |cx| {
                let _closed = window.update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| this.on_test_key(key, window, cx));
                });
            });
        };
        let (listen_a, listen_b) = (on_key.clone(), on_key.clone());
        // The view context has an `on_action` of its own, for one window's elements.
        let app: &mut App = cx;
        app.on_action(move |_: &ListenA, cx| listen_a(TestKey::Listen(Variant::A), cx));
        app.on_action(move |_: &ListenB, cx| listen_b(TestKey::Listen(Variant::B), cx));
        app.on_action(move |_: &SoundTheSame, cx| on_key(TestKey::Same, cx));
    }

    fn on_changes(&mut self, changes: Changes, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.app.read(cx);
        let testing = session.listening_test().is_some();
        let here = session.mode() == UiMode::Simple
            && session.page() == Page::Equalize
            && session.model.prefs().tune_tab == TuneTab::ForMe;
        let tuned = if let TuneStage::Done { model } = session.reference().tune_stage() {
            Some(model.clone())
        } else {
            None
        };
        let playing = session.playing().is_some();
        if playing && !here {
            // Leaving the test must give the sound back.
            self.app.update(cx, Session::leave_listening_test);
        } else if testing && !playing && here {
            self.note_sound(cx);
            self.app.update(cx, Session::resume_listening_test);
        }
        if !testing {
            self.before_test = None;
        }
        if let Some(model) = tuned {
            self.remember_tune(model, cx);
        }
        self.show_tuned_model(window, cx);
        if changes.intersects(WATCHED) {
            cx.notify();
        }
    }

    /// A tune just finished: note which headphone the EQ is tuned for and show it as matched.
    fn remember_tune(&mut self, model: String, cx: &mut Context<Self>) {
        let print = self
            .app
            .model(cx)
            .state()
            .map(|state| chain_print(&state.bands));
        self.search
            .update(cx, |search, cx| search.set_text(model.clone(), cx));
        self.suggesting = None;
        self.app.update(cx, |session| {
            // Dismissed, so undoing the tune later is not taken for a new one.
            session.reference_mut().cancel_tune();
            session
                .model
                .update_prefs(|prefs| prefs.tuned = print.map(|print| Tuned { model, print }));
        });
    }

    /// The search field shows the headphone the EQ is tuned for, for as long as it is.
    fn show_tuned_model(&mut self, window: &Window, cx: &mut Context<Self>) {
        let search = self.search.read(cx);
        let text = search.text();
        let session = self.app.read(cx);
        let Some(tuned) = &session.model.prefs().tuned else {
            return;
        };
        if search.focus_handle().is_focused(window)
            || !matches!(session.reference().tune_stage(), TuneStage::Idle)
            || session.model.state().is_none()
        {
            return;
        }
        let shown = match self.tuned_for(cx) {
            Some(model) if text.is_empty() => model.to_owned(),
            None if text.as_ref() == tuned.model => String::new(),
            Some(_) | None => return,
        };
        self.search
            .update(cx, |search, cx| search.set_text(shown, cx));
    }

    /// The headphone the EQ is still tuned for, whatever the tone sliders add on top.
    fn tuned_for<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let model = self.app.model(cx);
        let tuned = model.prefs().tuned.as_ref()?;
        let state = model.state()?;
        (chain_print(&state.bands) == tuned.print).then_some(tuned.model.as_str())
    }

    fn sound(&self, cx: &App) -> Sound {
        let model = self.app.model(cx);
        match model.state() {
            Some(state) if model.connection().is_connected() => {
                if state.enabled {
                    Sound::Ready
                } else {
                    Sound::SwitchedOff
                }
            }
            Some(_) | None => Sound::Offline,
        }
    }

    // ── Listening test ───────────────────────────────────────────────────────

    /// A round of the listening test is on screen and can take an answer.
    fn asking(&self, cx: &App) -> bool {
        let session = self.app.read(cx);
        session.mode() == UiMode::Simple
            && session.page() == Page::Equalize
            // An answer given while the connection is away would be lost.
            && session.model.connection().is_connected()
            && session
                .listening_test()
                .is_some_and(|test| test.progress() != TestProgress::Finished)
    }

    const fn answer_focus(&self, variant: Variant) -> &FocusHandle {
        let [a, b] = &self.answers;
        match variant {
            Variant::A => a,
            Variant::B => b,
        }
    }

    fn on_test_key(&mut self, key: TestKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            TestKey::Listen(variant) => self.hear(variant, window, cx),
            TestKey::Same => self.answer(Choice::SoundTheSame, window, cx),
        }
    }

    fn start_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_sound(cx);
        self.app.update(cx, Session::start_listening_test);
        window.focus(self.answer_focus(Variant::A), cx);
    }

    /// Keep the curve from before the test's variants play.
    fn note_sound(&mut self, cx: &App) {
        self.before_test = self
            .app
            .model(cx)
            .state()
            .map(|state| curve(&state.bands, state.sample_rate));
    }

    fn redo_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, Session::redo_listening_test);
        window.focus(self.answer_focus(Variant::A), cx);
    }

    /// Make a variant of the round that is asked audible.
    fn listen(&mut self, variant: Variant, cx: &mut Context<Self>) {
        if self.asking(cx) && self.app.read(cx).playing() != Some(variant) {
            self.app.update(cx, |session| session.play_variant(variant));
        }
    }

    /// Play a variant and let Enter choose it.
    fn hear(&mut self, variant: Variant, window: &mut Window, cx: &mut Context<Self>) {
        self.listen(variant, cx);
        window.focus(self.answer_focus(variant), cx);
    }

    fn answer(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if !self.asking(cx) {
            return;
        }
        // The next round starts on A; the card heard last stays the one heard.
        let heard = self.app.read(cx).playing();
        self.app.update(cx, |session| session.answer(choice));
        if self.asking(cx) {
            if let Some(variant) = heard {
                self.hear(variant, window, cx);
            }
        } else {
            window.focus(&self.result, cx);
        }
    }

    // ── Shared parts ─────────────────────────────────────────────────────────

    fn top_row(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let model = self.app.model(cx);
        let selected = match model.prefs().tune_tab {
            TuneTab::ForMe => 0,
            TuneTab::ByEar => 1,
        };
        let tabs = Segmented::new("tune-tabs", selected)
            .label("How to tune")
            .size(ControlSize::H32)
            .icon_option(Icon::MagicWand, "Tune for me")
            .icon_option(Icon::Faders, "Tune by ear")
            .on_change(cx.listener(|this, index: &usize, _, cx| {
                let tab = if *index == 0 {
                    TuneTab::ForMe
                } else {
                    TuneTab::ByEar
                };
                this.app.update(cx, |session| {
                    session.model.update_prefs(|prefs| prefs.tune_tab = tab);
                });
            }));
        let sounding = match model.current_profile() {
            Some(name) => stressed(format!("Sounding like {name}"), &[name], t.accent_ramp.s200),
            None => StyledText::new("No profile loaded"),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .child(
                div()
                    .debug_selector(|| "tune-tabs".into())
                    .flex_none()
                    .child(tabs),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(t.space.s8)
                    .child(
                        div()
                            .debug_selector(|| "sounding-like".into())
                            .min_w_0()
                            .truncate()
                            .text_spec(t.role(TextRole::Control))
                            .child(sounding),
                    )
                    .when(model.is_dirty(), |row| {
                        row.child(Tag::new("unsaved").tone(TagTone::Warn))
                    }),
            )
            .child(
                div().debug_selector(|| "to-effects".into()).child(
                    Button::new("to-effects", "Effects")
                        .icon(Icon::SlidersHorizontal)
                        .size(ControlSize::H32)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |session| session.go_to(Page::Effects));
                        })),
                ),
            )
    }

    /// Why controls are disabled, with the way out where there is one: a line, not a box.
    fn notice(sound: Sound, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = cx.theme();
        let text = match sound {
            Sound::Ready => return None,
            Sound::SwitchedOff => "The equalizer is switched off, so the sound plays unchanged.",
            Sound::Offline => {
                "Not connected to the sound engine. The controls come back when it answers."
            }
        };
        let switch_on = (sound == Sound::SwitchedOff).then(|| {
            div()
                .debug_selector(|| "switch-on".into())
                .flex_none()
                .child(
                    Button::new("switch-on", "Switch on")
                        .primary()
                        .size(ControlSize::H28)
                        .icon(Icon::Power)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app
                                .update(cx, |session| session.model.set_power(Switch::On));
                        })),
                )
        });
        Some(
            div()
                .debug_selector(|| "simple-notice".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s8)
                .min_h(ControlSize::H32.height(t))
                .child(icon(Icon::Warning).size(t.size.icon_md).color(t.warn))
                // A narrow window breaks the sentence rather than cutting it.
                .child(
                    div()
                        .min_w_0()
                        .text_spec(t.role(TextRole::RowTitle))
                        .child(text),
                )
                .children(switch_on),
        )
    }
}

impl Render for Simple {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sound = self.sound(cx);
        let class = WindowClass::of(window, cx);
        let tab = self.app.model(cx).prefs().tune_tab;
        let (body, below) = match tab {
            TuneTab::ForMe => (
                self.for_me(sound, class, window, cx).into_any_element(),
                self.list_room(class, window, cx),
            ),
            TuneTab::ByEar => (self.by_ear(sound, class, cx).into_any_element(), None),
        };
        let t = cx.theme();
        let margin = class.margin(t);
        // As between the bar and the graph in Advanced mode: the curve keeps its top edge.
        let gap = match class.height {
            HeightClass::Low => t.space.s8,
            HeightClass::Regular | HeightClass::Tall => t.space.s12,
        };
        let head = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(gap)
            .px(margin)
            .pt(margin)
            // The gap is the row's: what scrolls under it ends clear of the tabs.
            .pb(gap)
            .child(self.top_row(cx))
            .children(Self::notice(sound, cx));
        let body = div().flex().flex_col().px(margin).pb(margin).child(body);
        div()
            .debug_selector(|| "equalize-simple".into())
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(match class.width {
                // One column: the page scrolls under the top row.
                WidthClass::Compact => ScrollArea::new("simple")
                    .flex_1()
                    .min_h_0()
                    .child(match tab {
                        // The curve takes what the steps leave of the page.
                        TuneTab::ForMe => body.min_h_full(),
                        // Curve and sliders share a height that must be known: the page's,
                        // or the least they need.
                        TuneTab::ByEar => body
                            .h_full()
                            .min_h(Self::by_ear_least_height(class, t) + margin),
                    })
                    .children(below)
                    .into_any_element(),
                // The curve fills the page; only the panel beside it may scroll.
                WidthClass::Regular | WidthClass::Wide => {
                    body.flex_1().min_h_0().into_any_element()
                }
            })
    }
}

/// `text` with the parts in `stress`, in their order in the text, in `color`.
fn stressed(text: String, stress: &[&str], color: Hsla) -> StyledText {
    let mut from = 0;
    let highlights: Vec<(Range<usize>, HighlightStyle)> = stress
        .iter()
        .filter(|part| !part.is_empty())
        .filter_map(|part| {
            let start = from + text.get(from..)?.find(part)?;
            from = start + part.len();
            Some((start..from, color.into()))
        })
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

/// Where a frequency sits across a curve: 0 at 20 Hz, 1 at 20 kHz.
fn curve_x(hz: f64) -> f32 {
    let view = ViewRange::FULL;
    ((log_freq(hz) - view.lo()) / view.span()) as f32
}

/// The response of `bands` as plot points `(curve_x, dB)`.
fn curve(bands: &[BandState], sample_rate: f64) -> Vec<(f32, f32)> {
    let view = ViewRange::FULL;
    Response::of(bands, sample_rate)
        .trace(view, CURVE_POINTS)
        .into_iter()
        .map(|(log_hz, db)| (((log_hz - view.lo()) / view.span()) as f32, db as f32))
        .collect()
}

/// A print of the bands that are not tone sliders, stable across restarts: tells later
/// whether a tune is still in place under whatever the sliders add.
fn chain_print(bands: &[BandState]) -> i64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    // The daemon may hand a value back a last bit off.
    let cents = |value: f64| (value * 100.0).round() as i64;
    bands
        .iter()
        .filter(|band| ToneSlot::of(band).is_none())
        .flat_map(|band| {
            [
                band.band_type as i64,
                cents(band.freq),
                cents(band.gain_db),
                cents(band.q),
                i64::from(band.enabled),
            ]
        })
        .flat_map(i64::to_le_bytes)
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        })
        .cast_signed()
}
