//! Rows: the list row, the accordion, and the virtualised list for long lists.

use std::ops::Range;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled,
    StyledText, UniformListScrollHandle, Window, div, prelude::FluentBuilder, uniform_list,
};

use super::scroll::{Bar, ScrollbarState, keep_wheel, scrollbar};
use super::{Handler, IconButton, OnClick, focus_handle, focus_visible, reveal, tooltip_when};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint};

/// One line of text that ends in an ellipsis when there is no room for all of it, and then
/// shows the whole in a tooltip.
fn cut_off(id: &'static str, text: SharedString, cx: &App) -> Stateful<Div> {
    let line = StyledText::new(text.clone());
    let layout = line.layout().clone();
    tooltip_when(
        div().id(id).truncate().child(line),
        text,
        move |text| layout.text() != text.as_ref(),
        cx,
    )
}

/// A row of a list: icon, title and meta line, a trailing slot, and actions that appear
/// when the row is hovered or holds keyboard focus.
///
/// It is 44 high, 52 with a meta line and 32 when [`compact`](Self::compact); a line
/// separates it from the next row. The current row has a tinted fill and an accent mark.
#[derive(IntoElement)]
pub(crate) struct ListRow {
    id: ElementId,
    title: SharedString,
    meta: Option<SharedString>,
    icon: Option<Icon>,
    active: bool,
    muted: bool,
    last: bool,
    compact: bool,
    trailing: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    on_click: Option<OnClick>,
}

impl ListRow {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            meta: None,
            icon: None,
            active: false,
            muted: false,
            last: false,
            compact: false,
            trailing: Vec::new(),
            actions: Vec::new(),
            on_click: None,
        }
    }

    /// The quiet line under the title.
    #[must_use]
    pub(crate) fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The current item: accent rail, tinted fill, accent icon.
    #[must_use]
    pub(crate) const fn active(mut self) -> Self {
        self.active = true;
        self
    }

    /// Greyed title: the thing is muted or switched off.
    #[must_use]
    pub(crate) const fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// No line under the row: it is the last one of its list.
    #[must_use]
    pub(crate) const fn last(mut self) -> Self {
        self.last = true;
        self
    }

    /// A dense row, 32 high: one of many short lines, like a file or a check box.
    #[must_use]
    pub(crate) const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Adds an element that is always shown at the right: a tag, a slider, a toggle.
    #[must_use]
    pub(crate) fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// Adds an action that shows while the row is hovered or focused. Its width is
    /// reserved, so nothing moves when it appears.
    #[must_use]
    pub(crate) fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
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

impl RenderOnce for ListRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        // Tracks whether focus is on one of the actions, to keep them shown.
        let actions_focus = window
            .use_keyed_state(
                ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "actions".into()),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone();
        let t = cx.theme();
        let group = SharedString::from(format!("row-{:?}", self.id));
        let fill = t.accent_tint(Tint::Hover);
        let clickable = self.on_click.is_some();
        let revealed = focus.is_focused(window) || actions_focus.contains_focused(window, cx);
        let title_color = if self.muted { t.text_muted } else { t.text };
        let height = match (self.compact, self.meta.is_some()) {
            (true, _) => t.height.row_compact,
            (false, true) => t.height.row_two_line,
            (false, false) => t.height.row,
        };
        let actions = (!self.actions.is_empty()).then(|| {
            div()
                .track_focus(&actions_focus)
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s2)
                .when(!revealed, |actions| {
                    actions
                        .opacity(0.0)
                        .group_hover(group.clone(), |s| s.opacity(1.0))
                })
                .children(self.actions)
        });
        div()
            .id(self.id)
            .group(group.clone())
            .relative()
            // A virtual list sizes each row to its content otherwise.
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .min_h(height)
            .px(t.space.s12)
            .when(!self.last, |row| {
                row.border_b(t.size.border).border_color(t.border)
            })
            .when(self.active, |row| row.bg(fill))
            .role(Role::ListItem)
            .aria_label(self.title.clone())
            .aria_selected(self.active)
            .when_some(self.on_click, |row, handler| {
                row.track_focus(&focus)
                    .cursor_pointer()
                    .hover(|s| s.bg(fill))
                    .on_click(handler)
            })
            .when(self.active, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(t.size.rail_mark)
                        .bg(t.accent),
                )
            })
            .when(clickable && focus_visible(&focus, window), |row| {
                row.child(
                    div()
                        .absolute()
                        .top(t.size.border)
                        .left(t.size.border)
                        .right(t.size.border)
                        .bottom(t.size.border)
                        .rounded(t.radius.small)
                        .border(t.size.focus_ring)
                        .border_color(t.focus_ring)
                        .child(reveal(&focus)),
                )
            })
            .children(self.icon.map(|glyph| {
                icon(glyph).size(t.size.icon_lg).color(if self.active {
                    t.accent
                } else {
                    t.neutral.s500
                })
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        cut_off("title", self.title, cx)
                            .text_spec(t.role(TextRole::RowTitle))
                            .text_color(title_color),
                    )
                    .children(self.meta.map(|meta| {
                        cut_off("meta", meta, cx).text_spec(t.role(TextRole::RowMeta))
                    })),
            )
            .children(self.trailing)
            .children(actions)
    }
}

