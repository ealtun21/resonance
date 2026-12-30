//! Capability spike for the gpui client: one window that exercises each framework
//! feature the real client needs. Throwaway content, to be replaced by the client.
#![allow(clippy::pedantic, reason = "throwaway spike")]

mod text_input;

use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui::{
    Anchor, App, AssetSource, BorderStyle, Bounds, Context, CursorStyle, Decorations,
    DispatchPhase, Entity, FocusHandle, FontFeatures, FontWeight, Hitbox, HitboxBehavior,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    Point, ResizeEdge, ScrollEvent, SharedString, TextAlign, TextRun, TitlebarOptions, Window,
    WindowBounds, WindowDecorations, WindowOptions, actions, anchored, canvas, deferred, div, fill,
    point, prelude::*, px, quad, relative, rgb, rgba, size, svg, uniform_list,
};
use text_input::TextInput;

actions!(spike, [Undo, Cancel]);

const APP_ID: &str = "io.github.ealtun21.Resonance";
const FONT: &str = "Inter";
const BG: u32 = 0x1b1d23;
const PANEL: u32 = 0x23262e;
const RAISED: u32 = 0x2d313b;
const BORDER: u32 = 0x3a3f4b;
const TEXT: u32 = 0xe6e8ee;
const MUTED: u32 = 0x9aa1b0;
const ACCENT: u32 = 0x4da3ff;
const ON_ACCENT: u32 = 0x0b0c0f;
const PRESETS: [&str; 5] = [
    "Flat",
    "Bass boost",
    "Vocal clarity",
    "Harman target",
    "Night mode",
];
const SLIDER_WIDTH: f32 = 180.;
const THUMB: f32 = 14.;

static STARTED: OnceLock<Instant> = OnceLock::new();

// (h) Icons are embedded in the binary and served to gpui's `svg()` element.
const ICONS: &[(&str, &[u8])] = &[
    (
        "icons/equalizer.svg",
        include_bytes!("../assets/icons/equalizer.svg"),
    ),
    (
        "icons/chevron-down.svg",
        include_bytes!("../assets/icons/chevron-down.svg"),
    ),
    (
        "icons/minimize.svg",
        include_bytes!("../assets/icons/minimize.svg"),
    ),
    (
        "icons/maximize.svg",
        include_bytes!("../assets/icons/maximize.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../assets/icons/close.svg"),
    ),
];

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, data)| Cow::Borrowed(*data)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}

/// gpui reports the graphics adapter it picked through the `log` crate.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "[{}] {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

/// (j) Fed from a plain thread; its own entity so a new level notifies only this view.
struct Meter {
    level: f32,
}

impl Render for Meter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(160.))
            .h(px(8.))
            .flex_none()
            .rounded_full()
            .bg(rgb(PANEL))
            .overflow_hidden()
            .child(div().h_full().w(relative(self.level)).bg(rgb(0x41c98a)))
    }
}

/// A tooltip is drawn outside the window's element tree, so it inherits no text style.
struct Tooltip(&'static str);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(ON_ACCENT))
            .font_family(FONT)
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .child(self.0)
    }
}

struct Spike {
    focus: FocusHandle,
    input: Entity<TextInput>,
    meter: Entity<Meter>,
    /// Band nodes, normalised to the plot: x and y in 0..=1 from the top left.
    nodes: Vec<Point<f32>>,
    dragged_node: Option<usize>,
    right_drag_from: Option<Point<Pixels>>,
    status: SharedString,
    clicks: usize,
    undos: usize,
    slider: f32,
    slider_dragging: bool,
    dropdown_open: bool,
    dropdown_button_hovered: bool,
    preset: usize,
    selected_row: Option<usize>,
    title_drag_armed: bool,
}

impl Spike {
    fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Type here...", cx));
        let meter = cx.new(|_| Meter { level: 0. });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();

