//! Modal dialogs and toasts, shown by the one [`DialogLayer`] of the window.

use std::rc::Rc;

use gpui::{
    AnyView, App, ClickEvent, Context, FocusHandle, Global, InteractiveElement, IntoElement,
    KeyDownEvent, KeyUpEvent, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div, prelude::FluentBuilder,
};

use super::popover::dismiss;
use super::{
    Button, ButtonStyle, Callback, FocusNext, FocusPrev, focus_next_within, focus_prev_within,
};
use crate::icons::{Icon, icon};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

/// What a dialog button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Purpose {
    #[default]
    Plain,
    /// Runs on Enter.
    Default,
    /// Runs on Escape.
    Cancel,
}

type Check = Rc<dyn Fn(&App) -> bool>;

/// A button in a dialog's action row. It closes the dialog, then runs its handler.
pub(crate) struct DialogAction {
    label: SharedString,
    style: ButtonStyle,
    purpose: Purpose,
    keep_open: bool,
    tooltip: Option<SharedString>,
    handler: Option<Callback>,
    disabled: Option<Check>,
}

impl DialogAction {
    /// A neutral button.
    pub(crate) fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            style: ButtonStyle::Secondary,
            purpose: Purpose::Plain,
            keep_open: false,
            tooltip: None,
            handler: None,
            disabled: None,
        }
    }

    /// The button Escape stands for.
    pub(crate) fn cancel(label: impl Into<SharedString>) -> Self {
        Self {
            purpose: Purpose::Cancel,
            ..Self::new(label)
        }
    }

    /// The accent button Enter stands for.
    pub(crate) fn confirm(label: impl Into<SharedString>) -> Self {
        Self {
            style: ButtonStyle::Primary,
            purpose: Purpose::Default,
            ..Self::new(label)
        }
    }

    /// A button in the cut colour: delete, overwrite. Enter does not stand for it: it has
    /// to be clicked, or reached with Tab.
    pub(crate) fn destroy(label: impl Into<SharedString>) -> Self {
        Self {
            style: ButtonStyle::Danger,
            ..Self::new(label)
        }
    }

    /// Leaves the dialog open: the handler closes it itself with [`close`] when it is
    /// satisfied (a name that validates, say).
    #[must_use]
    pub(crate) const fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }

    #[must_use]
    pub(crate) fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    #[must_use]
    pub(crate) fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Rc::new(handler));
        self
    }

    /// Does nothing, and looks it, for as long as `check` holds. It is asked on every draw,
    /// so what it reads has to redraw the window when it changes, as an entity does.
    #[must_use]
    pub(crate) fn disabled_when(mut self, check: impl Fn(&App) -> bool + 'static) -> Self {
        self.disabled = Some(Rc::new(check));
        self
    }

    fn is_disabled(&self, cx: &App) -> bool {
        self.disabled.as_ref().is_some_and(|check| check(cx))
    }
}

/// A modal dialog: title, a message, optional content of your own, and an action row.
///
/// Escape runs the cancel action (or just closes), Enter runs the confirm action if there
/// is one, Tab stays inside the dialog.
pub(crate) struct Dialog {
    title: SharedString,
    message: Option<SharedString>,
    content: Option<AnyView>,
    actions: Vec<DialogAction>,
    /// At 100 % zoom from [`DialogLayer::push`] on: the zoom may change while it is open.
    width: Option<Pixels>,
}

impl Dialog {
    pub(crate) fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: None,
            content: None,
            actions: Vec::new(),
            width: None,
        }
    }

    /// Explanatory text under the title.
    #[must_use]
    pub(crate) fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// A view of your own between the message and the actions.
    #[must_use]
    pub(crate) fn content(mut self, content: impl Into<AnyView>) -> Self {
        self.content = Some(content.into());
        self
    }

    /// Adds a button; they are laid out left to right, at the right of the dialog.
    #[must_use]
    pub(crate) fn action(mut self, action: DialogAction) -> Self {
        self.actions.push(action);
        self
    }

    /// Wider or narrower than the usual 420.
    #[must_use]
    pub(crate) const fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }
}

struct Open {
    dialog: Dialog,
    /// The card, a marker after its content, and the action row.
    focus: FocusHandle,
    end: FocusHandle,
    actions: FocusHandle,
    return_focus: Option<FocusHandle>,
}

/// What a toast reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ToastTone {
    #[default]
    Info,
    Success,
    Warn,
    Error,
}

struct Toast {
    id: u64,
    message: SharedString,
    tone: ToastTone,
    /// Dropping it cancels the dismissal.
    _dismiss: Task<()>,
}

/// The Enter key, followed through the whole window: X11 reports a repeat of a held key
/// as one more press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum EnterKey {
    #[default]
    Up,
    Pressed,
    Repeating,
}

/// The window's dialog stack and toasts.
///
/// The shell creates one with `cx.new(DialogLayer::new)` and adds it as the last child of
/// its `relative()` root, which also passes on [`key_pressed`] and [`key_released`]. Pages
/// use [`open`], [`close`] and [`toast`].
pub(crate) struct DialogLayer {
    dialogs: Vec<Open>,
    enter: EnterKey,
    toasts: Vec<Toast>,
    next_toast: u64,
}

