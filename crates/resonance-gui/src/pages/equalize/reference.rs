//! The reference controls in the bar over the graph: the overlay switch, the target, the
//! measurement, the view options and, at the right end, Auto-EQ. What does not fit the bar
//! moves into an overflow menu.

use gpui::{
    AnyElement, App, AppContext, AvailableSpace, Context, Entity, IntoElement, Pixels, Render,
    SharedString, Window, canvas, div, prelude::*, size,
};
use resonance_reference::reference::Channel;

use crate::app::AppHandle;
use crate::dialogs;
use crate::dialogs::customize::Customizer;
use crate::icons::Icon;
use crate::kit::{
    Align, Button, Dialog, DialogAction, Divider, IconButton, Kicker, Menu, MenuItem, Pill,
    Popover, PopoverState, Select, SelectItem, TextInput, TextInputState, dialog, with_tooltip,
};
use crate::model::browser::Purpose;
use crate::model::event::Changes;
use crate::model::reference::{RefError, RefOption};
use crate::model::session::Session;
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

use super::tour::{self, Anchor, Part, Tour};

const OFF_HINT: &str = "overlay a target + measurement to EQ by eye";
/// Characters of a measurement name the head shows.
const NAME_CHARS: usize = 20;
const SHORT_NAME_CHARS: usize = 8;

/// How far the parts that never leave the head give way to keep the target readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Squeeze {
    None,
    /// A shorter measurement name, and no "Target · " before the target's.
    Name,
    /// The measurement chip is its icon only.
    Icon,
}

impl Squeeze {
    const ALL: [Self; 3] = [Self::None, Self::Name, Self::Icon];
}

/// A control that moves into the overflow menu when the head is too narrow. The switch,
/// the target and the measurement always stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Customize,
    Manage,
    Channel,
    Raw,
    Bounds,
    Normalize,
    AutoEq,
}

impl Control {
    /// In display order.
    const ALL: [Self; 7] = [
        Self::Customize,
        Self::Manage,
        Self::Channel,
        Self::Raw,
        Self::Bounds,
        Self::Normalize,
        Self::AutoEq,
    ];

    /// The lowest leaves the head first.
    const fn rank(self) -> u8 {
        match self {
            Self::Normalize => 0,
            Self::Bounds => 1,
            Self::Raw => 2,
            Self::Channel => 3,
            Self::Manage => 4,
            Self::Customize => 5,
            Self::AutoEq => 6,
        }
    }

    const fn selector(self) -> &'static str {
        match self {
            Self::Customize => "ref-customize",
            Self::Manage => "ref-manage",
            Self::Channel => "ref-channel",
            Self::Raw => "ref-raw",
            Self::Bounds => "ref-bounds",
            Self::Normalize => "ref-normalize",
            Self::AutoEq => "ref-auto-eq",
        }
    }
}

/// The controls that stay in the head, given each one's width with its gap, the width
/// the others need, and that of the overflow button.
fn fit(
    controls: &[(Control, Pixels)],
    fixed: Pixels,
    overflow: Pixels,
    available: Pixels,
) -> Vec<Control> {
    let mut kept = controls.to_vec();
    loop {
        let more = if kept.len() < controls.len() {
            overflow
        } else {
            Pixels::ZERO
        };
        let used = kept
            .iter()
            .fold(fixed + more, |sum, (_, width)| sum + *width);
        let last = kept
            .iter()
            .map(|(control, _)| *control)
            .min_by_key(|control| control.rank());
        match last {
            Some(last) if used > available => kept.retain(|(control, _)| *control != last),
            Some(_) | None => return kept.into_iter().map(|(control, _)| control).collect(),
        }
    }
}

/// What the Auto-EQ button can do now.
enum AutoEq {
    Ready,
    Running,
    Blocked(RefError),
}

