//! The dropdown select, and the list navigation it shares with menus.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Div, ElementId, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    Keystroke, ParentElement, Pixels, RenderOnce, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, div, prelude::FluentBuilder,
};

use super::popover::{Popover, PopoverState};
use super::{
    Handler, ScrollArea, TextInput, TextInputState, focus_handle, focus_ring, with_tooltip,
};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

/// Keyboard position in an open list, kept while the list's owner is on screen.
pub(super) struct ListNav {
    pub(super) highlight: Option<usize>,
    typed: String,
    typed_at: Instant,
    pub(super) scroll: ScrollHandle,
    was_open: bool,
}

impl ListNav {
    pub(super) fn new() -> Self {
        Self {
            highlight: None,
            typed: String::new(),
            typed_at: Instant::now(),
            scroll: ScrollHandle::new(),
            was_open: false,
        }
    }

    /// Call on every render; `true` on the render the list opens in.
    pub(super) fn just_opened(&mut self, open: bool) -> bool {
        let opened = open && !self.was_open;
        self.was_open = open;
        if opened {
            self.typed.clear();
        }
        opened
    }

    /// Adds a typed character and returns the text to look for. Typing pauses longer than
    /// `patience` start over.
    pub(super) fn type_ahead(&mut self, typed: &str, patience: Duration) -> &str {
        if self.typed_at.elapsed() > patience {
            self.typed.clear();
        }
        self.typed_at = Instant::now();
        self.typed.push_str(&typed.to_lowercase());
        &self.typed
    }
}

/// What a key press does in an open list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ListKey {
    /// Move the highlight to this row.
    Highlight(usize),
    /// Choose the highlighted row.
    Choose,
    /// A character to search the labels for.
    Typed(String),
}

/// How typing is read while a list is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Typing {
    /// Letters jump to the row that starts with them; Space chooses.
    Jumps,
    /// Letters go to the search field.
    Searches,
}

/// Reads a key press against the rows that can be highlighted (`rows`, in display order)
/// and the current highlight.
pub(super) fn list_key(
    keystroke: &Keystroke,
    rows: &[usize],
    highlight: Option<usize>,
    typing: Typing,
) -> Option<ListKey> {
    let m = keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return None;
    }
    let position = highlight.and_then(|row| rows.iter().position(|candidate| *candidate == row));
    let at = |index: usize| rows.get(index).copied().map(ListKey::Highlight);
    match keystroke.key.as_str() {
        "down" => at(position.map_or(0, |p| (p + 1).min(rows.len().saturating_sub(1)))),
        "up" => at(position.map_or(rows.len().saturating_sub(1), |p| p.saturating_sub(1))),
        "home" | "pageup" => at(0),
        "end" | "pagedown" => at(rows.len().saturating_sub(1)),
        "enter" => Some(ListKey::Choose),
        "space" if typing == Typing::Jumps => Some(ListKey::Choose),
        _ if typing == Typing::Jumps => keystroke
            .key_char
            .clone()
            .filter(|typed| typed.chars().all(|c| !c.is_control()) && !typed.is_empty())
            .map(ListKey::Typed),
        _ => None,
    }
}

/// The first of `rows` whose label starts with `typed` (already lower case).
pub(super) fn find_typed<'a>(
    rows: impl IntoIterator<Item = (usize, &'a str)>,
    typed: &str,
) -> Option<usize> {
    rows.into_iter()
        .find(|(_, label)| label.to_lowercase().starts_with(typed))
        .map(|(row, _)| row)
}

/// The entries a search query leaves: matching items, and a section title only while one
/// of its items is left.
fn matching(entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    let mut title = None;
    let mut left = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            Entry::Header(_) => title = Some(entry),
            Entry::Item(_, ref item) if matches(query, &item.label, item.meta.as_deref()) => {
                left.extend(title.take());
                left.push(entry);
            }
            Entry::Item(..) => {}
        }
    }
    left
}

/// Whether `label` (or its second line) matches a search query.
fn matches(query: &str, label: &str, meta: Option<&str>) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || label.to_lowercase().contains(&query)
        || meta.is_some_and(|meta| meta.to_lowercase().contains(&query))
}

