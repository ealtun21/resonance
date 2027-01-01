//! Interaction tests: the widgets in a headless test window, driven by simulated mouse
//! and keyboard input.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, Bounds, Context, Entity, InputEvent, InteractiveElement, IntoElement,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, ScrollDelta, ScrollEvent, ScrollHandle, ScrollStrategy, Styled,
    TestAppContext, UniformListScrollHandle, VisualTestContext, Window, div, point,
    prelude::FluentBuilder, px,
};

use super::{
    Accordion, Button, Checkbox, Dialog, DialogAction, DialogLayer, EmptyState, Fill, FormRow,
    IconButton, ListRow, Menu, MenuItem, MiniPlot, NumberField, Pill, PlotFill, Popover,
    ScrollArea, SectionHead, Segmented, Select, SelectItem, SelectStyle, Series, Slider, SliderRow,
    TextInput, TextInputState, ToastTone, Toggle, VSlider, ValueRange, VirtualList, dialog,
};
use crate::icons::Icon;
use crate::theme::{self, ActiveTheme, ControlSize, Theme};

type Build<S> = Box<dyn Fn(&S, &mut Window, &mut Context<Host<S>>) -> AnyElement>;

/// A root view that rebuilds its content from `state` on every frame.
struct Host<S: 'static> {
    state: S,
    build: Build<S>,
}

impl<S: 'static> Render for Host<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = (self.build)(&self.state, window, cx);
        div().relative().size_full().child(content)
    }
}

fn host<S: 'static>(
    cx: &mut TestAppContext,
    state: impl FnOnce(&mut Window, &mut Context<Host<S>>) -> S,
    build: impl Fn(&S, &mut Window, &mut Context<Host<S>>) -> AnyElement + 'static,
) -> (Entity<Host<S>>, &mut VisualTestContext) {
    cx.update(|cx| {
        theme::init(Theme::default(), cx).expect("fonts");
        super::init(cx);
    });
    let (host, cx) = cx.add_window_view(|window, cx| Host {
        state: state(window, cx),
        build: Box::new(build),
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (host, cx)
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element marked {selector}"))
}

fn center(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    bounds(cx, selector).center()
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = center(cx, selector);
    cx.simulate_click(at, Modifiers::none());
}

/// A full key press: gpui clicks a focused control on the release of Enter or Space.
fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("keystroke"),
    });
}

fn drag_to(cx: &mut VisualTestContext, to: Point<Pixels>) {
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
}

fn double_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
}

fn wheel(cx: &mut VisualTestContext, at: Point<Pixels>, lines: f32) {
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0.0, lines)),
        ..ScrollEvent::default()
    });
}

/// One notch of the wheel, in the lines the platforms report for it.
const NOTCH: f32 = 3.0;

fn marked(selector: &'static str, element: impl IntoElement) -> gpui::Div {
    div().debug_selector(|| selector.into()).child(element)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[derive(Default)]
struct Gesture {
    value: f64,
    begins: usize,
    changes: Vec<f64>,
    ends: Vec<f64>,
}

const PERCENT: ValueRange = ValueRange::new(0.0, 100.0, 1.0);
/// A slider this wide has a 240 px track: the knob is 14 px and stays inside it.
const SLIDER_W: f32 = 254.0;

#[gpui::test]
fn slider_takes_its_value_from_the_press_and_the_total_travel(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| Gesture {
            value: 10.0,
            ..Gesture::default()
        },
        |state, _, cx| {
            // 240 px of track: 2.4 px per unit.
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(SLIDER_W))
                .child(marked(
                    "slider",
                    Slider::new("slider", state.value, PERCENT)
                        .default_value(25.0)
                        .w_full()
                        .on_begin(cx.listener(|host, _, _, cx| {
                            host.state.begins += 1;
                            cx.notify();
                        }))
                        .on_change(cx.listener(|host, value, _, cx| {
                            host.state.value = *value;
                            host.state.changes.push(*value);
                            cx.notify();
                        }))
                        .on_end(cx.listener(|host, value, _, cx| {
                            host.state.ends.push(*value);
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    let track = bounds(cx, "slider");
    assert_eq!(track.size.width, px(SLIDER_W));
    let at = |value: f32| point(px(107.0 + 2.4 * value), track.center().y);
    let value = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.value);

    // A press on the track jumps there and goes on as a drag.
    cx.simulate_mouse_down(at(50.0), MouseButton::Left, Modifiers::none());
    assert!(close(value(cx), 50.0), "jumped to {}", value(cx));
    host.read_with(cx, |host, _| assert_eq!(host.state.begins, 1));
    drag_to(cx, at(75.0));
    assert!(close(value(cx), 75.0));
    // Far outside the widget the pointer still drives it, and the value stops at the end.
    drag_to(cx, point(px(900.0), px(600.0)));
    assert!(close(value(cx), 100.0));
    // Back inside: the value is press value plus total travel, not a sum of deltas.
    drag_to(cx, at(30.0));
    assert!(close(value(cx), 30.0));
    cx.simulate_mouse_up(at(30.0), MouseButton::Left, Modifiers::none());
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.begins, 1);
        assert_eq!(host.state.ends, vec![30.0]);
    });

    // Grabbing the knob off-centre does not move it; it then follows the travel.
    let grab = at(30.0) + point(px(4.0), px(0.0));
    cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    assert!(close(value(cx), 30.0), "grab moved it to {}", value(cx));
    drag_to(cx, grab + point(px(24.0), px(0.0)));
    assert!(close(value(cx), 40.0));
    cx.simulate_mouse_up(grab, MouseButton::Left, Modifiers::none());
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.begins, 2);
        assert_eq!(host.state.ends, vec![30.0, 40.0]);
    });

    // Moving without a button held changes nothing.
    cx.simulate_mouse_move(at(90.0), None, Modifiers::none());
    assert!(close(value(cx), 40.0));

    double_click(cx, at(80.0));
    assert!(close(value(cx), 25.0), "double click gave {}", value(cx));

    wheel(cx, at(25.0), NOTCH);
    assert!(close(value(cx), 26.0), "wheel up gave {}", value(cx));
    wheel(cx, at(25.0), -NOTCH);
    assert!(close(value(cx), 25.0));

    // The clicks focused it: the keyboard works from here.
    cx.simulate_keystrokes("right");
    assert!(close(value(cx), 26.0));
    cx.simulate_keystrokes("shift-right");
    assert!(close(value(cx), 26.1));
    cx.simulate_keystrokes("left");
    assert!(close(value(cx), 25.0), "left from 26.1 gave {}", value(cx));
    cx.simulate_keystrokes("pageup");
    assert!(close(value(cx), 35.0));
    cx.simulate_keystrokes("end");
    assert!(close(value(cx), 100.0));
    cx.simulate_keystrokes("home");
    assert!(close(value(cx), 0.0));
}

#[gpui::test]
fn vertical_slider_rises_upwards(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| 0.0_f64,
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "slider",
                    VSlider::new("slider", *state, ValueRange::new(-8.0, 8.0, 1.0)).on_change(
                        cx.listener(|host, value, _, cx| {
                            host.state = *value;
                            cx.notify();
                        }),
                    ),
                ))
                .into_any_element()
        },
    );
    let track = bounds(cx, "slider");
    let value = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state);
    // A quarter of the way down from the top is half-way up the positive side.
    let upper = point(track.center().x, track.top() + track.size.height * 0.25);
    cx.simulate_mouse_down(upper, MouseButton::Left, Modifiers::none());
    assert!(
        value(cx) > 2.0 && value(cx) < 6.0,
        "upper press gave {}",
        value(cx)
    );
    let pressed = value(cx);
    drag_to(cx, upper + point(px(0.0), px(-500.0)));
    assert!(close(value(cx), 8.0));
    cx.simulate_mouse_up(upper, MouseButton::Left, Modifiers::none());
    cx.simulate_keystrokes("down");
    assert!(close(value(cx), 7.0));
    cx.simulate_keystrokes("up");
    assert!(close(value(cx), 8.0));
    assert!(pressed > 0.0);
}

struct Numbers {
    gesture: Gesture,
    clicks: usize,
}

#[gpui::test]
fn number_field_drags_steps_and_types(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| Numbers {
            gesture: Gesture {
                value: 4.7,
                ..Gesture::default()
            },
            clicks: 0,
        },
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .gap(px(20.0))
                .child(marked(
                    "field",
                    NumberField::new(
                        "field",
                        state.gesture.value,
                        ValueRange::new(-40.0, 40.0, 0.1),
                    )
                    .unit("dB")
                    .signed()
                    .drag_speed(0.1)
                    .on_begin(cx.listener(|host, _, _, cx| {
                        host.state.gesture.begins += 1;
                        cx.notify();
                    }))
                    .on_change(cx.listener(|host, value, _, cx| {
                        host.state.gesture.value = *value;
                        host.state.gesture.changes.push(*value);
                        cx.notify();
                    }))
                    .on_end(cx.listener(|host, value, _, cx| {
                        host.state.gesture.ends.push(*value);
                        cx.notify();
                    })),
                ))
                .child(
                    Button::new("next", "Next").on_click(cx.listener(|host, _, _, cx| {
                        host.state.clicks += 1;
                        cx.notify();
                    })),
                )
                .into_any_element()
        },
    );
    let at = center(cx, "field");
    let value = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.gesture.value);

    // A press that barely moves is not a drag.
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    drag_to(cx, at + point(px(2.0), px(0.0)));
    assert!(close(value(cx), 4.7));
    host.read_with(cx, |host, _| assert_eq!(host.state.gesture.begins, 0));
    // 23 px at 0.1 per pixel, from the value at the press.
    drag_to(cx, at + point(px(23.0), px(0.0)));
    assert!(close(value(cx), 7.0), "drag gave {}", value(cx));
    drag_to(cx, at + point(px(-10.0), px(300.0)));
    assert!(close(value(cx), 3.7));
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.gesture.begins, 1);
        assert_eq!(host.state.gesture.ends.len(), 1);
    });

    // The drag ended far away: the wheel is for the field once the pointer is back on it.
    cx.simulate_mouse_move(at, None, Modifiers::none());
    wheel(cx, at, NOTCH);
    assert!(close(value(cx), 3.8), "wheel gave {}", value(cx));
    cx.simulate_keystrokes("up");
    assert!(close(value(cx), 3.9));
    cx.simulate_keystrokes("shift-down");
    assert!(close(value(cx), 3.89));

    // Enter opens the field with everything selected; typing replaces it; Enter commits.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("-12.5");
    cx.simulate_keystrokes("enter");
    assert!(close(value(cx), -12.5), "typed value gave {}", value(cx));

    // Escape drops what was typed.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("33");
    cx.simulate_keystrokes("escape");
    assert!(close(value(cx), -12.5), "escape committed {}", value(cx));

    // After Escape the box has focus again: Enter edits once more. A typed value beyond
    // the range is clamped. Tab commits and moves on to the next control.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("99");
    cx.simulate_keystrokes("tab");
    assert!(close(value(cx), 40.0), "tab committed {}", value(cx));
    press(cx, "enter");
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.clicks, 1, "Tab moved on to the button");
    });

    // A double click types too, in a box that keeps its width; clicking elsewhere commits.
    let width = bounds(cx, "field").size.width;
    double_click(cx, at);
    assert_eq!(bounds(cx, "field").size.width, width);
    cx.simulate_input("-1k");
    cx.simulate_click(point(px(600.0), px(600.0)), Modifiers::none());
    assert!(
        close(value(cx), -40.0),
        "-1k clamps to the bottom, got {}",
        value(cx)
    );
    double_click(cx, at);
    cx.simulate_input("-3,5");
    cx.simulate_click(point(px(600.0), px(600.0)), Modifiers::none());
    assert!(close(value(cx), -3.5), "decimal comma gave {}", value(cx));
}

struct Texts {
    first: Entity<TextInputState>,
    second: Entity<TextInputState>,
    changes: Rc<Cell<usize>>,
    submitted: Rc<RefCell<Vec<String>>>,
    cancels: Rc<Cell<usize>>,
}

