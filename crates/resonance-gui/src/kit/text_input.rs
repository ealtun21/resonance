//! The single-line text field and the search box built on it.
// The editing core is adapted from gpui's `examples/input.rs` (Apache-2.0).

use std::ops::Range;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, ContentMask, Context, DispatchPhase, Div, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, GlobalElementId, Hsla,
    InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement, Pixels,
    Point, RenderOnce, Role, ShapedLine, SharedString, StatefulInteractiveElement, Style,
    StyleRefinement, Styled, Subscription, Task, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, div, fill, point, prelude::FluentBuilder, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use super::{Callback, Handler, IconButton, focus_ring};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// Where a caret movement goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
}

/// Whether a movement drags the selection along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Select {
    Move,
    Extend,
}

/// What a key press does in a text field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Move(Motion, Select),
    Delete(Motion),
    SelectAll,
    Copy,
    Cut,
    Paste,
    Submit,
    Cancel,
}

/// The modifier conventions of the platform a key press is read with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    /// Command for shortcuts and line ends, Option for words.
    Mac,
    /// Control for shortcuts and words.
    Other,
}

impl Keys {
    const fn native() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Other
        }
    }
}

/// Maps a key press to an edit; `None` leaves the key to the platform (typed text) or
/// to whoever is next.
fn edit_for(keystroke: &Keystroke, keys: Keys) -> Option<Edit> {
    let m = keystroke.modifiers;
    let (shortcut, word, line) = match keys {
        Keys::Mac => (m.platform, m.alt, m.platform),
        Keys::Other => (m.control, m.control, false),
    };
    let select = if m.shift {
        Select::Extend
    } else {
        Select::Move
    };
    let horizontal = |by_word: Motion, by_char: Motion, to_end: Motion| {
        if line {
            to_end
        } else if word {
            by_word
        } else {
            by_char
        }
    };
    Some(match keystroke.key.as_str() {
        "left" => Edit::Move(
            horizontal(Motion::WordLeft, Motion::Left, Motion::Home),
            select,
        ),
        "right" => Edit::Move(
            horizontal(Motion::WordRight, Motion::Right, Motion::End),
            select,
        ),
        // Up and Down are left alone: around a search field they move through the list.
        "home" => Edit::Move(Motion::Home, select),
        "end" => Edit::Move(Motion::End, select),
        "backspace" => Edit::Delete(horizontal(Motion::WordLeft, Motion::Left, Motion::Home)),
        "delete" => Edit::Delete(horizontal(Motion::WordRight, Motion::Right, Motion::End)),
        "a" if shortcut => Edit::SelectAll,
        "c" if shortcut => Edit::Copy,
        "x" if shortcut => Edit::Cut,
        "v" if shortcut => Edit::Paste,
        "enter" if !m.modified() => Edit::Submit,
        "escape" if !m.modified() => Edit::Cancel,
        _ => return None,
    })
}

fn previous_boundary(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .rev()
        .find_map(|(index, _)| (index < offset).then_some(index))
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    text.grapheme_indices(true)
        .find_map(|(index, _)| (index > offset).then_some(index))
        .unwrap_or(text.len())
}

fn word_left(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .into_iter()
        .flat_map(UnicodeSegmentation::split_word_bound_indices)
        .rev()
        .find(|(_, word)| !word.trim().is_empty())
        .map_or(0, |(index, _)| index)
}

fn word_right(text: &str, offset: usize) -> usize {
    text.get(offset..)
        .into_iter()
        .flat_map(UnicodeSegmentation::split_word_bound_indices)
        .find(|(_, word)| !word.trim().is_empty())
        .map_or(text.len(), |(index, word)| offset + index + word.len())
}

/// The word (or the run of spaces) around `offset`.
fn word_at(text: &str, offset: usize) -> Range<usize> {
    text.split_word_bound_indices()
        .map(|(index, word)| index..index + word.len())
        .find(|range| range.end > offset)
        .unwrap_or(text.len()..text.len())
}

fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    text.char_indices()
        .find_map(|(index, ch)| {
            let at = (utf16 >= offset).then_some(index);
            utf16 += ch.len_utf16();
            at
        })
        .unwrap_or(text.len())
}