/// The row of a floating list: highlight fill, pointer cursor, padding.
pub(super) fn list_row(
    id: impl Into<ElementId>,
    highlighted: bool,
    tint: gpui::Hsla,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s8)
        .min_h(t.height.menu_row)
        .px(t.space.s8)
        .rounded(t.radius.control)
        .cursor_pointer()
        .when(highlighted, |row| row.bg(tint))
}

/// How high a list may be: `most`, or less so that it ends with a whole row while it is
/// scrolled to its top.
pub(super) fn whole_rows(rows: impl IntoIterator<Item = Pixels>, most: Pixels) -> Pixels {
    let mut end = Pixels::ZERO;
    for row in rows {
        if end + row > most {
            return end;
        }
        end += row;
    }
    most
}

/// One choice of a [`Select`].
pub(crate) struct SelectItem {
    label: SharedString,
    closed: Option<SharedString>,
    meta: Option<SharedString>,
    icon: Option<Icon>,
    disabled: bool,
}

impl SelectItem {
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            closed: None,
            meta: None,
            icon: None,
            disabled: false,
        }
    }

    /// What the closed control shows for this entry, where the name in the list says
    /// less: "Automatic" in the list, the device it stands for when closed.
    #[must_use]
    pub(crate) fn closed(mut self, closed: impl Into<SharedString>) -> Self {
        self.closed = Some(closed.into());
        self
    }

    /// A quiet second line.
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

    /// Shown, but cannot be chosen.
    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

enum Entry {
    Header(SharedString),
    Item(usize, SelectItem),
}

impl Entry {
    fn height(&self, t: &Tokens) -> Pixels {
        let line = |role| {
            let text = t.role(role);
            text.size * text.line_height
        };
        match self {
            Self::Header(_) => t.space.s8 + t.space.s4 + line(TextRole::Caption),
            Self::Item(_, item) if item.meta.is_some() => {
                let lines = line(TextRole::Control) + line(TextRole::RowMeta);
                t.height.menu_row.max(lines + t.space.s4 * 2.0)
            }
            Self::Item(..) => t.height.menu_row,
        }
    }
}

/// What the closed select looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SelectStyle {
    /// 32 high, radius 8: the device selector.
    #[default]
    Field,
    /// 32 high, accent outline, mono text: the band type box.
    Mono,
    /// The same box with a neutral outline: secondary band settings.
    MonoQuiet,
    /// A cell of a table: 28 high, and without a border until it is hovered, focused,
    /// open or [`framed`](Select::framed).
    Quiet,
}

struct SelectState {
    nav: ListNav,
    search: Option<Entity<TextInputState>>,
}

/// A dropdown: a trigger showing the current choice and a floating list of all of them.
///
/// Up and Down move, Enter chooses, typing jumps to a match (or filters, when
/// searchable), Escape closes. Size it like any element; it hugs its text by default.
#[derive(IntoElement)]
pub(crate) struct Select {
    base: Div,
    id: ElementId,
    selected: Option<usize>,
    entries: Vec<Entry>,
    count: usize,
    placeholder: SharedString,
    prefix: SharedString,
    label: Option<SharedString>,
    style: SelectStyle,
    framed: bool,
    leading: Option<Icon>,
    icon_only: bool,
    searchable: bool,
    disabled: bool,
    on_change: Option<Handler<usize>>,
}

impl Select {
    /// `selected` is the index of the current item, counting items only.
    pub(crate) fn new(id: impl Into<ElementId>, selected: Option<usize>) -> Self {
        Self {
            base: div(),
            id: id.into(),
            selected,
            entries: Vec::new(),
            count: 0,
            placeholder: "Choose".into(),
            prefix: SharedString::default(),
            label: None,
            style: SelectStyle::default(),
            framed: false,
            leading: None,
            icon_only: false,
            searchable: false,
            disabled: false,
            on_change: None,
        }
    }

    #[must_use]
    pub(crate) fn item(mut self, item: SelectItem) -> Self {
        self.entries.push(Entry::Item(self.count, item));
        self.count += 1;
        self
    }

    /// Adds one plain item per label.
    #[must_use]
    pub(crate) fn items<L: Into<SharedString>>(self, labels: impl IntoIterator<Item = L>) -> Self {
        labels
            .into_iter()
            .fold(self, |select, label| select.item(SelectItem::new(label)))
    }