#[gpui::test]
fn text_input_edits_selects_and_reports(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |window, cx| Texts {
            first: cx.new(|cx| TextInputState::new(window, cx)),
            second: cx.new(|cx| TextInputState::new(window, cx).with_text("old")),
            changes: Rc::default(),
            submitted: Rc::default(),
            cancels: Rc::default(),
        },
        |state, _, _| {
            let (changes, submitted, cancels) = (
                Rc::clone(&state.changes),
                Rc::clone(&state.submitted),
                Rc::clone(&state.cancels),
            );
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .flex_col()
                .gap(px(20.0))
                .w(px(400.0))
                .child(marked(
                    "first",
                    TextInput::new(&state.first)
                        .placeholder("Name")
                        .on_change(move |_, _, _| changes.set(changes.get() + 1))
                        .on_submit(move |text, _, _| submitted.borrow_mut().push(text.to_string()))
                        .on_cancel(move |_, _| cancels.set(cancels.get() + 1)),
                ))
                .child(marked(
                    "second",
                    TextInput::new(&state.second).select_on_focus(),
                ))
                .into_any_element()
        },
    );
    let (first, second) = host.read_with(cx, |host, _| {
        (host.state.first.clone(), host.state.second.clone())
    });
    let text = |cx: &mut VisualTestContext, input: &Entity<TextInputState>| {
        input.read_with(cx, |input, _| input.text().to_string())
    };

    click(cx, "first");
    cx.simulate_input("hello");
    assert_eq!(text(cx, &first), "hello");
    host.read_with(cx, |host, _| assert_eq!(host.state.changes.get(), 5));

    cx.simulate_keystrokes("shift-left shift-left");
    cx.simulate_input("y");
    assert_eq!(text(cx, &first), "hely");
    cx.simulate_keystrokes("home delete");
    assert_eq!(text(cx, &first), "ely");
    cx.simulate_keystrokes("end backspace");
    assert_eq!(text(cx, &first), "el");

    // Whole words, the clipboard, select all.
    first.update(cx, |input, cx| input.set_text("warm bass", cx));
    // The Mac has Command for the shortcuts and Option for whole words.
    let (key, word) = if cfg!(target_os = "macos") {
        ("cmd", "alt")
    } else {
        ("ctrl", "ctrl")
    };
    cx.simulate_keystrokes(&format!("end {word}-shift-left {key}-c"));
    cx.simulate_keystrokes(&format!("home {key}-v"));
    assert_eq!(text(cx, &first), "basswarm bass");
    cx.simulate_keystrokes(&format!("{word}-backspace"));
    assert_eq!(text(cx, &first), "warm bass");
    cx.simulate_keystrokes(&format!("{key}-a {key}-x"));
    assert_eq!(text(cx, &first), "");
    cx.simulate_keystrokes(&format!("{key}-v {key}-v"));
    assert_eq!(text(cx, &first), "warm basswarm bass");
    cx.simulate_keystrokes(&format!("{key}-a"));
    cx.simulate_input("x");
    assert_eq!(text(cx, &first), "x");

    cx.simulate_keystrokes("enter");
    host.read_with(cx, |host, _| {
        assert_eq!(*host.state.submitted.borrow(), vec!["x".to_string()]);
    });
    cx.simulate_keystrokes("escape");
    host.read_with(cx, |host, _| assert_eq!(host.state.cancels.get(), 1));

    // Tab moves on; a field that selects on focus is replaced by the first key.
    cx.simulate_keystrokes("tab");
    cx.simulate_input("new");
    assert_eq!(text(cx, &second), "new");
    assert_eq!(text(cx, &first), "x");

    // A click puts the caret where the pointer is; a drag selects.
    second.update(cx, |input, cx| input.set_text("abcdef", cx));
    let field = bounds(cx, "second");
    let start = point(field.left() + px(2.0), field.center().y);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    drag_to(cx, point(field.right() - px(2.0), field.center().y));
    cx.simulate_mouse_up(start, MouseButton::Left, Modifiers::none());
    cx.simulate_input("z");
    assert_eq!(text(cx, &second), "z");

    // Text offered to be typed over stays selected through the first click into its field.
    let offer = |cx: &mut VisualTestContext| {
        first.update_in(cx, |input, window, cx| {
            input.set_text("last search", cx);
            input.offer(cx);
            input.focus(window, cx);
        });
    };
    offer(cx);
    click(cx, "first");
    cx.simulate_input("n");
    assert_eq!(text(cx, &first), "n");
    // The second click puts the caret, as every click does once something was typed.
    offer(cx);
    click(cx, "first");
    click(cx, "first");
    cx.simulate_input("n");
    assert_eq!(text(cx, &first).len(), "last search".len() + 1);
    offer(cx);
    cx.simulate_input("new");
    click(cx, "first");
    cx.simulate_input("!");
    assert_eq!(text(cx, &first).len(), 4);
}

#[derive(Default)]
struct Controls {
    clicks: Vec<&'static str>,
    switch: bool,
    check: bool,
    pill: bool,
    segment: usize,
}

#[gpui::test]
fn controls_take_tab_enter_and_space(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| Controls::default(),
        |state, _, cx| {
            let clicked = |name: &'static str| {
                cx.listener(
                    move |host: &mut Host<Controls>, _: &gpui::ClickEvent, _, cx| {
                        host.state.clicks.push(name);
                        cx.notify();
                    },
                )
            };
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .gap(px(20.0))
                .child(marked(
                    "one",
                    Button::new("one", "One").on_click(clicked("one")),
                ))
                .child(
                    Button::new("off", "Off")
                        .disabled()
                        .on_click(clicked("off")),
                )
                .child(IconButton::new("two", Icon::Ear, "Solo").on_click(clicked("two")))
                .child(
                    Toggle::new("switch", "Switch", state.switch).on_change(cx.listener(
                        |host, on, _, cx| {
                            host.state.switch = *on;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    Checkbox::new("check", "Check", state.check).on_change(cx.listener(
                        |host, on, _, cx| {
                            host.state.check = *on;
                            cx.notify();
                        },
                    )),
                )
                .child(Pill::new("pill", "Pill", state.pill).on_change(cx.listener(
                    |host, on, _, cx| {
                        host.state.pill = *on;
                        cx.notify();
                    },
                )))
                .child(
                    Segmented::new("segments", state.segment)
                        .option("A")
                        .option("B")
                        .option("C")
                        .on_change(cx.listener(|host, index, _, cx| {
                            host.state.segment = *index;
                            cx.notify();
                        })),
                )
                .into_any_element()
        },
    );
    // With nothing focused, Tab starts at the first control.
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    // The disabled button is not a stop.
    cx.simulate_keystrokes("tab");
    press(cx, "space");
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.clicks, vec!["one", "two"]);
    });
    cx.simulate_keystrokes("shift-tab");
    press(cx, "space");
    host.read_with(cx, |host, _| {
        assert_eq!(host.state.clicks, vec!["one", "two", "one"]);
    });

    cx.simulate_keystrokes("tab tab");
    press(cx, "space");
    cx.simulate_keystrokes("tab");
    press(cx, "space");
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    host.read_with(cx, |host, _| {
        assert!(host.state.switch && host.state.check && host.state.pill);
    });

    // The segmented control is one stop; the arrows move inside it.
    cx.simulate_keystrokes("tab right");
    host.read_with(cx, |host, _| assert_eq!(host.state.segment, 1));
    cx.simulate_keystrokes("end");
    host.read_with(cx, |host, _| assert_eq!(host.state.segment, 2));
    cx.simulate_keystrokes("left left left");
    host.read_with(cx, |host, _| assert_eq!(host.state.segment, 0));

    // The mouse works too, and does not need focus first.
    click(cx, "one");
    host.read_with(cx, |host, _| assert_eq!(host.state.clicks.len(), 4));
}

#[gpui::test]
fn a_click_on_a_row_action_is_not_a_click_on_the_row(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| Vec::<&'static str>::new(),
        |_, _, cx| {
            let clicked = |name: &'static str| {
                cx.listener(
                    move |host: &mut Host<Vec<&'static str>>, _: &gpui::ClickEvent, _, cx| {
                        host.state.push(name);
                        cx.notify();
                    },
                )
            };
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(500.0))
                .child(marked(
                    "row",
                    ListRow::new("row", "HD 650 · evening")
                        .meta("10 bands")
                        .action(marked(
                            "action",
                            IconButton::new("export", Icon::Export, "Export")
                                .on_click(clicked("action")),
                        ))
                        .action(marked(
                            "more",
                            Menu::new(
                                "more",
                                IconButton::new("dots", Icon::DotsThree, "More actions"),
                            )
                            .item(MenuItem::new("Rename")),
                        ))
                        .on_click(clicked("row")),
                ))
                .into_any_element()
        },
    );
    // Opening the row's menu, and closing it again, is not a click on the row either.
    click(cx, "more");
    click(cx, "more");
    host.read_with(cx, |host, _| {
        assert!(host.state.is_empty(), "{:?}", host.state);
    });
    click(cx, "action");
    host.read_with(cx, |host, _| assert_eq!(host.state, vec!["action"]));
    let row = bounds(cx, "row");
    cx.simulate_click(
        point(row.left() + px(40.0), row.center().y),
        Modifiers::none(),
    );
    host.read_with(cx, |host, _| assert_eq!(host.state, vec!["action", "row"]));
    // The click focused the row. From the keyboard: the row, then its action.
    press(cx, "enter");
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    host.read_with(cx, |host, _| {
        assert_eq!(host.state, vec!["action", "row", "row", "action"]);
    });
}

#[gpui::test]
fn select_opens_chooses_and_gives_focus_back(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (Some(0_usize), Vec::<usize>::new()),
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "select",
                    Select::new("select", state.0)
                        .items(["Peaking", "Low shelf", "High shelf", "Notch"])
                        .on_change(cx.listener(|host, index, _, cx| {
                            host.state.0 = Some(*index);
                            host.state.1.push(*index);
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    let chosen = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.1.clone());

    // Mouse opens, arrows move from the current item, Enter chooses.
    click(cx, "select");
    cx.simulate_keystrokes("down enter");
    assert_eq!(chosen(cx), vec![1]);

    // Focus is back on the trigger: Enter opens again, typing jumps to a match.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("n");
    cx.simulate_keystrokes("enter");
    assert_eq!(chosen(cx), vec![1, 3]);

    // Escape closes without choosing; the arrow keys then do not reach a hidden list.
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("up up escape");
    assert_eq!(chosen(cx), vec![1, 3]);

    // Space opens too; Home and End go to the ends.
    cx.simulate_keystrokes("space home enter");
    assert_eq!(chosen(cx), vec![1, 3, 0]);

    // A click outside closes it and focus returns: End does nothing on the closed
    // trigger, Enter opens the list again, and Escape leaves the choice alone.
    click(cx, "select");
    cx.simulate_click(point(px(900.0), px(700.0)), Modifiers::none());
    cx.simulate_keystrokes("end enter escape");
    assert_eq!(chosen(cx), vec![1, 3, 0]);
    // A click on a row chooses it: the rows are 32 high, under a 4 px gap and padding.
    click(cx, "select");
    let trigger = bounds(cx, "select");
    let third = point(
        trigger.center().x,
        trigger.bottom() + px(4.0 + 1.0 + 4.0 + 2.5 * LIST_ROW),
    );
    cx.simulate_mouse_move(third, None, Modifiers::none());
    cx.simulate_click(third, Modifiers::none());
    assert_eq!(chosen(cx), vec![1, 3, 0, 2]);
}

#[gpui::test]
fn menu_runs_an_action_and_closes(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let (_host, cx) = host(
        cx,
        {
            let ran = Rc::clone(&ran);
            move |_, _| ran
        },
        |ran, _, _| {
            let run = |name: &'static str| {
                let ran = Rc::clone(ran);
                move |_: &mut Window, _: &mut gpui::App| ran.borrow_mut().push(name)
            };
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "menu",
                    Menu::new("menu", IconButton::new("more", Icon::DotsThree, "More"))
                        .item(MenuItem::new("Rename").on_click(run("rename")))
                        .item(MenuItem::new("Locked").disabled().on_click(run("locked")))
                        .separator()
                        .item(MenuItem::new("Delete").danger().on_click(run("delete"))),
                ))
                .into_any_element()
        },
    );
    click(cx, "menu");
    cx.simulate_keystrokes("down enter");
    assert_eq!(*ran.borrow(), vec!["rename"]);
    // Closed and focus returned: Enter opens it again; the disabled item is skipped.
    cx.simulate_keystrokes("enter down down enter");
    assert_eq!(*ran.borrow(), vec!["rename", "delete"]);
    // Up does nothing on the closed trigger, so Enter only opens the menu again.
    cx.simulate_keystrokes("enter escape up enter escape");
    assert_eq!(ran.borrow().len(), 2, "Escape closed the menu");
    // Opened by the mouse nothing is highlighted yet: Enter alone runs nothing.
    click(cx, "menu");
    cx.simulate_keystrokes("enter");
    assert_eq!(ran.borrow().len(), 2);
    cx.simulate_input("d");
    cx.simulate_keystrokes("enter");
    assert_eq!(*ran.borrow(), vec!["rename", "delete", "delete"]);
}

#[gpui::test]
fn popover_keeps_clicks_inside_and_closes_on_one_outside(cx: &mut TestAppContext) {
    let inside = Rc::new(Cell::new(0_usize));
    let (_host, cx) = host(
        cx,
        {
            let inside = Rc::clone(&inside);
            move |_, _| inside
        },
        |inside, _, _| {
            let inside = Rc::clone(inside);
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "trigger",
                    Popover::new("popover", Button::new("open", "Open")).content(move |_, _| {
                        div().p(px(12.0)).child(marked(
                            "inside",
                            Button::new("inside", "Inside")
                                .on_click(move |_, _, _| inside.set(inside.get() + 1)),
                        ))
                    }),
                ))
                .into_any_element()
        },
    );
    click(cx, "trigger");
    let button = center(cx, "inside");
    assert!(button.y > center(cx, "trigger").y, "the card opens below");
    cx.simulate_click(button, Modifiers::none());
    cx.simulate_click(button, Modifiers::none());
    assert_eq!(inside.get(), 2);
    // Tab stays inside the card.
    cx.simulate_keystrokes("tab tab tab");
    press(cx, "enter");
    assert_eq!(inside.get(), 3);
    cx.simulate_click(point(px(900.0), px(700.0)), Modifiers::none());
    cx.simulate_click(button, Modifiers::none());
    assert_eq!(inside.get(), 3, "the card is gone");
    // Clicking the trigger while open closes it rather than reopening.
    click(cx, "trigger");
    click(cx, "trigger");
    cx.simulate_click(button, Modifiers::none());
    assert_eq!(inside.get(), 3);
}

struct Dialogs {
    layer: Entity<DialogLayer>,
    confirmed: Rc<Cell<usize>>,
    cancelled: Rc<Cell<usize>>,
    behind: Rc<Cell<usize>>,
}

