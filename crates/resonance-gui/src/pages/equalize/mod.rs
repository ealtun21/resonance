//! The Equalize page. The composition is final; the band editor, the chip strip, the
//! reference controls and the Simple view are placeholders until their packages land.

pub(crate) mod band_editor;
pub(crate) mod band_strip;
pub(crate) mod graph;
pub(crate) mod reference;
pub(crate) mod simple;
pub(crate) mod tour;

use std::collections::VecDeque;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, KeyBinding, Render,
    Window, actions, div, prelude::*,
};

use resonance_ipc::BandState;

use crate::app::AppHandle;
use crate::kit::{Card, Kicker};
use crate::model::Model;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::theme::ActiveTheme;

use band_editor::BandEditor;
use band_strip::BandStrip;
use graph::Graph;
use reference::ReferenceBar;
use simple::Simple;
use tour::{Anchor, Part, Tour};

actions!(equalize, [RemoveBand]);

/// Where the page's keys work: anywhere on it but in a text field, which needs them itself.
const KEYS: &str = "Equalize && !TextInput";

/// As many as there can be steps to undo.
const SELECTIONS: usize = 100;

/// Which band was selected with which bands on the page.
struct Selection {
    bands: Vec<BandState>,
    selected: Option<usize>,
}

impl Selection {
    fn of(model: &Model) -> Option<Self> {
        Some(Self {
            bands: model.state()?.bands.clone(),
            selected: model.selected_band().map(|(index, _)| index),
        })
    }
}

pub(crate) struct Equalize {
    app: AppHandle,
    selection: Option<Selection>,
    /// The selection before each change of the number of bands, oldest first.
    past_selections: VecDeque<Selection>,
    focus: FocusHandle,
    graph: Entity<Graph>,
    reference: Entity<ReferenceBar>,
    editor: Entity<BandEditor>,
    strip: Entity<BandStrip>,
    simple: Entity<Simple>,
    tour: Entity<Tour>,
}

impl Equalize {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::PREFS | Changes::STATE, cx);
        cx.bind_keys([
            KeyBinding::new("delete", RemoveBand, Some(KEYS)),
            KeyBinding::new("backspace", RemoveBand, Some(KEYS)),
        ]);
        app.subscribe_in(window, cx, |this: &mut Self, changes, _, cx| {
            if changes.intersects(Changes::STATE) {
                this.keep_selection(cx);
            }
        })
        .detach();
        let tour = cx.new(|cx| Tour::new(app.clone(), window, cx));
        Self {
            selection: Selection::of(app.model(cx)),
            past_selections: VecDeque::new(),
            focus: cx.focus_handle(),
            graph: cx.new(|cx| Graph::new(app.clone(), tour.clone(), window, cx)),
            reference: cx.new(|cx| {
                let mut bar = ReferenceBar::new(app.clone(), window, cx);
                bar.show_to(tour.clone());
                bar
            }),
            editor: cx.new(|cx| BandEditor::new(app.clone(), window, cx)),
            strip: cx.new(|cx| BandStrip::new(app.clone(), window, cx)),
            simple: cx.new(|cx| Simple::new(app.clone(), window, cx)),
            tour,
            app,
        }
    }

    pub(crate) fn take_tour(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.tour.update(cx, |tour, cx| tour.open(window, cx));
    }

    /// Undo brings the bands back, but not which one was selected with them.
    fn keep_selection(&mut self, cx: &mut Context<Self>) {
        let model = self.app.model(cx);
        let Some(now) = Selection::of(model) else {
            return;
        };
        // An edit leaves nothing to redo.
        let undone = model.can_redo();
        let known = match self.selection.take() {
            Some(before) if before.bands.len() != now.bands.len() => {
                let known = self
                    .past_selections
                    .iter()
                    .rev()
                    .find(|past| undone && past.bands == now.bands)
                    .and_then(|past| past.selected);
                if self.past_selections.len() >= SELECTIONS {
                    self.past_selections.pop_front();
                }
                self.past_selections.push_back(before);
                known
            }
            _ => None,
        };
        self.selection = Some(now);
        if let Some(index) = known {
            self.app
                .update(cx, |session| session.model.select_band(index));
        }
    }

    /// Delete and Backspace take the selected band away.
    fn remove_band(&mut self, _: &RemoveBand, _: &mut Window, cx: &mut Context<Self>) {
        // Simple mode shows no bands, and the tour is no place to lose one.
        if self.app.read(cx).mode() != UiMode::Advanced
            || self.tour.read(cx).is_open()
            || graph::in_gesture(cx)
        {
            return;
        }
        self.app.update(cx, |session| {
            if let Some((index, _)) = session.model.selected_band() {
                session.model.remove_band(index);
            }
        });
    }

    /// How many bands there are and how their phase is kept.
    fn head_note(&self, cx: &App) -> String {
        let Some(state) = self.app.model(cx).state() else {
            return String::new();
        };
        let bands = match state.bands.len() {
            1 => "1 band".to_owned(),
            count => format!("{count} bands"),
        };
        let phase = if state.phase_mode_linear {
            "linear phase"
        } else {
            "minimum phase"
        };
        format!("{bands} · {phase}")
    }

    /// The graph card with the band editor at its foot, then the chip strip. Each part
    /// carries an anchor, so that the tour can point at it.
    fn advanced(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let anchor = |part| tour::anchor(&self.tour, Anchor::Part(part));
        let kicker = Kicker::new("Equalizer");
        // The reference controls need the room of the note when there is little.
        let narrow = window.viewport_size().width < t.size.column_min_w * 2.5;
        let card = Card::new()
            .kicker(if narrow {
                kicker
            } else {
                kicker.note(self.head_note(cx))
            })
            .tall_head()
            .head_right(self.reference.clone())
            .flush()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.graph.clone())
                    .child(anchor(Part::Graph)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .border_t(t.size.border)
                    .border_color(t.border)
                    .child(self.editor.clone())
                    .child(anchor(Part::Editor)),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(t.space.card_gap)
            .px(t.space.card_x)
            .py(t.space.card_y)
            .child(card)
            .child(
                // A flex box: in a plain block the strip's negative inner margin would pull it up.
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(self.strip.clone())
                    .child(anchor(Part::Chips)),
            )
    }
}

impl Focusable for Equalize {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Equalize {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .track_focus(&self.focus)
            .key_context("Equalize")
            .on_action(cx.listener(Self::remove_band))
            .debug_selector(|| "page-equalize".into())
            .relative()
            .size_full();
        match self.app.read(cx).mode() {
            UiMode::Simple => page.child(self.simple.clone()),
            UiMode::Advanced => page
                .child(self.advanced(window, cx))
                .child(tour::anchor(&self.tour, Anchor::Page))
                // Above the page only: the bars stay usable during the tour.
                .child(self.tour.clone()),
        }
    }
}

#[cfg(test)]
mod tests;
