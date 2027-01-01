//! Menus: a list of actions that floats from a trigger or from a right click.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Point, RenderOnce, Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    Window, div, prelude::FluentBuilder,
};

use super::popover::{Align, Popover, PopoverState};
use super::select::{ListKey, ListNav, Typing, find_typed, list_key, list_row, whole_rows};
use super::toggle::toggled;
use super::{Callback, ScrollArea, with_tooltip};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint};

/// One action of a [`Menu`].
pub(crate) struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    checked: Option<bool>,
    danger: bool,
    disabled: bool,
    keep_open: bool,
    tooltip: Option<SharedString>,
    on_click: Option<Callback>,
}

impl MenuItem {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            checked: None,
            danger: false,
            disabled: false,
            keep_open: false,
            tooltip: None,
            on_click: None,
        }
    }

    #[must_use]
    pub(crate) const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// An option that is on or off: a check mark in the icon's place while it is on, and
    /// the same room left empty while it is off.
    #[must_use]
    pub(crate) const fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// In the cut colour: delete, remove.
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

    /// Leaves the menu open, for a switch or a value that steps on with each click.
    #[must_use]
    pub(crate) const fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }

    /// A word on the action, or on why it is disabled.
    #[must_use]
    pub(crate) fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Runs after the menu has closed, unless the item keeps it open.
    #[must_use]
    pub(crate) fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

enum Entry {
    Separator,
    Item(usize, MenuItem),
}

/// A menu of actions on a trigger element: a "more" button, or with `.context()` any
/// element that is right-clicked.
///
/// Up and Down move, Enter or Space runs the action, typing jumps to it, Escape closes.
#[derive(IntoElement)]
pub(crate) struct Menu {
    base: Div,
    id: ElementId,
    trigger: AnyElement,
    entries: Vec<Entry>,
    footer: Vec<(usize, MenuItem)>,
    count: usize,
    align: Align,
    context: bool,
}

impl Menu {
    pub(crate) fn new(id: impl Into<ElementId>, trigger: impl IntoElement) -> Self {
        Self {
            base: div(),
            id: id.into(),
            trigger: trigger.into_any_element(),
            entries: Vec::new(),
            footer: Vec::new(),
            count: 0,
            align: Align::Start,
            context: false,
        }
    }

    #[must_use]
    pub(crate) fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(self.count, item));
        self.count += 1;
        self
    }

    /// An action on the whole list: it stays below the other items, under a line, while
    /// they scroll.
    #[must_use]
    pub(crate) fn footer(mut self, item: MenuItem) -> Self {
        self.footer.push((self.count, item));
        self.count += 1;
        self
    }

    /// A thin line between groups of actions.
    #[must_use]
    pub(crate) fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// Which edge of the trigger the menu lines up with (`End` for a button at the right
    /// of a row).
    #[must_use]
    pub(crate) const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Opens on a right click, at the pointer.
    #[must_use]
    pub(crate) const fn context(mut self) -> Self {
        self.context = true;
        self
    }
}

