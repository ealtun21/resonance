//! "Tune for me": the hero curve, the headphone search and the listening test.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, Pixels, Role, ScrollStrategy, SharedString, WeakEntity, Window, canvas,
    deferred, div, prelude::*, px, relative,
};
use resonance_reference::download::ModelEntry;

use super::{ListeningOn, Simple, Sound, curve, curve_x, stressed};
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Button, MiniPlot, PlotFill, ProgressBar, ScrollArea, SectionHead, Segmented, Series,
    Spinner, Tag, TagTone, TextInput, VirtualList,
};
use crate::model::format;
use crate::model::prefs::Page;
use crate::model::reference::{OtherEntries, RefError, TuneError, TuneStage};
use crate::model::session::Session;
use crate::model::tone::{Choice, ListeningTest, TestProgress, TestSummary, Variant};
use crate::pages::{WidthClass, WindowClass, section};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

/// Matches in sight under the search field, once this much is typed.
const SUGGESTIONS: usize = 6;
const SUGGESTIONS_MIN_CHARS: usize = 2;
/// The least height of the hero curve, at 100 %.
const HERO_MIN_H: Pixels = px(120.0);
/// The steps of a tune: find the model, download its measurement, fit the EQ.
const TUNE_STEPS: u8 = 3;

/// What the line under the hero curve says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeroNote<'a> {
    Offline,
    /// A round is asked: the curve must not give the variants away.
    Testing,
    /// The test is over and its result plays, not kept yet.
    TestResult,
    SwitchedOff,
    /// A "Tune for me" result is in place for this headphone.
    Tuned(&'a str),
    /// This many bands shape the sound.
    Custom(usize),
    Flat,
}

impl<'a> HeroNote<'a> {
    pub(super) const fn of(
        sound: Sound,
        test: Option<TestProgress>,
        tuned: Option<&'a str>,
        bands: usize,
    ) -> Self {
        match (sound, test, tuned) {
            (Sound::Offline, ..) => Self::Offline,
            (_, Some(TestProgress::Round { .. }), _) => Self::Testing,
            (_, Some(TestProgress::Finished), _) => Self::TestResult,
            (Sound::SwitchedOff, ..) => Self::SwitchedOff,
            (Sound::Ready, None, Some(model)) => Self::Tuned(model),
            (Sound::Ready, None, None) if bands > 0 => Self::Custom(bands),
            (Sound::Ready, None, None) => Self::Flat,
        }
    }

    pub(super) fn text(self) -> String {
        match self {
            Self::Offline => "Not connected".to_owned(),
            Self::Testing => {
                "Listening test in progress · the curve shows the sound from before it".to_owned()
            }
            Self::TestResult => "The result of your listening test · not kept yet".to_owned(),
            Self::SwitchedOff => "Switched off · the sound plays unchanged".to_owned(),
            Self::Tuned(model) => format!("Tuned for {model} · matched from measurement"),
            Self::Custom(1) => "Custom tuning · 1 adjustment".to_owned(),
            Self::Custom(bands) => format!("Custom tuning · {bands} adjustments"),
            Self::Flat => "No tuning yet · the sound plays unchanged".to_owned(),
        }
    }
}

/// A failed tune in plain words.
pub(super) fn tune_error_text(error: &TuneError) -> String {
    const CHECK: &str = "Check your internet connection and try again.";
    match error {
        TuneError::CatalogueUnavailable { .. } => {
            format!("The headphone list could not be loaded. {CHECK}")
        }
        TuneError::NoMatch { query } => format!(
            "“{query}” is not in the sources that are switched on. Check the spelling, or switch \
             on more sources: under Presets > AutoEq / squig.link, or in the squig.link browser \
             under Advanced > Reference."
        ),
        TuneError::Download {
            model,
            detail,
            others,
        } => {
            let reason = detail.strip_prefix("fetch failed: ").unwrap_or(detail);
            let next = match others {
                OtherEntries::Listed => "Pick another entry of your model from the list.",
                OtherEntries::NotListed => {
                    "No other entry of this model is listed. Try the listening test, or switch \
                     on more sources."
                }
            };
            format!("The measurement of {model} could not be fetched: {reason}. {next}")
        }
        TuneError::Reference(error) => match error {
            RefError::NotConnected => {
                "The sound engine is not connected, so the tune could not be applied.".to_owned()
            }
            RefError::FitRunning => {
                "Another tune is still running. Wait for it to finish, then try again.".to_owned()
            }
            RefError::Download { .. } => format!("The download failed. {CHECK}"),
            RefError::Spawn(_) | RefError::DownloaderStopped => {
                "The download helper is not running. Restart Resonance and try again.".to_owned()
            }
            RefError::ReadCurve { .. }
            | RefError::NotACurve { .. }
            | RefError::CurveTooLarge { .. }
            | RefError::NoMeasurement => {
                "The measurement could not be read. Try another model.".to_owned()
            }
            RefError::WriteTarget { .. }
            | RefError::RemoveTarget { .. }
            | RefError::NoTarget
            | RefError::Demo => "The target sound could not be set up. Try again.".to_owned(),
        },
    }
}