fn offset_to_utf16(text: &str, offset: usize) -> usize {
    text.char_indices()
        .take_while(|(index, _)| *index < offset)
        .map(|(_, ch)| ch.len_utf16())
        .sum()
}

/// How far the text is shifted left so that the caret at `caret` stays in a view `view`
/// wide; text that fits is not shifted.
fn scroll_for_caret(
    scroll: Pixels,
    caret: Pixels,
    text: Pixels,
    view: Pixels,
    caret_width: Pixels,
) -> Pixels {
    let room = view - caret_width;
    if text <= room {
        return Pixels::ZERO;
    }
    let scroll = if caret < scroll {
        caret
    } else if caret > scroll + room {
        caret - room
    } else {
        scroll
    };
    scroll.clamp(Pixels::ZERO, text - room)
}

#[derive(Default, Clone)]
struct Handlers {
    change: Option<Handler<SharedString>>,
    submit: Option<Handler<SharedString>>,
    blur: Option<Handler<SharedString>>,
    cancel: Option<Callback>,
}

/// The state of one text field. A view creates it once with `cx.new` and keeps it.
pub(crate) struct TextInputState {
    focus: FocusHandle,
    text: SharedString,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    layout: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    /// Where the laid-out line starts relative to `bounds` (scroll and centring).
    line_x: Pixels,
    scroll: Pixels,
    selecting: bool,
    select_on_focus: bool,
    /// The whole text was offered to be typed over, and no click has come since.
    offered: bool,
    blink_from: Instant,
    /// Set by the element on every render.
    handlers: Handlers,
    /// Got focus, and the blur handler has not run for it yet.
    entered: bool,
    _subscriptions: [Subscription; 2],
    /// Redraws for the caret, while the field has focus.
    blink: Option<Task<()>>,
}