struct Layer(WeakEntity<DialogLayer>);

impl Global for Layer {}

fn layer(cx: &App) -> Option<gpui::Entity<DialogLayer>> {
    cx.try_global::<Layer>()?.0.upgrade()
}

/// Shows `dialog` above everything, on top of any dialog already open. Focus starts on
/// the dialog itself; to start in a text field of your content, focus that field after
/// this call.
pub(crate) fn open(dialog: Dialog, window: &mut Window, cx: &mut App) {
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, cx| layer.push(dialog, window, cx));
    }
}

/// Closes the top dialog without running any of its actions.
pub(crate) fn close(window: &mut Window, cx: &mut App) {
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, cx| layer.pop(window, cx));
    }
}

/// Shows a short message at the bottom right for a few seconds.
pub(crate) fn toast(message: impl Into<SharedString>, tone: ToastTone, cx: &mut App) {
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, cx| layer.add_toast(message.into(), tone, cx));
    }
}

/// Takes away the errors still on screen: something newer replaced them.
pub(crate) fn clear_error_toasts(cx: &mut App) {
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, cx| {
            layer.toasts.retain(|toast| toast.tone != ToastTone::Error);
            cx.notify();
        });
    }
}

/// For `capture_key_down` of the window's root.
pub(crate) fn key_pressed(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if event.keystroke.key != "enter" {
        return;
    }
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, _| {
            layer.enter = match layer.enter {
                EnterKey::Up => EnterKey::Pressed,
                EnterKey::Pressed | EnterKey::Repeating => EnterKey::Repeating,
            };
        });
    }
}

/// For `capture_key_up` of the window's root.
pub(crate) fn key_released(event: &KeyUpEvent, _: &mut Window, cx: &mut App) {
    if event.keystroke.key != "enter" {
        return;
    }
    if let Some(layer) = layer(cx) {
        layer.update(cx, |layer, _| layer.enter = EnterKey::Up);
    }
}