#[gpui::test]
fn dialog_traps_focus_and_answers_enter_and_escape(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, cx| Dialogs {
            layer: cx.new(DialogLayer::new),
            confirmed: Rc::default(),
            cancelled: Rc::default(),
            behind: Rc::default(),
        },
        |state, _, _| {
            let (confirmed, cancelled, behind) = (
                Rc::clone(&state.confirmed),
                Rc::clone(&state.cancelled),
                Rc::clone(&state.behind),
            );
            div()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .left(px(20.0))
                        .top(px(20.0))
                        .flex()
                        .gap(px(20.0))
                        .child(marked(
                            "open",
                            Button::new("open", "Delete…").on_click(move |_, window, cx| {
                                let (confirmed, cancelled) =
                                    (Rc::clone(&confirmed), Rc::clone(&cancelled));
                                dialog::open(
                                    Dialog::new("Delete the profile?")
                                        .message("This cannot be undone.")
                                        .action(DialogAction::cancel("Cancel").on_click(
                                            move |_, _| cancelled.set(cancelled.get() + 1),
                                        ))
                                        .action(DialogAction::destroy("Delete").on_click(
                                            move |_, _| confirmed.set(confirmed.get() + 1),
                                        )),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(marked(
                            "behind",
                            Button::new("behind", "Behind")
                                .on_click(move |_, _, _| behind.set(behind.get() + 1)),
                        )),
                )
                .child(state.layer.clone())
                .into_any_element()
        },
    );
    let counts = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            (
                host.state.confirmed.get(),
                host.state.cancelled.get(),
                host.state.behind.get(),
            )
        })
    };
    let open = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, cx| host.state.layer.read(cx).open_dialogs())
    };

    click(cx, "open");
    assert_eq!(open(cx), 1);
    // The window behind the scrim is out of reach.
    click(cx, "behind");
    assert_eq!(counts(cx), (0, 0, 0));
    // Enter deletes nothing until Tab has moved to the button.
    press(cx, "enter");
    assert_eq!((open(cx), counts(cx)), (1, (0, 0, 0)));
    cx.simulate_keystrokes("tab tab");
    press(cx, "enter");
    assert_eq!((open(cx), counts(cx)), (0, (1, 0, 0)));

    // Focus went back to the button that opened it.
    press(cx, "enter");
    assert_eq!(open(cx), 1);
    cx.simulate_keystrokes("escape");
    assert_eq!(counts(cx), (1, 1, 0));
    assert_eq!(open(cx), 0);

    // Tab goes round the two buttons and never leaves the dialog.
    press(cx, "enter");
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    assert_eq!(counts(cx), (1, 2, 0), "first stop is Cancel");
    press(cx, "enter");
    cx.simulate_keystrokes("tab tab tab");
    press(cx, "space");
    assert_eq!(counts(cx), (1, 3, 0), "three Tabs wrap round to Cancel");
    press(cx, "enter");
    cx.simulate_keystrokes("shift-tab");
    press(cx, "enter");
    assert_eq!(
        counts(cx),
        (2, 3, 0),
        "Shift-Tab from the card reaches the last button"
    );
    assert_eq!(open(cx), 0);
    click(cx, "behind");
    assert_eq!(counts(cx), (2, 3, 1));
}

#[gpui::test]
fn toasts_leave_on_their_own(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| div().size_full().child(layer.clone()).into_any_element(),
    );
    let lifetime = cx.update(|_, cx| {
        dialog::toast("Profile exported", ToastTone::Info, cx);
        dialog::toast("Could not reach the sound engine", ToastTone::Error, cx);
        cx.theme().motion.toast
    });
    let shown =
        |cx: &mut VisualTestContext| host.read_with(cx, |host, cx| host.state.read(cx).toasts());
    cx.run_until_parked();
    assert_eq!(shown(cx), 2);
    cx.executor().advance_clock(lifetime / 2);
    cx.run_until_parked();
    assert_eq!(shown(cx), 2);
    cx.executor().advance_clock(lifetime);
    cx.run_until_parked();
    assert_eq!(shown(cx), 0);
}

#[gpui::test]
fn scroll_area_follows_the_wheel_and_the_thumb(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| ScrollHandle::new(),
        |handle, _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "area",
                    ScrollArea::new("area")
                        .track(handle)
                        .w(px(200.0))
                        .h(px(100.0))
                        .child(div().w_full().h(px(1000.0))),
                ))
                .into_any_element()
        },
    );
    let offset = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.offset().y);
    let area = bounds(cx, "area");
    assert_eq!(area.size.height, px(100.0));
    wheel(cx, area.center(), -3.0);
    assert!(
        offset(cx) < px(0.0),
        "wheel down scrolled to {:?}",
        offset(cx)
    );
    wheel(cx, area.center(), 100.0);
    assert_eq!(offset(cx), px(0.0));

    // The thumb is at its 24 px minimum on a 96 px track: 72 px of travel for 900 px of
    // content, so 36 px of drag is half the way.
    let bar = point(area.right() - px(4.0), area.top() + px(5.0));
    cx.simulate_mouse_move(bar, None, Modifiers::none());
    cx.simulate_mouse_down(bar, MouseButton::Left, Modifiers::none());
    drag_to(cx, bar + point(px(0.0), px(36.0)));
    cx.simulate_mouse_up(bar, MouseButton::Left, Modifiers::none());
    assert_eq!(offset(cx), px(-450.0));

    // The right button does not end the drag. Wayland reports the last button only, and
    // none once that one is up.
    let down = |y: f32| bar + point(px(0.0), px(y));
    cx.simulate_mouse_down(down(36.0), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_down(down(36.0), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_move(down(27.0), MouseButton::Right, Modifiers::none());
    assert_eq!(offset(cx), px(-337.5));
    cx.simulate_mouse_up(down(27.0), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_move(down(18.0), None, Modifiers::none());
    assert_eq!(offset(cx), px(-225.0));
    cx.simulate_mouse_up(down(18.0), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(down(0.0), None, Modifiers::none());
    assert_eq!(offset(cx), px(-225.0));

    // A release that never arrived is still noticed.
    cx.simulate_mouse_down(down(18.0), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(down(0.0), None, Modifiers::none());
    cx.simulate_mouse_move(down(0.0), MouseButton::Left, Modifiers::none());
    assert_eq!(offset(cx), px(-225.0));
}

#[gpui::test]
fn a_sideways_area_scrolls_its_row_and_leaves_the_wheel_to_the_page(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (ScrollHandle::new(), ScrollHandle::new()),
        |state, _, _| {
            let chips = (0..6_usize).map(|index| {
                div()
                    .flex_none()
                    .debug_selector(move || format!("chip-{index}"))
                    .child(Button::new(index, "A band"))
            });
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("page")
                        .track(&state.0)
                        .w(px(200.0))
                        .h(px(100.0))
                        .child(marked(
                            "strip",
                            ScrollArea::new("strip")
                                .horizontal()
                                .track(&state.1)
                                .child(div().flex().children(chips)),
                        ))
                        .child(div().w_full().h(px(1000.0))),
                )
                .into_any_element()
        },
    );
    let offsets = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            (host.state.0.offset().y, host.state.1.offset().x)
        })
    };
    let strip = bounds(cx, "strip");
    assert_eq!(strip.size.width, px(200.0));
    let reach = host.read_with(cx, |host, _| host.state.1.max_offset().x);
    assert!(reach > px(0.0), "the row is no wider than the view");

    // Shift and the wheel arrive as a sideways turn.
    cx.simulate_event(ScrollEvent {
        position: strip.center(),
        delta: ScrollDelta::Lines(point(-1.0, 0.0)),
        ..ScrollEvent::default()
    });
    let (page, row) = offsets(cx);
    assert_eq!(page, px(0.0));
    assert!(row < px(0.0), "the row stayed at {row:?}");

    wheel(cx, strip.center(), -1.0);
    let (page, after) = offsets(cx);
    assert!(page < px(0.0), "the page stayed at {page:?}");
    assert_eq!(after, row);

    // Tab to the last chip brings it into the view.
    wheel(cx, strip.center(), 100.0);
    click(cx, "chip-0");
    (0..5).for_each(|_| cx.simulate_keystrokes("tab"));
    cx.run_until_parked();
    let last = bounds(cx, "chip-5");
    assert!(
        last.right() <= strip.right(),
        "the last chip ends at {:?}",
        last.right()
    );
}

#[gpui::test]
fn an_area_inside_another_keeps_the_wheel_until_its_end(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (ScrollHandle::new(), ScrollHandle::new()),
        |state, _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("page")
                        .track(&state.0)
                        .w(px(200.0))
                        .h(px(100.0))
                        .child(marked(
                            "inner",
                            ScrollArea::new("inner")
                                .track(&state.1)
                                .h(px(50.0))
                                .child(div().w_full().h(px(80.0))),
                        ))
                        .child(div().w_full().h(px(1000.0))),
                )
                .into_any_element()
        },
    );
    let offsets = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            (host.state.0.offset().y, host.state.1.offset().y)
        })
    };
    let at = center(cx, "inner");
    // 30 px to go inside: the first turn stays there, the next one finds it at its end.
    wheel(cx, at, -100.0);
    cx.run_until_parked();
    assert_eq!(offsets(cx), (px(0.0), px(-30.0)));
    wheel(cx, at, -1.0);
    cx.run_until_parked();
    let (page, inner) = offsets(cx);
    assert!(page < px(0.0), "the page stayed at {page:?}");
    assert_eq!(inner, px(-30.0));
}

#[gpui::test]
fn searchable_select_filters_and_chooses(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (Some(0_usize), Vec::<usize>::new()),
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "select",
                    Select::new("select", state.0)
                        .items(["Peaking", "Low shelf", "High shelf", "Notch"])
                        .searchable()
                        .on_change(cx.listener(|host, index, _, cx| {
                            host.state.0 = Some(*index);
                            host.state.1.push(*index);
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    let chosen = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.1.clone());

    // Typing goes to the search field; Enter takes the first match.
    click(cx, "select");
    cx.simulate_input("shelf");
    cx.simulate_keystrokes("enter");
    assert_eq!(chosen(cx), vec![1]);
    // The arrows still work the list: the second of the two matches.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("shelf");
    cx.simulate_keystrokes("down enter");
    assert_eq!(chosen(cx), vec![1, 2]);

    // The field starts empty again. One row is left under gap, border, field and padding.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("notch");
    let trigger = bounds(cx, "select");
    let row = point(
        trigger.center().x,
        trigger.bottom() + px(4.0 + 1.0 + LIST_ROW + 4.0 + 15.0),
    );
    cx.simulate_mouse_move(row, None, Modifiers::none());
    cx.simulate_click(row, Modifiers::none());
    assert_eq!(chosen(cx), vec![1, 2, 3]);

    // Nothing matches: Enter chooses nothing, Escape closes.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("zzz");
    cx.simulate_keystrokes("enter escape");
    assert_eq!(chosen(cx), vec![1, 2, 3]);
    // Closed: Up does nothing. Enter opens with the whole list, Up is the row above Notch.
    cx.simulate_keystrokes("up enter up enter");
    assert_eq!(chosen(cx), vec![1, 2, 3, 2]);
}

#[gpui::test]
fn context_menu_opens_at_the_pointer(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let (_host, cx) = host(
        cx,
        {
            let ran = Rc::clone(&ran);
            move |_, _| ran
        },
        |ran, _, _| {
            let run = |name: &'static str| {
                let ran = Rc::clone(ran);
                move |_: &mut Window, _: &mut gpui::App| ran.borrow_mut().push(name)
            };
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "graph",
                    Menu::new("graph", div().w(px(300.0)).h(px(200.0)))
                        .context()
                        .item(MenuItem::new("Add a band here").on_click(run("add")))
                        .item(MenuItem::new("Reset the view").on_click(run("reset"))),
                ))
                .into_any_element()
        },
    );
    // A left click is not for the menu.
    click(cx, "graph");
    cx.simulate_keystrokes("down enter");
    assert!(ran.borrow().is_empty());

    let at = center(cx, "graph");
    let right_click = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    };
    right_click(cx);
    cx.simulate_keystrokes("down down enter");
    assert_eq!(*ran.borrow(), vec!["reset"]);

    // The first row sits under the pointer's gap, the border and the padding.
    right_click(cx);
    let first = at + point(px(40.0), px(4.0 + 1.0 + 4.0 + 15.0));
    cx.simulate_mouse_move(first, None, Modifiers::none());
    cx.simulate_click(first, Modifiers::none());
    assert_eq!(*ran.borrow(), vec!["reset", "add"]);

    // A right press elsewhere on the graph brings the open menu there; a left one closes it.
    right_click(cx);
    let before = bounds(cx, "item-0").origin;
    let by = point(px(-60.0), px(-40.0));
    cx.simulate_mouse_down(at + by, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at + by, MouseButton::Right, Modifiers::none());
    assert_eq!(bounds(cx, "item-0").origin, before + by);
    cx.simulate_keystrokes("down enter");
    assert_eq!(*ran.borrow(), vec!["reset", "add", "add"]);
    right_click(cx);
    cx.simulate_click(at + by, Modifiers::none());
    assert!(cx.debug_bounds("item-0").is_none());
}