impl Styled for Menu {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Menu {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let nav = window.use_keyed_state(self.id.clone(), cx, |_, _| ListNav::new());
        let popover = window.use_keyed_state(self.id.clone(), cx, |_, cx| PopoverState::new(cx));
        let open = popover.read(cx).is_open();
        if nav.update(cx, |nav, _| nav.just_opened(open)) {
            nav.update(cx, |nav, _| {
                nav.highlight = None;
                nav.scroll.set_offset(Point::default());
            });
        }
        let highlight = nav.read(cx).highlight;
        let scroll = nav.read(cx).scroll.clone();
        // The items from top to bottom, with their place among the rows that scroll;
        // separators take a place too.
        let items: Vec<(usize, &MenuItem, Option<usize>)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(place, entry)| match entry {
                Entry::Item(index, item) => Some((*index, item, Some(place))),
                Entry::Separator => None,
            })
            .chain(self.footer.iter().map(|(index, item)| (*index, item, None)))
            .collect();
        let places: Vec<(usize, usize)> = items
            .iter()
            .filter_map(|(index, _, place)| Some((*index, (*place)?)))
            .collect();
        // Where a click on a row leaves the menu open.
        let staying: Vec<usize> = items
            .iter()
            .filter_map(|(index, item, _)| item.keep_open.then_some(*index))
            .collect();
        // The rows that can run, in order, with what typing matches and what they do.
        let actions: Rc<Vec<(usize, SharedString, Option<Callback>)>> = Rc::new(
            items
                .iter()
                .filter(|(_, item, _)| !item.disabled)
                .map(|(index, item, _)| (*index, item.label.clone(), item.on_click.clone()))
                .collect(),
        );
        let run = {
            let (actions, popover) = (Rc::clone(&actions), popover.clone());
            move |index: usize, window: &mut Window, cx: &mut App| {
                if !staying.contains(&index) {
                    popover.update(cx, |popover, cx| popover.close(window, cx));
                }
                let action = actions.iter().find(|(row, ..)| *row == index);
                if let Some((_, _, Some(action))) = action {
                    action(window, cx);
                }
            }
        };
        let patience = cx.theme().motion.type_ahead;
        let on_key = {
            let (nav, run) = (nav.clone(), run.clone());
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let order: Vec<usize> = actions.iter().map(|(index, ..)| *index).collect();
                let highlight = nav.read(cx).highlight;
                let Some(key) = list_key(&event.keystroke, &order, highlight, Typing::Jumps) else {
                    return;
                };
                cx.stop_propagation();
                let target = match key {
                    ListKey::Choose => {
                        // A held key must not flip a switch back and forth.
                        if let Some(index) = highlight.filter(|_| !event.is_held) {
                            run(index, window, cx);
                        }
                        return;
                    }
                    ListKey::Highlight(index) => Some(index),
                    ListKey::Typed(typed) => nav.update(cx, |nav, _| {
                        let typed = nav.type_ahead(&typed, patience);
                        find_typed(
                            actions
                                .iter()
                                .map(|(index, label, _)| (*index, label.as_ref())),
                            typed,
                        )
                    }),
                };
                if let Some(index) = target {
                    nav.update(cx, |nav, cx| {
                        nav.highlight = Some(index);
                        if let Some((_, place)) = places.iter().find(|(row, _)| *row == index) {
                            nav.scroll.scroll_to_item(*place);
                        }
                        cx.notify();
                    });
                }
            }
        };
        let (entries, footer) = (self.entries, self.footer);
        let content = move |_: &mut Window, cx: &mut App| {
            let t = cx.theme();
            let row = |(index, item): (usize, MenuItem)| {
                let (text, glyph, tint) = if item.danger {
                    (t.cut, t.cut, Tint::Active.of(t.cut))
                } else {
                    (t.text, t.text_secondary, t.accent_tint(Tint::Active))
                };
                let row = list_row(("item", index), highlight == Some(index), tint, cx)
                    .pr(t.space.s12)
                    .text_color(text)
                    .role(Role::MenuItem)
                    .aria_label(item.label.clone())
                    .when_some(item.checked, |row, on| {
                        row.aria_toggled(toggled(on)).child(
                            div()
                                .when(!on, Styled::invisible)
                                .child(icon(Icon::Check).size(t.size.icon_md).color(glyph)),
                        )
                    })
                    .children(
                        item.icon
                            .map(|icon_name| icon(icon_name).size(t.size.icon_md).color(glyph)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(item.label));
                let row = with_tooltip(row, item.tooltip, cx);
                if item.disabled {
                    return row.opacity(t.disabled_opacity).into_any_element();
                }
                let (nav, run) = (nav.clone(), run.clone());
                row.on_mouse_move(move |_, _, cx| {
                    if nav.read(cx).highlight != Some(index) {
                        nav.update(cx, |nav, cx| {
                            nav.highlight = Some(index);
                            cx.notify();
                        });
                    }
                })
                .on_click(move |_, window, cx| run(index, window, cx))
                .into_any_element()
            };
            let line = t.space.s4 * 2.0 + t.size.border;
            let height = whole_rows(
                entries.iter().map(|entry| match entry {
                    Entry::Separator => line,
                    Entry::Item(..) => t.height.menu_row,
                }),
                t.height.menu_max - t.space.s4 * 2.0,
            );
            let list = (!entries.is_empty()).then(|| {
                ScrollArea::new("rows")
                    .track(&scroll)
                    .bar_stays()
                    .max_h(height)
                    .px(t.space.s4)
                    .children(entries.into_iter().map(|entry| {
                        match entry {
                            Entry::Separator => div()
                                .flex_none()
                                .h(t.size.border)
                                .my(t.space.s4)
                                .bg(t.border)
                                .into_any_element(),
                            Entry::Item(index, item) => row((index, item)),
                        }
                    }))
            });
            let footer = (!footer.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .px(t.space.s4)
                    .when(list.is_some(), |footer| {
                        footer
                            .mt(t.space.s4)
                            .pt(t.space.s4)
                            .border_t(t.size.border)
                            .border_color(t.border)
                    })
                    .children(footer.into_iter().map(row))
            });
            div()
                .id("menu")
                .debug_selector(|| "open-menu".into())
                .flex()
                .flex_col()
                .min_w(t.size.menu_min_w)
                // A name someone typed can be any length: the row cuts it.
                .max_w(t.size.column_min_w)
                .py(t.space.s4)
                .text_spec(t.role(TextRole::Control))
                .role(Role::Menu)
                .children(list)
                .children(footer)
        };
        let mut popover = Popover::new(self.id, self.trigger)
            .state(&popover)
            .align(self.align)
            .on_key(on_key)
            .content(content)
            .when(self.context, Popover::context);
        *popover.style() = self.base.style().clone();
        popover
    }
}