impl DialogLayer {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        cx.set_global(Layer(this));
        Self {
            dialogs: Vec::new(),
            enter: EnterKey::default(),
            toasts: Vec::new(),
            next_toast: 0,
        }
    }

    /// How many dialogs are stacked up.
    pub(crate) const fn open_dialogs(&self) -> usize {
        self.dialogs.len()
    }

    /// Keeps the keyboard in the top dialog. Whether there is one.
    pub(crate) fn focus_top(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(top) = self.dialogs.last() else {
            return false;
        };
        if !top.focus.contains_focused(window, cx) {
            window.focus(&top.focus, cx);
        }
        true
    }

    #[cfg(test)]
    pub(crate) const fn toasts(&self) -> usize {
        self.toasts.len()
    }

    fn push(&mut self, mut dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        dismiss(window, cx);
        let scale = cx.theme().scale;
        dialog.width = dialog.width.map(|width| width / scale);
        let focus = cx.focus_handle();
        let return_focus = window.focused(cx);
        window.focus(&focus, cx);
        self.dialogs.push(Open {
            dialog,
            focus,
            end: cx.focus_handle(),
            actions: cx.focus_handle(),
            return_focus,
        });
        cx.notify();
    }

    fn pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dismiss(window, cx);
        if let Some(open) = self.dialogs.pop() {
            match open.return_focus {
                Some(back) => window.focus(&back, cx),
                None => window.blur(cx),
            }
            cx.notify();
        }
    }

    /// Runs the action `index` of the top dialog: closes first, then calls its handler
    /// once this layer is free again (the handler may open another dialog).
    fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self
            .dialogs
            .last()
            .and_then(|open| open.dialog.actions.get(index))
        else {
            return;
        };
        if action.is_disabled(cx) {
            return;
        }
        let (handler, keep_open) = (action.handler.clone(), action.keep_open);
        if !keep_open {
            self.pop(window, cx);
        }
        if let Some(handler) = handler {
            window.defer(cx, move |window, cx| handler(window, cx));
        }
    }

    fn run_purpose(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.dialogs.last().and_then(|open| {
            open.dialog
                .actions
                .iter()
                .position(|action| action.purpose == purpose)
        });
        match (index, purpose) {
            (Some(index), _) => self.run(index, window, cx),
            (None, Purpose::Cancel) => self.pop(window, cx),
            (None, Purpose::Default | Purpose::Plain) => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let on_a_button = self
            .dialogs
            .last()
            .is_some_and(|open| open.actions.contains_focused(window, cx));
        match event.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                self.run_purpose(Purpose::Cancel, window, cx);
            }
            // A focused button answers Enter itself.
            "enter" if !on_a_button => {
                cx.stop_propagation();
                // A repeat may come from the press that opened this dialog.
                if !event.is_held && self.enter != EnterKey::Repeating {
                    self.run_purpose(Purpose::Default, window, cx);
                }
            }
            _ => {}
        }
    }

    fn add_toast(&mut self, message: SharedString, tone: ToastTone, cx: &mut Context<Self>) {
        let id = self.next_toast;
        self.next_toast += 1;
        let lifetime = cx.theme().motion.toast;
        let dismiss = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(lifetime).await;
            // The layer is gone when its window closed first.
            let _gone = this.update(cx, |this, cx| this.remove_toast(id, cx));
        });
        self.toasts.push(Toast {
            id,
            message,
            tone,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    fn remove_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        cx.notify();
    }

    fn render_dialog(
        level: usize,
        open: &Open,
        top: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let dialog = &open.dialog;
        let actions = dialog.actions.iter().enumerate().map(|(index, action)| {
            Button::new(("action", index), action.label.clone())
                .style(action.style)
                .size(ControlSize::H32)
                .when_some(action.tooltip.clone(), Button::tooltip)
                .when(action.is_disabled(cx), Button::disabled)
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    // The rest of a double click was not meant for the dialog that is in
                    // front by now.
                    if event.click_count() < 2 {
                        this.run(index, window, cx);
                    }
                }))
        });
        let actions = (!dialog.actions.is_empty()).then(|| {
            div()
                .track_focus(&open.actions)
                .flex()
                .flex_none()
                .justify_end()
                .gap(t.space.s8)
                .pt(t.space.s16)
                .children(actions)
        });
        let (focus, end) = (open.focus.clone(), open.end.clone());
        let card = div()
            .id("card")
            .track_focus(&open.focus)
            .flex()
            .flex_col()
            .w(dialog
                .width
                .map_or(t.size.dialog_w, |width| t.scaled(width)))
            .max_w_full()
            .max_h_full()
            .p(t.space.s16)
            .bg(t.popover)
            .border(t.size.border)
            .border_color(t.border_strong)
            .rounded(t.radius.dialog)
            .shadow(t.shadow_dialog())
            .role(Role::Dialog)
            .aria_label(dialog.title.clone())
            .when(top, |card| {
                card.on_key_down(cx.listener(Self::key_down))
                    .on_action({
                        let focus = focus.clone();
                        move |_: &FocusNext, window, cx| {
                            if !focus_next_within(&focus, window, cx) {
                                window.focus(&focus, cx);
                            }
                        }
                    })
                    .on_action(move |_: &FocusPrev, window, cx| {
                        if !focus_prev_within(&focus, &end, window, cx) {
                            window.focus(&focus, cx);
                        }
                    })
            })
            .child(
                div()
                    .flex_none()
                    .text_spec(t.role(TextRole::DialogTitle))
                    .child(dialog.title.clone()),
            )
            .children(dialog.message.clone().map(|message| {
                div()
                    .flex_none()
                    .pt(t.space.s6)
                    .text_spec(t.role(TextRole::Body))
                    .child(message)
            }))
            .children(dialog.content.clone().map(|content| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .pt(t.space.s12)
                    .child(content)
            }))
            .children(actions)
            .child(div().track_focus(&open.end));
        let card_focus = open.focus.clone();
        div()
            .id(("dialog", level))
            .occlude()
            // A press that focuses nothing in the dialog still keeps the keyboard in it.
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                if !card_focus.contains_focused(window, cx) {
                    window.focus(&card_focus, cx);
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(t.space.page)
            .bg(t.scrim)
            .child(card)
    }

    fn render_toast(toast: &Toast, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let (glyph, color) = match toast.tone {
            ToastTone::Info => (Icon::Info, t.accent),
            ToastTone::Success => (Icon::CheckCircle, t.boost),
            ToastTone::Warn => (Icon::Warning, t.warn),
            ToastTone::Error => (Icon::XCircle, t.cut),
        };
        let id = toast.id;
        div()
            .id(("toast", usize::try_from(id).unwrap_or_default()))
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .w(t.size.toast_w)
            .px(t.space.s12)
            .py(t.space.s8)
            .bg(t.popover)
            .border(t.size.border)
            .border_color(t.border_strong)
            .rounded(t.radius.control)
            .shadow(t.shadow_popover())
            .text_spec(t.role(TextRole::Body))
            .text_color(t.text)
            .cursor_pointer()
            .role(Role::Status)
            .aria_label(toast.message.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.remove_toast(id, cx)))
            .child(icon(glyph).size(t.size.icon_md).color(color))
            .child(div().flex_1().min_w_0().child(toast.message.clone()))
    }
}

impl Render for DialogLayer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let last = self.dialogs.len().saturating_sub(1);
        let dialogs = self
            .dialogs
            .iter()
            .enumerate()
            .map(|(level, open)| {
                Self::render_dialog(level, open, level == last, cx).into_any_element()
            })
            .collect::<Vec<_>>();
        let toasts = self
            .toasts
            .iter()
            .map(|toast| Self::render_toast(toast, cx).into_any_element())
            .collect::<Vec<_>>();
        let t = cx.theme();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(dialogs)
            .when(!toasts.is_empty(), |layer| {
                layer.child(
                    div()
                        .debug_selector(|| "toasts".into())
                        .absolute()
                        .right(t.space.page)
                        // Clear of the status bar, which shows the latest message.
                        .bottom(t.height.status + t.space.s12)
                        .flex()
                        .flex_col()
                        .gap(t.space.s8)
                        .children(toasts),
                )
            })
    }
}
