//! Things that show and group: tag, kicker, card, divider, badge, chip, meter, progress
//! bar, spinner, empty state, form row and field.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, Hsla, InteractiveElement,
    IntoElement, ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, TimedTransformation, Transformation, Window, div,
    prelude::FluentBuilder, svg,
};

use super::{OnClick, focus_handle, focus_ring};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// What a status tag says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TagTone {
    #[default]
    Neutral,
    /// Active, connected, on.
    Boost,
    Accent,
    /// Needs attention.
    Warn,
}

/// A small rounded status label: "active", "idle", "mapped to 1 device".
#[derive(IntoElement)]
pub(crate) struct Tag {
    label: SharedString,
    tone: TagTone,
}

impl Tag {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: TagTone::default(),
        }
    }

    #[must_use]
    pub(crate) const fn tone(mut self, tone: TagTone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let (text, border) = match self.tone {
            TagTone::Neutral => (t.text_muted, t.border),
            TagTone::Boost => (t.boost, Tint::TagBorder.of(t.boost)),
            TagTone::Accent => (t.accent_ink, Tint::TagBorder.of(t.accent)),
            // The icon says "warning"; the colour alone never does.
            TagTone::Warn => (t.text, Tint::TagBorder.of(t.warn)),
        };
        let sign = (self.tone == TagTone::Warn)
            .then(|| icon(Icon::Warning).size(t.size.icon_xs).color(t.warn));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s4)
            .px(t.space.s8)
            .py(t.size.border)
            .rounded(t.radius.card)
            .border(t.size.border)
            .border_color(border)
            .text_spec(t.role(TextRole::Tag))
            .text_color(text)
            .whitespace_nowrap()
            .children(sign)
            .child(self.label)
    }
}

/// A section heading in sentence case, with an optional quiet note after it.
#[derive(IntoElement)]
pub(crate) struct Kicker {
    label: SharedString,
    note: Option<SharedString>,
}

impl Kicker {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            note: None,
        }
    }

    #[must_use]
    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }
}

impl RenderOnce for Kicker {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_baseline()
            .gap(t.space.s8)
            .child(
                div()
                    .id("kicker")
                    .text_spec(t.role(TextRole::Heading))
                    .whitespace_nowrap()
                    .role(Role::Label)
                    .aria_label(self.label.clone())
                    .child(self.label),
            )
            .children(self.note.map(|note| {
                div()
                    .text_spec(t.role(TextRole::Caption))
                    .whitespace_nowrap()
                    .child(note)
            }))
    }
}

/// The heading of a section: its title, a quiet note after it and an action at the right.
///
/// It is as high as a control with or without the action, so that the headings of
/// neighbouring columns stand on one line.
#[derive(IntoElement)]
pub(crate) struct SectionHead {
    heading: Kicker,
    action: Option<AnyElement>,
}

impl SectionHead {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            heading: Kicker::new(title),
            action: None,
        }
    }

    /// A quiet line after the title, on its baseline.
    #[must_use]
    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.heading = self.heading.note(note);
        self
    }

    /// What stands at the right end: a button, a tag, a search box.
    #[must_use]
    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for SectionHead {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .h(ControlSize::default().height(t))
            // A narrow column cuts the note, not the action.
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.heading),
            )
            .children(self.action.map(|action| div().flex_none().child(action)))
    }
}

/// A card: fill, 1 px border, radius 10, an optional head and a body.
///
/// Children go into the body. It is a styled element: size it with the usual methods.
#[derive(IntoElement)]
pub(crate) struct Card {
    base: Div,
    kicker: Option<Kicker>,
    title: Option<SharedString>,
    head_right: Vec<AnyElement>,
    tall: bool,
    flush: bool,
    gap: Option<Pixels>,
    children: Vec<AnyElement>,
}

impl Card {
    pub(crate) fn new() -> Self {
        Self {
            base: div(),
            kicker: None,
            title: None,
            head_right: Vec::new(),
            tall: false,
            flush: false,
            gap: None,
            children: Vec::new(),
        }
    }