        // (j) A plain thread produces values; a foreground task awaits them and updates the UI.
        // SPIKE_METER_MS sets the update interval, for measuring the cost of repainting; 0 = off.
        let interval = std::env::var("SPIKE_METER_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .unwrap_or(100);
        let (sender, receiver) = async_channel::bounded::<f32>(8);
        std::thread::spawn(move || {
            let mut phase = 0.0_f32;
            // Ends when the receiving task is gone (window closed).
            while interval > 0 && sender.send_blocking(0.5 + 0.45 * phase.sin()).is_ok() {
                phase += 0.0035 * interval as f32;
                std::thread::sleep(Duration::from_millis(interval));
            }
        });
        let weak_meter = meter.downgrade();
        cx.spawn(async move |_, cx| {
            while let Ok(level) = receiver.recv().await {
                let updated = weak_meter.update(cx, |meter, cx| {
                    meter.level = level;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            focus: cx.focus_handle(),
            input,
            meter,
            nodes: vec![
                point(0.18, 0.35),
                point(0.45, 0.62),
                point(0.72, 0.42),
                point(0.9, 0.55),
            ],
            dragged_node: None,
            right_drag_from: None,
            status: "ready".into(),
            clicks: 0,
            undos: 0,
            slider: 0.4,
            slider_dragging: false,
            dropdown_open: false,
            dropdown_button_hovered: false,
            preset: 0,
            selected_row: None,
            title_drag_armed: false,
        }
    }

    fn report(&mut self, message: String, cx: &mut Context<Self>) {
        eprintln!("{message}");
        self.status = message.into();
        cx.notify();
    }

    // (i) Key bindings arrive as actions.
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.undos += 1;
        self.report(format!("action Undo #{}", self.undos), cx);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.dropdown_open = false;
        self.report("action Cancel".into(), cx);
    }

    /// (l) Our own title bar, shown when the compositor leaves decorations to the client.
    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("title-bar")
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pl_3()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            // The move starts on the first motion, not on the press: a press may still
            // become a double click, and a window move swallows the release.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.title_drag_armed = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.title_drag_armed = false),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
                if this.title_drag_armed && event.dragging() {
                    this.title_drag_armed = false;
                    window.start_window_move();
                }
            }))
            .on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.zoom_window();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("icons/equalizer.svg", ACCENT))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Resonance")),
            )
            .child(
                div()
                    .flex()
                    .h_full()
                    .child(window_button("minimize", |window| window.minimize_window()))
                    .child(window_button("maximize", |window| window.zoom_window()))
                    .child(window_button("close", |window| window.remove_window())),
            )
    }

    /// (a) The bundled font at the sizes and weights the client uses.
    fn text_samples(&self) -> impl IntoElement {
        let sample = |size: f32, weight: FontWeight, name: &str| {
            div().text_size(px(size)).font_weight(weight).child(format!(
                "{name} {size} px  Preamp -3.5 dB, 1 kHz, Q 1.41, Harman target"
            ))
        };
        let tabular = FontFeatures(Arc::new(vec![("tnum".into(), 1)]));
        let numbers = |label: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_end()
                .child(div().text_color(rgb(MUTED)).child(label))
                .child("1111.11")
                .child("8888.88")
        };
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap_8()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(sample(11., FontWeight::NORMAL, "Regular"))
                    .child(sample(12., FontWeight::NORMAL, "Regular"))
                    .child(sample(13., FontWeight::MEDIUM, "Medium"))
                    .child(sample(16., FontWeight::SEMIBOLD, "SemiBold")),
            )
            .child(numbers("proportional"))
            .child(numbers("tabular").font_features(tabular))
            .child(div().font_family("Adwaita Mono").child("mono: 1111.11 Hz"))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(icon("icons/equalizer.svg", TEXT))
                    .child(icon("icons/equalizer.svg", ACCENT).size(px(24.)))
                    .child(icon("icons/equalizer.svg", 0x41c98a).size(px(32.))),
            )
    }

    /// (b) Custom painting with mouse handling that outlives the element's bounds.
    fn plot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let nodes = self.nodes.clone();
        let dragged = self.dragged_node;
        div()
            .h(px(260.))
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(0x16181d))
            .overflow_hidden()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                this.report(
                    format!(
                        "scroll on plot: dx {:.1} dy {:.1} ({:?})",
                        f32::from(delta.x),
                        f32::from(delta.y),
                        event.delta
                    ),
                    cx,
                );
            }))
            .child(
                canvas(
                    // A hitbox makes "is the pointer on the plot" respect whatever covers it.
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        paint_plot(bounds, &hitbox, &nodes, dragged, &entity, window, cx);
                    },
                )
                .size_full(),
            )
    }

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.slider;
        let entity = cx.entity();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            // (c)
            .child(self.input.clone())
            // (d)
            .child(
                div()
                    .id("button")
                    // Lets a test find this element's bounds by name.
                    .debug_selector(|| "counter".into())
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(RAISED)))
                    .active(|style| style.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
                    .tooltip(|_, cx| cx.new(|_| Tooltip("Counts its clicks")).into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clicks += 1;
                        cx.notify();
                    }))
                    .child(format!("Clicked {}", self.clicks)),
            )
            // (e)
            .child(
                div()
                    .w(px(SLIDER_WIDTH))
                    .h(px(20.))
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(BORDER))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(value))
                                    .rounded_full()
                                    .bg(rgb(ACCENT)),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(3.))
                            .left(px(value * (SLIDER_WIDTH - THUMB)))
                            .size(px(THUMB))
                            .rounded_full()
                            .bg(rgb(TEXT)),
                    )
                    .child(
                        canvas(
                            |bounds, window, _| {
                                window.insert_hitbox(bounds, HitboxBehavior::Normal)
                            },
                            move |bounds, hitbox, window, _| {
                                slider_events(bounds, hitbox, entity, window)
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            .child(div().w(px(36.)).child(format!("{value:.2}")))
            // (f)
            .child(self.dropdown(cx))
            .child(self.meter.clone())
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(format!("undo x{}", self.undos)),
            )
    }

    /// (f) A list anchored under its button, drawn above everything else.
    fn dropdown(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.dropdown_open.then(|| {
            deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .id("dropdown-list")
                            .occlude()
                            .mt_1()
                            .w(px(170.))
                            .py_1()
                            .flex()
                            .flex_col()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(PANEL))
                            .shadow_lg()
                            // A press on the button is also "outside": leave that one to the
                            // button's click, or the list would close and open again.
                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                if !this.dropdown_button_hovered {
                                    this.dropdown_open = false;
                                    cx.notify();
                                }
                            }))
                            .children(PRESETS.iter().enumerate().map(|(ix, name)| {
                                div()
                                    .id(("preset", ix))
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.preset = ix;
                                        this.dropdown_open = false;
                                        cx.notify();
                                    }))
                                    .child(*name)
                            })),
                    ),
            )
            .priority(1)
        });
        div()
            .child(
                div()
                    .id("dropdown")
                    .w(px(170.))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(RAISED)))
                    .on_hover(
                        cx.listener(|this, hovered, _, _| this.dropdown_button_hovered = *hovered),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dropdown_open = !this.dropdown_open;
                        cx.notify();
                    }))
                    .child(PRESETS[self.preset])
                    .child(icon("icons/chevron-down.svg", MUTED)),
            )
            .children(list)
    }

    /// (g) 200 rows, only the visible ones are built.
    fn rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected_row;
        div()
            .flex_1()
            .min_h(px(0.))
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .child(
                uniform_list(
                    "rows",
                    200,
                    cx.processor(move |_, range: Range<usize>, _, cx| {
                        range
                            .map(|ix| {
                                div()
                                    .id(ix)
                                    .w_full()
                                    .h(px(24.))
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .when(selected == Some(ix), |row| row.bg(rgba(0x4da3ff33)))
                                    .hover(|style| style.bg(rgba(0xffffff12)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_row = Some(ix);
                                        cx.notify();
                                    }))
                                    .child(format!("Row {}", ix + 1))
                                    .child(
                                        div()
                                            .text_color(rgb(MUTED))
                                            .child(format!("{} Hz", 20 + ix * 100)),
                                    )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full(),
            )
    }
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(started) = STARTED.get()
            && self.status.as_ref() == "ready"
        {
            self.status = format!("first render after {} ms", started.elapsed().as_millis()).into();
            eprintln!("{}", self.status);
        }
        // (l) The compositor may decorate the window itself (tiling ones usually do).
        let client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
        let title_bar = client_decorated.then(|| self.title_bar(cx));
        let resizable = client_decorated && !window.is_maximized() && !window.is_fullscreen();
        let summary = format!(
            "{}   |   input: {:?}   |   preset: {}   |   row: {}   |   decorations: {:?}",
            self.status,
            self.input.read(cx).content,
            PRESETS[self.preset],
            self.selected_row
                .map_or("-".to_string(), |ix| (ix + 1).to_string()),
            window.window_decorations(),
        );
        div()
            .track_focus(&self.focus)
            .key_context("Spike")
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::cancel))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(FONT)
            .text_size(px(13.))
            .children(title_bar)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .child(self.text_samples())
                    .child(self.plot(cx))
                    .child(self.controls(cx))
                    .child(self.rows(cx))
                    .child(
                        div()
                            .flex_none()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(summary),
                    ),
            )
            .when(resizable, |root| root.children(resize_handles()))
    }
}