#[gpui::test]
fn a_right_press_on_another_row_opens_the_menu_of_that_row(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(Cell::new(0_usize));
    let (_host, cx) = host(cx, |_, _| (), {
        let (ran, clicks) = (Rc::clone(&ran), Rc::clone(&clicks));
        move |(), _, _| {
            let row = |name: &'static str| {
                let (ran, clicks) = (Rc::clone(&ran), Rc::clone(&clicks));
                let row =
                    ListRow::new(name, name).on_click(move |_, _, _| clicks.set(clicks.get() + 1));
                marked(
                    name,
                    Menu::new(name, row)
                        .context()
                        .item(MenuItem::new("Load").on_click(move |_, _| {
                            ran.borrow_mut().push(name);
                        })),
                )
            };
            div()
                .w(px(300.0))
                .child(row("second"))
                .child(row("first"))
                .into_any_element()
        }
    });
    let right_click = |cx: &mut VisualTestContext, at: Point<Pixels>| {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    };
    let (first, second) = (center(cx, "first"), center(cx, "second"));
    right_click(cx, first);
    let from_first = bounds(cx, "item-0").origin - first;
    right_click(cx, second);
    assert_eq!(bounds(cx, "item-0").origin - second, from_first);
    cx.simulate_keystrokes("down enter");
    assert_eq!(*ran.borrow(), vec!["second"], "one menu is open");
    assert!(cx.debug_bounds("item-0").is_none());

    right_click(cx, first);
    cx.simulate_click(second, Modifiers::none());
    assert!(cx.debug_bounds("item-0").is_none());
    assert_eq!(clicks.get(), 0, "neither button clicked the row");
}

#[gpui::test]
fn accordion_opens_from_its_head_and_its_caret(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (false, false),
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(300.0))
                .child(marked(
                    "accordion",
                    Accordion::new("fidelity", "Fidelity", state.0)
                        .head(marked(
                            "switch",
                            Toggle::new("on", "Fidelity", state.1).on_change(cx.listener(
                                |host, on, _, cx| {
                                    host.state.1 = *on;
                                    cx.notify();
                                },
                            )),
                        ))
                        .on_toggle(cx.listener(|host, open, _, cx| {
                            host.state.0 = *open;
                            cx.notify();
                        }))
                        .child(marked("body", div().h(px(40.0)))),
                ))
                .into_any_element()
        },
    );
    let state = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state);
    assert!(cx.debug_bounds("body").is_none());

    // The empty part of the head opens it.
    let head = bounds(cx, "accordion");
    cx.simulate_click(head.origin + point(px(200.0), px(10.0)), Modifiers::none());
    assert_eq!(state(cx), (true, false));
    assert!(cx.debug_bounds("body").is_some());

    // A control in the head does its own thing only.
    click(cx, "switch");
    assert_eq!(state(cx), (true, true));

    // From the keyboard the caret button is the next stop.
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    assert_eq!(state(cx), (false, true));
    assert!(cx.debug_bounds("body").is_none());
}

#[gpui::test]
fn virtual_list_builds_only_the_rows_on_screen(cx: &mut TestAppContext) {
    let built = Rc::new(RefCell::new(0..0));
    let (host, cx) = host(
        cx,
        {
            let built = Rc::clone(&built);
            move |_, _| (built, UniformListScrollHandle::new())
        },
        |state, _, _| {
            let built = Rc::clone(&state.0);
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "list",
                    VirtualList::new("rows", 500, move |range, _, _| {
                        *built.borrow_mut() = range.clone();
                        range.map(|_| div().h(px(20.0))).collect()
                    })
                    .track(&state.1)
                    .w(px(200.0))
                    .h(px(200.0)),
                ))
                .into_any_element()
        },
    );
    let rows = || built.borrow().clone();
    assert_eq!(rows().start, 0);
    assert!(rows().len() <= 12, "built {:?} of 500", rows());

    let at = center(cx, "list");
    cx.simulate_mouse_move(at, None, Modifiers::none());
    wheel(cx, at, -5.0);
    assert!(rows().start > 0, "the wheel scrolled to {:?}", rows());

    host.update_in(cx, |host, window, _| {
        host.state.1.scroll_to_item(250, ScrollStrategy::Center);
        window.refresh();
    });
    cx.run_until_parked();
    assert!(rows().contains(&250), "row 250 is in {:?}", rows());
    assert!(rows().len() <= 12);
}

/// A dialog body with one text field.
struct Form {
    input: Entity<TextInputState>,
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        marked("field", TextInput::new(&self.input))
    }
}

#[gpui::test]
fn a_text_field_in_a_dialog_keeps_what_is_typed(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |window, cx| {
            let input = cx.new(|cx| TextInputState::new(window, cx));
            let form = cx.new(|_| Form {
                input: input.clone(),
            });
            (cx.new(DialogLayer::new), input, form)
        },
        |state, _, _| div().size_full().child(state.0.clone()).into_any_element(),
    );
    let (layer, input, form) = host.read_with(cx, |host, _| {
        (
            host.state.0.clone(),
            host.state.1.clone(),
            host.state.2.clone(),
        )
    });
    cx.update(|window, cx| {
        dialog::open(
            Dialog::new("Save the profile as")
                .content(form)
                .action(DialogAction::cancel("Cancel"))
                .action(DialogAction::confirm("Save")),
            window,
            cx,
        );
    });
    cx.run_until_parked();
    let text = |cx: &mut VisualTestContext| input.read_with(cx, |input, _| input.text());

    click(cx, "field");
    cx.simulate_input("Evening");
    assert_eq!(text(cx).as_ref(), "Evening");

    // A press on the scrim takes the caret away but keeps the keyboard in the dialog.
    cx.simulate_click(point(px(5.0), px(5.0)), Modifiers::none());
    cx.simulate_input("x");
    assert_eq!(text(cx).as_ref(), "Evening");
    cx.simulate_keystrokes("escape");
    assert_eq!(layer.read_with(cx, |layer, _| layer.open_dialogs()), 0);
}

#[gpui::test]
fn tab_scrolls_to_the_control_it_lands_on(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| ScrollHandle::new(),
        |handle, _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("area")
                        .track(handle)
                        .w(px(200.0))
                        .h(px(100.0))
                        .child(Button::new("first", "First"))
                        .child(div().h(px(600.0)))
                        .child(marked("last", Button::new("last", "Last")))
                        .child(div().h(px(300.0))),
                )
                .into_any_element()
        },
    );
    let offset = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.offset().y);
    cx.simulate_keystrokes("tab tab");
    cx.run_until_parked();
    // The button and the ring 4 px around it are clear of the bottom edge at 200.
    assert_eq!(bounds(cx, "last").bottom(), px(190.0));
    assert!(offset(cx) < px(-500.0));

    // The wheel may move away again; the focused control does not pull the view back.
    let at = point(px(150.0), px(150.0));
    cx.simulate_mouse_move(at, None, Modifiers::none());
    let before = offset(cx);
    wheel(cx, at, -3.0);
    cx.run_until_parked();
    assert!(offset(cx) < before);

    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(offset(cx), px(0.0));
}

#[gpui::test]
fn plot_fills_the_width_at_the_height_it_is_given(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, cx| {
            let fill = cx.theme().accent_ramp.s900;
            let curve = || Series::new([(0.0, -3.0), (0.4, 0.0), (1.0, 6.0)]);
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(300.0))
                .child(marked(
                    "tall",
                    MiniPlot::new("tall")
                        .series(curve().smooth().fill(PlotFill::ToBottom, fill))
                        .series(curve().dashed())
                        .guides([0.25, 0.75])
                        .mark(0.5, "mids")
                        .h(px(96.0)),
                ))
                // Without data, and in a row: still the size asked for.
                .child(
                    div().flex().child(marked(
                        "small",
                        MiniPlot::new("small")
                            .no_zero_line()
                            .w(px(120.0))
                            .h(px(64.0)),
                    )),
                )
                .into_any_element()
        },
    );
    assert_eq!(bounds(cx, "tall").size, gpui::size(px(300.0), px(96.0)));
    assert_eq!(bounds(cx, "small").size, gpui::size(px(120.0), px(64.0)));
}

#[gpui::test]
fn the_wheel_scrolls_the_page_past_a_slider(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (ScrollHandle::new(), 50.0_f64),
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("area")
                        .track(&state.0)
                        .w(px(300.0))
                        .h(px(200.0))
                        .child(div().h(px(250.0)))
                        .child(marked(
                            "slider",
                            Slider::new("slider", state.1, PERCENT).w_full().on_change(
                                cx.listener(|host, value, _, cx| {
                                    host.state.1 = *value;
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(div().h(px(600.0))),
                )
                .into_any_element()
        },
    );
    let offset = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.0.offset().y);
    let value = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.1);
    let hold = cx.update(|_, cx| cx.theme().motion.wheel_hold);

    // The pointer rests; the slider passes under it while the wheel turns.
    let rest = point(px(250.0), px(206.0));
    cx.simulate_mouse_move(rest, None, Modifiers::none());
    let passed = (0..4)
        .filter(|_| {
            wheel(cx, rest, -NOTCH);
            bounds(cx, "slider").contains(&rest)
        })
        .count();
    assert!(passed > 0, "the slider never was under the pointer");
    assert!(
        close(value(cx), 50.0),
        "the slider changed to {}",
        value(cx)
    );
    assert!(
        offset(cx) < px(-100.0),
        "the page stopped at {:?}",
        offset(cx)
    );

    // Put the slider under the resting pointer and wait: it still is the page's wheel.
    let at = point(px(250.0), px(250.0));
    cx.simulate_mouse_move(at, None, Modifiers::none());
    host.update_in(cx, |host, window, _| {
        host.state.0.set_offset(point(px(0.0), px(-112.0)));
        window.refresh();
    });
    cx.run_until_parked();
    cx.executor().advance_clock(hold * 2);
    wheel(cx, at, -NOTCH);
    assert!(close(value(cx), 50.0));
    let scrolled = offset(cx);
    assert!(scrolled < px(-112.0));

    // Pointing at the slider is not enough either, however long ago the page moved.
    let put_back = |cx: &mut VisualTestContext| {
        host.update_in(cx, |host, window, _| {
            host.state.0.set_offset(point(px(0.0), px(-112.0)));
            window.refresh();
        });
        cx.run_until_parked();
        cx.executor().advance_clock(hold * 2);
    };
    put_back(cx);
    cx.simulate_mouse_move(at + point(px(1.0), px(0.0)), None, Modifiers::none());
    wheel(cx, at, -NOTCH);
    assert!(close(value(cx), 50.0));
    assert!(offset(cx) < px(-112.0));

    // With keyboard focus the wheel is the slider's, and the page stays.
    cx.simulate_keystrokes("tab");
    put_back(cx);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    wheel(cx, at, -NOTCH);
    assert!(
        close(value(cx), 49.0),
        "wheel down is one step down, got {}",
        value(cx)
    );
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(-NOTCH, 0.0)),
        modifiers: Modifiers::shift(),
        ..ScrollEvent::default()
    });
    assert!(close(value(cx), 48.9), "Shift gave {}", value(cx));
    assert_eq!(offset(cx), px(-112.0), "and the page stays");
}

#[gpui::test]
fn the_wheel_is_for_the_control_only_where_nothing_around_it_scrolls(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (ScrollHandle::new(), 50.0_f64, px(0.0)),
        |state, _, cx| {
            let change = |host: &mut Host<(ScrollHandle, f64, Pixels)>,
                          value: &f64,
                          _: &mut Window,
                          cx: &mut Context<_>| {
                host.state.1 = *value;
                cx.notify();
            };
            let range = ValueRange::new(0.0, 100.0, 1.0);
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("page")
                        .track(&state.0)
                        .w(px(300.0))
                        .h(px(300.0))
                        // One that fits, inside the page: the page still counts.
                        .child(
                            ScrollArea::new("inner")
                                .child(marked(
                                    "slider",
                                    Slider::new("slider", state.1, range)
                                        .w_full()
                                        .on_change(cx.listener(change)),
                                ))
                                .child(
                                    div().flex().child(marked(
                                        "number",
                                        NumberField::new("number", state.1, range)
                                            .on_change(cx.listener(change)),
                                    )),
                                )
                                .child(
                                    div().flex().child(marked(
                                        "vertical",
                                        VSlider::new("vertical", state.1, range)
                                            .on_change(cx.listener(change)),
                                    )),
                                ),
                        )
                        .child(div().h(state.2)),
                )
                .into_any_element()
        },
    );
    for control in ["slider", "number", "vertical"] {
        for (rest, taken) in [(px(0.0), true), (px(600.0), false)] {
            host.update(cx, |host, cx| {
                host.state.0.set_offset(Point::default());
                host.state.1 = 50.0;
                host.state.2 = rest;
                cx.notify();
            });
            cx.run_until_parked();
            let at = center(cx, control);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(5));
            wheel(cx, at, -NOTCH);
            let (offset, value) =
                host.read_with(cx, |host, _| (host.state.0.offset().y, host.state.1));
            assert_eq!(close(value, 49.0), taken, "{control}: {value}");
            assert_eq!(close(value, 50.0), !taken, "{control}: {value}");
            assert_eq!(offset == px(0.0), taken, "{control}: page at {offset:?}");
        }
    }
}

/// A slider and a number field on the same value, to put both through the same input.
struct Pair {
    gesture: Gesture,
    range: ValueRange,
    fill: Fill,
    disabled: bool,
    hidden: bool,
}