    /// Adds the head with a kicker at its left.
    #[must_use]
    pub(crate) fn kicker(mut self, kicker: Kicker) -> Self {
        self.kicker = Some(kicker);
        self
    }

    /// Adds the head with a plain title at its left instead of a kicker.
    #[must_use]
    pub(crate) fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Adds an element to the right side of the head.
    #[must_use]
    pub(crate) fn head_right(mut self, element: impl IntoElement) -> Self {
        self.head_right.push(element.into_any_element());
        self
    }

    /// The head of the graph card: its right side takes the free width.
    #[must_use]
    pub(crate) const fn tall_head(mut self) -> Self {
        self.tall = true;
        self
    }

    /// No body padding: for lists whose rows reach the card edge.
    #[must_use]
    pub(crate) const fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Space between the children of the body.
    #[must_use]
    pub(crate) const fn body_gap(mut self, gap: Pixels) -> Self {
        self.gap = Some(gap);
        self
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl Styled for Card {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let has_head = self.kicker.is_some() || self.title.is_some() || !self.head_right.is_empty();
        let head = has_head.then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(t.space.s8)
                .h(t.height.head)
                .px(t.space.card_x)
                .border_b(t.size.border)
                .border_color(t.border)
                .children(self.kicker)
                .children(self.title.map(|title| {
                    div()
                        .text_spec(t.role(TextRole::CardTitle))
                        .whitespace_nowrap()
                        .child(title)
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(t.space.s8)
                        // Lets a control in the graph card head fit itself to the free width.
                        .when(self.tall, |right| right.flex_1().min_w_0().justify_end())
                        .children(self.head_right),
                )
        });
        self.base
            .flex()
            .flex_col()
            .bg(t.card)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.card)
            .children(head)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(!self.flush, |body| {
                        body.px(t.space.card_x).py(t.space.card_y)
                    })
                    .when_some(self.gap, Styled::gap)
                    .children(self.children),
            )
    }
}

/// A 1 px line between things.
#[derive(IntoElement)]
pub(crate) struct Divider {
    vertical: bool,
    length: Option<Pixels>,
}

impl Divider {
    /// A full-width line between stacked things.
    pub(crate) const fn horizontal() -> Self {
        Self {
            vertical: false,
            length: None,
        }
    }

    /// A 24 px tall line between inline controls.
    pub(crate) const fn vertical() -> Self {
        Self {
            vertical: true,
            length: None,
        }
    }

    #[must_use]
    pub(crate) const fn length(mut self, length: Pixels) -> Self {
        self.length = Some(length);
        self
    }
}

impl RenderOnce for Divider {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let line = div().flex_none().bg(t.border);
        if self.vertical {
            line.w(t.size.border)
                .h(self.length.unwrap_or(t.size.divider))
        } else {
            line.h(t.size.border).map(|line| match self.length {
                Some(length) => line.w(length),
                None => line.w_full(),
            })
        }
    }
}

/// The 26 px accent square with the selected band's number.
#[derive(IntoElement)]
pub(crate) struct Badge {
    label: SharedString,
}

impl Badge {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
        }
    }
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(t.size.badge)
            .rounded(t.radius.control)
            .bg(t.accent)
            .text_spec(t.role(TextRole::Badge))
            .child(self.label)
    }
}

/// A band chip: index, label and a signed value.
#[derive(IntoElement)]
pub(crate) struct Chip {
    id: ElementId,
    label: SharedString,
    index: Option<SharedString>,
    value: Option<(SharedString, Hsla)>,
    icon: Option<Icon>,
    selected: bool,
    disabled: bool,
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
}

