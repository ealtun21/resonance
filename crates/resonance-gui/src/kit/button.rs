//! Buttons: text button, icon button and link.

use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::{OnClick, Spinner, focus_handle, focus_ring, with_tooltip};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

/// How loud a button is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ButtonStyle {
    /// Accent outline: the one main action of a card or dialog.
    Primary,
    /// Neutral outline.
    #[default]
    Secondary,
    /// No outline until hovered.
    Ghost,
    /// Outline in the cut colour: delete, reset.
    Danger,
    /// Accent text without a frame: the action at the end of a line of text.
    Text,
}

/// Colours of one control across its states.
struct Paint {
    border: Hsla,
    text: Hsla,
    fill: Hsla,
    hover_border: Hsla,
    hover_text: Hsla,
    hover_fill: Hsla,
    pressed_fill: Hsla,
}

impl ButtonStyle {
    fn paint(self, t: &Tokens) -> Paint {
        let clear = t.accent.alpha(0.0);
        match self {
            Self::Primary => Paint {
                border: t.accent,
                text: t.accent_ink,
                fill: clear,
                hover_border: t.accent,
                hover_text: t.accent_ink,
                hover_fill: t.accent_tint(Tint::Active),
                pressed_fill: t.accent_tint(Tint::Halo),
            },
            Self::Secondary => Paint {
                border: t.border,
                text: t.text,
                fill: clear,
                hover_border: t.accent_ramp.s700,
                hover_text: t.accent_ramp.s200,
                hover_fill: clear,
                pressed_fill: t.accent_tint(Tint::Hover),
            },
            Self::Ghost => Paint {
                border: clear,
                text: t.text_secondary,
                fill: clear,
                hover_border: clear,
                hover_text: t.text,
                hover_fill: Tint::Active.of(t.neutral.s400),
                pressed_fill: Tint::Halo.of(t.neutral.s400),
            },
            Self::Text => Paint {
                border: clear,
                text: t.accent_ink,
                fill: clear,
                hover_border: clear,
                hover_text: t.accent_ink,
                hover_fill: t.accent_tint(Tint::Active),
                pressed_fill: t.accent_tint(Tint::Halo),
            },
            Self::Danger => Paint {
                border: Tint::TagBorder.of(t.cut),
                text: t.cut,
                fill: clear,
                hover_border: t.cut,
                hover_text: t.cut,
                hover_fill: Tint::Active.of(t.cut),
                pressed_fill: Tint::Halo.of(t.cut),
            },
        }
    }
}

/// A text button, with an optional icon before or after the label.
#[derive(IntoElement)]
pub(crate) struct Button {
    id: ElementId,
    label: SharedString,
    style: ButtonStyle,
    size: ControlSize,
    leading: Option<Icon>,
    trailing: Option<Icon>,
    mono: Option<Hsla>,
    full_width: bool,
    busy: bool,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_click: Option<OnClick>,
}

impl Button {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            style: ButtonStyle::default(),
            size: ControlSize::default(),
            leading: None,
            trailing: None,
            mono: None,
            full_width: false,
            busy: false,
            disabled: false,
            tooltip: None,
            on_click: None,
        }
    }

    #[must_use]
    pub(crate) const fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    #[must_use]
    pub(crate) const fn primary(self) -> Self {
        self.style(ButtonStyle::Primary)
    }

    #[must_use]
    pub(crate) const fn ghost(self) -> Self {
        self.style(ButtonStyle::Ghost)
    }

    #[must_use]
    pub(crate) const fn danger(self) -> Self {
        self.style(ButtonStyle::Danger)
    }

    #[must_use]
    pub(crate) const fn text(self) -> Self {
        self.style(ButtonStyle::Text)
    }

    #[must_use]
    pub(crate) const fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// An icon before the label.
    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }

    /// An icon after the label.
    #[must_use]
    pub(crate) const fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    /// Shows the label as a value: mono text in `color`, for a button that opens a setting.
    #[must_use]
    pub(crate) const fn mono(mut self, color: Hsla) -> Self {
        self.mono = Some(color);
        self
    }

    /// Work is running: a spinner takes the place of the icon, so the width stays.
    #[must_use]
    pub(crate) const fn busy(mut self) -> Self {
        self.busy = true;
        self
    }

    #[must_use]
    pub(crate) const fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    #[must_use]
    pub(crate) fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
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

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let paint = self.style.paint(t);
        // An action is always this shape; a pill says on or off.
        let radius = t.radius.control;
        // A value button stands next to selects: same caret.
        let glyph_size = if self.mono.is_some() {
            t.size.icon_xs
        } else {
            t.size.icon_sm
        };
        let glyph = |glyph: Icon| icon(glyph).size(glyph_size);
        let control = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(if self.mono.is_some() {
                t.space.s8
            } else {
                t.space.s6
            })
            .h(self.size.height(t))
            .px(self.size.pad_x(t))
            .rounded(radius)
            .border(t.size.border)
            .border_color(paint.border)
            .bg(paint.fill)
            .text_spec(t.role(if self.mono.is_some() {
                TextRole::MonoControl
            } else {
                TextRole::Control
            }))
            .text_color(self.mono.unwrap_or(paint.text))
            .whitespace_nowrap()
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when(self.full_width, Styled::w_full)
            .children(self.busy.then(|| Spinner::new().size(t.size.icon_sm)))
            .children(self.leading.filter(|_| !self.busy).map(glyph))
            .child(self.label)
            .children(self.trailing.map(glyph));
        let control = if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .hover(|s| {
                    s.border_color(paint.hover_border)
                        .text_color(paint.hover_text)
                        .bg(paint.hover_fill)
                })
                .active(|s| s.bg(paint.pressed_fill))
                .when_some(self.on_click, |control, handler| {
                    control.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        };
        with_tooltip(control, self.tooltip, cx)
    }
}