fn pair(
    cx: &mut TestAppContext,
    value: f64,
    range: ValueRange,
    fill: Fill,
) -> (Entity<Host<Pair>>, &mut VisualTestContext) {
    host(
        cx,
        move |_, _| Pair {
            gesture: Gesture {
                value,
                ..Gesture::default()
            },
            range,
            fill,
            disabled: false,
            hidden: false,
        },
        |state, _, cx| {
            if state.hidden {
                return div().into_any_element();
            }
            let begin = |host: &mut Host<Pair>, _: &f64, _: &mut Window, _: &mut Context<_>| {
                host.state.gesture.begins += 1;
            };
            let change =
                |host: &mut Host<Pair>, value: &f64, _: &mut Window, cx: &mut Context<_>| {
                    host.state.gesture.value = *value;
                    host.state.gesture.changes.push(*value);
                    cx.notify();
                };
            let end = |host: &mut Host<Pair>, value: &f64, _: &mut Window, _: &mut Context<_>| {
                host.state.gesture.ends.push(*value);
            };
            let value = state.gesture.value;
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(SLIDER_W))
                .flex()
                .flex_col()
                .gap(px(40.0))
                .child(marked(
                    "slider",
                    Slider::new("slider", value, state.range)
                        .fill(state.fill)
                        .w_full()
                        .on_begin(cx.listener(begin))
                        .on_change(cx.listener(change))
                        .on_end(cx.listener(end))
                        .when(state.disabled, Slider::disabled),
                ))
                .child(
                    div().flex().child(marked(
                        "number",
                        NumberField::new("number", value, state.range)
                            .on_begin(cx.listener(begin))
                            .on_change(cx.listener(change))
                            .on_end(cx.listener(end))
                            .when(state.disabled, NumberField::disabled),
                    )),
                )
                .into_any_element()
        },
    )
}

fn set_value(cx: &mut VisualTestContext, host: &Entity<Host<Pair>>, value: f64) {
    host.update(cx, |host, cx| {
        host.state.gesture = Gesture {
            value,
            ..Gesture::default()
        };
        cx.notify();
    });
    cx.run_until_parked();
}

/// Wheel events that all arrive before the next frame.
fn wheel_burst(cx: &mut VisualTestContext, at: Point<Pixels>, lines: &[f32]) {
    cx.update(|window, cx| {
        for lines in lines {
            let event = ScrollEvent {
                position: at,
                delta: ScrollDelta::Lines(point(0.0, *lines)),
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn every_notch_of_a_fast_wheel_turn_counts(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        let at = center(cx, control);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        for (lines, expected) in [
            (vec![NOTCH, NOTCH, NOTCH], 53.0),
            (vec![2.0 * NOTCH], 52.0),
            (vec![NOTCH, -NOTCH], 50.0),
            // A fine wheel reports parts of a notch.
            (vec![NOTCH / 4.0; 4], 51.0),
        ] {
            set_value(cx, &host, 50.0);
            wheel_burst(cx, at, &lines);
            let value = host.read_with(cx, |host, _| host.state.gesture.value);
            assert!(close(value, expected), "{control}: {lines:?} gave {value}");
        }
        // The next turn starts from the value the page shows, not from the last turn.
        set_value(cx, &host, 10.0);
        wheel(cx, at, NOTCH);
        let value = host.read_with(cx, |host, _| host.state.gesture.value);
        assert!(close(value, 11.0), "{control}: from 10 to {value}");
    }
}

#[gpui::test]
fn shift_and_the_wheel_make_fine_steps(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        let at = center(cx, control);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        set_value(cx, &host, 50.0);
        // With Shift held the turn arrives on the other axis.
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(NOTCH, 0.0)),
            modifiers: Modifiers::shift(),
            ..ScrollEvent::default()
        });
        let value = host.read_with(cx, |host, _| host.state.gesture.value);
        assert!(close(value, 50.1), "{control}: {value}");
    }
}

#[gpui::test]
fn the_wheel_still_works_after_a_key_press(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        let at = center(cx, control);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_click(at, Modifiers::none());
        set_value(cx, &host, 50.0);
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        wheel(cx, at, NOTCH);
        let value = host.read_with(cx, |host, _| host.state.gesture.value);
        assert!(close(value, 52.0), "{control}: {value}");
    }
}

#[gpui::test]
fn a_mouse_press_brings_the_keyboard_along(cx: &mut TestAppContext) {
    // Which control heard a key last.
    let (host, cx) = host(
        cx,
        |_, _| Vec::<&'static str>::new(),
        |_, _, cx| {
            let heard = |name: &'static str| {
                move |host: &mut Host<Vec<&'static str>>, _: &mut Context<_>| host.state.push(name)
            };
            let value = |name| {
                let heard = heard(name);
                cx.listener(move |host, _: &f64, _, cx| heard(host, cx))
            };
            let click = |name| {
                let heard = heard(name);
                cx.listener(move |host, _: &gpui::ClickEvent, _, cx| heard(host, cx))
            };
            let segment = heard("segmented");
            let (switch, check) = (heard("toggle"), heard("checkbox"));
            div()
                .w(px(300.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(marked(
                    "slider",
                    Slider::new("slider", 50.0, PERCENT)
                        .w_full()
                        .on_change(value("slider")),
                ))
                .child(div().flex().child(marked(
                    "number",
                    NumberField::new("number", 50.0, PERCENT).on_change(value("number")),
                )))
                .child(
                    div().flex().child(marked(
                        "segmented",
                        Segmented::new("segmented", 1)
                            .option("One")
                            .option("Two")
                            .option("Three")
                            .on_change(
                                cx.listener(move |host, _: &usize, _, cx| segment(host, cx)),
                            ),
                    )),
                )
                .child(
                    div().flex().child(marked(
                        "toggle",
                        Toggle::new("toggle", "Toggle", false)
                            .on_change(cx.listener(move |host, _: &bool, _, cx| switch(host, cx))),
                    )),
                )
                .child(
                    div().flex().child(marked(
                        "checkbox",
                        Checkbox::new("checkbox", "Checkbox", false)
                            .on_change(cx.listener(move |host, _: &bool, _, cx| check(host, cx))),
                    )),
                )
                .child(div().flex().child(marked(
                    "button",
                    Button::new("button", "Button").on_click(click("button")),
                )))
                .child(marked(
                    "row",
                    ListRow::new("row", "Row").on_click(click("row")),
                ))
                .into_any_element()
        },
    );
    for (control, key) in [
        ("slider", "right"),
        ("number", "right"),
        ("segmented", "right"),
        ("toggle", "space"),
        ("checkbox", "space"),
        ("button", "space"),
        ("row", "enter"),
    ] {
        click(cx, control);
        // The ring is drawn for the keyboard only.
        assert!(cx.update(|window, _| !window.last_input_was_keyboard()));
        host.update(cx, |host, _| host.state.clear());
        press(cx, key);
        host.read_with(cx, |host, _| assert_eq!(host.state, [control], "{control}"));
    }
}

#[gpui::test]
fn keys_and_the_wheel_step_a_value_beyond_the_range_back_from_where_it_is(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 0.0, ValueRange::new(-8.0, 8.0, 0.5), Fill::FromZero);
    for control in ["slider", "number"] {
        let at = center(cx, control);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_click(at, Modifiers::none());
        set_value(cx, &host, 12.0);
        cx.simulate_keystrokes("up right shift-up pageup end");
        wheel(cx, at, NOTCH);
        host.read_with(cx, |host, _| {
            let gesture = &host.state.gesture;
            assert_eq!(
                (gesture.begins, &gesture.changes),
                (0, &vec![]),
                "{control}"
            );
        });
        cx.simulate_keystrokes("down down");
        wheel(cx, at, -NOTCH);
        host.read_with(cx, |host, _| {
            let changes = &host.state.gesture.changes;
            assert_eq!(changes, &vec![11.5, 11.0, 10.5], "{control}");
        });
    }
}

#[gpui::test]
fn a_drag_from_beyond_the_range_starts_at_its_end(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 0.0, ValueRange::new(-8.0, 8.0, 0.5), Fill::FromZero);
    let changes = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| host.state.gesture.changes.clone())
    };
    let by = |x: f32| point(px(x), px(0.0));
    for control in ["slider", "number"] {
        set_value(cx, &host, 12.0);
        let area = bounds(cx, control);
        // The knob of the slider sits at the end of its track.
        let at = match control {
            "slider" => point(area.right() - px(6.0), area.center().y),
            _ => area.center(),
        };
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        assert!(changes(cx).is_empty(), "{control}: a press moved it");

        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        for away in [5.0, 60.0] {
            drag_to(cx, at + by(away));
            assert!(changes(cx).is_empty(), "{control}: {away} px moved it");
        }
        drag_to(cx, at + by(-30.0));
        let toward = changes(cx);
        assert_eq!(toward.len(), 1, "{control}");
        assert!((-8.0..8.0).contains(&toward[0]), "{control}: {toward:?}");
        cx.simulate_mouse_up(at + by(-30.0), MouseButton::Left, Modifiers::none());
        host.read_with(cx, |host, _| {
            assert_eq!(host.state.gesture.ends.last(), toward.last(), "{control}");
        });
    }
}

#[gpui::test]
fn key_combinations_are_not_for_the_control(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        let at = center(cx, control);
        cx.simulate_click(at, Modifiers::none());
        set_value(cx, &host, 50.0);
        cx.simulate_keystrokes("ctrl-home alt-left cmd-up ctrl-shift-end");
        host.read_with(cx, |host, _| {
            assert_eq!(host.state.gesture.changes, Vec::<f64>::new(), "{control}");
        });
        cx.simulate_keystrokes("home");
        let value = host.read_with(cx, |host, _| host.state.gesture.value);
        assert!(close(value, 0.0), "{control}: {value}");
    }
}

#[gpui::test]
fn a_right_click_does_not_end_a_left_drag(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    let ends = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            let gesture = &host.state.gesture;
            (gesture.begins, gesture.ends.len())
        })
    };
    for control in ["slider", "number"] {
        set_value(cx, &host, 50.0);
        let at = center(cx, control);
        let away = |x: f32| at + point(px(x), px(0.0));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        drag_to(cx, away(10.0));
        // Wayland reports the last button only, and none once that one is up.
        cx.simulate_mouse_down(away(10.0), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_move(away(12.0), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(away(12.0), MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_move(away(24.0), None, Modifiers::none());
        assert_eq!(ends(cx), (1, 0), "{control} ended early");
        let value = host.read_with(cx, |host, _| host.state.gesture.value);
        assert!(value > 55.0, "{control} stopped at {value}");
        cx.simulate_mouse_up(away(24.0), MouseButton::Left, Modifiers::none());
        assert_eq!(ends(cx), (1, 1), "{control}");

        // A release that never arrived is still noticed.
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        drag_to(cx, away(10.0));
        cx.simulate_mouse_move(away(12.0), None, Modifiers::none());
        assert_eq!(ends(cx), (2, 2), "{control}");
    }
}

#[gpui::test]
fn a_control_disabled_while_dragged_ends_its_gesture(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        set_value(cx, &host, 50.0);
        let at = center(cx, control);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        drag_to(cx, at + point(px(24.0), px(0.0)));
        for disabled in [true, false] {
            host.update(cx, |host, cx| {
                host.state.disabled = disabled;
                cx.notify();
            });
            cx.run_until_parked();
            host.read_with(cx, |host, _| {
                let gesture = &host.state.gesture;
                assert!(gesture.value > 50.0, "{control}");
                assert_eq!(gesture.begins, 1, "{control}");
                assert_eq!(gesture.ends, vec![gesture.value], "{control}");
            });
        }
        // Usable again, but the old press is over.
        drag_to(cx, at + point(px(48.0), px(0.0)));
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        host.read_with(cx, |host, _| assert_eq!(host.state.gesture.ends.len(), 1));
    }
}

#[gpui::test]
fn a_control_that_leaves_while_dragged_ends_its_gesture(cx: &mut TestAppContext) {
    let (host, cx) = pair(cx, 50.0, PERCENT, Fill::FromMin);
    for control in ["slider", "number"] {
        set_value(cx, &host, 50.0);
        let at = center(cx, control);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        drag_to(cx, at + point(px(24.0), px(0.0)));
        for hidden in [true, false] {
            host.update(cx, |host, cx| {
                host.state.hidden = hidden;
                cx.notify();
            });
            cx.run_until_parked();
            host.read_with(cx, |host, _| {
                let gesture = &host.state.gesture;
                assert_eq!(gesture.begins, 1, "{control}");
                assert_eq!(gesture.ends, vec![gesture.value], "{control}");
            });
        }
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    }
}

#[gpui::test]
fn a_section_heading_is_as_high_with_an_action_as_without(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(300.0))
                .flex()
                .flex_col()
                .child(marked("plain", SectionHead::new("Outputs")))
                .child(marked(
                    "full",
                    SectionHead::new("Channels")
                        .note("a note that is far too long for a column as narrow as this one")
                        .action(marked("action", Button::new("clear", "Clear routing"))),
                ))
                .child(marked("empty", EmptyState::line("Nothing is playing")))
                .child(marked(
                    "form",
                    FormRow::new("Linear phase")
                        .child(marked("control", Toggle::new("on", "", true))),
                ))
                .into_any_element()
        },
    );
    let (control, row) = cx.read(|cx| {
        let t = cx.theme();
        (ControlSize::default().height(t), t.height.row)
    });
    let (plain, full) = (bounds(cx, "plain"), bounds(cx, "full"));
    assert_eq!((plain.size.height, full.size.height), (control, control));
    // The note gives way; the action keeps its place at the right end.
    assert_eq!(bounds(cx, "action").right(), full.right());
    assert_eq!(full.size.width, px(300.0));
    // A section without rows says so in one line of a row's height, and so does a setting.
    assert_eq!(bounds(cx, "empty").size.height, row);
    assert_eq!(bounds(cx, "form").size.height, row);
}

