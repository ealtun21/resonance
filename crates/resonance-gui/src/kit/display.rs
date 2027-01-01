//! Things that show and group: tag, section heading, divider, badge, meter, progress bar,
//! spinner, empty state, form row and field.

use gpui::{
    AnyElement, App, Div, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, StyleRefinement, Styled, TimedTransformation,
    Transformation, Window, div, prelude::FluentBuilder, svg,
};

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

/// The heading of a section: its title, a quiet note after it and an action at the right.
///
/// It is as high as a control with or without the action, so that the headings of
/// neighbouring columns stand on one line.
#[derive(IntoElement)]
pub(crate) struct SectionHead {
    title: SharedString,
    note: Option<SharedString>,
    action: Option<AnyElement>,
}

impl SectionHead {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            note: None,
            action: None,
        }
    }

    /// A quiet line after the title, on its baseline.
    #[must_use]
    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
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
                    .items_baseline()
                    .gap(t.space.s8)
                    .overflow_hidden()
                    .child(
                        div()
                            .id("title")
                            .flex_none()
                            .text_spec(t.role(TextRole::Heading))
                            .whitespace_nowrap()
                            .role(Role::Label)
                            .aria_label(self.title.clone())
                            .child(self.title),
                    )
                    .children(self.note.map(|note| {
                        div()
                            .flex_none()
                            .text_spec(t.role(TextRole::Caption))
                            .whitespace_nowrap()
                            .child(note)
                    })),
            )
            .children(self.action.map(|action| div().flex_none().child(action)))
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