impl TextInputState {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = [
            cx.on_focus(&focus, window, Self::focused),
            cx.on_blur(&focus, window, Self::blurred),
        ];
        Self {
            focus,
            text: SharedString::default(),
            selected: 0..0,
            reversed: false,
            marked: None,
            layout: None,
            bounds: None,
            line_x: Pixels::ZERO,
            scroll: Pixels::ZERO,
            selecting: false,
            select_on_focus: false,
            offered: false,
            blink_from: Instant::now(),
            handlers: Handlers::default(),
            entered: false,
            _subscriptions: subscriptions,
            blink: None,
        }
    }

    /// Starts with `text` in the field.
    #[must_use]
    pub(crate) fn with_text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = text.into();
        self.selected = self.text.len()..self.text.len();
        self
    }

    pub(crate) fn text(&self) -> SharedString {
        self.text.clone()
    }

    pub(crate) const fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Replaces the text without reporting a change; the caret goes to the end.
    pub(crate) fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.text = text.into();
        self.selected = self.text.len()..self.text.len();
        self.reversed = false;
        self.marked = None;
        self.scroll = Pixels::ZERO;
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..self.text.len();
        self.reversed = false;
        self.touch(cx);
    }

    /// Select the text for the user to type over, as a remembered search is. The first click
    /// into the field then leaves it selected, like the click that gives a
    /// [`TextInput::select_on_focus`] field the focus; the next one puts the caret.
    pub(crate) fn offer(&mut self, cx: &mut Context<Self>) {
        self.select_all(cx);
        self.offered = true;
    }

    /// Moves keyboard focus into the field.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn blinking(&self, cx: &App) -> bool {
        self.selected.is_empty() && !cx.reduce_motion()
    }

    fn caret_shown(&self, cx: &App) -> bool {
        let period = cx.theme().motion.caret_blink.as_millis().max(1);
        !self.blinking(cx) || (self.blink_from.elapsed().as_millis() / period).is_multiple_of(2)
    }

    /// Redraws with the caret solid: something just happened at it.
    fn touch(&mut self, cx: &mut Context<Self>) {
        self.blink_from = Instant::now();
        cx.notify();
    }

    fn focused(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.select_on_focus && !self.selecting {
            self.selected = 0..self.text.len();
            self.reversed = false;
        }
        self.entered = true;
        let interval = cx.theme().motion.caret_blink;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let alive = this.update(cx, |this, cx| {
                    if this.blinking(cx) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
        self.touch(cx);
    }

    /// The blur handler and the text for it, once for each time the field had focus.
    fn leave(&mut self) -> Option<(Handler<SharedString>, SharedString)> {
        let handler = self.handlers.blur.clone()?;
        std::mem::take(&mut self.entered).then(|| (handler, self.text.clone()))
    }

    fn blurred(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blink = None;
        self.selecting = false;
        self.marked = None;
        self.selected = self.cursor()..self.cursor();
        self.scroll = Pixels::ZERO;
        if let Some((handler, text)) = self.leave() {
            window.defer(cx, move |window, cx| handler(&text, window, cx));
        }
        cx.notify();
    }

    const fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected = offset..offset;
        self.reversed = false;
        self.touch(cx);
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
        self.touch(cx);
    }

    fn target(&self, motion: Motion) -> usize {
        let at = self.cursor();
        match motion {
            Motion::Left => previous_boundary(&self.text, at),
            Motion::Right => next_boundary(&self.text, at),
            Motion::WordLeft => word_left(&self.text, at),
            Motion::WordRight => word_right(&self.text, at),
            Motion::Home => 0,
            Motion::End => self.text.len(),
        }
    }

    /// Replaces `range` with `new_text`, puts the caret after it and reports the change.
    fn replace(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(before), Some(after)) =
            (self.text.get(..range.start), self.text.get(range.end..))
        else {
            return;
        };
        self.text = format!("{before}{new_text}{after}").into();
        let caret = range.start + new_text.len();
        self.selected = caret..caret;
        self.reversed = false;
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        self.changed(window, cx);
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handler) = self.handlers.change.clone() {
            let text = self.text.clone();
            // After this update, so the handler may read the field.
            window.defer(cx, move |window, cx| handler(&text, window, cx));
        }
        self.touch(cx);
    }

    fn copy(&self, cx: &App) {
        if let Some(selection) = self
            .text
            .get(self.selected.clone())
            .filter(|s| !s.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(selection.to_owned()));
        }
    }

    /// Applies a key press; `false` when the key is not for the field.
    fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(edit) = edit_for(&event.keystroke, Keys::native()) else {
            return false;
        };
        match edit {
            Edit::Move(motion, Select::Extend) => self.select_to(self.target(motion), cx),
            Edit::Move(motion, Select::Move) => {
                let to = match motion {
                    Motion::Left if !self.selected.is_empty() => self.selected.start,
                    Motion::Right if !self.selected.is_empty() => self.selected.end,
                    Motion::Left
                    | Motion::Right
                    | Motion::WordLeft
                    | Motion::WordRight
                    | Motion::Home
                    | Motion::End => self.target(motion),
                };
                self.move_to(to, cx);
            }
            Edit::Delete(motion) => {
                if self.selected.is_empty() {
                    self.select_to(self.target(motion), cx);
                }
                if !self.selected.is_empty() {
                    self.replace(self.selected.clone(), "", window, cx);
                }
            }
            Edit::SelectAll => self.select_all(cx),
            Edit::Copy => self.copy(cx),
            Edit::Cut => {
                self.copy(cx);
                if !self.selected.is_empty() {
                    self.replace(self.selected.clone(), "", window, cx);
                }
            }
            Edit::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let line = text.replace(['\n', '\r'], " ");
                    self.replace(self.selected.clone(), &line, window, cx);
                }
            }
            Edit::Submit => {
                let Some(handler) = self.handlers.submit.clone() else {
                    return false;
                };
                let text = self.text.clone();
                window.defer(cx, move |window, cx| handler(&text, window, cx));
            }
            Edit::Cancel => {
                let Some(handler) = self.handlers.cancel.clone() else {
                    return false;
                };
                window.defer(cx, move |window, cx| handler(window, cx));
            }
        }
        true
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.bounds, self.layout.as_ref()) else {
            return 0;
        };
        if self.text.is_empty() {
            return 0;
        }
        line.closest_index_for_x(position.x - bounds.left() - self.line_x)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.select_on_focus && !self.focus.is_focused(window) {
            // The first click picks the field up whole; `focused` selects it.
            return;
        }
        // So does the first click on offered text that is still selected.
        if std::mem::take(&mut self.offered) && self.selected == (0..self.text.len()) {
            return;
        }
        let at = self.index_at(event.position);
        match event.click_count {
            1 if event.modifiers.shift => self.select_to(at, cx),
            1 => self.move_to(at, cx),
            2 => {
                self.selected = word_at(&self.text, at);
                self.reversed = false;
                self.touch(cx);
            }
            _ => self.select_all(cx),
        }
        self.selecting = event.click_count == 1;
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        offset_from_utf16(&self.text, range.start)..offset_from_utf16(&self.text, range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        offset_to_utf16(&self.text, range.start)..offset_to_utf16(&self.text, range.end)
    }
}