#[gpui::test]
fn a_list_row_has_one_of_three_heights(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(300.0))
                .flex()
                .flex_col()
                .child(marked("plain", ListRow::new("plain", "A row")))
                .child(marked(
                    "meta",
                    ListRow::new("meta", "A row").meta("with a line under it"),
                ))
                .child(marked(
                    "compact",
                    ListRow::new("compact", "A row").compact().last(),
                ))
                .into_any_element()
        },
    );
    let heights = cx.read(|cx| cx.theme().height);
    let height = |cx: &mut VisualTestContext, row| bounds(cx, row).size.height;
    assert_eq!(height(cx, "plain"), heights.row);
    assert_eq!(height(cx, "meta"), heights.row_two_line);
    assert_eq!(height(cx, "compact"), heights.row_compact);
}

#[gpui::test]
fn a_table_cell_ends_its_figure_at_the_right(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .flex()
                .items_start()
                .child(marked(
                    "cell",
                    NumberField::new("cell", 1.0, PERCENT)
                        .quiet()
                        .min_width(px(200.0)),
                ))
                .into_any_element()
        },
    );
    let inset = cx.read(|cx| {
        let t = cx.theme();
        t.space.s8 + t.size.border
    });
    let (cell, text) = (bounds(cx, "cell"), bounds(cx, "number-text"));
    assert_eq!(text.right(), cell.right() - inset);
    assert!(text.left() > cell.left() + inset);
}

#[gpui::test]
fn a_table_cell_is_lower_than_a_field_and_works_like_one(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| 0_usize,
        |chosen, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .flex_col()
                .items_start()
                .child(marked("field", NumberField::new("field", 1.0, PERCENT)))
                .child(marked(
                    "cell",
                    NumberField::new("cell", 1.0, PERCENT).quiet(),
                ))
                .child(marked(
                    "framed",
                    NumberField::new("framed", 1.0, PERCENT).quiet().framed(),
                ))
                .child(marked(
                    "select",
                    Select::new("select", Some(0)).items(["One", "Two"]),
                ))
                .child(marked(
                    "quiet",
                    Select::new("quiet", Some(*chosen))
                        .kind(SelectStyle::Quiet)
                        .items(["One", "Two"])
                        .on_change(cx.listener(|host, index, _, cx| {
                            host.state = *index;
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    let (cell, field) = cx.read(|cx| {
        let t = cx.theme();
        (ControlSize::H28.height(t), ControlSize::H32.height(t))
    });
    let height = |cx: &mut VisualTestContext, what| bounds(cx, what).size.height;
    assert_eq!((height(cx, "field"), height(cx, "select")), (field, field));
    assert_eq!((height(cx, "cell"), height(cx, "framed")), (cell, cell));
    assert_eq!(height(cx, "quiet"), cell);
    click(cx, "quiet");
    cx.simulate_keystrokes("down enter");
    host.read_with(cx, |host, _| assert_eq!(host.state, 1));
}

#[gpui::test]
fn controls_of_one_size_are_one_height(cx: &mut TestAppContext) {
    const SIZES: [ControlSize; 3] = [ControlSize::H28, ControlSize::H32, ControlSize::H36];
    let (_host, cx) = host(
        cx,
        |window, cx| cx.new(|cx| TextInputState::new(window, cx)),
        |input, _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .flex_col()
                .items_start()
                .children(SIZES.into_iter().enumerate().map(|(row, size)| {
                    div()
                        .flex()
                        .items_start()
                        .debug_selector(move || format!("size-{row}"))
                        .child(Button::new(("button", row), "Button").size(size))
                        .child(Pill::new(("pill", row), "Pill", true).size(size))
                        .child(
                            Segmented::new(("segments", row), 0)
                                .option("One")
                                .option("Two")
                                .size(size),
                        )
                        .child(TextInput::new(input).size(size).w(px(120.0)))
                }))
                .child(marked("icon", IconButton::new("icon", Icon::Gear, "Icon")))
                .child(marked(
                    "small",
                    IconButton::new("small", Icon::Gear, "Small").small(),
                ))
                .child(marked(
                    "select",
                    Select::new("select", Some(0)).items(["One"]),
                ))
                .child(marked("number", NumberField::new("number", 1.0, PERCENT)))
                .into_any_element()
        },
    );
    let heights = cx.read(|cx| SIZES.map(|size| size.height(cx.theme())));
    // A row is as high as its highest control: none of the four is higher than its size.
    for (row, height) in heights.into_iter().enumerate() {
        let selector: &'static str = ["size-0", "size-1", "size-2"][row];
        assert_eq!(bounds(cx, selector).size.height, height, "{selector}");
    }
    let [small, default, _] = heights;
    for control in ["icon", "select", "number"] {
        assert_eq!(bounds(cx, control).size.height, default, "{control}");
    }
    assert_eq!(bounds(cx, "small").size.height, small);
}

#[gpui::test]
fn a_slider_row_gives_the_name_its_width_first_and_then_grows_the_slider(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| 539.0_f32,
        |width, _, _| {
            let row = |id: &'static str| {
                SliderRow::new(id, "Built-in speakers")
                    .icon(Icon::SpeakerHigh)
                    .value("85%")
                    .trailing(IconButton::new("mute", Icon::SpeakerHigh, "Mute"))
            };
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(*width))
                .flex()
                .flex_col()
                .child(marked(
                    "plain",
                    row("plain").slider(marked("slider", Slider::new("volume", 85.0, PERCENT))),
                ))
                .child(marked(
                    "noted",
                    row("noted")
                        .slider(marked("other", Slider::new("other", 85.0, PERCENT)))
                        .note("One line about it."),
                ))
                .child(marked(
                    "compact",
                    SliderRow::new("compact", "Level out").compact().last(),
                ))
                .into_any_element()
        },
    );
    let (size, height) = cx.read(|cx| (cx.theme().size, cx.theme().height));
    // Icon, value, button, the gaps and the padding at both ends.
    let fixed = px(176.0);
    for (row, slider) in [
        (539.0, 183.0),
        (624.0, 268.0),
        (719.0, 360.0),
        (900.0, 360.0),
    ] {
        host.update(cx, |host, cx| {
            host.state = row;
            cx.notify();
        });
        cx.run_until_parked();
        let got = bounds(cx, "slider").size.width;
        assert!((got - px(slider)).abs() < px(0.5), "{row}: {got:?}");
        // What is left is the name's: never less than its own width.
        let name = px(row) - fixed - got;
        assert!(name >= size.name_w - px(0.5), "{row}: {name:?}");
        // The columns of two rows stand under each other.
        assert_eq!(bounds(cx, "slider").left(), bounds(cx, "other").left());
    }
    assert_eq!(bounds(cx, "plain").size.height, height.row);
    assert_eq!(bounds(cx, "compact").size.height, height.row_compact);
    // One line of description: 2 above it, the line, 12 under it.
    assert_eq!(
        bounds(cx, "noted").size.height,
        height.row + px(2.0 + 20.0 + 12.0)
    );
}

#[gpui::test]
fn a_form_row_keeps_its_control_near_its_label(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(900.0))
                .child(
                    FormRow::new("Linear phase")
                        .child(marked("control", Toggle::new("on", "", true))),
                )
                .into_any_element()
        },
    );
    let widest = cx.read(|cx| cx.theme().size.form_max_w);
    assert_eq!(bounds(cx, "control").right(), px(100.0) + widest);
}

#[gpui::test]
fn a_slider_stops_at_its_longest_unless_told_otherwise(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| (0.0_f64, 0.0_f64),
        |&(capped, free), _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(2.0 * SLIDER_W))
                .child(marked(
                    "capped",
                    Slider::new("capped", capped, PERCENT)
                        .w_full()
                        .on_change(cx.listener(|host, value, _, cx| {
                            host.state.0 = *value;
                            cx.notify();
                        })),
                ))
                .child(marked(
                    "free",
                    Slider::new("free", free, PERCENT)
                        .w_full()
                        .max_w_full()
                        .on_change(cx.listener(|host, value, _, cx| {
                            host.state.1 = *value;
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    let cap = cx.read(|cx| cx.theme().size.slider_max_w);
    let values = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state);
    // The row is wider than the longest slider: its right end is not part of the slider.
    let row = bounds(cx, "capped");
    assert!(row.size.width > cap);
    cx.simulate_click(
        point(row.right() - px(20.0), row.center().y),
        Modifiers::none(),
    );
    assert!(close(values(cx).0, 0.0), "{:?}", values(cx));
    cx.simulate_click(
        point(row.left() + cap / 2.0, row.center().y),
        Modifiers::none(),
    );
    assert!(close(values(cx).0, 50.0), "{:?}", values(cx));
    // One that is told to may take the whole row.
    click(cx, "free");
    assert!(close(values(cx).1, 50.0), "{:?}", values(cx));
}

#[gpui::test]
fn a_two_way_slider_holds_on_to_zero(cx: &mut TestAppContext) {
    // 240 px of track from -1 to 1: 1.2 px per step of 0.01.
    let (host, cx) = pair(cx, 0.5, ValueRange::new(-1.0, 1.0, 0.01), Fill::FromZero);
    let zero = center(cx, "slider");
    let value = |cx: &mut VisualTestContext| host.read_with(cx, |host, _| host.state.gesture.value);
    let near = |x: f32| zero + point(px(x), px(0.0));
    cx.simulate_mouse_down(near(60.0), MouseButton::Left, Modifiers::none());
    for (x, expected) in [(6.0, 0.05), (2.9, 0.0), (-2.9, 0.0), (-6.0, -0.05)] {
        drag_to(cx, near(x));
        assert!(close(value(cx), expected), "{x} px gave {}", value(cx));
    }
    cx.simulate_mouse_up(near(-6.0), MouseButton::Left, Modifiers::none());
    // The keyboard still reaches the values next to zero.
    cx.simulate_keystrokes("home");
    set_value(cx, &host, 0.0);
    cx.simulate_keystrokes("right");
    assert!(close(value(cx), 0.01), "{}", value(cx));
    // A press on the track next to the mark lands on it too.
    set_value(cx, &host, 0.5);
    cx.simulate_mouse_down(near(2.0), MouseButton::Left, Modifiers::none());
    assert!(close(value(cx), 0.0), "{}", value(cx));
    cx.simulate_mouse_up(near(2.0), MouseButton::Left, Modifiers::none());
}

/// Rows with a number each, one of them open in a field, as in the band editor.
struct Rows {
    selected: Option<usize>,
    log: Rc<RefCell<Vec<String>>>,
}

#[gpui::test]
fn a_typed_number_goes_to_its_row_before_the_press_selects_another(cx: &mut TestAppContext) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let (host, cx) = host(
        cx,
        {
            let log = Rc::clone(&log);
            move |_, _| Rows {
                selected: Some(0),
                log,
            }
        },
        |state, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .flex()
                .gap(px(20.0))
                .children(state.selected.map(|index| {
                    let log = Rc::clone(&state.log);
                    marked(
                        "field",
                        NumberField::new(("field", index), 1.0, PERCENT).on_change(
                            move |value, _, _| {
                                log.borrow_mut().push(format!("row {index} = {value}"));
                            },
                        ),
                    )
                }))
                .child(marked("other", div().size(px(30.0))).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|host, _, _, cx| {
                        host.state.selected = Some(1);
                        host.state.log.borrow_mut().push("select 1".to_owned());
                        cx.notify();
                    }),
                ))
                .into_any_element()
        },
    );
    let field = center(cx, "field");
    double_click(cx, field);
    cx.simulate_input("33");
    click(cx, "other");
    cx.run_until_parked();
    assert_eq!(*log.borrow(), vec!["row 0 = 33", "select 1"]);

    // Fields that were typed into are let go of when they leave the screen: the log is
    // held by this test and the host only.
    let field = center(cx, "field");
    double_click(cx, field);
    host.update(cx, |host, cx| {
        host.state.selected = None;
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_mouse_move(point(px(5.0), px(5.0)), None, Modifiers::none());
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(Rc::strong_count(&log), 2);
}

#[gpui::test]
fn a_number_field_takes_the_callers_color(cx: &mut TestAppContext) {
    let tint = theme::freq_color(1000.0);
    let (_host, cx) = host(
        cx,
        |_, _| (),
        move |(), _, _| {
            // The test platform draws no glyphs, but an underline has the colour of its text.
            div()
                .underline()
                .child(NumberField::new("number", 1.0, ValueRange::new(0.0, 2.0, 1.0)).color(tint))
                .into_any_element()
        },
    );
    let drawn = cx.update(|window, _| window.painted_underlines());
    assert!(!drawn.is_empty() && drawn.iter().all(|line| line.color == tint));
}

#[gpui::test]
fn the_caret_blinks_only_while_its_field_has_focus(cx: &mut TestAppContext) {
    let draws = Rc::new(Cell::new(0_usize));
    let (_host, cx) = host(
        cx,
        {
            let draws = Rc::clone(&draws);
            move |window, cx| (draws, cx.new(|cx| TextInputState::new(window, cx)))
        },
        |(draws, input), _, _| {
            draws.set(draws.get() + 1);
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(200.0))
                .child(marked("field", TextInput::new(input)))
                .into_any_element()
        },
    );
    let period = cx.update(|_, cx| cx.theme().motion.caret_blink);
    let wait = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let before = draws.get();
        for _ in 0..4 {
            cx.executor().advance_clock(period);
            cx.run_until_parked();
        }
        draws.get() - before
    };
    assert_eq!(wait(cx), 0, "never focused");
    click(cx, "field");
    assert!(wait(cx) >= 3, "the caret stands still");
    cx.simulate_click(point(px(600.0), px(600.0)), Modifiers::none());
    assert_eq!(wait(cx), 0, "after losing focus");
}