/// A row that sets one value: a leading slot, an icon, the name with its tags, the slider,
/// the value, a trailing slot, and an optional quiet line under the name.
///
/// The name gets its first 180 px, then the slider grows from 160 to 360, then the name
/// takes the rest; a row too short for that takes from the slider first. The row is 44
/// high, 32 when [`compact`](Self::compact), and higher by its second line. Effects,
/// volumes and levels are all rows of this kind, so their columns line up.
#[derive(IntoElement)]
pub(crate) struct SliderRow {
    id: ElementId,
    name: SharedString,
    name_slot: Option<AnyElement>,
    leading: Option<AnyElement>,
    icon: Option<Icon>,
    tags: Vec<AnyElement>,
    slider: Option<AnyElement>,
    value: Option<SharedString>,
    trailing: Vec<AnyElement>,
    note: Option<SharedString>,
    body: Option<AnyElement>,
    muted: bool,
    idle: bool,
    current: bool,
    compact: bool,
    short_name: bool,
    last: bool,
}

impl SliderRow {
    /// `name` is drawn, cut with an ellipsis when it is too long, and read out.
    pub(crate) fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            name_slot: None,
            leading: None,
            icon: None,
            tags: Vec::new(),
            slider: None,
            value: None,
            trailing: Vec::new(),
            note: None,
            body: None,
            muted: false,
            idle: false,
            current: false,
            compact: false,
            short_name: false,
            last: false,
        }
    }

    /// What leads the row, before the icon: the switch of an effect.
    #[must_use]
    pub(crate) fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Draws `element` in the name's place: the output picker of the master row. A tag
    /// then follows the name's room and takes from the slider.
    #[must_use]
    pub(crate) fn name_slot(mut self, element: impl IntoElement) -> Self {
        self.name_slot = Some(element.into_any_element());
        self
    }

    /// Adds a tag after the name.
    #[must_use]
    pub(crate) fn tag(mut self, element: impl IntoElement) -> Self {
        self.tags.push(element.into_any_element());
        self
    }

    /// The slider, or what stands in its place: a meter, a segmented switch, a sentence.
    #[must_use]
    pub(crate) fn slider(mut self, element: impl IntoElement) -> Self {
        self.slider = Some(element.into_any_element());
        self
    }

    /// The readout after the slider, right-aligned in its own column: "100%", "−12 dB".
    #[must_use]
    pub(crate) fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Adds an element at the row's end: the mute button, the button that opens details.
    #[must_use]
    pub(crate) fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// A quiet line under the row, from the name's left edge. It may wrap.
    #[must_use]
    pub(crate) fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// What opens under the row, from the name's left edge and inside the row's line: the
    /// picture of an effect.
    #[must_use]
    pub(crate) fn body(mut self, element: impl IntoElement) -> Self {
        self.body = Some(element.into_any_element());
        self
    }

    /// A quieter name: the thing is listed but does nothing now, like an application that
    /// plays no sound.
    #[must_use]
    pub(crate) const fn idle(mut self) -> Self {
        self.idle = true;
        self
    }

    /// Greyed name, icon and value: the thing is muted or switched off.
    #[must_use]
    pub(crate) const fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    /// The row whose details are shown: tinted fill and an accent mark.
    #[must_use]
    pub(crate) const fn current(mut self) -> Self {
        self.current = true;
        self
    }

    /// A dense row, 32 high: a level under the row it belongs to.
    #[must_use]
    pub(crate) const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Every name of the list is short, so the slider gets the room: the effects.
    #[must_use]
    pub(crate) const fn short_name(mut self) -> Self {
        self.short_name = true;
        self
    }

    /// No line under the row: it is the last one of its list.
    #[must_use]
    pub(crate) const fn last(mut self) -> Self {
        self.last = true;
        self
    }
}