impl EntityInputHandler for TextInputState {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        self.text.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected),
            reversed: self.reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = self.range_from_utf16(&range_utf16);
        self.reversed = false;
        window.notify_text_selection_changed(&self.focus);
        self.touch(cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.text.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected.clone());
        self.replace(range, &new_text.replace(['\n', '\r'], " "), window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected.clone());
        let start = range.start;
        self.replace(range, new_text, window, cx);
        self.marked = (!new_text.is_empty()).then(|| start..start + new_text.len());
        if let Some(selected) = new_selected_range_utf16 {
            let inserted = new_text.encode_utf16().count();
            let base = offset_to_utf16(&self.text, start);
            self.selected = self.range_from_utf16(
                &(base + selected.start.min(inserted)..base + selected.end.min(inserted)),
            );
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let left = bounds.left() + self.line_x;
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.bounds?.contains(&point).then_some(())?;
        Some(offset_to_utf16(&self.text, self.index_at(point)))
    }
}

/// The text line itself: shaping, selection, caret, and the platform input hook.
struct TextLine {
    state: Entity<TextInputState>,
    placeholder: SharedString,
    placeholder_color: Hsla,
    selection_color: Hsla,
    caret_color: Hsla,
    caret_width: Pixels,
    align: TextAlign,
}

struct LinePaint {
    line: ShapedLine,
    line_x: Pixels,
    scroll: Pixels,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl Element for TextLine {
    type RequestLayoutState = ();
    type PrepaintState = Option<LinePaint>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state = self.state.read(cx);
        let style = window.text_style();
        let empty = state.text.is_empty();
        let (text, color) = if empty {
            (self.placeholder.clone(), self.placeholder_color)
        } else {
            (state.text.clone(), style.color)
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match state.marked.as_ref().filter(|_| !empty) {
            Some(marked) => [
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.end - marked.start,
                    underline: Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: text.len().saturating_sub(marked.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text, font_size, &runs, None);
        let focused = state.focus.is_focused(window);
        let caret_x = if empty {
            Pixels::ZERO
        } else {
            line.x_for_index(state.cursor())
        };
        let text_width = if empty { Pixels::ZERO } else { line.width };
        let scroll = if focused {
            scroll_for_caret(
                state.scroll,
                caret_x,
                text_width,
                bounds.size.width,
                self.caret_width,
            )
        } else {
            Pixels::ZERO
        };
        let slack = bounds.size.width - line.width;
        let line_x = match self.align {
            TextAlign::Center if slack > Pixels::ZERO => slack / 2.0,
            TextAlign::Right if slack > Pixels::ZERO => slack,
            TextAlign::Left | TextAlign::Center | TextAlign::Right => -scroll,
        };
        let left = bounds.left() + line_x;
        let selection = (!state.selected.is_empty() && focused).then(|| {
            fill(
                Bounds::from_corners(
                    point(left + line.x_for_index(state.selected.start), bounds.top()),
                    point(left + line.x_for_index(state.selected.end), bounds.bottom()),
                ),
                self.selection_color,
            )
        });
        let caret = (focused && state.selected.is_empty() && state.caret_shown(cx)).then(|| {
            fill(
                Bounds::new(
                    point(left + caret_x, bounds.top()),
                    size(self.caret_width, bounds.size.height),
                ),
                self.caret_color,
            )
        });
        Some(LinePaint {
            line,
            line_x,
            scroll,
            selection,
            caret,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(paint) = prepaint.take() else {
            return;
        };
        let focus = self.state.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.state.clone()),
            cx,
        );
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = paint.selection {
                window.paint_quad(selection);
            }
            // A line that cannot be painted leaves the field blank for a frame.
            let _unpainted = paint.line.paint(
                point(bounds.left() + paint.line_x, bounds.top()),
                window.line_height(),
                TextAlign::Left,
                None,
                window,
                cx,
            );
            if let Some(caret) = paint.caret {
                window.paint_quad(caret);
            }
        });
        // A drag that selects goes on outside the field.
        window.on_mouse_event({
            let state = self.state.clone();
            move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && state.read(cx).selecting {
                    state.update(cx, |state, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            state.select_to(state.index_at(event.position), cx);
                        } else {
                            state.selecting = false;
                        }
                    });
                }
            }
        });
        window.on_mouse_event({
            let state = self.state.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && state.read(cx).selecting
                {
                    state.update(cx, |state, _| state.selecting = false);
                }
            }
        });
        self.state.update(cx, |state, _| {
            state.layout = Some(paint.line);
            state.bounds = Some(bounds);
            state.line_x = paint.line_x;
            state.scroll = paint.scroll;
        });
    }
}