#[gpui::test]
fn a_long_popover_stays_in_the_window_and_scrolls(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "trigger",
                    Popover::new("popover", Button::new("open", "Open")).content(|_, _| {
                        div()
                            .p(px(12.0))
                            .flex()
                            .flex_col()
                            .children((0..60_usize).map(|index| {
                                div()
                                    .debug_selector(move || format!("line-{index}"))
                                    .child(Button::new(index, "A channel"))
                            }))
                    }),
                ))
                .into_any_element()
        },
    );
    let window = cx.update(|window, _| window.viewport_size());
    click(cx, "trigger");
    let first = bounds(cx, "line-0");
    assert_eq!(
        first.top(),
        px(8.0 + 1.0 + 12.0),
        "pinned to the top margin"
    );
    assert!(bounds(cx, "line-59").top() > window.height);

    wheel(cx, first.center(), -1000.0);
    cx.run_until_parked();
    // Card margin, border and the content's padding are left under the last line.
    let last = bounds(cx, "line-59").bottom();
    assert_eq!(last, window.height - px(8.0 + 1.0 + 12.0));

    // Tab goes round to the first line and brings it back into view.
    wheel(cx, first.center(), -1000.0);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(bounds(cx, "line-0").top() >= px(8.0));
}

#[gpui::test]
fn an_open_popover_keeps_the_wheel_from_the_page_and_follows_its_trigger(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| ScrollHandle::new(),
        |page, _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(
                    ScrollArea::new("page")
                        .track(page)
                        .w(px(400.0))
                        .h(px(300.0))
                        .child(div().h(px(150.0)))
                        .child(
                            div().flex().child(marked(
                                "trigger",
                                Popover::new("popover", Button::new("open", "Open"))
                                    .content(|_, _| marked("card", div().size(px(50.0)))),
                            )),
                        )
                        .child(div().h(px(900.0))),
                )
                .into_any_element()
        },
    );
    let shown = |cx: &mut VisualTestContext| cx.debug_bounds("card").is_some();
    click(cx, "trigger");
    let gap =
        |cx: &mut VisualTestContext| bounds(cx, "card").top() - bounds(cx, "trigger").bottom();
    let (before, open_gap) = (bounds(cx, "trigger").top(), gap(cx));
    wheel(cx, point(px(450.0), px(120.0)), -2.0);
    assert_eq!(bounds(cx, "trigger").top(), before, "the page scrolled");
    assert!(shown(cx), "the wheel closed it");
    host.update(cx, |host, cx| {
        host.state.set_offset(point(px(0.0), px(-40.0)));
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(bounds(cx, "trigger").top(), before - px(40.0));
    assert_eq!(gap(cx), open_gap);

    // A press on the trigger closes it; released elsewhere it is no click.
    let at = center(cx, "trigger");
    let away = point(px(600.0), px(600.0));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    drag_to(cx, away);
    cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
    assert!(!shown(cx));
    click(cx, "trigger");
    assert!(shown(cx), "the next click was lost");
}

#[gpui::test]
fn tab_scrolls_to_the_list_row_it_lands_on(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "area",
                    ScrollArea::new("area")
                        .w(px(300.0))
                        .h(px(100.0))
                        .children((0..10_usize).map(|index| {
                            div()
                                .debug_selector(move || format!("row-{index}"))
                                .child(ListRow::new(index, "A profile").on_click(|_, _, _| {}))
                        })),
                ))
                .into_any_element()
        },
    );
    let view = bounds(cx, "area");
    assert!(bounds(cx, "row-7").top() > view.bottom());
    (0..8).for_each(|_| cx.simulate_keystrokes("tab"));
    cx.run_until_parked();
    let row = bounds(cx, "row-7");
    assert!(
        row.top() >= view.top() && row.bottom() <= view.bottom(),
        "{row:?}"
    );
}

/// The height of the rows of a floating list.
const LIST_ROW: f32 = 32.0;

/// Clicks the row `up` rows above the lowest one a long list shows under its trigger.
fn click_from_the_bottom(cx: &mut VisualTestContext, trigger: &'static str, up: f32) {
    let trigger = bounds(cx, trigger);
    // The bar is inset by 2 px from the part that scrolls.
    let bottom = bounds(cx, "scrollbar").bottom() + px(2.0);
    let at = point(
        trigger.left() + px(20.0),
        bottom - px(LIST_ROW * (up + 0.5)),
    );
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_click(at, Modifiers::none());
}

#[gpui::test]
fn a_long_menu_follows_the_highlight(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (_host, cx) = host(
        cx,
        {
            let ran = Rc::clone(&ran);
            move |_, _| ran
        },
        |ran, _, _| {
            let menu = Menu::new("menu", IconButton::new("more", Icon::DotsThree, "More"));
            let menu = (0..20_usize).fold(menu, |menu, index| {
                let ran = Rc::clone(ran);
                let menu = menu.item(
                    MenuItem::new(format!("Action {index}"))
                        .on_click(move |_, _| ran.borrow_mut().push(index)),
                );
                if index % 5 == 4 {
                    menu.separator()
                } else {
                    menu
                }
            });
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked("menu", menu))
                .into_any_element()
        },
    );
    click(cx, "menu");
    cx.simulate_keystrokes("end");
    click_from_the_bottom(cx, "menu", 0.0);
    assert_eq!(*ran.borrow(), vec![19]);
    // It opens at its top again.
    click(cx, "menu");
    let first = bounds(cx, "menu").bottom_left() + point(px(20.0), px(4.0 + 1.0 + 4.0 + 15.0));
    cx.simulate_click(first, Modifiers::none());
    assert_eq!(*ran.borrow(), vec![19, 0]);
}

#[gpui::test]
fn a_long_select_opens_at_the_current_choice(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| 25_usize,
        |selected, _, cx| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .child(marked(
                    "select",
                    Select::new("select", Some(*selected))
                        .items((0..40).map(|index| format!("Target {index}")))
                        .on_change(cx.listener(|host, index, _, cx| {
                            host.state = *index;
                            cx.notify();
                        })),
                ))
                .into_any_element()
        },
    );
    click(cx, "select");
    // The choice is the lowest row on screen; the row above it is one before it.
    click_from_the_bottom(cx, "select", 1.0);
    host.read_with(cx, |host, _| assert_eq!(host.state, 24));
}

#[gpui::test]
fn a_list_row_shows_text_that_is_cut_off_in_a_tooltip(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            div()
                .absolute()
                .left(px(100.0))
                .top(px(100.0))
                .w(px(200.0))
                .child(marked(
                    "row",
                    ListRow::new("row", "Short")
                        .meta("A second line that is much longer than the row it has to fit in"),
                ))
                .into_any_element()
        },
    );
    let delay = cx.update(|_, cx| cx.theme().motion.tooltip_delay);
    let row = bounds(cx, "row");
    let shows = |cx: &mut VisualTestContext, y: f32| {
        let at = point(row.left() + px(30.0), row.top() + px(y));
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.executor().advance_clock(delay * 2);
        cx.run_until_parked();
        cx.debug_bounds("tooltip").is_some()
    };
    assert!(!shows(cx, 16.0), "the title fits");
    assert!(shows(cx, 38.0), "the second line is cut off");
    // The box starts clear of the pointer: it hides neither its first letters nor the row.
    let (pointer, tip) = (
        point(row.left() + px(30.0), row.top() + px(38.0)),
        bounds(cx, "tooltip"),
    );
    assert!(tip.left() >= pointer.x + px(8.0) && tip.top() >= pointer.y + px(16.0));
}

#[gpui::test]
fn a_tooltip_makes_way_for_what_its_control_opened(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| {
            let trigger = |name: &'static str| Button::new(name, name).tooltip("What it does");
            div()
                .size_full()
                .p(px(100.0))
                .flex()
                .items_start()
                .gap(px(100.0))
                .child(marked(
                    "menu",
                    Menu::new("menu", trigger("Menu")).item(MenuItem::new("Item")),
                ))
                .child(marked(
                    "popover",
                    Popover::new("popover", trigger("Popover")).content(|_, _| {
                        marked("inside", Button::new("inside", "Inside").tooltip("Help"))
                    }),
                ))
                .child(marked(
                    "dialog",
                    trigger("Dialog")
                        .on_click(|_, window, cx| dialog::open(Dialog::new("Title"), window, cx)),
                ))
                .child(layer.clone())
                .into_any_element()
        },
    );
    let delay = cx.update(|_, cx| cx.theme().motion.tooltip_delay);
    let shows = |cx: &mut VisualTestContext, at: Point<Pixels>| {
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.executor().advance_clock(delay * 2);
        cx.run_until_parked();
        cx.debug_bounds("tooltip").is_some()
    };
    let away = point(px(5.0), px(400.0));
    let aside = |at: Point<Pixels>| at + point(px(2.0), px(0.0));
    for control in ["menu", "popover", "dialog"] {
        let at = center(cx, control);
        assert!(shows(cx, at), "{control}: at rest");
        cx.simulate_click(at, Modifiers::none());
        assert!(!shows(cx, aside(at)), "{control}: after the press");
        assert!(!shows(cx, away), "{control}: away");
        assert!(!shows(cx, at), "{control}: back while it is open");
        if control == "popover" {
            let inside = center(cx, "inside");
            assert!(shows(cx, inside), "a tooltip in the card");
        }
        cx.simulate_keystrokes("escape");

        // Pressed before the tooltip had time to show.
        assert!(!shows(cx, away));
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.executor().advance_clock(delay / 2);
        cx.simulate_click(at, Modifiers::none());
        cx.executor().advance_clock(delay * 2);
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("tooltip").is_none(),
            "{control}: quick press"
        );
        cx.simulate_keystrokes("escape");

        assert!(!shows(cx, away));
        assert!(shows(cx, at), "{control}: closed again");
        assert!(!shows(cx, away));
    }
}

/// A dialog body that shows where it is.
struct Marker;

impl Render for Marker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        marked("content", div().w_full().h(px(20.0)))
    }
}

/// The middle of the last button of the top dialog, whose content is a [`Marker`].
fn last_action(cx: &mut VisualTestContext) -> Point<Pixels> {
    let content = bounds(cx, "content");
    let space = cx.read(|cx| cx.theme().space.s16);
    content.bottom_right() + point(px(-20.0), space + px(15.0))
}

#[gpui::test]
fn two_quick_clicks_answer_one_dialog(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| div().size_full().child(layer.clone()).into_any_element(),
    );
    let open = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, cx| host.state.read(cx).open_dialogs())
    };
    let ask = |action: DialogAction, window: &mut Window, cx: &mut gpui::App| {
        let content = cx.new(|_| Marker);
        dialog::open(
            Dialog::new("Sure?").content(content).action(action),
            window,
            cx,
        );
    };
    let click =
        |click_count: usize, position: Point<Pixels>, window: &mut Window, cx: &mut gpui::App| {
            let down = MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..MouseDownEvent::default()
            };
            let up = MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..MouseUpEvent::default()
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(up.to_platform_input(), cx);
        };
    // The next dialog is drawn between the clicks, or both arrive before that.
    let drawn_between = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let at = last_action(cx);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.update(|window, cx| click(1, at, window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| click(2, at, window, cx));
        cx.run_until_parked();
    };
    let at_once = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let at = last_action(cx);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.update(|window, cx| {
            click(1, at, window, cx);
            click(2, at, window, cx);
        });
        cx.run_until_parked();
    };
    let double_clicks: [&dyn Fn(&mut VisualTestContext); 2] = [&drawn_between, &at_once];

    for double_click in double_clicks {
        cx.update(|window, cx| {
            ask(DialogAction::cancel("Close"), window, cx);
            ask(DialogAction::cancel("Cancel"), window, cx);
        });
        double_click(cx);
        assert_eq!(open(cx), 1);
        double_click(cx);
        assert_eq!(open(cx), 0);

        // The answer opens the next question in the same place.
        let next = DialogAction::confirm("Save").on_click(move |window, cx| {
            ask(DialogAction::destroy("Overwrite"), window, cx);
        });
        cx.update(|window, cx| ask(next, window, cx));
        double_click(cx);
        assert_eq!(open(cx), 1, "the second click answered the next question");
        cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn a_dialog_action_waits_until_its_condition_is_met(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| div().size_full().child(layer.clone()).into_any_element(),
    );
    let saved = Rc::new(Cell::new(0));
    let name = cx.update(|window, cx| {
        let name = cx.new(|cx| TextInputState::new(window, cx));
        let (typed, saved) = (name.clone(), Rc::clone(&saved));
        let save = DialogAction::confirm("Save")
            .disabled_when(move |cx| typed.read(cx).text().is_empty())
            .on_click(move |_, _| saved.set(saved.get() + 1));
        dialog::open(Dialog::new("Save?").action(save), window, cx);
        name
    });
    let open = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, cx| host.state.read(cx).open_dialogs())
    };
    press(cx, "enter");
    assert_eq!((open(cx), saved.get()), (1, 0));
    // Nor is it a stop for Tab.
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    assert_eq!((open(cx), saved.get()), (1, 0));

    cx.update(|_, cx| name.update(cx, |name, cx| name.set_text("Evening".to_owned(), cx)));
    cx.run_until_parked();
    press(cx, "enter");
    assert_eq!((open(cx), saved.get()), (0, 1));
}

#[gpui::test]
fn clearing_the_errors_leaves_the_other_toasts(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| div().size_full().child(layer.clone()).into_any_element(),
    );
    cx.update(|_, cx| {
        dialog::toast("Profile exported", ToastTone::Info, cx);
        dialog::toast("Enter a profile name", ToastTone::Error, cx);
        dialog::clear_error_toasts(cx);
    });
    let left = host.read_with(cx, |host, cx| host.state.read(cx).toasts());
    assert_eq!(left, 1);
}