    /// Starts a section: a small heading above the items that follow.
    #[must_use]
    pub(crate) fn section(mut self, title: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Header(title.into()));
        self
    }

    /// Shown in the trigger while nothing is selected.
    #[must_use]
    pub(crate) fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Words before the current choice in the trigger: "Target · ".
    #[must_use]
    pub(crate) fn prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// What is being chosen, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    #[must_use]
    pub(crate) const fn kind(mut self, style: SelectStyle) -> Self {
        self.style = style;
        self
    }

    /// Shows the border of a [`SelectStyle::Quiet`] select all the time: its row is the
    /// selected one.
    #[must_use]
    pub(crate) const fn framed(mut self) -> Self {
        self.framed = true;
        self
    }

    /// An icon at the start of the trigger.
    #[must_use]
    pub(crate) const fn leading_icon(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }

    /// Where there is no room for the text: the leading icon and the caret alone, and the
    /// text in a tooltip.
    #[must_use]
    pub(crate) const fn icon_only(mut self) -> Self {
        self.icon_only = true;
        self
    }

    /// Adds a search field above the list: for long lists.
    #[must_use]
    pub(crate) const fn searchable(mut self) -> Self {
        self.searchable = true;
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Called with the index of the chosen item, counting items only.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl Styled for Select {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl Select {
    /// What the closed control reads, and whether that is a choice and not the placeholder.
    pub(crate) fn closed_text(&self) -> (SharedString, bool) {
        let current = self.entries.iter().find_map(|entry| match entry {
            Entry::Item(index, item) if Some(*index) == self.selected => {
                Some(item.closed.clone().unwrap_or_else(|| item.label.clone()))
            }
            Entry::Item(..) | Entry::Header(_) => None,
        });
        let chosen = current.is_some();
        let shown = current.unwrap_or_else(|| self.placeholder.clone());
        (format!("{}{shown}", self.prefix).into(), chosen)
    }
}

/// The closed control.
fn trigger(
    style: SelectStyle,
    text: Option<SharedString>,
    chosen: bool,
    leading: Option<Icon>,
    open: bool,
    // Whether a quiet select draws its border now.
    framed: bool,
    cx: &App,
) -> Div {
    let t = cx.theme();
    let (height, pad, role, border, color, caret) = match style {
        SelectStyle::Field => (
            t.height.input,
            t.space.s10,
            TextRole::Control,
            t.border,
            t.text,
            t.size.icon_xs + t.size.border,
        ),
        SelectStyle::Mono => (
            t.size.icon_button,
            t.space.s8,
            TextRole::MonoControl,
            t.accent_ramp.s800,
            t.accent_ramp.s200,
            t.size.icon_xs,
        ),
        SelectStyle::MonoQuiet => (
            t.size.icon_button,
            t.space.s8,
            TextRole::MonoControl,
            t.border,
            t.text,
            t.size.icon_xs,
        ),
        SelectStyle::Quiet => (
            ControlSize::H28.height(t),
            t.space.s8,
            TextRole::Control,
            if framed {
                t.border
            } else {
                t.border.alpha(0.0)
            },
            t.text,
            t.size.icon_xs,
        ),
    };
    let hover = t.accent_ramp.s700;
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(t.space.s8)
        .h(height)
        .px(pad)
        .rounded(t.radius.control)
        .border(t.size.border)
        .border_color(if open { t.accent } else { border })
        .text_spec(t.role(role))
        .text_color(if chosen { color } else { t.text_muted })
        .when(!open, |trigger| trigger.hover(|s| s.border_color(hover)))
        .children(leading.map(|glyph| icon(glyph).size(t.size.icon_md).color(t.text_secondary)))
        .children(text.map(|text| div().flex_1().min_w_0().truncate().child(text)))
        .child(
            icon(if open { Icon::CaretUp } else { Icon::CaretDown })
                .size(caret)
                .color(t.neutral.s500),
        )
}

impl RenderOnce for Select {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let searchable = self.searchable;
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| SelectState {
            nav: ListNav::new(),
            search: searchable.then(|| cx.new(|cx| TextInputState::new(window, cx))),
        });
        let popover = window.use_keyed_state(self.id.clone(), cx, |_, cx| PopoverState::new(cx));
        let open = popover.read(cx).is_open();
        let selected = self.selected;
        let search = state.read(cx).search.clone();
        if state.update(cx, |state, _| state.nav.just_opened(open)) {
            let place = self.entries.iter().position(
                |entry| matches!(entry, Entry::Item(index, _) if Some(*index) == selected),
            );
            state.update(cx, |state, _| {
                state.nav.highlight = selected;
                if let Some(place) = place {
                    state.nav.scroll.scroll_to_item(place);
                }
            });
            if let Some(search) = &search {
                search.update(cx, |search, cx| search.set_text("", cx));
            }
        }
        let query = search
            .as_ref()
            .map_or_default(|search| search.read(cx).text());
        let highlight = state.read(cx).nav.highlight;
        let scroll = state.read(cx).nav.scroll.clone();
        let t = cx.theme();
        // A choice from a list is always this shape; a pill says on or off.
        let radius = t.radius.control;
        let (shown, chosen) = self.closed_text();
        let (text, hint) = if self.icon_only {
            (None, (!open).then(|| shown.clone()))
        } else {
            (Some(shown.clone()), None)
        };
        let framed = self.framed || focus.is_focused(window);
        let closed = trigger(self.style, text, chosen, self.leading, open, framed, cx);
        let control = div()
            .id("trigger")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .role(Role::ComboBox)
            .aria_label(self.label.unwrap_or_else(|| self.placeholder.clone()))
            .aria_value(shown)
            .aria_expanded(open)
            .child(closed);
        let control = with_tooltip(control, hint, cx);
        if self.disabled {
            return self
                .base
                .flex()
                .child(control.opacity(t.disabled_opacity))
                .into_any_element();
        }
        let control = control
            .track_focus(&focus)
            .cursor_pointer()
            .children(focus_ring(&focus, radius, window, cx));

        let entries = matching(self.entries, &query);
        // Rows that can be highlighted, in display order, and what typing matches.
        let rows: Rc<Vec<(usize, usize, SharedString)>> = Rc::new(
            entries
                .iter()
                .enumerate()
                .filter_map(|(child, entry)| match entry {
                    Entry::Item(index, item) if !item.disabled => {
                        Some((*index, child, item.label.clone()))
                    }
                    Entry::Item(..) | Entry::Header(_) => None,
                })
                .collect(),
        );
        // While searching, Enter takes the first match unless the arrows chose another.
        let first_match = (!query.trim().is_empty())
            .then(|| rows.first().map(|(index, ..)| *index))
            .flatten();
        let highlight = highlight
            .filter(|index| rows.iter().any(|(row, ..)| row == index))
            .or(first_match);
        let choose = {
            let (handler, popover) = (self.on_change, popover.clone());
            move |index: usize, window: &mut Window, cx: &mut App| {
                popover.update(cx, |popover, cx| popover.close(window, cx));
                if let Some(handler) = &handler
                    && Some(index) != selected
                {
                    handler(&index, window, cx);
                }
            }
        };
        let on_key = {
            let (state, rows, choose) = (state.clone(), Rc::clone(&rows), choose.clone());
            let patience = t.motion.type_ahead;
            let typing = if searchable {
                Typing::Searches
            } else {
                Typing::Jumps
            };
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let order: Vec<usize> = rows.iter().map(|(index, ..)| *index).collect();
                let highlight = state
                    .read(cx)
                    .nav
                    .highlight
                    .filter(|index| order.contains(index))
                    .or(first_match);
                let Some(key) = list_key(&event.keystroke, &order, highlight, typing) else {
                    return;
                };
                cx.stop_propagation();
                let target = match key {
                    ListKey::Choose => {
                        if let Some(index) = highlight {
                            choose(index, window, cx);
                        }
                        return;
                    }
                    ListKey::Highlight(index) => Some(index),
                    ListKey::Typed(typed) => state.update(cx, |state, _| {
                        let typed = state.nav.type_ahead(&typed, patience);
                        find_typed(
                            rows.iter()
                                .map(|(index, _, label)| (*index, label.as_ref())),
                            typed,
                        )
                    }),
                };
                let Some(index) = target else {
                    return;
                };
                state.update(cx, |state, cx| {
                    state.nav.highlight = Some(index);
                    if let Some((_, child, _)) = rows.iter().find(|(row, ..)| *row == index) {
                        state.nav.scroll.scroll_to_item(*child);
                    }
                    cx.notify();
                });
            }
        };
        let content = {
            let state = state.clone();
            let search = search.clone();
            move |_: &mut Window, cx: &mut App| {
                let t = cx.theme();
                let tint = t.accent_tint(Tint::Active);
                let none_match = rows.is_empty();
                let height = whole_rows(
                    entries.iter().map(|entry| entry.height(t)),
                    t.height.menu_max - t.space.s4 * 2.0,
                );
                let list = entries
                    .into_iter()
                    .map(|entry| match entry {
                        Entry::Header(title) => div()
                            .flex_none()
                            .px(t.space.s8)
                            .pt(t.space.s8)
                            .pb(t.space.s4)
                            .text_spec(t.role(TextRole::Caption))
                            .child(title)
                            .into_any_element(),
                        Entry::Item(index, item) => {
                            let on = Some(index) == selected;
                            let row = list_row(("item", index), highlight == Some(index), tint, cx)
                                .role(Role::ListBoxOption)
                                .aria_label(item.label.clone())
                                .aria_selected(on)
                                .children(item.icon.map(|glyph| {
                                    icon(glyph).size(t.size.icon_md).color(t.text_secondary)
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .when(item.meta.is_some(), |text| text.py(t.space.s4))
                                        .child(
                                            div().truncate().text_color(t.text).child(item.label),
                                        )
                                        .children(item.meta.map(|meta| {
                                            div()
                                                .truncate()
                                                .text_spec(t.role(TextRole::RowMeta))
                                                .child(meta)
                                        })),
                                )
                                .children(on.then(|| {
                                    icon(Icon::Check).size(t.size.icon_sm).color(t.accent)
                                }));
                            if item.disabled {
                                return row.opacity(t.disabled_opacity).into_any_element();
                            }
                            let (state, choose) = (state.clone(), choose.clone());
                            row.on_mouse_move(move |_, _, cx| {
                                if state.read(cx).nav.highlight != Some(index) {
                                    state.update(cx, |state, cx| {
                                        state.nav.highlight = Some(index);
                                        cx.notify();
                                    });
                                }
                            })
                            .on_click(move |_, window, cx| choose(index, window, cx))
                            .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>();
                div()
                    .flex()
                    .flex_col()
                    .text_spec(t.role(TextRole::Control))
                    .children(search.map(|search| {
                        // Always focused while the list is open: no box and no ring of its own.
                        div()
                            .flex_none()
                            .h(t.height.input_large)
                            .px(t.space.s12)
                            .border_b(t.size.border)
                            .border_color(t.divider)
                            .child(
                                TextInput::new(&search)
                                    .bare()
                                    .placeholder("Search")
                                    .leading_icon(Icon::MagnifyingGlass),
                            )
                    }))
                    .child(
                        div()
                            .id("list")
                            .flex()
                            .flex_col()
                            .py(t.space.s4)
                            .role(Role::ListBox)
                            .child(
                                ScrollArea::new("rows")
                                    .track(&scroll)
                                    .bar_stays()
                                    .max_h(height)
                                    .px(t.space.s4)
                                    .children(list),
                            )
                            .when(none_match, |list| {
                                list.child(
                                    div()
                                        .px(t.space.s12)
                                        .py(t.space.s6)
                                        .text_color(t.text_muted)
                                        .child("Nothing matches"),
                                )
                            }),
                    )
            }
        };
        let search_focus = search.map(|search| search.read(cx).focus_handle().clone());
        let mut popover = Popover::new(self.id, control)
            .state(&popover)
            .match_width()
            .on_key(on_key)
            .content(content)
            .when_some(search_focus, Popover::initial_focus);
        *popover.style() = self.base.style().clone();
        popover.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::Modifiers;

    use super::*;

    fn key(key: &str, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.into(),
            key_char: key_char.map(str::to_owned),
        }
    }

    #[test]
    fn arrows_move_over_the_rows_that_can_be_chosen() {
        // Row 1 is disabled, so the order skips it.
        let rows = [0, 2, 3];
        let press =
            |name: &str, highlight| list_key(&key(name, None), &rows, highlight, Typing::Jumps);
        assert_eq!(press("down", None), Some(ListKey::Highlight(0)));
        assert_eq!(press("down", Some(0)), Some(ListKey::Highlight(2)));
        assert_eq!(press("down", Some(3)), Some(ListKey::Highlight(3)));
        assert_eq!(press("up", Some(2)), Some(ListKey::Highlight(0)));
        assert_eq!(press("up", None), Some(ListKey::Highlight(3)));
        assert_eq!(press("end", Some(0)), Some(ListKey::Highlight(3)));
        assert_eq!(press("home", Some(3)), Some(ListKey::Highlight(0)));
        assert_eq!(press("enter", Some(2)), Some(ListKey::Choose));
        assert_eq!(press("down", Some(1)), Some(ListKey::Highlight(0)));
        assert_eq!(list_key(&key("down", None), &[], None, Typing::Jumps), None);
    }

    #[test]
    fn typing_jumps_or_searches() {
        let rows = [0, 1];
        let p = key("p", Some("p"));
        assert_eq!(
            list_key(&p, &rows, None, Typing::Jumps),
            Some(ListKey::Typed("p".into()))
        );
        assert_eq!(list_key(&p, &rows, None, Typing::Searches), None);
        let space = key("space", Some(" "));
        assert_eq!(
            list_key(&space, &rows, Some(1), Typing::Jumps),
            Some(ListKey::Choose)
        );
        assert_eq!(list_key(&space, &rows, Some(1), Typing::Searches), None);
        let with_control = Keystroke {
            modifiers: Modifiers::control(),
            ..key("p", Some("p"))
        };
        assert_eq!(list_key(&with_control, &rows, None, Typing::Jumps), None);
        assert_eq!(list_key(&key("f5", None), &rows, None, Typing::Jumps), None);
    }

    #[test]
    fn type_ahead_finds_by_prefix_and_starts_over_after_a_pause() {
        let labels = [
            (0, "Peaking"),
            (1, "Low shelf"),
            (2, "Low pass"),
            (3, "High shelf"),
        ];
        assert_eq!(find_typed(labels, "l"), Some(1));
        assert_eq!(find_typed(labels, "low p"), Some(2));
        assert_eq!(find_typed(labels, "x"), None);
        let mut nav = ListNav::new();
        assert_eq!(nav.type_ahead("L", Duration::from_secs(60)), "l");
        assert_eq!(nav.type_ahead("o", Duration::from_secs(60)), "lo");
        assert_eq!(nav.type_ahead("h", Duration::ZERO), "h");
        assert!(nav.just_opened(true));
        assert!(!nav.just_opened(true));
        assert_eq!(nav.type_ahead("p", Duration::from_secs(60)), "p");
    }

    #[test]
    fn a_section_title_leaves_with_its_last_item() {
        let entries = || {
            vec![
                Entry::Header("Over-ear".into()),
                Entry::Item(0, SelectItem::new("HD 650")),
                Entry::Item(1, SelectItem::new("DT 770")),
                Entry::Header("In-ear".into()),
                Entry::Item(2, SelectItem::new("Blessing")),
            ]
        };
        let shape = |query: &str| {
            matching(entries(), query)
                .iter()
                .map(|entry| match entry {
                    Entry::Header(_) => None,
                    Entry::Item(index, _) => Some(*index),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(""), vec![None, Some(0), Some(1), None, Some(2)]);
        assert_eq!(shape("dt"), vec![None, Some(1)]);
        assert_eq!(shape("bless"), vec![None, Some(2)]);
        assert_eq!(shape("zzz"), vec![]);
    }

    #[test]
    fn search_matches_either_line() {
        assert!(matches("", "anything", None));
        assert!(matches("  DAC ", "D1 24-bit DAC", None));
        assert!(matches("usb", "D1 24-bit DAC", Some("USB · 96 kHz")));
        assert!(!matches("hdmi", "D1 24-bit DAC", Some("USB · 96 kHz")));
    }
}