impl AutoEq {
    fn of(session: &Session) -> Self {
        let reference = session.reference();
        if reference.is_fitting() {
            Self::Running
        } else if reference.measurement_name().is_none() {
            Self::Blocked(RefError::NoMeasurement)
        } else if !reference.can_auto_eq() {
            Self::Blocked(RefError::NoTarget)
        } else if session.model.state().is_none() {
            Self::Blocked(RefError::NotConnected)
        } else {
            Self::Ready
        }
    }
}

fn short_name(name: &str, chars: usize) -> String {
    match name.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", name.get(..end).unwrap_or(name).trim_end()),
        None => name.to_owned(),
    }
}

const fn channel_label(channel: Channel) -> &'static str {
    match channel {
        Channel::Avg => "L+R",
        Channel::Left => "L",
        Channel::Right => "R",
    }
}

fn stop_auto_eq(session: &mut Session) {
    session.reference_mut().cancel_auto_eq();
    session.model.say("Auto-EQ: stopped");
}

/// A handler that makes one change to the session.
fn change(
    app: &AppHandle,
    change: impl Fn(&mut Session) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let app = app.clone();
    move |_, cx| app.update(cx, &change)
}

/// A handler that opens a dialog.
fn show(
    app: &AppHandle,
    open: impl Fn(&AppHandle, &mut Window, &mut App) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let app = app.clone();
    move |window, cx| open(&app, window, cx)
}

fn marked(selector: &'static str, element: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .debug_selector(|| selector.into())
        .child(element)
        .into_any_element()
}

fn width_of(mut element: AnyElement, window: &mut Window, cx: &mut App) -> Pixels {
    let free = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
    element.layout_as_root(free, window, cx).width
}

pub(crate) struct ReferenceBar {
    app: AppHandle,
    customizer: Entity<Customizer>,
    customizing: Entity<PopoverState>,
    /// The tour that points at the controls; `None` where there is none.
    tour: Option<Entity<Tour>>,
}