/// How a text field is framed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Frame {
    /// The boxed field: fill, 1 px border, radius 8.
    #[default]
    Boxed,
    /// Only the text: the field sits inside another control.
    Bare,
}

/// A single-line text field over a [`TextInputState`]. Size it like any element.
#[derive(IntoElement)]
pub(crate) struct TextInput {
    base: Div,
    state: Entity<TextInputState>,
    placeholder: SharedString,
    label: Option<SharedString>,
    leading: Option<Icon>,
    trailing: Vec<AnyElement>,
    size: ControlSize,
    frame: Frame,
    role: TextRole,
    align: TextAlign,
    select_on_focus: bool,
    disabled: bool,
    handlers: Handlers,
}

impl TextInput {
    pub(crate) fn new(state: &Entity<TextInputState>) -> Self {
        Self {
            base: div(),
            state: state.clone(),
            placeholder: SharedString::default(),
            label: None,
            leading: None,
            trailing: Vec::new(),
            size: ControlSize::H32,
            frame: Frame::default(),
            role: TextRole::Control,
            align: TextAlign::Left,
            select_on_focus: false,
            disabled: false,
            handlers: Handlers::default(),
        }
    }

    #[must_use]
    pub(crate) fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// What the field holds, for screen readers; the placeholder is used without one.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    #[must_use]
    pub(crate) const fn leading_icon(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }

