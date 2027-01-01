//! Window chrome for client-side decorations: the title-bar drag region and the three
//! window buttons.

use gpui::{
    App, CursorStyle, Decorations, Div, ElementId, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, ResizeEdge, Stateful, StatefulInteractiveElement, Styled, Window,
    WindowControlArea, actions, div,
};

use super::IconButton;
use crate::icons::Icon;
use crate::theme::ActiveTheme;

actions!(
    chrome,
    [
        /// The close button was pressed. The window's view handles it to ask first;
        /// unhandled, the window closes.
        CloseWindow
    ]
);

/// Turns `bar` into the window's title bar: dragging it moves the window and a double
/// click maximises or restores it. Wrap the controls that sit on it in [`no_drag`].
pub(crate) fn drag_region(
    id: impl Into<ElementId>,
    bar: Div,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    // Windows draws the title bar itself. A drag area there makes every pointer move over
    // the bar a title-bar move, which carries no pressed button: a slider on the bar lost
    // its drag at the first move.
    if cfg!(target_os = "windows") {
        return bar.id(id);
    }
    // Whether a press on the bar is waiting to become a move.
    let armed = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let arm = |to: bool| {
        let armed = armed.clone();
        move |cx: &mut App| armed.update(cx, |armed, _| *armed = to)
    };
    let (press, release, release_out) = (arm(true), arm(false), arm(false));
    bar.id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, move |_, _, cx| press(cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| release(cx))
        .on_mouse_down_out(move |_, _, cx| release_out(cx))
        .on_mouse_move(move |_, window, cx| {
            if armed.update(cx, |armed, _| std::mem::take(armed)) {
                window.start_window_move();
            }
        })
        .on_click(|event, window, _| {
            if event.click_count() == 2 {
                if cfg!(target_os = "macos") {
                    window.titlebar_double_click();
                } else {
                    window.zoom_window();
                }
            }
        })
}

/// Wraps controls on the title bar so that pressing them does not drag the window.
pub(crate) fn no_drag(controls: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(controls)
}

/// Minimise, maximise or restore, and close, for Linux client-side decorations.
///
/// Draws nothing when the compositor decorates the window, and nothing on macOS and
/// Windows, which keep their native buttons.
#[derive(IntoElement)]
pub(crate) struct WindowButtons;

impl RenderOnce for WindowButtons {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let client_side = match window.window_decorations() {
            Decorations::Client { .. } => cfg!(target_os = "linux"),
            Decorations::Server => false,
        };
        let controls = window.window_controls();
        let maximized = window.is_maximized();
        let buttons = client_side.then(|| {
            div()
                .flex()
                .items_center()
                .gap(t.space.s2)
                .children(controls.minimize.then(|| {
                    IconButton::new("minimize", Icon::Minus, "Minimise")
                        .on_click(|_, window, _| window.minimize_window())
                }))
                .children(controls.maximize.then(|| {
                    let (glyph, name) = if maximized {
                        (Icon::CopySimple, "Restore")
                    } else {
                        (Icon::Square, "Maximise")
                    };
                    IconButton::new("maximize", glyph, name)
                        .on_click(|_, window, _| window.zoom_window())
                }))
                .child(
                    IconButton::new("close", Icon::X, "Close")
                        .danger()
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(CloseWindow), cx);
                        }),
                )
        });
        no_drag(div().children(buttons))
    }
}

/// The edges and corners a client-decorated window is resized by: add them as the last
/// children of the window's `relative()` root. None when the compositor decorates the
/// window, on tiled edges, and while maximised or fullscreen.
pub(crate) fn resize_strips(window: &Window, cx: &App) -> Vec<Div> {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };
    if !cfg!(target_os = "linux") || window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    let t = cx.theme();
    let (edge, corner) = (t.space.s4, t.space.s12);
    let strip = |side: ResizeEdge, cursor: CursorStyle| {
        div()
            .absolute()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(side);
            })
    };
    let (ns, ew) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
    let (nwse, nesw) = (
        CursorStyle::ResizeUpLeftDownRight,
        CursorStyle::ResizeUpRightDownLeft,
    );
    let (top, bottom, left, right) = (!tiling.top, !tiling.bottom, !tiling.left, !tiling.right);
    // Corners last: they lie over the ends of the edges.
    [
        top.then(|| {
            strip(ResizeEdge::Top, ns)
                .top_0()
                .left_0()
                .right_0()
                .h(edge)
        }),
        bottom.then(|| {
            strip(ResizeEdge::Bottom, ns)
                .bottom_0()
                .left_0()
                .right_0()
                .h(edge)
        }),
        left.then(|| {
            strip(ResizeEdge::Left, ew)
                .left_0()
                .top_0()
                .bottom_0()
                .w(edge)
        }),
        right.then(|| {
            strip(ResizeEdge::Right, ew)
                .right_0()
                .top_0()
                .bottom_0()
                .w(edge)
        }),
        (top && left).then(|| {
            strip(ResizeEdge::TopLeft, nwse)
                .top_0()
                .left_0()
                .size(corner)
        }),
        (top && right).then(|| {
            strip(ResizeEdge::TopRight, nesw)
                .top_0()
                .right_0()
                .size(corner)
        }),
        (bottom && left).then(|| {
            strip(ResizeEdge::BottomLeft, nesw)
                .bottom_0()
                .left_0()
                .size(corner)
        }),
        (bottom && right).then(|| {
            strip(ResizeEdge::BottomRight, nwse)
                .bottom_0()
                .right_0()
                .size(corner)
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}