impl ReferenceBar {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::REFERENCE | Changes::CONNECTION, cx);
        let customizing = cx.new(PopoverState::new);
        cx.observe(&customizing, |_, _, cx| cx.notify()).detach();
        Self {
            customizer: cx.new(|cx| Customizer::new(app.clone(), window, cx)),
            customizing,
            tour: None,
            app,
        }
    }

    fn is_on(&self, option: RefOption, cx: &App) -> bool {
        self.app.read(cx).reference().is_on(option)
    }

    fn switch(
        &self,
        option: RefOption,
        label: &'static str,
        tooltip: &'static str,
        cx: &App,
    ) -> Pill {
        let toggle = change(&self.app, move |session| {
            session.reference_mut().toggle(option);
        });
        Pill::new(label, label, self.is_on(option, cx))
            .tooltip(tooltip)
            .on_change(move |_, window, cx| toggle(window, cx))
    }

    fn master(&self, cx: &App) -> AnyElement {
        let tooltip = if self.is_on(RefOption::Enabled, cx) {
            "turn off the reference overlay"
        } else {
            OFF_HINT
        };
        let pill = self
            .switch(RefOption::Enabled, "Reference", tooltip, cx)
            .icon(Icon::Waveform);
        marked("ref-master", pill)
    }

    fn target(&self, squeeze: Squeeze, cx: &App) -> AnyElement {
        let t = cx.theme();
        let reference = self.app.read(cx).reference();
        let options = reference.target_options();
        let selected = options
            .iter()
            .position(|(_, target)| target == reference.selected_target());
        let library = reference.library();
        let is_added = |label: &str| {
            library
                .iter()
                .any(|entry| entry.label == label && !entry.builtin)
        };
        let first_added = options.iter().position(|(label, _)| is_added(label));
        let mut select = Select::new("target", selected)
            .label("Target curve")
            .prefix(if squeeze == Squeeze::None {
                "Target · "
            } else {
                ""
            })
            .placeholder(reference.target_label())
            .searchable()
            .flex_1()
            .min_w_0()
            .max_w(t.size.menu_min_w + t.size.vtrack_h / 2.0);
        for (index, (label, _)) in options.iter().enumerate() {
            if Some(index) == first_added {
                select = select.section("Added");
            } else if index == 1 {
                select = select.section("Built in");
            }
            select = select.item(SelectItem::new(label.clone()));
        }
        let app = self.app.clone();
        let select = select.on_change(move |index, _, cx| {
            if let Some((_, target)) = options.get(*index) {
                app.update(cx, |session| {
                    session.reference_mut().select_target(target.clone());
                });
            }
        });
        // The button cuts a long name off.
        let full = reference.target_label().clone();
        let target = div()
            .id("ref-target")
            .flex()
            .min_w(t.size.vtrack_h)
            .debug_selector(|| "ref-target".into())
            .child(select);
        with_tooltip(target, Some(full.into()), cx).into_any_element()
    }

    fn measurement(&self, squeeze: Squeeze, cx: &App) -> AnyElement {
        let name = self.app.read(cx).reference().measurement_name();
        let chars = if squeeze == Squeeze::None {
            NAME_CHARS
        } else {
            SHORT_NAME_CHARS
        };
        let (label, tooltip) = match name {
            Some(name) => (
                short_name(name, chars),
                format!("{name}: measurement to overlay, click to pick another"),
            ),
            None => (
                if squeeze == Squeeze::None {
                    "Load measurement…".to_owned()
                } else {
                    "Load…".to_owned()
                },
                "Pick a headphone/IEM measurement from squig.link to overlay".to_owned(),
            ),
        };
        let app = &self.app;
        let menu = if squeeze == Squeeze::Icon {
            let button = IconButton::new("chip", Icon::Headphones, tooltip).bordered();
            Menu::new("measurement", button)
        } else {
            // It opens a menu: a button, where a pill would say on or off.
            let chip = Button::new("chip", label)
                .icon(Icon::Headphones)
                .trailing_icon(Icon::CaretDown)
                .tooltip(tooltip);
            Menu::new("measurement", chip)
        };
        let menu = menu
            .item(
                MenuItem::new("Browse squig.link…")
                    .icon(Icon::Globe)
                    .on_click(show(app, dialogs::squig::open)),
            )
            .item(
                MenuItem::new("Load from file…")
                    .icon(Icon::FolderOpen)
                    .on_click(show(app, |app, window, cx| {
                        dialogs::file_browser::open(app, Purpose::LoadMeasurement, window, cx);
                    })),
            )
            .when(name.is_some(), |menu| {
                menu.separator()
                    .item(
                        MenuItem::new("Save as target")
                            .icon(Icon::Target)
                            .on_click(change(app, save_as_target)),
                    )
                    .item(
                        MenuItem::new("Capture EQ'd result as target…")
                            .icon(Icon::FloppyDisk)
                            .on_click(show(app, open_capture)),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Clear measurement")
                            .icon(Icon::X)
                            .on_click(change(app, Session::clear_measurement)),
                    )
            });
        marked("ref-measurement", menu)
    }

    /// `control` without the popover it may open: what its width is measured on.
    fn face(&self, control: Control, cx: &App) -> AnyElement {
        let session = self.app.read(cx);
        match control {
            Control::Customize => Button::new("customize", "Customize")
                .icon(Icon::SlidersHorizontal)
                .tooltip(
                    "Shape the selected target: tilt + bass / ear-gain / treble shelves \
                     (stacks on any target)",
                )
                .when(self.customizing.read(cx).is_open(), Button::primary)
                .into_any_element(),
            Control::Manage => {
                let open = show(&self.app, dialogs::manage_targets::open);
                IconButton::new(
                    "manage",
                    Icon::DownloadSimple,
                    "Manage targets: add curves or measurements from squig.link, or remove them",
                )
                .bordered()
                .on_click(move |_, window, cx| open(window, cx))
                .into_any_element()
            }
            Control::Channel => {
                let cycle = change(&self.app, |session| session.reference_mut().cycle_channel());
                Button::new("channel", channel_label(session.reference().channel()))
                    .tooltip("Measurement channel: cycle L+R average / Left / Right")
                    .on_click(move |_, window, cx| cycle(window, cx))
                    .into_any_element()
            }
            Control::Raw => self
                .switch(
                    RefOption::Raw,
                    "Raw",
                    "Also draw the raw (un-EQ'd) measurement",
                    cx,
                )
                .into_any_element(),
            Control::Bounds => self
                .switch(
                    RefOption::Bounds,
                    "Bounds",
                    "Shade the listener-preference tolerance band around the target (tight in \
                     the mids, wider in bass/treble): keep the result inside it",
                    cx,
                )
                .into_any_element(),
            Control::Normalize => self
                .switch(
                    RefOption::Normalize,
                    "Normalize",
                    "Flatten the target to 0 dB; show the EQ'd result as deviation",
                    cx,
                )
                .into_any_element(),
            Control::AutoEq => self.auto_eq(cx),
        }
    }

    fn auto_eq(&self, cx: &App) -> AnyElement {
        let button = |label: &'static str| Button::new("auto-eq", label).primary();
        match AutoEq::of(self.app.read(cx)) {
            AutoEq::Ready => {
                let start = change(&self.app, Session::auto_eq);
                button("Auto-EQ")
                    .icon(Icon::MagicWand)
                    .tooltip(
                        "Fit EQ bands so the EQ'd measurement matches the target (peqdb AutoEQ)",
                    )
                    .on_click(move |_, window, cx| start(window, cx))
                    .into_any_element()
            }
            AutoEq::Running => {
                let stop = change(&self.app, stop_auto_eq);
                button("Auto-EQ")
                    .busy()
                    .tooltip("Fitting the bands. Click to stop")
                    .on_click(move |_, window, cx| stop(window, cx))
                    .into_any_element()
            }
            AutoEq::Blocked(reason) => button("Auto-EQ")
                .icon(Icon::MagicWand)
                .disabled()
                .tooltip(format!("Auto-EQ: {reason}"))
                .into_any_element(),
        }
    }

    fn inline(&self, control: Control, cx: &App) -> AnyElement {
        let face = self.face(control, cx);
        let element = match control {
            Control::Customize => {
                let customizer = self.customizer.clone();
                Popover::new("customizer", face)
                    .state(&self.customizing)
                    .align(Align::Center)
                    .content(move |_, cx| {
                        let t = cx.theme();
                        div()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .gap(t.space.s8)
                            .w(t.size.dialog_w)
                            .p(t.space.s16)
                            .child(Kicker::new("Customize target"))
                            .child(customizer)
                    })
                    .into_any_element()
            }
            Control::Manage
            | Control::Channel
            | Control::Raw
            | Control::Bounds
            | Control::Normalize
            | Control::AutoEq => face,
        };
        marked(control.selector(), element)
    }

    fn menu_item(&self, control: Control, cx: &App) -> MenuItem {
        let app = &self.app;
        let option = |option, label: &'static str| {
            let shown = self.is_on(option, cx);
            MenuItem::new(label)
                .icon(if shown { Icon::Check } else { Icon::Minus })
                .keep_open()
                .on_click(change(app, move |session| {
                    session.reference_mut().toggle(option);
                }))
        };
        match control {
            Control::Customize => MenuItem::new("Customize target…")
                .icon(Icon::SlidersHorizontal)
                .on_click(show(app, dialogs::customize::open)),
            Control::Manage => MenuItem::new("Manage targets…")
                .icon(Icon::DownloadSimple)
                .on_click(show(app, dialogs::manage_targets::open)),
            Control::Channel => MenuItem::new(format!(
                "Channel: {}",
                channel_label(app.read(cx).reference().channel())
            ))
            .icon(Icon::ArrowsClockwise)
            .keep_open()
            .on_click(change(app, |session| {
                session.reference_mut().cycle_channel();
            })),
            Control::Raw => option(RefOption::Raw, "Show raw measurement"),
            Control::Bounds => option(RefOption::Bounds, "Preference bounds"),
            Control::Normalize => option(RefOption::Normalize, "Normalize to target"),
            Control::AutoEq => match AutoEq::of(app.read(cx)) {
                AutoEq::Ready => MenuItem::new("Auto-EQ")
                    .icon(Icon::MagicWand)
                    .on_click(change(app, Session::auto_eq)),
                AutoEq::Running => MenuItem::new("Auto-EQ… (stop)")
                    .icon(Icon::X)
                    .on_click(change(app, stop_auto_eq)),
                AutoEq::Blocked(reason) => MenuItem::new(format!("Auto-EQ ({reason})"))
                    .icon(Icon::MagicWand)
                    .disabled(),
            },
        }
    }

    /// The row for a bar of `available` width: the controls from the left, Auto-EQ at the
    /// right end.
    fn row(&self, available: Pixels, window: &mut Window, cx: &mut App) -> AnyElement {
        let t = cx.theme().clone();
        let gap = t.space.s6;
        let row = div()
            .flex()
            .items_center()
            .gap(gap)
            .w(available)
            .h(t.size.icon_button);
        if !self.is_on(RefOption::Enabled, cx) {
            let button = div()
                .relative()
                .flex_none()
                .debug_selector(|| "reference-controls".into())
                .child(self.master(cx))
                .children(self.tour_anchor());
            return row
                .child(button)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_spec(t.role(TextRole::Caption))
                        .child(OFF_HINT),
                )
                .into_any_element();
        }
        let reference = self.app.read(cx).reference();
        let (measured, stereo) = (
            reference.measurement_name().is_some(),
            reference.is_stereo(),
        );
        let present: Vec<Control> = Control::ALL
            .into_iter()
            .filter(|control| match control {
                Control::Customize | Control::Manage | Control::AutoEq => true,
                Control::Raw | Control::Bounds | Control::Normalize => measured,
                Control::Channel => stereo,
            })
            .collect();
        // A line before the measurement and one before the options of its view.
        let line = || Divider::vertical().into_any_element();
        let line_w = width_of(line(), window, cx) + gap;
        let lines = line_w * if measured { 2.0 } else { 1.0 };
        let master = width_of(self.master(cx), window, cx) + gap + lines;
        let overflow_w = t.size.icon_button + gap;
        let auto_eq = width_of(self.face(Control::AutoEq, cx), window, cx) + gap;
        let mut fits = |squeeze: Squeeze, beside: Pixels| {
            // With "Target · " in front the name needs more.
            let target = if squeeze == Squeeze::None {
                t.size.menu_min_w
            } else {
                t.size.vtrack_h
            };
            let chip = width_of(self.measurement(squeeze, cx), window, cx);
            master + target + chip + gap + overflow_w - gap + beside <= available
        };
        // The first step at which the parts that stay leave the target enough room: with
        // Auto-EQ at the end of the bar if that can be, since a shorter name says as much.
        let squeeze = Squeeze::ALL
            .into_iter()
            .find(|&squeeze| fits(squeeze, auto_eq))
            .or_else(|| {
                Squeeze::ALL
                    .into_iter()
                    .find(|&squeeze| fits(squeeze, Pixels::ZERO))
            })
            .unwrap_or(Squeeze::Icon);
        let mut fixed = master;
        for element in [self.target(squeeze, cx), self.measurement(squeeze, cx)] {
            fixed += width_of(element, window, cx) + gap;
        }
        let mut widths = Vec::with_capacity(present.len());
        for &control in &present {
            let face = self.face(control, cx);
            widths.push((control, width_of(face, window, cx) + gap));
        }
        // One gap too many was counted: there is none after the last control.
        let kept = fit(&widths, fixed - gap, overflow_w, available);
        let inline = |control: Control| kept.contains(&control).then(|| self.inline(control, cx));
        let collapsed: Vec<Control> = present
            .into_iter()
            .filter(|control| !kept.contains(control))
            .collect();
        let overflow = (!collapsed.is_empty()).then(|| {
            let button =
                IconButton::new("more", Icon::DotsThree, "More reference controls").bordered();
            let menu = collapsed.iter().fold(
                Menu::new("overflow", button).align(Align::End),
                |menu, control| menu.item(self.menu_item(*control, cx)),
            );
            marked("ref-overflow", menu)
        });
        let controls = div()
            .relative()
            .flex()
            .flex_1()
            .items_center()
            .min_w_0()
            .gap(gap)
            .debug_selector(|| "reference-controls".into())
            .child(self.master(cx))
            .child(self.target(squeeze, cx))
            .children(inline(Control::Customize))
            .children(inline(Control::Manage))
            .child(line())
            .child(self.measurement(squeeze, cx))
            .children(inline(Control::Channel))
            .children(measured.then(line))
            .children(inline(Control::Raw))
            .children(inline(Control::Bounds))
            .children(inline(Control::Normalize))
            .children(overflow)
            .child(div().flex_1())
            .children(inline(Control::AutoEq))
            .children(self.tour_anchor());
        row.child(controls).into_any_element()
    }

    /// Lets the tour point at the controls that are there.
    pub(super) fn show_to(&mut self, tour: Entity<Tour>) {
        self.tour = Some(tour);
    }

    fn tour_anchor(&self) -> Option<impl IntoElement + use<>> {
        self.tour
            .as_ref()
            .map(|tour| tour::anchor(tour, Anchor::Part(Part::Reference)))
    }
}

