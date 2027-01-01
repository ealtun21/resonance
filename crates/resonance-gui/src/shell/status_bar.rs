//! The status bar: what the audio runs on, the levels, and what just happened.

use std::time::Duration;

use gpui::{Context, Div, Hsla, IntoElement, Render, Task, Window, div, prelude::*};

use crate::app::{AppHandle, Meters};
use crate::icons::{Icon, icon};
use crate::kit::Button;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::model::{Connection, OutputSetup, StatusKind, format, labels};
use crate::pages::levels::{clip_text, fit_button};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

/// DSP load from which the figure is drawn as a warning, and as too much.
const LOAD_HIGH: f32 = 0.5;
const LOAD_TOO_HIGH: f32 = 0.8;
/// The figures change this often at the most: faster ones cannot be read, and each change
/// redraws the window. The clip light does not wait.
const FIGURES_EVERY: Duration = Duration::from_millis(250);
const SETUP_HELP: &str = "This playback device was added after Resonance was installed. Setting it up needs \
     administrator rights: Windows asks for them. The sound cuts out for a moment.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Load {
    #[default]
    Fine,
    High,
    TooHigh,
}

/// What the bar shows of the meters. The bar draws from this copy and never reads the
/// meters while drawing: a window is redrawn for every change of what its draw read,
/// and the meters change 30 times a second.
#[derive(Debug, PartialEq, Default)]
struct Readout {
    clipping: bool,
    /// In, out and load as written.
    levels: [String; 3],
    load: Load,
}

impl Readout {
    fn of(meters: &Meters) -> Self {
        let frame = &meters.frame.meters;
        Self {
            clipping: meters.clipping,
            levels: [
                format::level(frame.in_peak),
                format::level(frame.out_peak),
                format::load(frame.dsp_load),
            ],
            load: if frame.dsp_load > LOAD_TOO_HIGH {
                Load::TooHigh
            } else if frame.dsp_load > LOAD_HIGH {
                Load::High
            } else {
                Load::Fine
            },
        }
    }

    /// Whether the bar looks different with `new`. Simple mode shows the lamp only.
    fn differs_on_screen(&self, new: &Self, mode: UiMode) -> bool {
        match mode {
            UiMode::Simple => self.clipping != new.clipping,
            UiMode::Advanced => self != new,
        }
    }
}

pub(super) struct StatusBar {
    app: AppHandle,
    shown: Readout,
    /// Runs while the figures shown are too new to be replaced.
    waiting: Option<Task<()>>,
    /// The error that a toast shows now, which is then not repeated here.
    toasted: Option<(String, Task<()>)>,
    #[cfg(test)]
    pub(super) draws: usize,
}