/// How an icon button is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum IconButtonStyle {
    /// No frame; a soft fill on hover.
    #[default]
    Ghost,
    /// A 1 px frame that turns accent on hover.
    Bordered,
}

/// A square button that shows only an icon. The tooltip is also its accessible name.
#[derive(IntoElement)]
pub(crate) struct IconButton {
    id: ElementId,
    icon: Icon,
    tooltip: SharedString,
    style: IconButtonStyle,
    small: bool,
    selected: bool,
    alert: bool,
    danger: bool,
    disabled: bool,
    on_click: Option<OnClick>,
}

impl IconButton {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        icon: Icon,
        tooltip: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            tooltip: tooltip.into(),
            style: IconButtonStyle::default(),
            small: false,
            selected: false,
            alert: false,
            danger: false,
            disabled: false,
            on_click: None,
        }
    }

    #[must_use]
    pub(crate) const fn bordered(mut self) -> Self {
        self.style = IconButtonStyle::Bordered;
        self
    }

    /// The 28 px size, for the inside of a row.
    #[must_use]
    pub(crate) const fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// Lit in the accent: the control is on.
    #[must_use]
    pub(crate) const fn selected(mut self) -> Self {
        self.selected = true;
        self
    }

    /// The icon in the cut colour: something is silenced or wrong.
    #[must_use]
    pub(crate) const fn alert(mut self) -> Self {
        self.alert = true;
        self
    }

    /// Turns to the cut colour on hover: delete, remove.
    #[must_use]
    pub(crate) const fn danger(mut self) -> Self {
        self.danger = true;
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

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let clear = t.accent.alpha(0.0);
        let side = if self.small {
            t.size.icon_button_small
        } else {
            t.size.icon_button
        };
        let frame = match self.style {
            IconButtonStyle::Ghost => clear,
            IconButtonStyle::Bordered => t.border,
        };
        let (border, text, fill) = if self.selected {
            (
                match self.style {
                    IconButtonStyle::Ghost => clear,
                    IconButtonStyle::Bordered => t.accent,
                },
                t.accent,
                t.accent_tint(Tint::Active),
            )
        } else if self.alert {
            (frame, t.cut, clear)
        } else {
            (frame, t.text_secondary, clear)
        };
        let (hover_border, hover_text, hover_fill) = match (self.danger, self.style) {
            (true, IconButtonStyle::Ghost) => (clear, t.cut, Tint::Active.of(t.cut)),
            (true, IconButtonStyle::Bordered) => {
                (Tint::TagBorder.of(t.cut), t.cut, Tint::Active.of(t.cut))
            }
            (false, IconButtonStyle::Ghost) => (clear, t.text, Tint::Active.of(t.neutral.s400)),
            (false, IconButtonStyle::Bordered) => (t.accent_ramp.s700, t.accent_ramp.s200, fill),
        };
        let pressed = Tint::Halo.of(if self.danger { t.cut } else { t.neutral.s400 });
        let radius = t.radius.control;
        let control = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded(radius)
            .border(t.size.border)
            .border_color(border)
            .bg(fill)
            .text_color(text)
            .role(Role::Button)
            .aria_label(self.tooltip.clone())
            .child(icon(self.icon).size(t.size.icon_md));
        let control = if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .hover(|s| {
                    s.border_color(hover_border)
                        .text_color(hover_text)
                        .bg(hover_fill)
                })
                .active(|s| s.bg(pressed))
                .when_some(self.on_click, |control, handler| {
                    control.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        handler(event, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        };
        with_tooltip(control, Some(self.tooltip), cx)
    }
}

/// Accent text that opens a URL in the browser.
#[derive(IntoElement)]
pub(crate) struct Link {
    id: ElementId,
    label: SharedString,
    url: SharedString,
}

impl Link {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        url: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            url: url.into(),
        }
    }
}

impl RenderOnce for Link {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let hover = t.accent_ramp.s200;
        let url = self.url;
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .track_focus(&focus)
            .cursor_pointer()
            .text_color(t.accent_ink)
            .hover(|s| s.text_color(hover))
            .role(Role::Link)
            .aria_label(self.label.clone())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            })
            .child(self.label)
            .children(focus_ring(&focus, t.radius.small, window, cx))
    }
}