/// (h) Tinted through the element's text colour: only the alpha of the SVG is used.
fn icon(path: &'static str, color: u32) -> gpui::Svg {
    svg()
        .path(path)
        .size(px(16.))
        .flex_none()
        .text_color(rgb(color))
}

fn window_button(name: &'static str, action: fn(&mut Window)) -> impl IntoElement {
    let path = ICONS
        .iter()
        .map(|(path, _)| *path)
        .find(|path| path.contains(name))
        .unwrap_or("");
    div()
        .id(name)
        .w(px(40.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(|style| style.bg(rgb(BORDER)))
        // Keep the press from the bar underneath, which would arm a window move.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, _| action(window))
        .child(icon(path, MUTED))
}

/// (l) Invisible strips along the window edges that start an interactive resize.
fn resize_handles() -> impl Iterator<Item = impl IntoElement> {
    use ResizeEdge::*;
    let (edge, corner) = (px(5.), px(12.));
    [
        Top,
        Bottom,
        Left,
        Right,
        TopLeft,
        TopRight,
        BottomLeft,
        BottomRight,
    ]
    .into_iter()
    .map(move |side| {
        let handle = div()
            .absolute()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(side);
            });
        match side {
            Top => handle
                .top_0()
                .left_0()
                .right_0()
                .h(edge)
                .cursor(CursorStyle::ResizeUpDown),
            Bottom => handle
                .bottom_0()
                .left_0()
                .right_0()
                .h(edge)
                .cursor(CursorStyle::ResizeUpDown),
            Left => handle
                .left_0()
                .top_0()
                .bottom_0()
                .w(edge)
                .cursor(CursorStyle::ResizeLeftRight),
            Right => handle
                .right_0()
                .top_0()
                .bottom_0()
                .w(edge)
                .cursor(CursorStyle::ResizeLeftRight),
            TopLeft => handle
                .top_0()
                .left_0()
                .size(corner)
                .cursor(CursorStyle::ResizeUpLeftDownRight),
            TopRight => handle
                .top_0()
                .right_0()
                .size(corner)
                .cursor(CursorStyle::ResizeUpRightDownLeft),
            BottomLeft => handle
                .bottom_0()
                .left_0()
                .size(corner)
                .cursor(CursorStyle::ResizeUpRightDownLeft),
            BottomRight => handle
                .bottom_0()
                .right_0()
                .size(corner)
                .cursor(CursorStyle::ResizeUpLeftDownRight),
        }
    })
}

