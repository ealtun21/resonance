//! The Equalize page. Advanced mode: the reference controls in a bar, the graph, and the
//! bands in a table beside it, or under it in a narrow window.

pub(crate) mod band_table;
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
use crate::kit::{Divider, ScrollArea};
use crate::model::Model;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::pages::levels::Levels;
use crate::pages::{HeightClass, WidthClass, WindowClass, page_frame};
use crate::theme::ActiveTheme;

use band_table::BandTable;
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
    bands: Entity<BandTable>,
    levels: Entity<Levels>,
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
        let focus = cx.focus_handle();
        Self {
            selection: Selection::of(app.model(cx)),
            past_selections: VecDeque::new(),
            levels: cx.new(|cx| Levels::new(app.clone(), Some(focus.clone()), cx)),
            focus,
            graph: cx.new(|cx| Graph::new(app.clone(), tour.clone(), window, cx)),
            reference: cx.new(|cx| {
                let mut bar = ReferenceBar::new(app.clone(), window, cx);
                bar.show_to(tour.clone());
                bar
            }),
            bands: cx.new(|cx| BandTable::new(app.clone(), cx)),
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

    /// The reference controls in a bar, under it the graph, and the bands beside the graph or,
    /// in a narrow window, under it. The tour can point at each: they carry an anchor.
    fn advanced(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let class = WindowClass::of(window, cx);
        let anchor = |part| tour::anchor(&self.tour, Anchor::Part(part));
        // A low window has less to give to the space between the parts, and to the graph.
        let (gap, graph_min) = match class.height {
            HeightClass::Low => (t.space.s8, t.size.graph_low_h),
            HeightClass::Regular | HeightClass::Tall => (t.space.s12, t.size.graph_min_h),
        };
        let graph = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(graph_min)
            .child(self.graph.clone())
            .child(anchor(Part::Graph));
        let bands = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(self.bands.clone())
            .child(anchor(Part::Bands));
        let body = match class.width {
            WidthClass::Compact => div().flex().flex_col().gap(gap).child(graph).child(bands),
            WidthClass::Regular | WidthClass::Wide => {
                // What one watches while tuning by graph, where the window has the height.
                let docked = window.viewport_size().height >= t.size.dock_min_h;
                let panel = div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(t.size.panel_w)
                    .min_h_0()
                    .child(bands.flex_1())
                    .when(docked, |panel| {
                        panel
                            .child(
                                div()
                                    .flex_none()
                                    .py(t.space.s8)
                                    .child(Divider::horizontal()),
                            )
                            .child(self.levels.clone())
                    });
                div().flex().gap(t.space.gutter).child(graph).child(panel)
            }
        };
        let page = page_frame(window, cx)
            .debug_selector(|| "equalize-advanced".into())
            .flex()
            .flex_col()
            .gap(gap)
            .child(div().flex().flex_none().child(self.reference.clone()))
            .child(body.flex_1().min_h_0());
        match class.width {
            // Graph and table share a height that must be known: the page's, or the least
            // they need, and then the page scrolls.
            WidthClass::Compact => ScrollArea::new("advanced")
                .size_full()
                .child(page.min_h(t.size.page_least_h))
                .into_any_element(),
            WidthClass::Regular | WidthClass::Wide => page.into_any_element(),
        }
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
