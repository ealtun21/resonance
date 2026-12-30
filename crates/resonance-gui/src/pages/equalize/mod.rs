//! The Equalize page. The composition is final; the parts are placeholders until the
//! `graph`, `bands`, `reference` and `simple` packages land.

pub(crate) mod band_editor;
pub(crate) mod band_strip;
pub(crate) mod graph;
pub(crate) mod reference;
pub(crate) mod simple;
pub(crate) mod tour;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement, Render, Window, div,
    prelude::*,
};

use crate::app::AppHandle;
use crate::kit::{Card, Kicker};
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::theme::ActiveTheme;

use band_editor::BandEditor;
use band_strip::BandStrip;
use graph::Graph;
use reference::ReferenceBar;
use simple::Simple;
use tour::Tour;

pub(crate) struct Equalize {
    app: AppHandle,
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
        Self {
            focus: cx.focus_handle(),
            graph: cx.new(|cx| Graph::new(app.clone(), window, cx)),
            reference: cx.new(|cx| ReferenceBar::new(app.clone(), window, cx)),
            editor: cx.new(|cx| BandEditor::new(app.clone(), window, cx)),
            strip: cx.new(|cx| BandStrip::new(app.clone(), window, cx)),
            simple: cx.new(|cx| Simple::new(app.clone(), window, cx)),
            tour: cx.new(|cx| Tour::new(app.clone(), window, cx)),
            app,
        }
    }

    /// The graph card with the band editor at its foot, then the chip strip.
    fn advanced(&self, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let bands = self
            .app
            .model(cx)
            .state()
            .map_or(0, |state| state.bands.len());
        let card = Card::new()
            .kicker(Kicker::new("Equalizer").note(format!("{bands} bands")))
            .tall_head()
            .head_right(self.reference.clone())
            .flush()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_h_0().child(self.graph.clone()))
            .child(
                div()
                    .flex_none()
                    .border_t(t.size.border)
                    .border_color(t.border)
                    .child(self.editor.clone()),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(t.space.card_gap)
            .px(t.space.card_x)
            .py(t.space.card_y)
            .child(card)
            .child(div().flex_none().child(self.strip.clone()))
    }
}

impl Focusable for Equalize {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Equalize {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .track_focus(&self.focus)
            .key_context("Equalize")
            .debug_selector(|| "page-equalize".into())
            .relative()
            .size_full();
        match self.app.read(cx).mode() {
            UiMode::Simple => page.child(self.simple.clone()),
            UiMode::Advanced => page
                .child(self.advanced(cx))
                // Above the page only: the bars stay usable during the tour.
                .child(self.tour.clone()),
        }
    }
}