impl Render for ReferenceBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        // The row is built once the free width is known, so it always fits it.
        let row = canvas(
            move |bounds, window, cx| {
                let mut row = this.update(cx, |this, cx| this.row(bounds.size.width, window, cx));
                row.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                row
            },
            |_, mut row, window, cx| row.paint(window, cx),
        )
        .size_full();
        div()
            .debug_selector(|| "equalize-reference".into())
            .flex_1()
            .min_w_0()
            .h(cx.theme().size.icon_button)
            .child(row)
    }
}

/// Add the measurement as shown to the library and select it.
fn save_as_target(session: &mut Session) {
    let saved = session.reference_mut().measurement_to_target();
    if let Some(name) = session.report(saved) {
        session.model.say(format!("Added the target {name}"));
    }
}

/// Ask for a name, then save measurement plus EQ as a target.
fn open_capture(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let suggested: SharedString = app.read(cx).reference().capture_name().into();
    let name = cx.new(|cx| TextInputState::new(window, cx).with_text(suggested));
    let content = cx.new(|_| CaptureName(name.clone()));
    let save = {
        let (app, name) = (app.clone(), name.clone());
        move |_: &mut Window, cx: &mut App| {
            let name = name.read(cx).text();
            app.update(cx, |session| session.capture_result(&name));
        }
    };
    let dialog = Dialog::new("Capture EQ'd result")
        .message("Save the current EQ'd result (measurement + EQ) as a target.")
        .content(content)
        .action(DialogAction::cancel("Cancel"))
        .action(
            DialogAction::confirm("Save")
                .tooltip("Capture the EQ'd result into the target library")
                .on_click(save),
        );
    dialog::open(dialog, window, cx);
    name.update(cx, |name, cx| {
        name.select_all(cx);
        name.focus(window, cx);
    });
}