impl RenderOnce for SliderRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let height = if self.compact {
            t.height.row_compact
        } else {
            t.height.row
        };
        let (name_color, quiet) = if self.muted {
            (t.text_muted, t.text_muted)
        } else if self.idle {
            (t.text_secondary, t.text_secondary)
        } else {
            (t.text, t.text_secondary)
        };
        let lead = (self.leading.is_some() || self.icon.is_some()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s12)
                .h(height)
                .children(self.leading)
                .children(
                    self.icon
                        .map(|glyph| icon(glyph).size(t.size.icon_nav).color(quiet)),
                )
        });
        // The tag of a control in the name's place stands after the name's room: it takes
        // from the slider and leaves the control its width.
        let (tags, tags_after) = if self.name_slot.is_some() {
            (Vec::new(), self.tags)
        } else {
            (self.tags, Vec::new())
        };
        let name = match self.name_slot {
            Some(slot) => div().min_w_0().child(slot),
            None => div().min_w_0().child(
                cut_off("name", self.name.clone(), cx)
                    .text_spec(t.role(TextRole::RowTitle))
                    .text_color(name_color),
            ),
        };
        let line = div()
            .flex()
            .items_center()
            .h(height)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    // First to its width, then the slider to its longest, then the rest.
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(if self.short_name {
                        t.size.name_short_w
                    } else {
                        t.size.name_w
                    })
                    .min_w_0()
                    .child(name)
                    .children(tags),
            )
            .children((!tags_after.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(t.space.s8)
                    .ml(t.space.s8)
                    .children(tags_after)
            }))
            .children(self.slider.map(|slider| {
                div()
                    .ml(t.space.s16)
                    .flex_grow(1000.0)
                    // In a row that is too short the slider gives first: the names of a
                    // list keep their column.
                    .flex_shrink(1000.0)
                    .flex_basis(t.size.slider_min_w)
                    .min_w_0()
                    .max_w(t.size.slider_max_w)
                    .child(slider)
            }))
            .children(self.value.map(|value| {
                div()
                    .flex_none()
                    .ml(t.space.s12)
                    .w(t.size.value_w)
                    .text_right()
                    .whitespace_nowrap()
                    .text_spec(t.role(TextRole::MonoValue))
                    .text_color(name_color)
                    .child(value)
            }))
            .children((!self.trailing.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(t.space.s4)
                    .ml(t.space.s8)
                    .children(self.trailing)
            }));
        let note = self.note.map(|note| {
            div()
                .mt(t.space.s2)
                .pb(t.space.s12)
                .max_w(t.size.prose_max_w)
                .text_spec(t.role(TextRole::Help))
                .child(note)
        });
        div()
            .id(self.id)
            .relative()
            .w_full()
            .flex()
            .flex_none()
            .items_start()
            .gap(t.space.s12)
            .px(t.space.s12)
            .when(self.current, |row| row.bg(t.accent_tint(Tint::Hover)))
            .role(Role::ListItem)
            .aria_label(self.name)
            .aria_selected(self.current)
            .when(self.current, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(t.size.rail_mark)
                        .bg(t.accent),
                )
            })
            // Drawn over the row's lower edge, so that it adds nothing to the height.
            .when(!self.last, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(t.size.border)
                        .bg(t.border),
                )
            })
            .children(lead)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(line)
                    .children(note)
                    .children(self.body),
            )
    }
}

