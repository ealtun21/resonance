//! The three-step tour of the graph: a scrim over the Equalize page, a ring around the
//! part a step is about and a card that explains it.

use gpui::{
    Animation, AnimationExt, App, Bounds, ClickEvent, Context, Div, Empty, Entity, FocusHandle,
    IntoElement, KeyDownEvent, Pixels, Render, Role, Size, Subscription, Window, canvas, div,
    point, prelude::*, size,
};

use crate::app::AppHandle;
use crate::icons::{Icon, icon};
use crate::kit::{self, Button, FocusNext, FocusPrev};
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint, Tokens};

/// The card is never wider than this share of the page.
const CARD_MAX_SHARE: f32 = 0.82;

/// The parts of the page the tour points at, in the order of its steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Graph,
    Bands,
    Reference,
}

impl Part {
    const ALL: [Self; 3] = [Self::Graph, Self::Bands, Self::Reference];

    const fn index(self) -> usize {
        match self {
            Self::Graph => 0,
            Self::Bands => 1,
            Self::Reference => 2,
        }
    }

    fn next(self) -> Option<Self> {
        Self::ALL.get(self.index() + 1).copied()
    }

    fn back(self) -> Option<Self> {
        Self::ALL.get(self.index().checked_sub(1)?).copied()
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Graph => Icon::HandGrabbing,
            Self::Bands => Icon::Faders,
            Self::Reference => Icon::Waveform,
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Graph => "Shape sound on the graph",
            Self::Bands => "Every band in one table",
            Self::Reference => "EQ by eye, or let it fit itself",
        }
    }

    const fn text(self) -> &'static str {
        match self {
            Self::Graph => {
                "Every dot on the graph is an EQ band. Drag one to move its frequency and \
                 gain, right-drag up or down to narrow or widen it (Q), and double-click any \
                 empty spot to add a new band right there."
            }
            Self::Bands => {
                "Each row is a band: switch it off, pick its filter type, or type an exact \
                 frequency, gain and Q. Click a row to select its band on the graph. Solo \
                 plays the selected band alone. Slope, Mid/Side scope and dynamic EQ appear \
                 here once they are switched on in Setup."
            }
            Self::Reference => {
                "Reference overlays a target curve and your headphone\u{2019}s measurement. \
                 Keep the result curve inside the shaded bounds, or press Auto-EQ and the \
                 bands are fitted for you."
            }
        }
    }
}

/// Something whose place on screen the tour has to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    /// The whole Equalize page: the scrim covers it.
    Page,
    Part(Part),
}

/// Where the anchors were last drawn, in window coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Places {
    page: Bounds<Pixels>,
    graph: Bounds<Pixels>,
    bands: Bounds<Pixels>,
    reference: Bounds<Pixels>,
}

impl Places {
    const fn slot(&mut self, anchor: Anchor) -> &mut Bounds<Pixels> {
        match anchor {
            Anchor::Page => &mut self.page,
            Anchor::Part(Part::Graph) => &mut self.graph,
            Anchor::Part(Part::Bands) => &mut self.bands,
            Anchor::Part(Part::Reference) => &mut self.reference,
        }
    }

    /// The ring around `part`, in page coordinates: a little clear of the part itself.
    fn ring(&self, part: Part, t: &Tokens) -> Bounds<Pixels> {
        let part = match part {
            Part::Graph => self.graph,
            Part::Bands => self.bands,
            Part::Reference => self.reference,
        };
        Bounds::new(part.origin - self.page.origin, part.size).dilate(t.space.s4)
    }
}