const fn is_busy(stage: &TuneStage) -> bool {
    match stage {
        TuneStage::Searching { .. } | TuneStage::Downloading { .. } | TuneStage::Fitting { .. } => {
            true
        }
        TuneStage::Idle | TuneStage::Done { .. } | TuneStage::Failed(_) => false,
    }
}

/// The height kept free for the list under the search field at its fullest.
fn list_height(t: &Tokens) -> Pixels {
    t.height.menu_row * (SUGGESTIONS + 1) as f32 + t.space.s16
}

/// Help and body text of a step, no wider than a line reads well.
fn prose(role: TextRole, t: &Tokens) -> Div {
    div().max_w(t.size.prose_max_w).text_spec(t.role(role))
}

impl Simple {
    /// The curve with the two steps in a panel beside it or, in a narrow window, under it.
    pub(super) fn for_me(
        &self,
        sound: Sound,
        class: WindowClass,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let hero = self.hero(sound, cx);
        let listening = self.listening(sound, window, cx);
        let test = self.test(sound, window, cx);
        let import = Self::import_line(cx);
        match class.width {
            WidthClass::Compact => div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(t.space.s16)
                .child(hero)
                .child(
                    // Side by side while each step gets the narrowest width of a column.
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .gap(t.space.section)
                        .child(listening.flex_1().min_w(t.size.column_min_w))
                        .child(test.flex_1().min_w(t.size.column_min_w)),
                )
                .child(import),
            WidthClass::Regular | WidthClass::Wide => {
                // Room for the focus ring of a control as wide as the panel.
                let ring = t.space.s8;
                let steps = div()
                    .flex()
                    .flex_col()
                    .gap(t.space.section)
                    .px(ring)
                    .pb(t.space.s16)
                    .child(listening)
                    .child(test);
                let panel = div()
                    .debug_selector(|| "simple-panel".into())
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(t.size.panel_w)
                    .min_h_0()
                    .child(
                        ScrollArea::new("tune-steps")
                            .flex_1()
                            .min_h_0()
                            .mx(-ring)
                            .child(steps),
                    )
                    .child(import);
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(t.space.gutter)
                    .child(hero)
                    .child(panel)
            }
        }
    }

    /// The list under the search field is open, or opens with the next letter.
    fn listing(&self, window: &Window, cx: &App) -> bool {
        self.suggesting.is_some() && self.search.read(cx).focus_handle().is_focused(window)
    }

    /// What a narrow window adds under the page while the list is open, so that the page
    /// can scroll far enough to show all of it.
    pub(super) fn list_room(
        &self,
        class: WindowClass,
        window: &Window,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        (class.width == WidthClass::Compact && self.listing(window, cx))
            .then(|| div().flex_none().h(list_height(cx.theme())))
    }

    // ── Hero ─────────────────────────────────────────────────────────────────