impl StatusBar {
    pub(super) fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        app.redraw_on(
            Changes::STATE | Changes::CONNECTION | Changes::STATUS | Changes::PREFS,
            cx,
        );
        cx.observe(app.meters(), |this, _, cx| this.follow_meters(cx))
            .detach();
        // What the meters hold already: a source that does not move them again shows too.
        let shown = Readout::of(app.meters().read(cx));
        Self {
            app,
            shown,
            waiting: None,
            toasted: None,
            #[cfg(test)]
            draws: 0,
        }
    }

    fn follow_meters(&mut self, cx: &mut Context<Self>) {
        let readout = Readout::of(self.app.meters().read(cx));
        let clip_changed = self.shown.clipping != readout.clipping;
        if self.waiting.is_some() && !clip_changed {
            return;
        }
        let redraw = self
            .shown
            .differs_on_screen(&readout, self.app.read(cx).mode());
        self.shown = readout;
        if redraw {
            // Looks again afterwards, so that the last figures are not missed.
            self.waiting = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIGURES_EVERY).await;
                let _closed = this.update(cx, |this, cx| {
                    this.waiting = None;
                    this.follow_meters(cx);
                });
            }));
            cx.notify();
        }
    }

    /// Whether a toast shows the error now.
    pub(super) const fn leaves_to_toast(&self) -> bool {
        self.toasted.is_some()
    }

    /// Leave `error` to the toast that shows it, for as long as a toast stays.
    pub(super) fn leave_to_toast(&mut self, error: String, cx: &mut Context<Self>) {
        let lifetime = cx.theme().motion.toast;
        let gone = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(lifetime).await;
            let _closed = this.update(cx, |this, cx| {
                this.toasted = None;
                cx.notify();
            });
        });
        self.toasted = Some((error, gone));
        cx.notify();
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let t = cx.theme();
        let session = self.app.read(cx);
        let model = &session.model;
        let state = model.state();
        let live = matches!(model.connection(), Connection::Connected(_));
        let mono = t.role(TextRole::MonoSmall);
        let separator = || {
            div()
                .flex_none()
                .w(t.size.border)
                .h(t.size.icon_sm)
                .bg(t.border)
        };
        let value = |text: String, color: Hsla| {
            div()
                .flex_none()
                .text_spec(mono)
                .text_color(color)
                .child(text)
        };
        let warning = || icon(Icon::Warning).size(t.size.icon_sm).color(t.warn);
        let labelled = |label: &'static str, text: String, color: Hsla| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s4)
                .child(label)
                .child(value(text, color))
        };

        let mut left: Vec<Div> = vec![match state {
            Some(state) => labelled(
                labels::backend_label(),
                format!(
                    "· {}",
                    format::rate_short(state.capture_rate, state.sample_rate)
                ),
                t.text,
            ),
            None => div().flex_none().child(labels::backend_label()),
        }];
        let readout = &self.shown;
        if let (Some(state), UiMode::Advanced) = (state, session.mode()) {
            let [input, output, load] = readout.levels.clone();
            let level = if readout.clipping { t.cut } else { t.text };
            // A high load gets the warning sign: its colour alone never says "warning".
            let (load_color, load_sign) = match readout.load {
                Load::TooHigh => (t.cut, None),
                Load::High => (t.text, Some(warning())),
                Load::Fine => (t.text, None),
            };
            left.push(div().flex_none().child(labels::channel_count_label(
                state.channels.max(1),
                state.out_channels,
            )));
            // The last levels heard are not the levels now.
            if live {
                left.extend([
                    labelled("in", input, level).debug_selector(|| "levels".into()),
                    labelled("out", output, level),
                    labelled("dsp", load, load_color).children(
                        load_sign
                            .map(|sign| div().debug_selector(|| "load-high".into()).child(sign)),
                    ),
                ]);
            }
            // The switches it points at are in Advanced mode only.
            left.extend(model.advanced_hint().map(|hint| {
                div()
                    .debug_selector(|| "adv-hint".into())
                    .flex_none()
                    .text_color(t.boost)
                    .child(hint)
            }));
        }
        let mut segments = Vec::with_capacity(left.len() * 2);
        for segment in left {
            if !segments.is_empty() {
                segments.push(separator());
            }
            segments.push(segment);
        }

        // What just happened; without news, the connection when there is none. A connection
        // that was just lost is the news itself.
        let news = model.status().filter(|status| match status.kind {
            StatusKind::Error => {
                self.toasted.as_ref().map(|(error, _)| error) != Some(&status.text)
            }
            StatusKind::Info => !matches!(model.connection(), Connection::Reconnecting(_)),
        });
        let message = match (news, model.connection()) {
            (Some(status), _) => Some((
                // One line of room: the rest of a long error was in the toast.
                status.text.lines().next().unwrap_or_default().to_owned(),
                match status.kind {
                    StatusKind::Info => t.text,
                    StatusKind::Error => t.cut,
                },
                false,
            )),
            (None, Connection::Connected(_)) => None,
            (None, Connection::Connecting) => Some(("Connecting…".to_owned(), t.text_muted, false)),
            (None, Connection::Reconnecting(_)) => Some(("Reconnecting…".to_owned(), t.text, true)),
            (None, Connection::Disconnected) => Some(("Not connected".to_owned(), t.text, true)),
        };
        let message = message.map(|(text, color, warns)| {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(t.space.s4)
                .children(warns.then(warning))
                .child(
                    div()
                        .debug_selector(|| "status".into())
                        .min_w_0()
                        .truncate()
                        .text_color(color)
                        .child(text),
                )
        });
        // What the settings allow, next to what the lamp measured.
        let risk = session.clip_risk().map(|risk| {
            // In a narrow bar the words give way; the button and the lamp stay.
            div()
                .debug_selector(|| "clip-hint".into())
                .flex()
                .min_w_0()
                .items_center()
                .gap(t.space.s4)
                .child(warning())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text)
                        .child(clip_text(risk)),
                )
                .child(
                    // As high as the bar, so that it is easy to hit.
                    div()
                        .flex_none()
                        .debug_selector(|| "fit-preamp".into())
                        .child(fit_button(&self.app, risk)),
                )
        });
        // An output Windows plays without the equalizer comes first: until it is set up,
        // nothing of the sound as shown reaches it.
        let setup = model.output_setup().map(|setup| {
            let app = self.app.clone();
            let button = Button::new(
                "set-up-output",
                if setup == OutputSetup::Needed {
                    "Set up…"
                } else {
                    "Setting up…"
                },
            )
            .text()
            .size(ControlSize::H28)
            .tooltip(SETUP_HELP)
            .on_click(move |_, _, cx| app.update(cx, |session| session.model.set_up_output()));
            div()
                .debug_selector(|| "setup-hint".into())
                .flex()
                .min_w_0()
                .items_center()
                .gap(t.space.s4)
                .child(warning())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text)
                        .child("The equalizer is not set up for this output"),
                )
                .child(
                    // As high as the bar, like the way out of the clip hint.
                    div()
                        .flex_none()
                        .debug_selector(|| "set-up-output".into())
                        .child(if setup == OutputSetup::Needed {
                            button
                        } else {
                            button.disabled()
                        }),
                )
        });
        let lamp = live.then(|| {
            let (lamp, color) = if readout.clipping {
                ("CLIP", t.cut)
            } else {
                ("OK", t.boost)
            };
            value(lamp.to_owned(), color).debug_selector(|| "lamp".into())
        });
        div()
            .debug_selector(|| "status-bar".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .h(t.height.status)
            .px(t.space.card_x)
            .border_t(t.size.border)
            .border_color(t.border)
            .text_spec(t.role(TextRole::Caption))
            .overflow_hidden()
            .children(segments)
            .child(div().flex_1())
            .children(message)
            .children(setup.or(risk))
            .children(lamp)
    }
}