/// Notes where a part of the page is drawn. Goes into the element that wraps the part.
pub(crate) fn anchor(tour: &Entity<Tour>, which: Anchor) -> impl IntoElement + use<> {
    let tour = tour.clone();
    canvas(
        move |bounds, window, cx| {
            if tour.update(cx, |tour, _| tour.place(which, bounds)) {
                // The open tour was laid out before this was known: draw it again.
                window.defer(cx, move |_, cx| tour.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The edge of the page the card hangs from, and how far from it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Edge {
    Top(Pixels),
    Bottom(Pixels),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    left: Pixels,
    edge: Edge,
}

/// The card goes where there is the most room: under the ring or above it, centred on it and
/// inside the page. A part as tall as the graph gets it at its side, where the page has the
/// room, so that the part stays whole; else inside its lower edge.
fn place_card(page: Size<Pixels>, ring: Bounds<Pixels>, width: Pixels, gap: Pixels) -> Placement {
    let (above, inside, below) = (ring.top(), ring.size.height, page.height - ring.bottom());
    let tall = inside >= above && inside >= below;
    let (before, after) = (ring.left(), page.width - ring.right());
    if tall && before.max(after) >= width + gap * 2.0 {
        let left = if after >= before {
            ring.right() + gap
        } else {
            ring.left() - gap - width
        };
        return Placement {
            left,
            edge: Edge::Top(ring.top().max(gap)),
        };
    }
    let edge = if tall {
        Edge::Bottom(below + gap)
    } else if below >= above {
        Edge::Top(ring.bottom() + gap)
    } else {
        Edge::Bottom(page.height - ring.top() + gap)
    };
    let left = (ring.center().x - width / 2.0)
        .min(page.width - width - gap)
        .max(gap);
    Placement { left, edge }
}

/// The rectangle `progress` of the way from `from` to `to`.
fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, progress: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * progress;
    Bounds::new(
        point(mix(from.left(), to.left()), mix(from.top(), to.top())),
        size(
            mix(from.size.width, to.size.width),
            mix(from.size.height, to.size.height),
        ),
    )
}

/// The scrim around `hole`, and the ring on its edge with a halo around it.
fn spotlight(hole: Bounds<Pixels>, t: &Tokens) -> [Div; 6] {
    let shade = || div().absolute().bg(t.scrim);
    let ring = hole.dilate(t.size.focus_ring);
    let halo = ring.dilate(t.space.s4);
    [
        shade().top_0().left_0().right_0().h(hole.top()),
        shade().top(hole.bottom()).left_0().right_0().bottom_0(),
        shade()
            .top(hole.top())
            .left_0()
            .w(hole.left())
            .h(hole.size.height),
        shade()
            .top(hole.top())
            .left(hole.right())
            .right_0()
            .h(hole.size.height),
        // A shadow would fill the hole as well: the glow is a second, faint ring.
        div()
            .absolute()
            .top(halo.top())
            .left(halo.left())
            .w(halo.size.width)
            .h(halo.size.height)
            .rounded(t.radius.control + t.space.s4)
            .border(t.space.s4)
            .border_color(t.accent_tint(Tint::Halo)),
        div()
            .debug_selector(|| "tour-ring".into())
            .absolute()
            .top(ring.top())
            .left(ring.left())
            .w(ring.size.width)
            .h(ring.size.height)
            // No rounder than this, or the square hole shows outside the ring's corners.
            .rounded(t.radius.control)
            .border(t.size.focus_ring)
            .border_color(t.accent),
    ]
}

/// Whether the window is tall enough for the card next to what it points at. The way in on the
/// graph goes away at the same height.
pub(crate) fn has_room(window: &Window, cx: &App) -> bool {
    window.viewport_size().height >= cx.theme().size.dialog_tall_h
}

/// Whether the tour still starts by itself the first time the page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoStart {
    Armed,
    Done,
}

pub(crate) struct Tour {
    app: AppHandle,
    focus: FocusHandle,
    /// Tracked by an element after the card: Shift-Tab wraps from here.
    end: FocusHandle,
    /// The step on screen; `None` while the tour is closed.
    step: Option<Part>,
    /// The part the ring glides from.
    from: Part,
    places: Places,
    auto: AutoStart,
    /// What had the keyboard before the tour took it.
    return_to: Option<FocusHandle>,
    /// The mode the tour was started from and goes back to, when that is not Advanced.
    back_to: Option<UiMode>,
    _mode_watch: Subscription,
}

impl Tour {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mode_watch = app.subscribe_in(window, cx, Self::on_changes);
        Self {
            app,
            focus: cx.focus_handle(),
            end: cx.focus_handle(),
            step: None,
            from: Part::Graph,
            places: Places::default(),
            // Tests of the page and of the parts under it start without the tour over them.
            auto: if cfg!(test) {
                AutoStart::Done
            } else {
                AutoStart::Armed
            },
            return_to: None,
            back_to: None,
            _mode_watch: mode_watch,
        }
    }

    pub(crate) const fn is_open(&self) -> bool {
        self.step.is_some()
    }

    /// The bars stay usable during the tour: a mode picked there ends it, and is kept.
    fn on_changes(&mut self, changes: Changes, _: &mut Window, cx: &mut Context<Self>) {
        if changes.contains(Changes::PREFS)
            && self.is_open()
            && self.app.read(cx).mode() != UiMode::Advanced
        {
            (self.step, self.back_to, self.return_to) = (None, None, None);
            cx.notify();
        }
    }

    /// Start the tour. It shows the page in Advanced mode, whatever mode it is started from.
    pub(crate) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            return;
        }
        let mode = self.app.read(cx).mode();
        if mode != UiMode::Advanced {
            self.back_to = Some(mode);
            self.app
                .update(cx, |session| session.set_mode(UiMode::Advanced));
        }
        self.return_to = window.focused(cx);
        (self.step, self.from) = (Some(Part::Graph), Part::Graph);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = None;
        if let Some(mode) = self.back_to.take() {
            self.app.update(cx, |session| session.set_mode(mode));
        }
        if let Some(focus) = self.return_to.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn show(&mut self, part: Part, cx: &mut Context<Self>) {
        if let Some(now) = self.step.replace(part) {
            self.from = now;
        }
        cx.notify();
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step.and_then(Part::next) {
            Some(next) => self.show(next, cx),
            None => self.close(window, cx),
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(back) = self.step.and_then(Part::back) {
            self.show(back, cx);
        }
    }

    /// Note where `anchor` was drawn; tells whether the open tour has to be drawn again.
    fn place(&mut self, anchor: Anchor, bounds: Bounds<Pixels>) -> bool {
        let slot = self.places.slot(anchor);
        let moved = *slot != bounds;
        *slot = bounds;
        moved && self.is_open()
    }

    /// The first time the page shows in Advanced mode the tour starts by itself. In a window
    /// too low for it, it waits for a taller one.
    fn auto_start(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.auto == AutoStart::Done || !has_room(window, cx) {
            return;
        }
        self.auto = AutoStart::Done;
        if !self.app.model(cx).prefs().tour_seen {
            cx.defer_in(window, |this, window, cx| {
                this.app.update(cx, |session| {
                    session.model.update_prefs(|prefs| prefs.tour_seen = true);
                });
                this.open(window, cx);
            });
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => self.close(window, cx),
            "right" => self.next(window, cx),
            "left" => self.back(cx),
            // A focused button answers Enter itself.
            "enter" if self.focus.is_focused(window) => self.next(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn card(&self, step: Part, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.places.page.size;
        let width = t.size.dialog_w.min(page.width * CARD_MAX_SHARE);
        let placement = place_card(page, self.places.ring(step, t), width, t.space.s12);
        let last = step.next().is_none();
        let head = div()
            .flex()
            .items_center()
            .gap(t.space.s8)
            .child(icon(step.icon()).size(t.size.icon_lg).color(t.accent))
            .child(
                div()
                    .flex_1()
                    .text_spec(t.role(TextRole::DialogTitle))
                    .child(step.title()),
            )
            .child(
                div()
                    .flex_none()
                    .text_spec(t.role(TextRole::Caption))
                    .child(format!("{} / {}", step.index() + 1, Part::ALL.len())),
            );
        let skip = Button::new("tour-skip", "Skip")
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        let next = Button::new("tour-next", if last { "Got it" } else { "Next" })
            .primary()
            .on_click(cx.listener(|this, _, window, cx| this.next(window, cx)));
        div()
            .id("tour-card")
            .debug_selector(|| "tour-card".into())
            .absolute()
            .left(placement.left)
            .map(|card| match placement.edge {
                Edge::Top(offset) => card.top(offset),
                Edge::Bottom(offset) => card.bottom(offset),
            })
            .w(width)
            .occlude()
            .flex()
            .flex_col()
            .gap(t.space.s10)
            .px(t.space.s16)
            .py(t.space.s16)
            .bg(t.popover)
            .border(t.size.border)
            .border_color(t.accent_ramp.s800)
            .rounded(t.radius.dialog)
            .shadow(t.shadow_dialog())
            .role(Role::Dialog)
            .aria_label(step.title())
            .child(head)
            .child(div().text_spec(t.role(TextRole::Body)).child(step.text()))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(t.space.s8)
                    .when(!last, |row| {
                        row.child(div().debug_selector(|| "tour-skip".into()).child(skip))
                    })
                    .child(div().debug_selector(|| "tour-next".into()).child(next)),
            )
    }
}

impl Render for Tour {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.auto_start(window, cx);
        let Some(step) = self.step else {
            return Empty.into_any_element();
        };
        let t = cx.theme().clone();
        let (from, to) = (self.places.ring(self.from, &t), self.places.ring(step, &t));
        let glide = Animation::new(t.motion.glide).with_easing(t.motion.ease);
        let lit = {
            let t = t.clone();
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .with_animation(
                    ("tour-ring", step.index()),
                    glide,
                    move |layer, progress| {
                        layer.children(spotlight(between(from, to, progress), &t))
                    },
                )
        };
        div()
            .id("tour")
            .track_focus(&self.focus)
            .key_context("Tour")
            .debug_selector(|| "tour".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            // The page under the scrim takes no clicks; one on the scrim skips the tour.
            .occlude()
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                // Enter is a click on whatever has the focus, and here it means the next step.
                if event.mouse_position().is_some() {
                    this.close(window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                if !kit::focus_next_within(&this.focus, window, cx) {
                    window.focus(&this.focus, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                if !kit::focus_prev_within(&this.focus, &this.end, window, cx) {
                    window.focus(&this.focus, cx);
                }
            }))
            .child(lit)
            .child(self.card(step, &t, cx))
            .child(div().track_focus(&self.end))
            .into_any_element()
    }
}

#[cfg(test)]
impl Tour {
    /// Let the tour start by itself again, as it does outside tests.
    pub(crate) const fn arm(&mut self) {
        self.auto = AutoStart::Armed;
    }
}

#[cfg(test)]
mod tests;