struct CaptureName(Entity<TextInputState>);

impl Render for CaptureName {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().debug_selector(|| "capture-name".into()).child(
            TextInput::new(&self.0)
                .placeholder("Target name")
                .label("Target name")
                .size(ControlSize::H32)
                .w_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use resonance_reference::reference::TargetSel;

    use super::{AutoEq, Control, ReferenceBar, fit, open_capture, short_name};
    use crate::app::AppHandle;
    use crate::model::reference::RefOption;
    use crate::model::session::Session;
    use crate::testing;
    use crate::theme::ActiveTheme;

    const FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contrib/dev/fixtures/measurement.txt"
    );

    fn is_on(app: &AppHandle, option: RefOption, cx: &VisualTestContext) -> bool {
        cx.read(|cx| app.read(cx).reference().is_on(option))
    }

    fn measured() -> Session {
        let mut session = Session::sample();
        if !session.reference().is_on(RefOption::Enabled) {
            session.reference_mut().toggle(RefOption::Enabled);
        }
        session.load_measurement(Path::new(FIXTURE));
        session
    }

    #[test]
    fn the_least_used_controls_leave_first() {
        let all: Vec<_> = [
            Control::Customize,
            Control::Raw,
            Control::Normalize,
            Control::AutoEq,
        ]
        .map(|control| (control, px(50.0)))
        .into();
        let kept = |available: f32| fit(&all, px(100.0), px(30.0), px(available));
        assert_eq!(kept(300.0).len(), 4);
        assert_eq!(
            kept(299.0),
            [Control::Customize, Control::Raw, Control::AutoEq]
        );
        assert_eq!(kept(180.0), [Control::AutoEq]);
        assert!(kept(0.0).is_empty());
    }