/// Whether a tooltip comes up while the pointer rests at `at`.
fn tooltip_at(cx: &mut VisualTestContext, at: Point<Pixels>) -> bool {
    let delay = cx.update(|_, cx| cx.theme().motion.tooltip_delay);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.executor()
        .advance_clock(delay + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    cx.debug_bounds("tooltip").is_some()
}

#[gpui::test]
fn a_disabled_menu_row_says_why(cx: &mut TestAppContext) {
    let (_, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            marked(
                "menu",
                Menu::new("menu", IconButton::new("more", Icon::DotsThree, "More"))
                    .item(MenuItem::new("Save").disabled().tooltip("Not connected"))
                    .item(MenuItem::new("Load")),
            )
            .w(px(28.0))
            .into_any_element()
        },
    );
    click(cx, "menu");
    let below = |down: f32, cx: &mut VisualTestContext| {
        let menu = bounds(cx, "menu");
        point(menu.left() + px(20.0), menu.bottom() + px(down))
    };
    let row = below(24.0, cx);
    assert!(tooltip_at(cx, row));
    let row = below(56.0, cx);
    assert!(!tooltip_at(cx, row), "a row without a tooltip has one");
}

#[gpui::test]
fn an_icon_only_select_keeps_its_text_in_a_tooltip(cx: &mut TestAppContext) {
    let (host, cx) = host(
        cx,
        |_, _| false,
        |icon_only, _, _| {
            div()
                .flex()
                .child(marked(
                    "select",
                    Select::new("select", Some(0))
                        .leading_icon(Icon::SpeakerHigh)
                        .items(["A device with a long name", "Speakers"])
                        .when(*icon_only, Select::icon_only),
                ))
                .into_any_element()
        },
    );
    let wide = bounds(cx, "select").size.width;
    let at = center(cx, "select");
    assert!(!tooltip_at(cx, at));
    host.update(cx, |host, cx| {
        host.state = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(bounds(cx, "select").size.width < wide / 2.0);
    cx.simulate_mouse_move(point(px(500.0), px(400.0)), None, Modifiers::none());
    let at = center(cx, "select");
    assert!(tooltip_at(cx, at));
}

/// A menu of `count` profiles with "Save as…" pinned under them, that notes what ran.
fn profiles_menu(count: usize, ran: &Rc<RefCell<Vec<usize>>>) -> Menu {
    let run = |index: usize| {
        let ran = Rc::clone(ran);
        move |_: &mut Window, _: &mut gpui::App| ran.borrow_mut().push(index)
    };
    (0..count)
        .fold(
            Menu::new("menu", Button::new("open", "Profiles")),
            |menu, index| menu.item(MenuItem::new(format!("Profile {index}")).on_click(run(index))),
        )
        .footer(MenuItem::new("Save as…").on_click(run(count)))
}

#[gpui::test]
fn a_long_menu_shows_a_scrollbar_whole_rows_and_its_footer(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (host, cx) = host(cx, |_, _| 10_usize, {
        let ran = Rc::clone(&ran);
        move |count, _, _| {
            div()
                .flex()
                .child(marked("menu", profiles_menu(*count, &ran)))
                .into_any_element()
        }
    });
    click(cx, "menu");
    cx.run_until_parked();
    // The bar is inset by 2 px from the part that scrolls.
    let view = bounds(cx, "scrollbar").bottom() + px(2.0);
    assert_eq!(bounds(cx, "item-8").bottom(), view);
    assert_eq!(bounds(cx, "item-9").top(), view);
    let footer = bounds(cx, "item-10");
    assert_eq!(footer.top(), view + px(4.0 + 1.0 + 4.0));

    // Down from the last row, End and typing reach the footer, and it does not move.
    cx.simulate_keystrokes("end up");
    assert_eq!(bounds(cx, "item-9").bottom(), view);
    cx.simulate_keystrokes("down");
    assert_eq!(bounds(cx, "item-10"), footer);
    cx.simulate_keystrokes("enter enter end enter enter");
    cx.simulate_input("s");
    cx.simulate_keystrokes("enter");
    assert_eq!(*ran.borrow(), vec![10, 10, 10]);
    click(cx, "menu");
    cx.simulate_click(footer.center(), Modifiers::none());
    assert_eq!(ran.borrow().len(), 4);

    // One that fits has no bar, and an empty one is the footer alone.
    host.update(cx, |host, cx| {
        host.state = 9;
        cx.notify();
    });
    click(cx, "menu");
    cx.run_until_parked();
    assert!(cx.debug_bounds("scrollbar").is_none());
    assert_eq!(
        bounds(cx, "item-9").top() - bounds(cx, "item-8").bottom(),
        px(4.0 + 1.0 + 4.0)
    );
    cx.simulate_keystrokes("escape");
    host.update(cx, |host, cx| {
        host.state = 0;
        cx.notify();
    });
    click(cx, "menu");
    let trigger = bounds(cx, "menu").bottom();
    assert_eq!(bounds(cx, "item-0").top(), trigger + px(4.0 + 1.0 + 4.0));
}

#[gpui::test]
fn a_long_select_ends_with_a_whole_row_whatever_its_rows_are(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, _| (),
        |(), _, _| {
            let select = (0..20_usize).fold(Select::new("select", None), |select, index| {
                let select = if index % 4 == 0 {
                    select.section(format!("Section {index}"))
                } else {
                    select
                };
                let item = SelectItem::new(format!("Target {index}"));
                select.item(if index % 2 == 0 {
                    item.meta("A second line")
                } else {
                    item
                })
            });
            marked("select", select).into_any_element()
        },
    );
    click(cx, "select");
    cx.run_until_parked();
    let view = bounds(cx, "scrollbar").bottom() + px(2.0);
    let nearest = (0..20_usize)
        .map(|index| {
            let selector: &'static str = format!("item-{index}").leak();
            (bounds(cx, selector).bottom() - view).abs()
        })
        .fold(px(1000.0), Pixels::min);
    // Text lines are not whole pixels high.
    assert!(nearest < px(1.0), "the last row is cut by {nearest}");
}

#[gpui::test]
fn a_press_beside_an_open_menu_closes_it_and_only_a_right_one_goes_on(cx: &mut TestAppContext) {
    let ran = Rc::new(RefCell::new(Vec::new()));
    let presses = Rc::new(Cell::new(0_usize));
    let (_host, cx) = host(cx, |_, _| (), {
        let (ran, presses) = (Rc::clone(&ran), Rc::clone(&presses));
        move |(), _, _| {
            let (clicks, rights) = (Rc::clone(&presses), Rc::clone(&presses));
            div()
                .flex()
                .gap(px(300.0))
                .child(marked("menu", profiles_menu(3, &ran)))
                .child(
                    marked(
                        "row",
                        ListRow::new("row", "Row")
                            .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                    )
                    .w(px(200.0))
                    .on_mouse_down(MouseButton::Right, move |_, _, _| {
                        rights.set(rights.get() + 1);
                    }),
                )
                .into_any_element()
        }
    });
    let shown = |cx: &mut VisualTestContext| cx.debug_bounds("item-0").is_some();
    let row = center(cx, "row");
    for (button, through) in [(MouseButton::Right, 1), (MouseButton::Left, 0)] {
        click(cx, "menu");
        assert!(shown(cx));
        cx.simulate_mouse_move(row, None, Modifiers::none());
        cx.simulate_mouse_down(row, button, Modifiers::none());
        cx.simulate_mouse_up(row, button, Modifiers::none());
        assert!(!shown(cx), "{button:?} left it open");
        assert_eq!(presses.take(), through, "{button:?} on the row");
    }
    // Focus went back to the trigger, and the next press is for the row again.
    cx.simulate_keystrokes("enter");
    assert!(shown(cx));
    cx.simulate_keystrokes("escape");
    assert!(!shown(cx));
    cx.simulate_click(row, Modifiers::none());
    assert_eq!(presses.get(), 1);

    // On its own trigger either button closes it, and the click does not open it again.
    let trigger = center(cx, "menu");
    for button in [MouseButton::Left, MouseButton::Right] {
        click(cx, "menu");
        assert!(shown(cx));
        cx.simulate_mouse_down(trigger, button, Modifiers::none());
        cx.simulate_mouse_up(trigger, button, Modifiers::none());
        assert!(!shown(cx), "{button:?} on the trigger");
    }
    click(cx, "menu");
    assert!(shown(cx), "the next click was lost");
    assert!(ran.borrow().is_empty());
}

#[gpui::test]
fn a_select_inside_a_popover_leaves_the_popover_open(cx: &mut TestAppContext) {
    let chosen = Rc::new(RefCell::new(Vec::new()));
    let (_host, cx) = host(cx, |_, _| (), {
        let chosen = Rc::clone(&chosen);
        move |(), _, _| {
            let chosen = Rc::clone(&chosen);
            let card = move |_: &mut Window, _: &mut gpui::App| {
                div()
                    .w(px(300.0))
                    .h(px(300.0))
                    .child(marked(
                        "select",
                        Select::new("select", Some(0))
                            .items(["One", "Two", "Three"])
                            .on_change(move |index, _, _| chosen.borrow_mut().push(*index)),
                    ))
                    .child(marked("card", div().size(px(20.0))).mt(px(200.0)))
            };
            div()
                .flex()
                .gap(px(500.0))
                .child(marked(
                    "trigger",
                    Popover::new("popover", Button::new("open", "Open")).content(card),
                ))
                .child(marked("other", profiles_menu(1, &Rc::default())))
                .into_any_element()
        }
    });
    let shown = |cx: &mut VisualTestContext| {
        (
            cx.debug_bounds("card").is_some(),
            cx.debug_bounds("item-1").is_some(),
        )
    };
    click(cx, "trigger");
    assert_eq!(shown(cx), (true, false));
    click(cx, "select");
    assert_eq!(shown(cx), (true, true));
    // Choosing, Escape, and a press elsewhere in the card or outside it close the list alone.
    click(cx, "item-1");
    assert_eq!(shown(cx), (true, false));
    assert_eq!(*chosen.borrow(), vec![1]);
    cx.simulate_keystrokes("enter");
    assert_eq!(shown(cx), (true, true), "focus is back on the select");
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), (true, false));
    for beside in ["card", "select", "other"] {
        click(cx, "select");
        assert_eq!(shown(cx), (true, true));
        click(cx, beside);
        assert_eq!(shown(cx), (true, false), "a press on {beside}");
    }
    // A right press goes on to the card, or closes that too when it is outside both.
    let right_click = |cx: &mut VisualTestContext, selector: &'static str| {
        let at = center(cx, selector);
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    };
    click(cx, "select");
    right_click(cx, "card");
    assert_eq!(shown(cx), (true, false));
    click(cx, "select");
    right_click(cx, "other");
    assert_eq!(shown(cx), (false, false));
    click(cx, "trigger");
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), (false, false));
    // Focus is back on the outer trigger.
    cx.simulate_keystrokes("enter");
    assert_eq!(shown(cx), (true, false));

    // What opens from code closes both.
    click(cx, "select");
    cx.update(super::popover::dismiss);
    cx.run_until_parked();
    assert_eq!(shown(cx), (false, false));
}

#[gpui::test]
fn a_press_beside_a_select_in_a_dialog_leaves_the_dialog_alone(cx: &mut TestAppContext) {
    let (_host, cx) = host(
        cx,
        |_, cx| cx.new(DialogLayer::new),
        |layer, _, _| {
            let behind = div().size(px(50.0));
            div()
                .size_full()
                .child(
                    Menu::new("behind", behind)
                        .context()
                        .item(MenuItem::new("Behind")),
                )
                .child(layer.clone())
                .into_any_element()
        },
    );
    let ran = Rc::new(Cell::new(0_usize));
    let count = Rc::clone(&ran);
    cx.update(|window, cx| {
        let content = cx.new(|_| Host {
            state: count,
            build: Box::new(|count: &Rc<Cell<usize>>, _, _| {
                let count = Rc::clone(count);
                div()
                    .child(marked(
                        "select",
                        Select::new("select", Some(0)).items(["One", "Two"]),
                    ))
                    .child(marked(
                        "button",
                        Button::new("button", "Button")
                            .on_click(move |_, _, _| count.set(count.get() + 1)),
                    ))
                    .into_any_element()
            }),
        });
        dialog::open(
            Dialog::new("Title")
                .content(content)
                .action(DialogAction::cancel("Cancel")),
            window,
            cx,
        );
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        (
            cx.debug_bounds("button").is_some(),
            cx.debug_bounds("item-1").is_some(),
        )
    };
    click(cx, "select");
    assert_eq!(shown(cx), (true, true));
    // Outside the dialog, so that the list does not cover it.
    cx.simulate_click(point(px(5.0), px(5.0)), Modifiers::none());
    assert_eq!(shown(cx), (true, false));
    // Nor does a right press reach what is under the dialog.
    click(cx, "select");
    let outside = point(px(5.0), px(5.0));
    cx.simulate_mouse_down(outside, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(outside, MouseButton::Right, Modifiers::none());
    assert_eq!(shown(cx), (true, false));
    assert!(cx.debug_bounds("item-0").is_none());
    // Focus is on the select in the dialog again; Tab goes on to the button and round.
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    assert_eq!(ran.get(), 1);
    cx.simulate_keystrokes("tab tab enter");
    assert_eq!(shown(cx), (true, true));
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), (true, false));
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), (false, false));
}