fn paint_plot(
    bounds: Bounds<Pixels>,
    hitbox: &Hitbox,
    nodes: &[Point<f32>],
    dragged: Option<usize>,
    entity: &Entity<Spike>,
    window: &mut Window,
    cx: &mut App,
) {
    let (left, top) = (bounds.left(), bounds.top());
    let (width, height) = (bounds.size.width, bounds.size.height);
    let at = move |p: Point<f32>| point(left + width * p.x, top + height * p.y);

    // Log-frequency grid, 20 Hz to 20 kHz, with labels painted as text.
    for decade in [10_f32, 100., 1000., 10000.] {
        for step in 1..10 {
            let frequency = decade * step as f32;
            if !(20.0..=20000.0).contains(&frequency) {
                continue;
            }
            let x = left + width * ((frequency / 20.).log10() / 3.);
            let color = if step == 1 {
                rgba(0xffffff2e)
            } else {
                rgba(0xffffff12)
            };
            window.paint_quad(fill(
                Bounds::new(point(x, top), size(px(1.), height)),
                color,
            ));
            if step == 1 {
                let label: SharedString = if frequency < 1000. {
                    format!("{frequency:.0}").into()
                } else {
                    format!("{:.0}k", frequency / 1000.).into()
                };
                let run = TextRun {
                    len: label.len(),
                    font: window.text_style().font(),
                    color: rgb(MUTED).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(label, px(11.), &[run], None);
                let origin = point(x + px(4.), top + height - px(18.));
                if let Err(error) = line.paint(origin, px(14.), TextAlign::Left, None, window, cx) {
                    eprintln!("label not painted: {error:#}");
                }
            }
        }
    }
    for step in 1..6 {
        let y = top + height * (step as f32 / 6.);
        let color = if step == 3 {
            rgba(0xffffff2e)
        } else {
            rgba(0xffffff12)
        };
        window.paint_quad(fill(
            Bounds::new(point(left, y), size(width, px(1.))),
            color,
        ));
    }

    // The response: a sum of bells around the nodes, one point every two pixels.
    let response = |x: f32| {
        let bells: f32 = nodes
            .iter()
            .map(|node| (node.y - 0.5) * (-((x - node.x) / 0.07).powi(2)).exp())
            .sum();
        (0.5 + bells).clamp(0.02, 0.98)
    };
    let steps = (f32::from(width) / 2.).max(2.) as usize;
    let points: Vec<_> = (0..=steps)
        .map(|step| {
            let x = step as f32 / steps as f32;
            at(point(x, response(x)))
        })
        .collect();

    let mut area = PathBuilder::fill();
    area.move_to(point(left, top + height));
    for point in &points {
        area.line_to(*point);
    }
    area.line_to(point(left + width, top + height));
    area.close();
    if let Ok(path) = area.build() {
        window.paint_path(path, rgba(0x4da3ff2b));
    }

    let mut curve = PathBuilder::stroke(px(2.));
    curve.move_to(points[0]);
    for point in &points[1..] {
        curve.line_to(*point);
    }
    if let Ok(path) = curve.build() {
        window.paint_path(path, rgb(ACCENT));
    }

    for (ix, node) in nodes.iter().enumerate() {
        let radius = if dragged == Some(ix) { px(8.) } else { px(6.) };
        let circle = Bounds::centered_at(at(*node), size(radius * 2., radius * 2.));
        window.paint_quad(quad(
            circle,
            radius,
            rgb(ACCENT),
            px(2.),
            rgb(0xffffff),
            BorderStyle::default(),
        ));
    }
    window.set_cursor_style(CursorStyle::Crosshair, hitbox);

    // Listeners registered while painting belong to the window, not to an element: they
    // see every mouse event until the next frame, so a drag continues outside the plot.
    window.on_mouse_event({
        let (entity, hitbox, nodes) = (entity.clone(), hitbox.clone(), nodes.to_vec());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            entity.update(cx, |this, cx| match event.button {
                MouseButton::Left => {
                    this.dragged_node = nodes.iter().position(|node| {
                        let offset = event.position - at(*node);
                        f32::from(offset.x).hypot(f32::from(offset.y)) < 12.
                    });
                    cx.notify();
                }
                MouseButton::Right => {
                    this.right_drag_from = Some(event.position);
                    this.report("right button down on plot".into(), cx);
                }
                _ => {}
            });
        }
    });
    window.on_mouse_event({
        let entity = entity.clone();
        move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            entity.update(cx, |this, cx| {
                if let Some(ix) = this.dragged_node {
                    let (x, y) = (
                        (event.position.x - left) / width,
                        (event.position.y - top) / height,
                    );
                    this.nodes[ix] = point(x.clamp(0., 1.), y.clamp(0., 1.));
                    cx.notify();
                } else if let Some(from) = this.right_drag_from {
                    let offset = event.position - from;
                    this.report(
                        format!(
                            "right drag on plot: dx {:.0} dy {:.0}",
                            f32::from(offset.x),
                            f32::from(offset.y)
                        ),
                        cx,
                    );
                }
            });
        }
    });
    window.on_mouse_event({
        let entity = entity.clone();
        move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                entity.update(cx, |this, cx| {
                    if this.dragged_node.take().is_some() | this.right_drag_from.take().is_some() {
                        cx.notify();
                    }
                });
            }
        }
    });
}