    #[test]
    fn long_names_are_cut_between_characters() {
        assert_eq!(short_name("Sennheiser HD600", 20), "Sennheiser HD600");
        assert_eq!(
            short_name("ßßßßßßßßßßßßßßßßßßßßß", 20),
            "ßßßßßßßßßßßßßßßßßßßß…"
        );
    }

    #[gpui::test]
    fn the_master_pill_brings_the_controls(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, Session::sample(), ReferenceBar::new);
        cx.simulate_resize(size(px(2000.0), px(700.0)));
        let before = is_on(&app, RefOption::Enabled, cx);
        assert_eq!(testing::shown(cx, "ref-target"), before);
        testing::click(cx, "ref-master");
        assert_eq!(is_on(&app, RefOption::Enabled, cx), !before);
        assert_eq!(testing::shown(cx, "ref-target"), !before);
    }

    #[gpui::test]
    fn the_controls_start_the_bar_and_auto_eq_ends_it(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        for width in [2000.0, 900.0] {
            cx.simulate_resize(size(px(width), px(700.0)));
            let bar = testing::bounds(cx, "equalize-reference");
            let (master, auto_eq) = (
                testing::bounds(cx, "ref-master"),
                testing::bounds(cx, "ref-auto-eq"),
            );
            assert_eq!(master.left(), bar.left(), "{width}");
            assert_eq!(auto_eq.right(), bar.right(), "{width}");
            // Everything else follows the switch, in its order.
            let measurement = testing::bounds(cx, "ref-measurement");
            assert!(master.right() < testing::bounds(cx, "ref-target").left());
            assert!(measurement.right() < auto_eq.left(), "{width}");
        }
        // Off, the switch stays where it was and says what it is for.
        let on = testing::bounds(cx, "ref-master");
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session.reference_mut().toggle(RefOption::Enabled);
            });
        });
        cx.run_until_parked();
        assert_eq!(testing::bounds(cx, "ref-master"), on);
        assert!(!testing::shown(cx, "ref-auto-eq"));
    }

    #[gpui::test]
    fn a_measurement_brings_its_view_pills(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        cx.simulate_resize(size(px(2000.0), px(700.0)));
        for (selector, option) in [
            ("ref-raw", RefOption::Raw),
            ("ref-bounds", RefOption::Bounds),
            ("ref-normalize", RefOption::Normalize),
        ] {
            let before = is_on(&app, option, cx);
            testing::click(cx, selector);
            assert_eq!(is_on(&app, option, cx), !before, "{selector}");
        }
        app_clear(&app, cx);
        assert!(!testing::shown(cx, "ref-raw"));
    }

    fn app_clear(app: &AppHandle, cx: &mut VisualTestContext) {
        cx.update(|_, cx| app.update(cx, Session::clear_measurement));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_target_is_picked_by_typing(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        cx.simulate_resize(size(px(2000.0), px(700.0)));
        testing::click(cx, "ref-target");
        cx.simulate_input("harman ie");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            cx.read(|cx| app.read(cx).reference().target_label()),
            "Harman IE 2019"
        );
    }

    #[gpui::test]
    fn a_narrow_head_collapses_into_a_menu(cx: &mut TestAppContext) {
        let (_app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        cx.simulate_resize(size(px(2400.0), px(700.0)));
        assert!(!testing::shown(cx, "ref-overflow"));
        assert!(testing::shown(cx, "ref-normalize"));
        cx.simulate_resize(size(px(700.0), px(700.0)));
        assert!(testing::shown(cx, "ref-overflow"));
        assert!(testing::shown(cx, "ref-measurement"));
        assert!(!testing::shown(cx, "ref-normalize"));
    }

    #[gpui::test]
    fn the_names_give_way_before_auto_eq_leaves(cx: &mut TestAppContext) {
        let (_app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        // The page of the smallest window: the least width the bar ever has.
        cx.simulate_resize(size(px(624.0), px(400.0)));
        assert!(testing::shown(cx, "ref-overflow") && testing::shown(cx, "ref-auto-eq"));
        let (bar, auto_eq) = (
            testing::bounds(cx, "equalize-reference"),
            testing::bounds(cx, "ref-auto-eq"),
        );
        assert_eq!(auto_eq.right(), bar.right());
        assert!(testing::bounds(cx, "ref-overflow").right() < auto_eq.left());
    }

    #[gpui::test]
    fn the_target_picker_never_collapses(cx: &mut TestAppContext) {
        let (_app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        for width in [700.0, 420.0, 340.0] {
            cx.simulate_resize(size(px(width), px(500.0)));
            let least = cx.read(|cx| cx.theme().size.vtrack_h);
            let target = testing::bounds(cx, "ref-target");
            assert!(target.size.width >= least, "{width}: {target:?}");
            assert!(testing::shown(cx, "ref-measurement"), "{width}");
        }
    }

    #[gpui::test]
    fn the_overflow_menu_stays_open_on_a_switch(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        cx.simulate_resize(size(px(700.0), px(700.0)));
        testing::click(cx, "ref-overflow");
        for (key, option) in [("n", RefOption::Normalize), ("up", RefOption::Bounds)] {
            let before = is_on(&app, option, cx);
            cx.simulate_keystrokes(key);
            cx.simulate_keystrokes("enter");
            assert_eq!(is_on(&app, option, cx), !before);
            // Still open on the same entry.
            cx.simulate_keystrokes("enter");
            assert_eq!(is_on(&app, option, cx), before);
        }
    }

    #[gpui::test]
    fn the_save_button_of_the_capture_says_what_it_does(cx: &mut TestAppContext) {
        let (app, _bar, cx) = testing::open(cx, measured(), ReferenceBar::new);
        cx.update(|window, cx| open_capture(&app, window, cx));
        cx.run_until_parked();
        let content = testing::bounds(cx, "capture-name");
        let space = cx.read(|cx| cx.theme().space.s16);
        let save = content.bottom_right() + point(px(-20.0), space + px(15.0));
        cx.simulate_mouse_move(save, None, Modifiers::none());
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        assert!(testing::shown(cx, "tooltip"));
    }

    #[test]
    fn auto_eq_says_what_is_missing() {
        let reason = |session: &Session| match AutoEq::of(session) {
            AutoEq::Blocked(reason) => reason.to_string(),
            AutoEq::Ready => "ready".to_owned(),
            AutoEq::Running => "running".to_owned(),
        };
        assert_eq!(reason(&Session::sample()), "load a measurement first");
        let mut offline = Session::offline();
        offline.load_measurement(Path::new(FIXTURE));
        assert_eq!(reason(&offline), "choose a target first");
        offline.reference_mut().select_target(TargetSel::Ultra);
        assert_eq!(reason(&offline), "the sound engine is not connected");
    }
}