impl Chip {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            index: None,
            value: None,
            icon: None,
            selected: false,
            disabled: false,
            focus: None,
            on_click: None,
        }
    }

    /// The dim number before the label.
    #[must_use]
    pub(crate) fn index(mut self, index: usize) -> Self {
        self.index = Some(index.to_string().into());
        self
    }

    /// The value after the label, in `color` (use `Tokens::sign_color` for gains).
    #[must_use]
    pub(crate) fn value(mut self, text: impl Into<SharedString>, color: Hsla) -> Self {
        self.value = Some((text.into(), color));
        self
    }

    /// An accent icon at the end: something about it is active.
    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Uses the caller's focus handle, to focus the chip in code.
    #[must_use]
    pub(crate) fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    #[must_use]
    pub(crate) const fn selected(mut self) -> Self {
        self.selected = true;
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    #[must_use]
    pub(crate) fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self
            .focus
            .unwrap_or_else(|| focus_handle(&self.id, window, cx));
        let t = cx.theme();
        let (border, fill, text) = if self.selected {
            (t.accent, t.accent_tint(Tint::Active), t.text)
        } else {
            (t.border, t.card, t.text_secondary)
        };
        let hover_border = if self.selected {
            t.accent
        } else {
            t.accent_ramp.s700
        };
        let radius = t.radius.control;
        let mono = t.role(TextRole::MonoControl);
        let control = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .h(t.height.input)
            .px(t.space.s12)
            .rounded(radius)
            .border(t.size.border)
            .border_color(border)
            .bg(fill)
            .text_spec(mono)
            .text_color(text)
            .whitespace_nowrap()
            .role(Role::Button)
            .aria_label(self.label.clone())
            .aria_selected(self.selected)
            .children(self.index.map(|index| {
                div()
                    .text_size(t.role(TextRole::MonoMeter).size)
                    .opacity(0.7)
                    .child(index)
            }))
            .child(self.label)
            .children(
                self.value
                    .map(|(value, color)| div().text_color(color).child(value)),
            )
            .children(
                self.icon
                    .map(|glyph| icon(glyph).size(t.size.icon_sm).color(t.accent)),
            );
        if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .hover(|s| s.border_color(hover_border))
                .when_some(self.on_click, |control, handler| {
                    control.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        }
    }
}

/// A 6 px level bar in the accent colour, with an optional peak-hold tick.
#[derive(IntoElement)]
pub(crate) struct Meter {
    base: Div,
    level: f32,
    peak: Option<f32>,
}

impl Meter {
    /// `level` is 0..=1 of the bar's length.
    pub(crate) fn new(level: f32) -> Self {
        Self {
            base: div(),
            level,
            peak: None,
        }
    }

    /// Where the held peak sits, 0..=1.
    #[must_use]
    pub(crate) const fn peak(mut self, peak: f32) -> Self {
        self.peak = Some(peak);
        self
    }
}

impl Styled for Meter {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Meter {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let level = self.level.clamp(0.0, 1.0);
        self.base
            .relative()
            .h(t.size.meter)
            .rounded(t.radius.track)
            .bg(t.border)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(gpui::relative(level))
                    .rounded(t.radius.track)
                    .bg(t.accent),
            )
            .children(self.peak.map(|peak| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(gpui::relative(peak.clamp(0.0, 1.0)))
                    .w(t.space.s2)
                    .ml(-t.space.s2)
                    .rounded(t.radius.track)
                    .bg(t.accent_ramp.s200)
            }))
    }
}

/// A 4 px progress bar.
#[derive(IntoElement)]
pub(crate) struct ProgressBar {
    base: Div,
    fraction: f32,
}

impl ProgressBar {
    /// `fraction` is 0..=1.
    pub(crate) fn new(fraction: f32) -> Self {
        Self {
            base: div(),
            fraction,
        }
    }
}

impl Styled for ProgressBar {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let fraction = self.fraction.clamp(0.0, 1.0);
        self.base
            .id("progress")
            .relative()
            .h(t.size.progress)
            .rounded(t.radius.track)
            .bg(t.border)
            .role(Role::ProgressIndicator)
            .aria_numeric_value(f64::from(fraction))
            .aria_min_numeric_value(0.0)
            .aria_max_numeric_value(1.0)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(gpui::relative(fraction))
                    .rounded(t.radius.track)
                    .bg(t.accent),
            )
    }
}