    /// Adds an element after the text, inside the frame.
    #[must_use]
    pub(crate) fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }

    /// 32 by default; 36 for the search box of a Simple panel.
    #[must_use]
    pub(crate) const fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// No frame and no padding: the field is part of another control.
    #[must_use]
    pub(crate) const fn bare(mut self) -> Self {
        self.frame = Frame::Bare;
        self
    }

    /// The type role of the text (a mono role for numbers).
    #[must_use]
    pub(crate) const fn text_role(mut self, role: TextRole) -> Self {
        self.role = role;
        self
    }

    #[must_use]
    pub(crate) const fn centered(mut self) -> Self {
        self.align = TextAlign::Center;
        self
    }

    /// Selects the whole text whenever the field gets focus.
    #[must_use]
    pub(crate) const fn select_on_focus(mut self) -> Self {
        self.select_on_focus = true;
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Called with the text after every edit.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.handlers.change = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the text on Enter. Without it Enter goes on to the surroundings.
    #[must_use]
    pub(crate) fn on_submit(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.handlers.submit = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called on Escape. Without it Escape goes on to the surroundings.
    #[must_use]
    pub(crate) fn on_cancel(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.handlers.cancel = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the text when the field loses focus.
    #[must_use]
    pub(crate) fn on_blur(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.handlers.blur = Some(std::rc::Rc::new(handler));
        self
    }
}

impl Styled for TextInput {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (handlers, select_on_focus) = (self.handlers, self.select_on_focus);
        let (focus, text) = self.state.update(cx, |state, _| {
            state.handlers = handlers;
            state.select_on_focus = select_on_focus;
            (state.focus.clone(), state.text.clone())
        });
        let t = cx.theme();
        let focused = focus.is_focused(window);
        let radius = t.radius.control;
        let spec = t.role(self.role);
        let line = TextLine {
            state: self.state.clone(),
            placeholder: self.placeholder.clone(),
            placeholder_color: t.text_muted,
            selection_color: t.accent_tint(Tint::Selection),
            caret_color: t.accent,
            caret_width: t.size.caret,
            align: self.align,
        };
        let id = ElementId::NamedInteger("text-input".into(), self.state.entity_id().as_u64());
        let field = self
            .base
            .id(id)
            .relative()
            .flex()
            .items_center()
            .gap(t.space.s8)
            .text_spec(spec)
            .text_color(t.text)
            .role(Role::TextInput)
            .aria_label(self.label.unwrap_or_else(|| self.placeholder.clone()))
            .aria_value(text)
            .when(!self.placeholder.is_empty(), |field| {
                field.aria_placeholder(self.placeholder)
            })
            .map(|field| match self.frame {
                Frame::Bare => field.size_full(),
                Frame::Boxed => field
                    .h(self.size.height(t))
                    .px(t.space.s10)
                    .rounded(radius)
                    .bg(t.well)
                    .border(t.size.border)
                    .border_color(if focused { t.accent } else { t.border })
                    .when(!focused && !self.disabled, |field| {
                        let hover = t.accent_ramp.s700;
                        field.hover(|s| s.border_color(hover))
                    }),
            })
            .children(
                self.leading
                    .map(|glyph| icon(glyph).size(t.size.icon_md).color(t.neutral.s500)),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().child(line))
            .children(self.trailing);
        if self.disabled {
            return field.opacity(t.disabled_opacity);
        }
        let state = self.state;
        field
            .track_focus(&focus)
            .key_context("TextInput")
            .cursor_text()
            .on_mouse_down(MouseButton::Left, {
                let state = state.clone();
                move |event, window, cx| {
                    state.update(cx, |state, cx| state.mouse_down(event, window, cx));
                }
            })
            // gpui keeps focus when empty space is clicked; a text field must let go of it.
            .on_mouse_down_out({
                let (state, focus) = (state.clone(), focus.clone());
                move |_, window, cx| {
                    // Before the press lands: it may replace the field.
                    if let Some((handler, text)) = state.update(cx, |state, _| state.leave()) {
                        handler(&text, window, cx);
                    }
                    if focus.is_focused(window) {
                        window.blur(cx);
                    }
                }
            })
            .on_key_down(move |event, window, cx| {
                if state.update(cx, |state, cx| state.key_down(event, window, cx)) {
                    cx.stop_propagation();
                }
            })
            .when(self.frame == Frame::Boxed, |field| {
                field.children(focus_ring(&focus, radius, window, cx))
            })
    }
}

/// A text field with a magnifier and a clear button. Escape clears it.
#[derive(IntoElement)]
pub(crate) struct SearchBox {
    base: Div,
    state: Entity<TextInputState>,
    placeholder: SharedString,
    size: ControlSize,
    on_change: Option<Handler<SharedString>>,
    on_submit: Option<Handler<SharedString>>,
}

impl SearchBox {
    pub(crate) fn new(state: &Entity<TextInputState>) -> Self {
        Self {
            base: div(),
            state: state.clone(),
            placeholder: "Search".into(),
            size: ControlSize::H32,
            on_change: None,
            on_submit: None,
        }
    }

    #[must_use]
    pub(crate) fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 32 by default; 36 for the search box of a Simple panel.
    #[must_use]
    pub(crate) const fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// Called with the query after every edit, and with "" when it is cleared.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the query on Enter.
    #[must_use]
    pub(crate) fn on_submit(
        mut self,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_submit = Some(std::rc::Rc::new(handler));
        self
    }
}

impl Styled for SearchBox {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for SearchBox {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let filled = !self.state.read(cx).text.is_empty();
        let clear = {
            let (state, on_change) = (self.state.clone(), self.on_change.clone());
            move |window: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| state.set_text("", cx));
                let focus = state.read(cx).focus.clone();
                window.focus(&focus, cx);
                if let Some(handler) = &on_change {
                    handler(&SharedString::default(), window, cx);
                }
            }
        };
        let mut input = TextInput::new(&self.state);
        input.base = self.base;
        input
            .placeholder(self.placeholder)
            .size(self.size)
            .leading_icon(Icon::MagnifyingGlass)
            .when_some(self.on_change, |input, handler| {
                input.on_change(move |text, window, cx| handler(text, window, cx))
            })
            .when_some(self.on_submit, |input, handler| {
                input.on_submit(move |text, window, cx| handler(text, window, cx))
            })
            .when(filled, |input| {
                let on_escape = clear.clone();
                input.on_cancel(on_escape).trailing(
                    IconButton::new("clear", Icon::X, "Clear")
                        .small()
                        .on_click(move |_, window, cx| clear(window, cx)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::Modifiers;

    use super::*;

    fn key(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: None,
        }
    }

    #[test]
    fn keys_map_to_edits() {
        let (none, ctrl, shift) = (Modifiers::none(), Modifiers::control(), Modifiers::shift());
        let other = |k: &str, m| edit_for(&key(k, m), Keys::Other);
        assert_eq!(
            other("left", none),
            Some(Edit::Move(Motion::Left, Select::Move))
        );
        assert_eq!(
            other("right", shift),
            Some(Edit::Move(Motion::Right, Select::Extend))
        );
        assert_eq!(
            other("left", ctrl),
            Some(Edit::Move(Motion::WordLeft, Select::Move))
        );
        assert_eq!(
            other("home", shift),
            Some(Edit::Move(Motion::Home, Select::Extend))
        );
        assert_eq!(other("backspace", none), Some(Edit::Delete(Motion::Left)));
        assert_eq!(other("delete", ctrl), Some(Edit::Delete(Motion::WordRight)));
        assert_eq!(other("a", ctrl), Some(Edit::SelectAll));
        assert_eq!(other("v", ctrl), Some(Edit::Paste));
        assert_eq!(other("enter", none), Some(Edit::Submit));
        assert_eq!(other("escape", none), Some(Edit::Cancel));
        // Typed characters and Tab are not the field's to handle.
        assert_eq!(other("a", none), None);
        assert_eq!(other("tab", none), None);
        assert_eq!(other("enter", ctrl), None);
        let mac = |k: &str, m| edit_for(&key(k, m), Keys::Mac);
        assert_eq!(
            mac("left", Modifiers::command()),
            Some(Edit::Move(Motion::Home, Select::Move))
        );
        assert_eq!(
            mac("right", Modifiers::alt()),
            Some(Edit::Move(Motion::WordRight, Select::Move))
        );
        assert_eq!(mac("c", Modifiers::command()), Some(Edit::Copy));
        assert_eq!(mac("c", ctrl), None);
    }

    #[test]
    fn boundaries_respect_graphemes_and_words() {
        let text = "HD 650 · e\u{301}vening";
        assert_eq!(previous_boundary(text, 2), 1);
        assert_eq!(next_boundary(text, text.len()), text.len());
        // "e" plus a combining accent is one step.
        let e = text.find('e').unwrap_or(0);
        assert_eq!(next_boundary(text, e), e + 1 + '\u{301}'.len_utf8());
        assert_eq!(word_left(text, 6), 3);
        assert_eq!(word_left(text, 3), 0);
        assert_eq!(word_right(text, 0), 2);
        assert_eq!(word_right(text, 2), 6);
        assert_eq!(word_right(text, text.len()), text.len());
        assert_eq!(word_at(text, 4), 3..6);
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let text = "a𝄞b−c";
        for (index, _) in text.char_indices().chain([(text.len(), ' ')]) {
            assert_eq!(offset_from_utf16(text, offset_to_utf16(text, index)), index);
        }
        assert_eq!(offset_to_utf16(text, text.len()), 6);
        assert_eq!(offset_from_utf16(text, 99), text.len());
    }

    #[test]
    fn the_caret_stays_in_view() {
        let caret = px(1.5);
        let scroll = |scroll: f32, at: f32, text: f32| {
            scroll_for_caret(px(scroll), px(at), px(text), px(100.0), caret)
        };
        // Text that fits never scrolls.
        assert_eq!(scroll(30.0, 50.0, 80.0), px(0.0));
        // The caret at the far end pulls the text left just enough.
        assert_eq!(scroll(0.0, 300.0, 300.0), px(201.5));
        // Moving back inside the view keeps the scroll.
        assert_eq!(scroll(201.5, 250.0, 300.0), px(201.5));
        // Moving left of the view follows the caret.
        assert_eq!(scroll(201.5, 40.0, 300.0), px(40.0));
        // Deleting text never leaves a gap at the right.
        assert_eq!(scroll(201.5, 120.0, 120.0), px(21.5));
    }
}
