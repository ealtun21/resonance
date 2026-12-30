//! Two-state and one-of-many controls: pill, segmented control, switch, checkbox.

use gpui::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce,
    Role, SharedString, StatefulInteractiveElement, Styled, Toggled, Window, div,
    prelude::FluentBuilder,
};

use super::{Handler, focus_handle, focus_ring, with_tooltip};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

const fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// A rounded toggle: lit while on.
#[derive(IntoElement)]
pub(crate) struct Pill {
    id: ElementId,
    label: SharedString,
    on: bool,
    size: ControlSize,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    swatch: Option<Hsla>,
    disabled: bool,
    tooltip: Option<SharedString>,
    on_change: Option<Handler<bool>>,
}

impl Pill {
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on,
            size: ControlSize::H28,
            icon: None,
            trailing: None,
            swatch: None,
            disabled: false,
            tooltip: None,
            on_change: None,
        }
    }

    /// 26 for preset pills, 28 by default, 30 for the gear pills.
    #[must_use]
    pub(crate) const fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// An icon after the label: a caret when the pill opens something.
    #[must_use]
    pub(crate) const fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    /// A colour dot before the label (channel legends).
    #[must_use]
    pub(crate) const fn swatch(mut self, color: Hsla) -> Self {
        self.swatch = Some(color);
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

    /// Called with the new state.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Pill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let height = self.size.height(t);
        let radius = height / 2.0;
        let (border, text, fill) = if self.on {
            (t.accent, t.accent_ramp.s200, t.accent_tint(Tint::Active))
        } else {
            (t.border, t.neutral.s300, t.accent.alpha(0.0))
        };
        let (hover_border, hover_text) = (
            if self.on {
                t.accent
            } else {
                t.accent_ramp.s700
            },
            t.accent_ramp.s200,
        );
        let pressed = t.accent_tint(if self.on { Tint::Halo } else { Tint::Hover });
        let role = match self.size {
            ControlSize::H26 => TextRole::Help,
            ControlSize::H28 | ControlSize::H30 | ControlSize::H32 | ControlSize::H34 => {
                self.size.text()
            }
        };
        let on = self.on;
        let control = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s6)
            .h(height)
            .px(self.size.pill_pad_x(t))
            .rounded(radius)
            .border(t.size.border)
            .border_color(border)
            .bg(fill)
            .text_spec(t.role(role))
            .text_color(text)
            .whitespace_nowrap()
            .role(Role::Button)
            .aria_label(self.label.clone())
            .aria_toggled(toggled(on))
            .children(self.swatch.map(|color| {
                div()
                    .flex_none()
                    .size(t.size.swatch)
                    .rounded(t.size.swatch)
                    .bg(color)
            }))
            .children(self.icon.map(|glyph| icon(glyph).size(t.size.icon_sm)))
            .child(self.label)
            .children(self.trailing.map(|glyph| icon(glyph).size(t.size.icon_xs)));
        let control = if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .hover(|s| s.border_color(hover_border).text_color(hover_text))
                .active(|s| s.bg(pressed))
                .when_some(self.on_change, |control, handler| {
                    control.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        handler(&!on, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        };
        with_tooltip(control, self.tooltip, cx)
    }
}

/// Two or more options of which one is picked. One tab stop; Left and Right move the pick.
#[derive(IntoElement)]
pub(crate) struct Segmented {
    id: ElementId,
    selected: usize,
    options: Vec<(Option<Icon>, SharedString)>,
    size: ControlSize,
    label: Option<SharedString>,
    full_width: bool,
    disabled: bool,
    on_change: Option<Handler<usize>>,
}

impl Segmented {
    pub(crate) fn new(id: impl Into<ElementId>, selected: usize) -> Self {
        Self {
            id: id.into(),
            selected,
            options: Vec::new(),
            size: ControlSize::H30,
            label: None,
            full_width: false,
            disabled: false,
            on_change: None,
        }
    }

    #[must_use]
    pub(crate) fn option(mut self, label: impl Into<SharedString>) -> Self {
        self.options.push((None, label.into()));
        self
    }

    #[must_use]
    pub(crate) fn icon_option(mut self, icon: Icon, label: impl Into<SharedString>) -> Self {
        self.options.push((Some(icon), label.into()));
        self
    }

    /// 30 by default; 32 for page tabs.
    #[must_use]
    pub(crate) const fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// What the group chooses, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Stretches over the available width, segments sharing it equally.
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

    /// Called with the index of the newly picked option.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }
}