/// A turning ring for work in progress. Stands still when the system asks for less motion.
#[derive(IntoElement)]
pub(crate) struct Spinner {
    size: Option<Pixels>,
}

impl Spinner {
    pub(crate) const fn new() -> Self {
        Self { size: None }
    }

    #[must_use]
    pub(crate) const fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        svg()
            .path(Icon::CircleNotch.path())
            .flex_none()
            .size(self.size.unwrap_or(t.size.icon_md))
            .text_color(t.accent)
            // Turned by the window in the finished frame: no redraw of the view.
            .with_timed_transformation(TimedTransformation::rotation(
                t.motion.spinner_turn,
                Transformation::default(),
            ))
    }
}

/// What a list or page shows when it has nothing: an icon, a line, a hint, an action.
/// A section without rows shows one muted line instead ([`EmptyState::line`]).
#[derive(IntoElement)]
pub(crate) struct EmptyState {
    /// `None` is the one-line form.
    icon: Option<Icon>,
    title: SharedString,
    hint: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub(crate) fn new(icon: Icon, title: impl Into<SharedString>) -> Self {
        Self {
            icon: Some(icon),
            title: title.into(),
            hint: None,
            action: None,
        }
    }

    /// One muted line as high as a row, in the place of the rows a section does not have.
    pub(crate) fn line(title: impl Into<SharedString>) -> Self {
        Self {
            icon: None,
            title: title.into(),
            hint: None,
            action: None,
        }
    }

    #[must_use]
    pub(crate) fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let Some(glyph) = self.icon else {
            return div()
                .flex()
                .flex_none()
                .items_center()
                .h(t.height.row)
                .px(t.space.s12)
                .text_spec(t.role(TextRole::Help))
                .child(div().min_w_0().truncate().child(self.title));
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(t.space.s6)
            .p(t.space.page)
            .child(icon(glyph).size(t.size.icon_empty).color(t.neutral.s600))
            .child(
                div()
                    .mt(t.space.s4)
                    .text_spec(t.role(TextRole::RowTitle))
                    .child(self.title),
            )
            .children(self.hint.map(|hint| {
                div()
                    .max_w(t.size.toast_w)
                    .text_spec(t.role(TextRole::Help))
                    .text_center()
                    .child(hint)
            }))
            .children(self.action.map(|action| div().mt(t.space.s8).child(action)))
    }
}

/// A settings row: label (and help) at the left, the control at the right. It is as high
/// as a row and never wider than `size.form_max_w`, so the control stays near its label.
#[derive(IntoElement)]
pub(crate) struct FormRow {
    label: SharedString,
    help: Option<SharedString>,
    children: Vec<AnyElement>,
}

impl FormRow {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            help: None,
            children: Vec::new(),
        }
    }

    /// A quiet line under the label.
    #[must_use]
    pub(crate) fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.help = Some(help.into());
        self
    }
}

impl ParentElement for FormRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for FormRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(t.space.s16)
            .min_h(t.height.row)
            .max_w(t.size.form_max_w)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_spec(t.role(TextRole::RowTitle))
                            .child(self.label),
                    )
                    .children(
                        self.help
                            .map(|help| div().text_spec(t.role(TextRole::Help)).child(help)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(t.space.s8)
                    .children(self.children),
            )
    }
}

/// A small label with its control: beside it, or above it when stacked.
#[derive(IntoElement)]
pub(crate) struct Field {
    label: SharedString,
    stacked: bool,
    children: Vec<AnyElement>,
}

impl Field {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            stacked: false,
            children: Vec::new(),
        }
    }

    /// Puts the label above the control.
    #[must_use]
    pub(crate) const fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }
}

impl ParentElement for Field {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Field {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let label = div()
            .text_spec(t.role(TextRole::Caption))
            .text_color(t.text_secondary)
            .whitespace_nowrap()
            .child(self.label);
        div()
            .flex()
            .map(|field| {
                if self.stacked {
                    field.flex_col().gap(t.space.s4)
                } else {
                    field.flex_none().items_center().gap(t.space.s6)
                }
            })
            .child(label)
            .children(self.children)
    }
}