/// A head row with a caret that shows or hides a body under it.
#[derive(IntoElement)]
pub(crate) struct Accordion {
    id: ElementId,
    expanded: bool,
    label: SharedString,
    head: Vec<AnyElement>,
    children: Vec<AnyElement>,
    on_toggle: Option<Handler<bool>>,
}

impl Accordion {
    /// `label` names what the caret opens ("Fidelity details"), for its tooltip.
    pub(crate) fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        expanded: bool,
    ) -> Self {
        Self {
            id: id.into(),
            expanded,
            label: label.into(),
            head: Vec::new(),
            children: Vec::new(),
            on_toggle: None,
        }
    }

    /// Adds an element to the head row, before the caret.
    #[must_use]
    pub(crate) fn head(mut self, element: impl IntoElement) -> Self {
        self.head.push(element.into_any_element());
        self
    }

    /// Called with the new state when the caret is used.
    #[must_use]
    pub(crate) fn on_toggle(
        mut self,
        handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some(std::rc::Rc::new(handler));
        self
    }
}

impl ParentElement for Accordion {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Accordion {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let expanded = self.expanded;
        let caret = IconButton::new(
            "caret",
            if expanded {
                Icon::CaretUp
            } else {
                Icon::CaretDown
            },
            self.label,
        )
        .when_some(self.on_toggle.clone(), |caret, handler| {
            caret.on_click(move |_, window, cx| handler(&!expanded, window, cx))
        });
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .aria_expanded(expanded)
            .child(
                div()
                    .id("head")
                    .flex()
                    .items_center()
                    .gap(t.space.s12)
                    // The whole head toggles for the mouse; the caret is the keyboard's way in.
                    .when_some(self.on_toggle, |head, handler| {
                        head.cursor_pointer()
                            .on_click(move |_, window, cx| handler(&!expanded, window, cx))
                    })
                    .children(self.head)
                    .child(caret),
            )
            .when(expanded, |accordion| accordion.children(self.children))
    }
}

type RenderRows = Box<dyn Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

/// A list that only builds the rows on screen: for hundreds of equal-height rows.
///
/// Give it a height (or let a flex parent size it).
#[derive(IntoElement)]
pub(crate) struct VirtualList {
    base: Div,
    id: ElementId,
    count: usize,
    rows: RenderRows,
    handle: Option<UniformListScrollHandle>,
}

impl VirtualList {
    /// `rows` builds the elements for a range of row indices; every row must have the
    /// same height.
    pub(crate) fn new<R: IntoElement>(
        id: impl Into<ElementId>,
        count: usize,
        rows: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<R> + 'static,
    ) -> Self {
        Self {
            base: div(),
            id: id.into(),
            count,
            rows: Box::new(move |range, window, cx| {
                rows(range, window, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect()
            }),
            handle: None,
        }
    }

    /// Uses the caller's scroll handle, to scroll to a row in code.
    #[must_use]
    pub(crate) fn track(mut self, handle: &UniformListScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

impl Styled for VirtualList {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for VirtualList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let own = window
            .use_keyed_state(self.id.clone(), cx, |_, _| UniformListScrollHandle::new())
            .read(cx)
            .clone();
        let bar = window.use_keyed_state(self.id.clone(), cx, |_, _| ScrollbarState::default());
        let handle = self.handle.unwrap_or(own);
        let base_handle = handle.0.borrow().base_handle.clone();
        let group = SharedString::from(format!("list-{:?}", self.id));
        self.base
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex()
            .flex_col()
            .role(Role::List)
            .on_scroll(keep_wheel(&base_handle))
            .child(
                uniform_list("rows", self.count, self.rows)
                    .flex_1()
                    .min_h_0()
                    .track_scroll(&handle),
            )
            .children(scrollbar(
                Bar::Vertical,
                &base_handle,
                &bar,
                Some(group),
                cx,
            ))
    }
}
