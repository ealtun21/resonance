//! The status bar: what the audio runs on, the levels, and what just happened.

use gpui::{Context, Div, Hsla, IntoElement, Render, Window, div, prelude::*};

use crate::app::{AppHandle, Meters};
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::model::{Connection, StatusKind, format, labels};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

/// DSP load from which the figure is drawn as a warning, and as too much.
const LOAD_HIGH: f32 = 0.5;
const LOAD_TOO_HIGH: f32 = 0.8;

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
    #[cfg(test)]
    pub(super) draws: usize,
}

impl StatusBar {
    pub(super) fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        app.redraw_on(
            Changes::STATE | Changes::CONNECTION | Changes::STATUS | Changes::PREFS,
            cx,
        );
        cx.observe(app.meters(), |this, meters, cx| {
            let readout = Readout::of(meters.read(cx));
            let redraw = this
                .shown
                .differs_on_screen(&readout, this.app.read(cx).mode());
            this.shown = readout;
            if redraw {
                cx.notify();
            }
        })
        .detach();
        Self {
            app,
            shown: Readout::default(),
            #[cfg(test)]
            draws: 0,
        }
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
        let labelled = |label: &'static str, text: String, color: Hsla| {
            div()
                .flex()
                .flex_none()
                .gap(t.space.s5)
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
                t.neutral.s200,
            ),
            None => div().flex_none().child(labels::backend_label()),
        }];
        let readout = &self.shown;
        if let (Some(state), UiMode::Advanced) = (state, session.mode()) {
            let [input, output, load] = readout.levels.clone();
            let level = if readout.clipping {
                t.cut
            } else {
                t.neutral.s200
            };
            let load_color = match readout.load {
                Load::TooHigh => t.cut,
                Load::High => t.warn,
                Load::Fine => t.neutral.s200,
            };
            left.extend([
                div().flex_none().child(labels::channel_count_label(
                    state.channels.max(1),
                    state.out_channels,
                )),
                labelled("in", input, level),
                labelled("out", output, level),
                labelled("dsp", load, load_color),
            ]);
        }
        // In Simple mode too: it hides every one of these features.
        if let Some(hint) = model.advanced_hint() {
            left.push(
                div()
                    .debug_selector(|| "adv-hint".into())
                    .flex_none()
                    .text_color(t.boost)
                    .child(hint),
            );
        }
        let mut segments = Vec::with_capacity(left.len() * 2);
        for segment in left {
            if !segments.is_empty() {
                segments.push(separator());
            }
            segments.push(segment);
        }

        // What just happened; without news, the connection when there is none.
        let message = match (model.status(), model.connection()) {
            (Some(status), _) => Some((
                status.text.clone(),
                match status.kind {
                    StatusKind::Info => t.neutral.s200,
                    StatusKind::Error => t.cut,
                },
            )),
            (None, Connection::Connected(_)) => None,
            (None, Connection::Connecting) => Some(("Connecting…".to_owned(), t.text_muted)),
            (None, Connection::Reconnecting(_)) => Some(("Reconnecting…".to_owned(), t.warn)),
            (None, Connection::Disconnected) => Some(("Not connected".to_owned(), t.text_muted)),
        };
        let message = message.map(|(text, color)| {
            div()
                .debug_selector(|| "status".into())
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(text)
        });
        let lamp = state.map(|_| {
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
            .children(lamp)
    }
}