    /// The curve in its well and, under it, the line that says what it shows.
    fn hero(&self, sound: Sound, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let session = self.app.read(cx);
        let state = session.model.state();
        let test = session.listening_test().map(ListeningTest::progress);
        let bands = state.map_or(0, |s| s.bands.iter().filter(|b| b.enabled).count());
        let note = HeroNote::of(sound, test, self.tuned_for(cx), bands);
        let points = match (&self.before_test, state) {
            (Some(before), _) if note == HeroNote::Testing => before.clone(),
            (_, Some(state)) => curve(&state.bands, state.sample_rate),
            (_, None) => Vec::new(),
        };
        let series = if sound == Sound::Ready {
            Series::new(points).fill(PlotFill::ToBottom, t.accent_tint(Tint::CurveFill))
        } else {
            Series::new(points).color(t.text_muted).dashed()
        };
        let plot = MiniPlot::new("hero-curve")
            .label("What your EQ is doing right now")
            .series(series)
            .guides([100.0, 1000.0, 10_000.0].map(curve_x))
            .mark(curve_x(60.0), "bass")
            .mark(curve_x(800.0), "mids")
            .mark(curve_x(8000.0), "treble")
            .flex_1()
            .rounded(t.radius.card);
        let (glyph, color) = match note {
            HeroNote::Offline => (Icon::Warning, t.warn),
            HeroNote::Testing | HeroNote::TestResult => (Icon::Ear, t.accent),
            HeroNote::SwitchedOff => (Icon::Power, t.text_muted),
            HeroNote::Tuned(_) => (Icon::CheckCircleFill, t.boost),
            HeroNote::Custom(_) | HeroNote::Flat => (Icon::Faders, t.text_muted),
        };
        let stress = match note {
            HeroNote::Tuned(model) => model,
            HeroNote::Offline
            | HeroNote::Testing
            | HeroNote::TestResult
            | HeroNote::SwitchedOff
            | HeroNote::Custom(_)
            | HeroNote::Flat => "",
        };
        // During a test the curve is the sound from before it, not what plays.
        let caption = match note {
            HeroNote::Testing | HeroNote::TestResult => None,
            HeroNote::Offline
            | HeroNote::SwitchedOff
            | HeroNote::Tuned(_)
            | HeroNote::Custom(_)
            | HeroNote::Flat => Some(
                div()
                    .debug_selector(|| "hero-caption".into())
                    .flex_none()
                    .text_spec(t.role(TextRole::Caption))
                    .child("what your EQ is doing right now"),
            ),
        };
        let line = div()
            .debug_selector(|| "hero-note".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .h(ControlSize::H32.height(t))
            .child(icon(glyph).size(t.size.icon_md).color(color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_spec(t.role(TextRole::RowTitle))
                    .child(stressed(note.text(), &[stress], t.accent_ramp.s200)),
            )
            .children(caption);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(t.space.s8)
            .child(
                // The curve takes the height and the width the steps leave.
                div()
                    .debug_selector(|| "hero-curve".into())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(t.scaled(HERO_MIN_H))
                    .child(plot),
            )
            .child(line)
    }

    // ── What are you listening on? ───────────────────────────────────────────

    fn listening(&self, sound: Sound, window: &Window, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let selected = match self.listening_on {
            ListeningOn::Headphones => 0,
            ListeningOn::Speakers => 1,
        };
        let on = Segmented::new("listening-on", selected)
            .label("What you are listening on")
            .icon_option(Icon::Headphones, "Headphones")
            .icon_option(Icon::SpeakerHifi, "Speakers")
            .on_change(cx.listener(|this, index: &usize, _, cx| {
                this.listening_on = if *index == 0 {
                    ListeningOn::Headphones
                } else {
                    ListeningOn::Speakers
                };
                this.suggesting = None;
                cx.notify();
            }));
        let body = match self.listening_on {
            ListeningOn::Headphones => self.headphones(sound, window, cx).into_any_element(),
            ListeningOn::Speakers => prose(TextRole::Help, t)
                .debug_selector(|| "speakers-help".into())
                .child(stressed(
                    "Every room is different, so speakers cannot be looked up. Take the \
                     listening test: it tunes to your speakers, your room and your ears at once."
                        .to_owned(),
                    &["listening test"],
                    t.accent_ramp.s200,
                ))
                .into_any_element(),
        };
        section(SectionHead::new("What are you listening on?"), cx)
            // In a row, so that the switch keeps its own width.
            .child(
                div()
                    .flex()
                    .child(div().debug_selector(|| "listening-on".into()).child(on)),
            )
            .child(body)
    }

    fn headphones(
        &self,
        sound: Sound,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let session = self.app.read(cx);
        let stage = session.reference().tune_stage();
        let testing = session.listening_test().is_some();
        let text = self.search.read(cx).text();
        let matched = self
            .tuned_for(cx)
            .is_some_and(|model| model == text.as_ref());
        let locked = sound == Sound::Offline || testing || is_busy(stage);
        let view = cx.weak_entity();
        let field = TextInput::new(&self.search)
            .size(ControlSize::H36)
            .leading_icon(Icon::MagnifyingGlass)
            .placeholder("Type your headphone model")
            .label("Headphone model")
            .select_on_focus()
            .when(matched, |field| {
                field.trailing(Tag::new("matched").tone(TagTone::Boost))
            })
            .when(locked, TextInput::disabled)
            .on_change(cx.listener(Self::search_changed))
            .on_submit(cx.listener(Self::search_submitted))
            .on_blur(cx.listener(|this, _: &SharedString, _, cx| this.close_list(cx)))
            .on_cancel(move |_, cx| {
                let _gone = view.update(cx, Self::close_list);
            });
        let listing = !locked && self.listing(window, cx);
        let list = self
            .suggesting
            .filter(|_| listing)
            .and_then(|row| self.suggestion_list(row, text.trim(), cx));
        // The field and the room of its list, which a page that scrolls brings into sight
        // once when the list opens.
        let reveal = (listing && self.reveal_list).then(|| {
            let view = cx.weak_entity();
            canvas(
                move |bounds, window, cx| {
                    window.request_autoscroll(bounds);
                    cx.defer(move |cx| {
                        // Fails only when the page has gone meanwhile.
                        let _gone = view.update(cx, |this, _| this.reveal_list = false);
                    });
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(-list_height(t))
        });
        let below = if testing {
            prose(TextRole::Help, t)
                .child("Finish or stop the listening test first.")
                .into_any_element()
        } else {
            match stage {
                TuneStage::Idle | TuneStage::Done { .. } => self.search_help(cx),
                TuneStage::Searching { query } => {
                    Self::tune_progress(1, format!("Looking for “{query}”…"), cx)
                }
                TuneStage::Downloading { model } => {
                    Self::tune_progress(2, format!("Downloading the measurement of {model}…"), cx)
                }
                TuneStage::Fitting { model } => {
                    Self::tune_progress(3, format!("Shaping the sound for {model}…"), cx)
                }
                TuneStage::Failed(error) => Self::tune_failure(error, cx),
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(t.space.s8)
            .child(
                div()
                    .debug_selector(|| "headphone-search".into())
                    .relative()
                    .on_key_down(cx.listener(Self::search_key))
                    .children(reveal)
                    .child(field)
                    .children(list),
            )
            .child(below)
    }

    fn search_help(&self, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let reference = self.app.read(cx).reference();
        let models = reference.catalogue().map_or(0, |c| c.models.len());
        if models == 0 && reference.is_downloading() {
            return div()
                .debug_selector(|| "catalogue-loading".into())
                .flex()
                .items_center()
                .gap(t.space.s8)
                .text_spec(t.role(TextRole::Help))
                .child(Spinner::new())
                .child("Loading the headphone list…")
                .into_any_element();
        }
        let library = if models == 0 {
            "an online library".to_owned()
        } else {
            format!("a library of {} headphones", format::grouped(models as u64))
        };
        // Said before it happens: the tuning from the listening test, the sliders or a profile
        // does not survive a pick.
        let session = self.app.read(cx);
        let replaces = session
            .model
            .state()
            .is_some_and(|state| !state.bands.is_empty());
        prose(TextRole::Help, t)
            .debug_selector(|| "search-help".into())
            .flex()
            .flex_col()
            .gap(t.space.s4)
            .child(format!(
                "Type your model and pick it from the list. We fetch its measurement from \
                 {library} and tune the sound for you. Nothing else to do."
            ))
            .when(replaces, |help| {
                help.child(
                    div()
                        .debug_selector(|| "replaces-tuning".into())
                        .child("This replaces the tuning you have now. Undo brings it back."),
                )
            })
            .into_any_element()
    }

    fn tune_progress(step: u8, text: String, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        div()
            .debug_selector(|| "tune-progress".into())
            .flex()
            .flex_col()
            .gap(t.space.s8)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    .child(Spinner::new())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_spec(t.role(TextRole::RowTitle))
                            .child(text),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_spec(t.role(TextRole::MonoMeter))
                            .child(format!("{step} / {TUNE_STEPS}")),
                    )
                    .child(
                        div().debug_selector(|| "tune-cancel".into()).child(
                            Button::new("tune-cancel", "Cancel")
                                .ghost()
                                .size(ControlSize::H28)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    // Empty, it goes back to the headphone the EQ is tuned for.
                                    this.search.update(cx, |search, cx| search.set_text("", cx));
                                    this.app.update(cx, |session| {
                                        session.reference_mut().cancel_tune();
                                    });
                                })),
                        ),
                    ),
            )
            .child(ProgressBar::new(
                (f32::from(step) - 0.5) / f32::from(TUNE_STEPS),
            ))
            .into_any_element()
    }

    fn tune_failure(error: &TuneError, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        div()
            .debug_selector(|| "tune-failed".into())
            .flex()
            .items_center()
            .gap(t.space.s8)
            .child(icon(Icon::Warning).size(t.size.icon_md).color(t.warn))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_spec(t.role(TextRole::Help))
                    .text_color(t.text)
                    .child(tune_error_text(error)),
            )
            .child(
                Button::new("tune-retry", "Try again")
                    .size(ControlSize::H28)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let text = this.search.read(cx).text();
                        this.app
                            .update(cx, |session| session.reference_mut().retry_tune(&text));
                    })),
            )
            .into_any_element()
    }

    /// The catalogue's matches for what is typed, the best first.
    fn suggestions<'a>(&self, query: &str, cx: &'a App) -> Vec<&'a ModelEntry> {
        if query.chars().count() < SUGGESTIONS_MIN_CHARS {
            return Vec::new();
        }
        self.app
            .read(cx)
            .reference()
            .search_models(query, usize::MAX)
    }

    /// The floating list under the search field, with `row` highlighted.
    fn suggestion_list(&self, row: usize, query: &str, cx: &Context<Self>) -> Option<AnyElement> {
        if query.chars().count() < SUGGESTIONS_MIN_CHARS {
            return None;
        }
        let t = cx.theme();
        let found: Vec<ModelEntry> = self.suggestions(query, cx).into_iter().cloned().collect();
        let total = found.len();
        let more = (total > SUGGESTIONS).then(|| {
            div()
                .debug_selector(|| "more-suggestions".into())
                .px(t.space.s10)
                .py(t.space.s4)
                .text_spec(t.role(TextRole::Caption))
                .child(format!("{total} matches · scroll to see them all"))
        });
        let row = row.min(total.saturating_sub(1));
        let rows = if found.is_empty() {
            self.no_suggestions(cx)
        } else {
            let view = cx.weak_entity();
            VirtualList::new("suggestion-rows", total, move |range, _, cx| {
                range
                    .filter_map(|index| Some((index, found.get(index)?)))
                    .map(|(index, model)| suggestion(index, model, index == row, &view, cx))
                    .collect()
            })
            .track(&self.suggestions_scroll)
            .h(t.height.menu_row * total.min(SUGGESTIONS) as f32)
            .into_any_element()
        };
        let list = div()
            .debug_selector(|| "suggestions".into())
            .absolute()
            .top(relative(1.0))
            .left_0()
            .right_0()
            .mt(t.space.s4)
            .occlude()
            // A press on the scrollbar must not take the focus from the field: that closes the list.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex()
            .flex_col()
            .p(t.space.s4)
            .rounded(t.radius.control)
            .bg(t.popover)
            .border(t.size.border)
            .border_color(t.border_strong)
            .shadow(t.shadow_popover())
            .child(rows)
            .children(more);
        Some(deferred(list).with_priority(1).into_any_element())
    }

    /// The line of a list without matches.
    fn no_suggestions(&self, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let reference = self.app.read(cx).reference();
        let unknown = reference.catalogue().is_none_or(|c| c.models.is_empty());
        let loading = unknown && reference.is_downloading();
        let line = div()
            .flex()
            .items_center()
            .gap(t.space.s8)
            .h(t.height.menu_row)
            .px(t.space.s10)
            .text_spec(t.role(TextRole::Help));
        if loading {
            line.child(Spinner::new())
                .child("Loading the headphone list…")
        } else if unknown {
            // The list is asked for with the first letter: it did not come.
            line.debug_selector(|| "list-not-loaded".into())
                .child("The headphone list is not loaded. Press Enter to look for your model.")
        } else {
            line.child("Not in this list. Press Enter to see where else to look.")
        }
        .into_any_element()
    }

    fn close_list(&mut self, cx: &mut Context<Self>) {
        self.suggesting = None;
        cx.notify();
    }

    fn search_changed(&mut self, _: &SharedString, _: &mut Window, cx: &mut Context<Self>) {
        self.reveal_list |= self.suggesting.is_none();
        self.suggesting = Some(0);
        self.suggestions_scroll
            .scroll_to_item(0, ScrollStrategy::Top);
        self.app.update(cx, |session| {
            if matches!(session.reference().tune_stage(), TuneStage::Failed(_)) {
                session.reference_mut().cancel_tune();
            }
            if session.reference().catalogue().is_none() {
                let asked = session.reference_mut().ensure_catalogue();
                session.report(asked);
            }
        });
        cx.notify();
    }

    /// Up and Down move through the open list; the field leaves them alone.
    fn search_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.suggesting else {
            return;
        };
        let row = match event.keystroke.key.as_str() {
            "down" => {
                let found = self.suggestions(self.search.read(cx).text().trim(), cx);
                (row + 1).min(found.len().saturating_sub(1))
            }
            "up" => row.saturating_sub(1),
            _ => return,
        };
        self.suggesting = Some(row);
        self.suggestions_scroll
            .scroll_to_item(row, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    /// Enter: the highlighted row, or the best match of the typed name.
    fn search_submitted(&mut self, text: &SharedString, _: &mut Window, cx: &mut Context<Self>) {
        let query = text.trim();
        if query.is_empty() {
            return;
        }
        let picked = self.suggesting.and_then(|row| {
            let found = self.suggestions(query, cx);
            let row = row.min(found.len().saturating_sub(1));
            found.get(row).copied().cloned()
        });
        if let Some(model) = picked {
            self.pick(&model, cx);
        } else {
            self.suggesting = None;
            self.app
                .update(cx, |session| session.reference_mut().tune_by_name(query));
            cx.notify();
        }
    }

    fn pick(&mut self, model: &ModelEntry, cx: &mut Context<Self>) {
        self.suggesting = None;
        self.search
            .update(cx, |search, cx| search.set_text(model.display.clone(), cx));
        self.app
            .update(cx, |session| session.reference_mut().tune_with(model));
        cx.notify();
    }

    // ── Listening test ───────────────────────────────────────────────────────

    fn test(&self, sound: Sound, window: &Window, cx: &Context<Self>) -> Div {
        match self.app.read(cx).listening_test() {
            None => self.test_idle(sound, cx),
            Some(test) => match test.progress() {
                TestProgress::Round { round, total } => {
                    self.test_round(round, total, sound, window, cx)
                }
                TestProgress::Finished => self.test_result(&test.summary(), sound, cx),
            },
        }
    }

    fn test_idle(&self, sound: Sound, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let blocked = if is_busy(self.app.read(cx).reference().tune_stage()) {
            Some("Wait for the headphone tune to finish")
        } else {
            match sound {
                Sound::Ready => None,
                // The test would switch it on and leave it on.
                Sound::SwitchedOff => Some("Switch the equalizer on first"),
                Sound::Offline => Some("Not connected to the sound engine"),
            }
        };
        let start = Button::new("test-start", "Start the test")
            .primary()
            .size(ControlSize::H36)
            .icon(Icon::Play)
            .full_width()
            .when_some(blocked, |button, why| button.tooltip(why).disabled())
            .on_click(cx.listener(|this, _, window, cx| this.start_test(window, cx)));
        section(SectionHead::new("Listening test").note("about 2 min"), cx)
            .child(prose(TextRole::Help, t).child(
                "Your music keeps playing while we flip between two subtle tunings. Pick the one \
             you like: after a few rounds the EQ is shaped to your taste. Works for any \
             headphones or speakers.",
            ))
            .child(div().debug_selector(|| "test-start".into()).child(start))
    }

    fn test_round(
        &self,
        round: usize,
        total: usize,
        sound: Sound,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let t = cx.theme();
        // What is pressed while the connection is away would be lost.
        let away = sound == Sound::Offline;
        let enter = match self.enter_takes(window, cx) {
            Some(Variant::A) => "Enter chooses A",
            Some(Variant::B) => "Enter chooses B",
            None => "Enter to choose",
        };
        let count = div()
            .debug_selector(|| "test-round".into())
            .text_spec(t.role(TextRole::MonoMeter))
            .child(format!("{round} / {total}"));
        let same = Button::new("test-same", "Sound the same")
            .size(ControlSize::H28)
            .tooltip("Key: S")
            .when(away, Button::disabled)
            .on_click(cx.listener(|this, _, window, cx| {
                this.answer(Choice::SoundTheSame, window, cx);
            }));
        let stop = Button::new("test-stop", "Stop")
            .ghost()
            .size(ControlSize::H28)
            .when(away, Button::disabled)
            .on_click(cx.listener(|this, _, _, cx| {
                this.app.update(cx, Session::stop_listening_test);
            }));
        section(SectionHead::new("Which sounds better?").action(count), cx)
            .child(
                div()
                    .flex()
                    .gap(t.space.s12)
                    .on_key_down(cx.listener(Self::answer_key))
                    .child(self.answer_card(Variant::A, sound, window, cx))
                    .child(self.answer_card(Variant::B, sound, window, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    .child(
                        ProgressBar::new((round.saturating_sub(1)) as f32 / total.max(1) as f32)
                            .flex_1(),
                    )
                    .child(div().debug_selector(|| "test-same".into()).child(same))
                    .child(div().debug_selector(|| "test-stop".into()).child(stop)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s4)
                    .child(prose(TextRole::Help, t).child(
                        "A and B play equally loud, so you compare the tone and not the volume.",
                    ))
                    .child(prose(TextRole::Caption, t).child(format!(
                        "Keys: A and B to listen · {enter} · S if they sound the same"
                    ))),
            )
    }

    /// The answer Enter chooses now: the one that plays, while it has the focus.
    fn enter_takes(&self, window: &Window, cx: &Context<Self>) -> Option<Variant> {
        self.app
            .read(cx)
            .playing()
            .filter(|&variant| self.answer_focus(variant).is_focused(window))
    }

    /// One of the two answers: it plays while pointed at or focused, a click chooses it.
    fn answer_card(
        &self,
        variant: Variant,
        sound: Sound,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let away = sound == Sound::Offline;
        let (id, letter, choice) = match variant {
            Variant::A => ("answer-a", "A", Choice::PreferA),
            Variant::B => ("answer-b", "B", Choice::PreferB),
        };
        let playing = self.app.read(cx).playing() == Some(variant);
        let focus = self.answer_focus(variant);
        let takes_enter = self.enter_takes(window, cx) == Some(variant);
        let (border, fill, hover_fill, letter_color) = if playing {
            (
                t.accent_ramp.s700,
                t.accent_tint(Tint::Spectrum),
                t.accent_tint(Tint::Pressed),
                t.accent_ramp.s200,
            )
        } else {
            (
                t.border,
                t.accent.alpha(0.0),
                t.accent_tint(Tint::Spectrum),
                t.text,
            )
        };
        let hover_border = t.accent;
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(t.space.s2)
            .h(t.size.simple_answer_card)
            .rounded(t.radius.card)
            .border(t.size.border)
            .border_color(border)
            .bg(fill)
            .map(|card| {
                if away {
                    card.opacity(t.disabled_opacity)
                } else {
                    card.cursor_pointer()
                        .hover(|style| style.border_color(hover_border).bg(hover_fill))
                }
            })
            .track_focus(focus)
            .role(Role::Button)
            .aria_label(format!("Tuning {letter}"))
            .on_hover(cx.listener(move |this, pointed: &bool, window, cx| {
                // The focus goes along, so Enter chooses what is heard.
                if *pointed && this.asking(cx) {
                    this.hear(variant, window, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.answer(choice, window, cx);
            }))
            .child(
                div()
                    .text_spec(t.role(TextRole::AbLetter))
                    .text_color(letter_color)
                    .child(letter),
            )
            .child(
                div()
                    .text_spec(t.role(TextRole::Caption))
                    .when(takes_enter, |line| {
                        line.debug_selector(|| "enter-takes".into())
                    })
                    .child(if playing {
                        "playing now"
                    } else {
                        "point here to hear"
                    }),
            )
            .children(kit::focus_ring(focus, t.radius.card, window, cx))
    }

    /// Left and Right move between the two answers.
    fn answer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let variant = match event.keystroke.key.as_str() {
            "left" => Variant::A,
            "right" => Variant::B,
            _ => return,
        };
        window.focus(self.answer_focus(variant), cx);
        cx.stop_propagation();
    }

    fn test_result(&self, summary: &TestSummary, sound: Sound, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        // A result that waits does not play until the sound is there again.
        let away = sound == Sound::Offline || self.app.read(cx).playing().is_none();
        let changed = !summary.changes.is_empty();
        let stress: Vec<&str> = summary.changes.iter().map(String::as_str).collect();
        let stop = || {
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.app.update(cx, Session::stop_listening_test);
            })
        };
        let keep = if changed {
            Button::new("test-use", "Use it")
                .icon(Icon::Check)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.app.update(cx, Session::apply_listening_test);
                }))
        } else {
            Button::new("test-use", "Done").on_click(stop())
        };
        // Not "Redo": that is the arrow in the top bar.
        let again = Button::new("test-redo", "Test again")
            .when(away, Button::disabled)
            .on_click(cx.listener(|this, _, window, cx| this.redo_test(window, cx)));
        let discard = changed.then(|| {
            div().debug_selector(|| "test-discard".into()).child(
                Button::new("test-discard", "Discard")
                    .ghost()
                    .when(away, Button::disabled)
                    .on_click(stop()),
            )
        });
        // The last answer leaves the focus on the text: once the button is drawn it goes there.
        let result = self.result.clone();
        let lead_on = canvas(
            move |_, window, cx| {
                if !away && result.is_focused(window) {
                    window.defer(cx, Window::focus_next);
                }
            },
            |_, (), _, _| {},
        )
        .absolute();
        section(SectionHead::new("Your ear profile is ready"), cx)
            .child(lead_on)
            .child(
                div()
                    .debug_selector(|| "test-summary".into())
                    .track_focus(&self.result)
                    .flex()
                    .flex_col()
                    .gap(t.space.s4)
                    .child(prose(TextRole::Body, t).child(stressed(
                        summary.to_string(),
                        &stress,
                        t.accent_ramp.s200,
                    )))
                    .when(changed && !away, |text| {
                        text.child(prose(TextRole::Help, t).child(
                            "You are hearing it now. Discard goes back to the sound from before \
                             the test.",
                        ))
                    }),
            )
            // The one main action on a line of its own, like the start of the test.
            .child(
                div().debug_selector(|| "test-use".into()).child(
                    keep.primary()
                        .size(ControlSize::H36)
                        .full_width()
                        .when(away, Button::disabled),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    .child(div().debug_selector(|| "test-redo".into()).child(again))
                    .children(discard),
            )
    }

    // ── Import ───────────────────────────────────────────────────────────────

    /// The way to the presets: a line under a hairline, at the end of the steps.
    fn import_line(cx: &Context<Self>) -> Div {
        let t = cx.theme();
        div()
            .debug_selector(|| "import-line".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .pt(t.space.s16)
            .border_t(t.size.border)
            .border_color(t.border)
            .child(
                icon(Icon::Bookmarks)
                    .size(t.size.icon_lg)
                    .color(t.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_spec(t.role(TextRole::RowTitle))
                    .child("Have a preset from FxSound, EqualizerAPO or AutoEq?"),
            )
            .child(
                div()
                    .debug_selector(|| "import-preset".into())
                    .flex_none()
                    .child(
                        Button::new("import-preset", "Import it")
                            .trailing_icon(Icon::ArrowRight)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.update(cx, |session| session.go_to(Page::Presets));
                            })),
                    ),
            )
    }
}

/// One match in the list under the search field.
fn suggestion(
    index: usize,
    model: &ModelEntry,
    marked: bool,
    view: &WeakEntity<Simple>,
    cx: &App,
) -> impl IntoElement + use<> {
    let t = cx.theme();
    let (view, model) = (view.clone(), model.clone());
    let (name, source) = (model.display.clone(), model.source.clone());
    div()
        .id(("suggestion", index))
        .debug_selector(move || format!("suggestion-{index}"))
        .flex()
        .flex_none()
        .w_full()
        .items_center()
        .gap(t.space.s12)
        .h(t.height.menu_row)
        .px(t.space.s10)
        .rounded(t.radius.control)
        .cursor_pointer()
        .when(marked, |line| line.bg(t.accent_tint(Tint::Active)))
        .hover(|style| style.bg(t.accent_tint(Tint::Hover)))
        .role(Role::ListBoxOption)
        .aria_label(name.clone())
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
            // Fails only when the page has gone meanwhile.
            let _closed = view.update(cx, |this, cx| this.pick(&model, cx));
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::RowTitle))
                .child(name),
        )
        .child(
            div()
                .flex_none()
                .text_spec(t.role(TextRole::Caption))
                .child(source),
        )
}