/// (e) The slider follows the pointer from a press on it until the release, wherever that is.
fn slider_events(
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    entity: Entity<Spike>,
    window: &mut Window,
) {
    let value_at = move |x: Pixels| {
        ((x - bounds.left() - px(THUMB / 2.)) / (bounds.size.width - px(THUMB))).clamp(0., 1.)
    };
    window.on_mouse_event({
        let entity = entity.clone();
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && event.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                entity.update(cx, |this, cx| {
                    this.slider_dragging = true;
                    this.slider = value_at(event.position.x);
                    cx.notify();
                });
            }
        }
    });
    window.on_mouse_event({
        let entity = entity.clone();
        move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                entity.update(cx, |this, cx| {
                    if this.slider_dragging {
                        this.slider = value_at(event.position.x);
                        cx.notify();
                    }
                });
            }
        }
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            entity.update(cx, |this, _| this.slider_dragging = false);
        }
    });
}

fn bind_keys(cx: &mut App) {
    text_input::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-z", Undo, None),
        KeyBinding::new("escape", Cancel, None),
    ]);
}

fn main() {
    STARTED.get_or_init(Instant::now);
    if log::set_logger(&StderrLog).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    gpui_platform::application()
        .with_assets(Assets)
        .run(|cx: &mut App| {
            // (a) Fonts are embedded and registered by family name.
            let fonts = [
                include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice(),
                include_bytes!("../assets/fonts/Inter-Medium.ttf").as_slice(),
                include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice(),
            ];
            if let Err(error) = cx
                .text_system()
                .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
            {
                eprintln!("bundled fonts not loaded: {error:#}");
            }
            bind_keys(cx);

            // (k) Window options.
            let window_size = std::env::var("RESONANCE_WINDOW_SIZE")
                .ok()
                .and_then(|value| {
                    let (width, height) = value.split_once('x')?;
                    Some(size(px(width.parse().ok()?), px(height.parse().ok()?)))
                })
                .unwrap_or(size(px(1240.), px(760.)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    window_size,
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Resonance".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                app_id: Some(APP_ID.into()),
                window_min_size: Some(size(px(720.), px(480.))),
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                match window.gpu_specs() {
                    Some(gpu) => eprintln!(
                        "gpu: {} (driver {} {}, software: {})",
                        gpu.device_name, gpu.driver_name, gpu.driver_info, gpu.is_software_emulated
                    ),
                    None => eprintln!("gpu: not reported on this platform"),
                }
                eprintln!("compositor: {}", cx.compositor_name());
                let view = cx.new(Spike::new);
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
                view
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};

    use super::*;

    // Runs without a display: the test platform lays out and dispatches, but draws nothing.
    #[gpui::test]
    fn keys_and_clicks_reach_the_view(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let view = Spike::new(cx);
            window.focus(&view.focus, cx);
            view
        });

        cx.simulate_keystrokes("ctrl-z ctrl-z");
        assert_eq!(view.read_with(cx, |view, _| view.undos), 2);

        let button = cx.debug_bounds("counter").expect("the button is drawn");
        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(view.read_with(cx, |view, _| view.clicks), 1);
    }
}