/// The option the keys move to from `selected` among `count`; `None` leaves it alone.
fn segment_for_key(key: &str, selected: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let next = match key {
        "left" | "up" => selected.checked_sub(1)?,
        "right" | "down" => selected.saturating_add(1),
        "home" => 0,
        "end" => last,
        _ => return None,
    };
    (next <= last && next != selected).then_some(next)
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let radius = t.radius.control;
        let inner = radius - t.size.border;
        let count = self.options.len();
        let selected = self.selected;
        let full_width = self.full_width;
        let handler = self.on_change.filter(|_| !self.disabled);
        let (hover_text, on_text, on_fill, off_text) = (
            t.accent_ramp.s200,
            t.accent_ramp.s200,
            t.accent_tint(Tint::Segment),
            t.neutral.s400,
        );
        let segments = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, (glyph, label))| {
                let on = index == selected;
                div()
                    .id(("segment", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(t.space.s7)
                    .h(self.size.height(t))
                    .px(t.space.s14)
                    .when(full_width, Styled::flex_1)
                    .when(index == 0, |s| s.rounded_l(inner))
                    .when(index + 1 == count, |s| s.rounded_r(inner))
                    .text_color(if on { on_text } else { off_text })
                    .when(on, |s| s.bg(on_fill))
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(toggled(on))
                    .when_some(handler.clone(), |segment, handler| {
                        segment
                            .cursor_pointer()
                            .hover(|s| s.text_color(hover_text))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                if !on {
                                    handler(&index, window, cx);
                                }
                            })
                    })
                    .children(glyph.map(|glyph| icon(glyph).size(t.size.icon_md)))
                    .child(label)
            })
            .collect::<Vec<_>>();
        div()
            .id(self.id)
            .relative()
            .flex()
            .when(!full_width, Styled::flex_none)
            .rounded(radius)
            .border(t.size.border)
            .border_color(t.border)
            .text_spec(t.role(self.size.text()))
            .whitespace_nowrap()
            .role(Role::RadioGroup)
            .when_some(self.label, StatefulInteractiveElement::aria_label)
            .when(self.disabled, |group| group.opacity(t.disabled_opacity))
            .when_some(handler, |group, handler| {
                group
                    .track_focus(&focus)
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if let Some(next) = segment_for_key(&event.keystroke.key, selected, count) {
                            cx.stop_propagation();
                            handler(&next, window, cx);
                        }
                    })
                    .children(focus_ring(&focus, radius, window, cx))
            })
            .children(segments)
    }
}

/// The 34 x 19 switch.
#[derive(IntoElement)]
pub(crate) struct Toggle {
    id: ElementId,
    on: bool,
    label: SharedString,
    disabled: bool,
    on_change: Option<Handler<bool>>,
}

impl Toggle {
    /// `label` names what the switch turns on; it is read out, not drawn.
    pub(crate) fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Self {
        Self {
            id: id.into(),
            on,
            label: label.into(),
            disabled: false,
            on_change: None,
        }
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Called with the new state.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let on = self.on;
        let inset = (t.size.toggle_h - t.size.toggle_knob) / 2.0;
        let (track, knob) = if on {
            (t.accent, t.knob_on)
        } else {
            (t.border, t.neutral.s400)
        };
        let radius = t.radius.card;
        let control = div()
            .id(self.id)
            .relative()
            .flex_none()
            .w(t.size.toggle_w)
            .h(t.size.toggle_h)
            .rounded(radius)
            .bg(track)
            .role(Role::Switch)
            .aria_label(self.label)
            .aria_toggled(toggled(on))
            .child(
                div()
                    .absolute()
                    .top(inset)
                    .when(on, |knob| knob.right(inset))
                    .when(!on, |knob| knob.left(inset))
                    .size(t.size.toggle_knob)
                    .rounded(t.size.toggle_knob)
                    .bg(knob),
            );
        if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .when_some(self.on_change, |control, handler| {
                    control.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        handler(&!on, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        }
    }
}

/// A 15 px check box with its label to the right; the label is part of the target.
#[derive(IntoElement)]
pub(crate) struct Checkbox {
    id: ElementId,
    checked: bool,
    label: SharedString,
    disabled: bool,
    on_change: Option<Handler<bool>>,
}

impl Checkbox {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        checked: bool,
    ) -> Self {
        Self {
            id: id.into(),
            checked,
            label: label.into(),
            disabled: false,
            on_change: None,
        }
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Called with the new state.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let t = cx.theme();
        let checked = self.checked;
        let (border, fill) = if checked {
            (t.accent, t.accent)
        } else {
            (t.border_strong, t.accent.alpha(0.0))
        };
        let hover_border = t.accent_ramp.s700;
        let group = SharedString::from(format!("checkbox-{:?}", self.id));
        let radius = t.radius.small;
        let control = div()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s9)
            .text_spec(t.role(TextRole::RowTitle))
            .role(Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(toggled(checked))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(t.size.checkbox)
                    .rounded(radius)
                    .border(t.size.border)
                    .border_color(border)
                    .bg(fill)
                    .when(!checked && !self.disabled, |mark| {
                        mark.group_hover(group, |s| s.border_color(hover_border))
                    })
                    .children(
                        checked.then(|| icon(Icon::Check).size(t.size.icon_xs).color(t.on_accent)),
                    ),
            )
            .when(!self.label.is_empty(), |control| control.child(self.label));
        if self.disabled {
            control.opacity(t.disabled_opacity)
        } else {
            control
                .track_focus(&focus)
                .cursor_pointer()
                .when_some(self.on_change, |control, handler| {
                    control.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        handler(&!checked, window, cx);
                    })
                })
                .children(focus_ring(&focus, radius, window, cx))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::segment_for_key;

    #[test]
    fn segment_keys_move_within_bounds() {
        assert_eq!(segment_for_key("right", 0, 3), Some(1));
        assert_eq!(segment_for_key("left", 1, 3), Some(0));
        assert_eq!(segment_for_key("left", 0, 3), None);
        assert_eq!(segment_for_key("right", 2, 3), None);
        assert_eq!(segment_for_key("end", 0, 3), Some(2));
        assert_eq!(segment_for_key("home", 2, 3), Some(0));
        assert_eq!(segment_for_key("home", 0, 3), None);
        assert_eq!(segment_for_key("a", 1, 3), None);
        assert_eq!(segment_for_key("right", 0, 0), None);
    }
}
