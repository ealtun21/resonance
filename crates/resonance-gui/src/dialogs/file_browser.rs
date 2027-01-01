//! The file browser: pick a preset, an impulse response or a curve file, or a place to
//! export to. The model has the listing, the preview and the outcome; this is its view.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, IntoElement,
    KeyDownEvent, Render, Role, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*,
};

use crate::app::AppHandle;
use crate::curve::{CurvePoint, ViewRange};
use crate::dialogs::confirm;
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Button, ButtonStyle, Dialog, EmptyState, IconButton, MiniPlot, PlotFill, ScrollArea,
    SearchBox, Series, Spinner, TextInput, TextInputState, VirtualList, dialog,
};
use crate::model::browser::{Browser, Choice, FileDialog, Item, ItemKind, Purpose, home_dir};
use crate::model::event::Changes;
use crate::model::labels::plural_s;
use crate::model::library::{Accept, Action};
use crate::model::profiles::{NameError, ProfileName};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// Rows Page Up and Page Down move by.
const PAGE_ROWS: isize = 10;

/// Open the file browser for `purpose`. The picked file goes where the purpose says.
pub(crate) fn open(app: &AppHandle, purpose: Purpose, window: &mut Window, cx: &mut App) {
    app.update(cx, |session| session.model.open_dialog(purpose.clone()));
    show(app, purpose, window, cx);
}

/// The dialog on a model whose file dialog is already open.
fn show(app: &AppHandle, purpose: Purpose, window: &mut Window, cx: &mut App) {
    let title = purpose.title();
    let width = cx.theme().size.file_dialog_w;
    let content = cx.new(|cx| FileBrowser::new(app.clone(), purpose, window, cx));
    let dialog = Dialog::new(title).width(width).content(content.clone());
    dialog::open(dialog, window, cx);
    content.update(cx, |browser, cx| browser.focus_first(window, cx));
}

/// The folder the side button jumps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Library {
    Presets,
    Curves,
}

impl Library {
    const fn of(purpose: &Purpose) -> Self {
        match purpose {
            Purpose::LoadPreset | Purpose::LoadProfile | Purpose::LoadIr | Purpose::Export(_) => {
                Self::Presets
            }
            Purpose::LoadMeasurement | Purpose::ImportTarget => Self::Curves,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Presets => "Library",
            Self::Curves => "Curves",
        }
    }

    const fn tooltip(self) -> &'static str {
        match self {
            Self::Presets => "Resonance preset library",
            Self::Curves => "Go to the Resonance curves folder",
        }
    }
}

/// The files a folder can hold for this purpose, for the empty state.
const fn wanted_files(purpose: &Purpose) -> &'static str {
    match purpose {
        Purpose::LoadPreset => "No .fac, .txt or .toml files in this folder.",
        Purpose::LoadProfile => "No .toml files in this folder.",
        Purpose::LoadIr => "No .wav files in this folder.",
        Purpose::LoadMeasurement | Purpose::ImportTarget | Purpose::Export(_) => {
            "This folder has no files yet."
        }
    }
}

/// What kind of file a row is, by its extension.
fn kind_hint(item: &Item) -> Option<&'static str> {
    if item.kind != ItemKind::File {
        return None;
    }
    let ext = item.path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "fac" => "FxSound",
        "toml" => "profile",
        "txt" => "text",
        "csv" => "table",
        "wav" => "impulse",
        _ => return None,
    })
}

pub(crate) struct FileBrowser {
    app: AppHandle,
    purpose: Purpose,
    /// The list has it while the arrow keys are not in a field.
    list_focus: FocusHandle,
    path: Entity<TextInputState>,
    search: Entity<TextInputState>,
    name: Entity<TextInputState>,
    scroll: UniformListScrollHandle,
    /// What the fields were last filled from, to notice when the model moves on.
    cwd: PathBuf,
    _changes: Subscription,
}

impl FileBrowser {
    pub(crate) fn new(
        app: AppHandle,
        purpose: Purpose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // However the dialog went away, the model must not keep listing for it.
        cx.on_release(|this, cx| {
            if this.app.model(cx).dialog().is_some() {
                this.app.update(cx, |session| session.model.close_dialog());
            }
        })
        .detach();
        let changes = app.subscribe_in(window, cx, |this, changes, window, cx| {
            if changes.contains(Changes::FILES) {
                this.follow_model(window, cx);
            }
        });
        let (cwd, filename) = app
            .model(cx)
            .dialog()
            .map_or_default(|dialog| (dialog.browser.cwd().to_owned(), dialog.filename.clone()));
        let shown = shown_path(&cwd);
        Self {
            app,
            purpose,
            list_focus: cx.focus_handle().tab_stop(true),
            path: cx.new(|cx| TextInputState::new(window, cx).with_text(shown)),
            search: cx.new(|cx| TextInputState::new(window, cx)),
            name: cx.new(|cx| TextInputState::new(window, cx).with_text(filename)),
            scroll: UniformListScrollHandle::new(),
            cwd,
            _changes: changes,
        }
    }

    /// The name when there is one to type, the list otherwise.
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.purpose.is_save() {
            self.name.update(cx, |name, cx| {
                name.focus(window, cx);
                name.select_all(cx);
            });
        } else {
            window.focus(&self.list_focus, cx);
        }
    }

    fn follow_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.app.model(cx).dialog() else {
            // The model is done with it. Closing needs the dialog layer to be free.
            window.defer(cx, dialog::close);
            return;
        };
        let cwd = dialog.browser.cwd().to_owned();
        let search = SharedString::from(dialog.browser.search().to_owned());
        let filename = SharedString::from(dialog.filename.clone());
        let moved = self.cwd != cwd;
        // A typed path that led nowhere gives way to the folder on screen.
        let rejected = dialog.browser.error().is_some()
            && !self.path.read(cx).focus_handle().is_focused(window);
        if moved || rejected {
            refill(&self.path, &shown_path(&cwd).into(), cx);
        }
        if moved {
            self.cwd = cwd;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        refill(&self.search, &search, cx);
        refill(&self.name, &filename, cx);
        cx.notify();
    }

    fn browser<'a>(&self, cx: &'a App) -> Option<&'a Browser> {
        Some(&self.app.model(cx).dialog()?.browser)
    }

    /// Change the model's dialog and show the result.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut FileDialog)) {
        self.app.update(cx, |session| {
            if let Some(dialog) = session.model.dialog_mut() {
                change(dialog);
            }
        });
        if let Some(dialog) = self.app.model(cx).dialog() {
            let filename = SharedString::from(dialog.filename.clone());
            refill(&self.name, &filename, cx);
        }
        cx.notify();
    }

    fn filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.change(cx, |dialog| {
            let browser = &mut dialog.browser;
            browser.set_search(text);
            // Enter should take the first match, not the way up.
            let first = browser.entries().first().map(|item| item.kind);
            if !text.is_empty() && first == Some(ItemKind::Parent) {
                browser.select(1);
            }
        });
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.change(cx, |dialog| dialog.browser.move_cursor(delta));
        if let Some(cursor) = self.browser(cx).map(Browser::cursor) {
            self.scroll.scroll_to_item(cursor, ScrollStrategy::Nearest);
        }
    }

    fn row_clicked(
        &mut self,
        index: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.list_focus, cx);
        if event.click_count() >= 2 {
            self.activate(index, window, cx);
        } else {
            self.change(cx, |dialog| dialog.select(index));
        }
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let action = self
            .app
            .update(cx, |session| session.model.activate_dialog_row(index));
        self.follow_up(action, window, cx);
    }

    fn accept(&mut self, accept: Accept, window: &mut Window, cx: &mut Context<Self>) {
        let action = self
            .app
            .update(cx, |session| session.model.accept_dialog(accept));
        self.follow_up(action, window, cx);
    }

    fn follow_up(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.clone();
        window.defer(cx, move |window, cx| {
            confirm::resolve(&app, action, window, cx);
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |session| session.model.close_dialog());
    }

    /// Backspace in an empty filter goes up, as it does on the list. Runs before the
    /// field, which would swallow the key.
    fn key_captured(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.search.read(cx);
        if event.keystroke.key == "backspace"
            && !event.keystroke.modifiers.modified()
            && !event.is_held
            && search.text().is_empty()
            && search.focus_handle().is_focused(window)
        {
            cx.stop_propagation();
            self.change(cx, |dialog| dialog.browser.go_to_parent());
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let on_list = self.list_focus.is_focused(window);
        let on_search = self.search.read(cx).focus_handle().is_focused(window);
        let on_name = self.name.read(cx).focus_handle().is_focused(window);
        match key.key.as_str() {
            "escape" => self.cancel(cx),
            "up" => self.move_cursor(-1, cx),
            "down" => self.move_cursor(1, cx),
            "pageup" => self.move_cursor(-PAGE_ROWS, cx),
            "pagedown" => self.move_cursor(PAGE_ROWS, cx),
            "home" => self.move_cursor(isize::MIN, cx),
            "end" => self.move_cursor(isize::MAX, cx),
            // A held key must not run through folder after folder.
            "enter" if event.is_held => {}
            "enter" if on_name => self.accept(Accept::Key, window, cx),
            "enter" if on_list || on_search => self.enter_row(window, cx),
            "backspace" if on_list && !event.is_held => {
                self.change(cx, |dialog| dialog.browser.go_to_parent());
            }
            _ if on_list => {
                let typed = key
                    .key_char
                    .as_deref()
                    .filter(|text| !text.trim().is_empty() && !text.chars().any(char::is_control));
                let Some(typed) = typed else { return };
                self.start_filter(typed, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Enter on the highlighted row: open the folder, or use the file.
    fn enter_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = self.browser(cx) else {
            return;
        };
        let (cursor, kind) = (browser.cursor(), browser.selected().map(|item| item.kind));
        match kind {
            Some(ItemKind::File) if self.purpose.is_save() => {
                self.change(cx, |dialog| dialog.select(cursor));
                self.accept(Accept::Key, window, cx);
            }
            Some(ItemKind::File | ItemKind::Folder | ItemKind::Parent) => {
                self.activate(cursor, window, cx);
            }
            None => {}
        }
    }

    /// Typing on the list filters it.
    fn start_filter(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{}{typed}", self.search.read(cx).text());
        self.search.update(cx, |search, cx| {
            search.set_text(text.clone(), cx);
            search.focus(window, cx);
        });
        self.filter(&text, cx);
    }

    // ── Rendering ────────────────────────────────────────────────────────────

    /// The path field. At rest a long folder shows its end, which the field cannot do.
    fn render_path(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let field = TextInput::new(&self.path)
            .w_full()
            .size(ControlSize::H32)
            .label("Folder path")
            .placeholder("Type a path and press Enter")
            .select_on_focus()
            .on_submit(cx.listener(|this, text: &SharedString, window, cx| {
                window.focus(&this.list_focus, cx);
                this.change(cx, |dialog| dialog.browser.go_to_typed(text));
            }))
            .on_cancel({
                let this = cx.weak_entity();
                move |window, cx| {
                    // Gone means the dialog closed in between.
                    let _gone = this.update(cx, |this, cx| this.reset_path(window, cx));
                }
            });
        let path = self.path.read(cx);
        let resting = (!path.focus_handle().is_focused(window)).then(|| {
            // Over the field's own text; it takes no clicks, so they reach the field.
            div()
                .absolute()
                .top(t.size.border)
                .bottom(t.size.border)
                .left(t.space.s10 + t.size.border)
                .right(t.space.s10 + t.size.border)
                .flex()
                .items_center()
                .bg(t.well)
                .child(
                    div()
                        .w_full()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .text_spec(t.role(TextRole::Control))
                        .text_color(t.text)
                        .child(path.text()),
                )
        });
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(field)
            .children(resting)
    }

    fn render_places(
        &self,
        browser: &Browser,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let library = Library::of(&self.purpose);
        let at_root = browser.cwd().parent().is_none();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s6)
            .child(
                IconButton::new("up", Icon::ArrowUp, "Up to parent folder")
                    .bordered()
                    .when(at_root, IconButton::disabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change(cx, |dialog| dialog.browser.go_to_parent());
                    })),
            )
            .child(
                IconButton::new("home", Icon::House, "Home folder")
                    .bordered()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change(cx, |dialog| dialog.browser.go_home());
                    })),
            )
            .child(
                Button::new("library", library.label())
                    .icon(Icon::Bookmarks)
                    .tooltip(library.tooltip())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |dialog| match library {
                            Library::Presets => dialog.browser.go_to_library(),
                            Library::Curves => dialog.browser.go_to_curves(),
                        });
                    })),
            )
            .child(self.render_path(window, cx))
    }

    fn reset_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = shown_path(&self.cwd);
        self.path.update(cx, |path, cx| path.set_text(shown, cx));
        window.focus(&self.list_focus, cx);
    }

    fn render_filter(&self, browser: &Browser, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let shown = browser
            .entries()
            .iter()
            .filter(|item| item.kind != ItemKind::Parent)
            .count();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s10)
            .child(
                SearchBox::new(&self.search)
                    .flex_1()
                    .min_w_0()
                    .size(ControlSize::H32)
                    .placeholder("Filter by name")
                    .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                        this.filter(text, cx);
                    })),
            )
            .children(browser.is_loading().then(Spinner::new))
            .child(
                div()
                    .flex_none()
                    .text_spec(t.role(TextRole::Caption))
                    .child(format!("{shown} item{}", plural_s(shown))),
            )
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(browser) = self.browser(cx) else {
            return Vec::new();
        };
        let cursor = browser.cursor();
        let rows: Vec<(usize, Item)> = range
            .filter_map(|index| Some((index, browser.entries().get(index)?.clone())))
            .collect();
        rows.into_iter()
            .map(|(index, item)| Self::render_row(index, item, index == cursor, cx))
            .collect()
    }

    fn render_row(index: usize, item: Item, current: bool, cx: &Context<Self>) -> AnyElement {
        let t = cx.theme();
        let glyph = match item.kind {
            ItemKind::Parent => Icon::ArrowUp,
            ItemKind::Folder => Icon::Folder,
            ItemKind::File => Icon::File,
        };
        let hint = kind_hint(&item);
        let fill = t.accent_tint(Tint::Hover);
        let row = div()
            .id(("file", index))
            .relative()
            .w_full()
            .h(t.height.menu_row)
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s10)
            .px(t.space.s12)
            .cursor_pointer()
            .hover(|s| s.bg(fill))
            .role(Role::ListItem)
            .aria_label(item.name.clone())
            .aria_selected(current)
            .when(current, |row| {
                row.bg(t.accent_tint(Tint::Pressed)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(t.size.rail_mark)
                        .bg(t.accent),
                )
            })
            .child(icon(glyph).size(t.size.icon_md).color(match item.kind {
                ItemKind::Folder => t.accent,
                ItemKind::Parent | ItemKind::File => t.neutral.s500,
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_spec(t.role(TextRole::Control))
                    .text_color(t.text)
                    .child(item.name),
            )
            .children(hint.map(|hint| {
                div()
                    .flex_none()
                    .text_spec(t.role(TextRole::Caption))
                    .child(hint)
            }))
            .on_click(cx.listener(move |this, event, window, cx| {
                this.row_clicked(index, event, window, cx);
            }));
        kit::with_tooltip(row, Some(item.path.display().to_string().into()), cx).into_any_element()
    }

    fn render_list(
        &self,
        browser: &Browser,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = browser.entries().len();
        let has_items = browser
            .entries()
            .iter()
            .any(|item| item.kind != ItemKind::Parent);
        let empty = (!has_items).then(|| {
            if browser.is_loading() {
                return Spinner::new().into_any_element();
            }
            if browser.search().is_empty() {
                EmptyState::new(Icon::FolderOpen, "Nothing here")
                    .hint(wanted_files(&self.purpose))
                    .into_any_element()
            } else {
                EmptyState::new(Icon::Funnel, "No match")
                    .hint(format!(
                        "No name contains \u{201c}{}\u{201d}.",
                        browser.search()
                    ))
                    .into_any_element()
            }
        });
        let t = cx.theme().clone();
        div()
            .id("files")
            .debug_selector(|| "file-list".into())
            .track_focus(&self.list_focus)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .py(t.space.s4)
            .bg(t.well)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.control)
            .children(kit::focus_ring(
                &self.list_focus,
                t.radius.control,
                window,
                cx,
            ))
            .child(
                VirtualList::new("rows", count, cx.processor(Self::render_rows))
                    .track(&self.scroll)
                    .map(|list| {
                        if has_items {
                            list.flex_1().min_h_0()
                        } else {
                            list.h(t.height.menu_row).flex_none()
                        }
                    }),
            )
            .children(empty.map(|empty| {
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(empty)
            }))
    }

    fn render_preview(&self, browser: &Browser, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let pane = div()
            .debug_selector(|| "file-preview".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(t.size.file_preview_w)
            .bg(t.well)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.control);
        let file = browser
            .selected()
            .filter(|item| item.kind == ItemKind::File);
        let lines = browser.preview().iter().map(|line| {
            div()
                .min_h(t.space.s8)
                .text_spec(t.role(TextRole::MonoSmall))
                .child(line.clone())
        });
        // A folder, the way up and an empty list have their own line.
        if file.is_none() && !browser.preview().is_empty() {
            return pane.p(t.space.s12).children(lines);
        }
        let Some(file) = file else {
            let hint = match self.purpose {
                Purpose::LoadIr => "select a .wav to preview",
                _ => "select a file to preview",
            };
            return pane
                .items_center()
                .justify_center()
                .child(EmptyState::new(Icon::File, "Preview").hint(hint));
        };
        let curve = browser.preview_curve();
        pane.child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(t.space.s8)
                .p(t.space.s12)
                .border_b(t.size.border)
                .border_color(t.border)
                .child(
                    div()
                        .truncate()
                        .text_spec(t.role(TextRole::RowTitle))
                        .child(file.name.clone()),
                )
                .children((!curve.is_empty()).then(|| {
                    MiniPlot::new("curve")
                        .h(t.size.file_plot_h)
                        .series(
                            Series::new(unit_points(curve))
                                .fill(PlotFill::ToZero, t.accent_tint(Tint::CurveFill)),
                        )
                        .label(format!("Response of {}", file.name))
                })),
        )
        .child(
            ScrollArea::new("facts").flex_1().min_h_0().child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s4)
                    .p(t.space.s12)
                    .children(lines),
            ),
        )
    }

    fn render_name(&self, choice: &Choice, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let (note, color) = match choice {
            Choice::Overwrite(_) => (
                "A file with this name exists and will be replaced".to_owned(),
                t.cut,
            ),
            Choice::Save(path) => (format!("→ {}", shown_path(path)), t.text_muted),
            Choice::Nothing if self.browser(cx).is_some_and(Browser::is_loading) => {
                ("Reading the folder…".to_owned(), t.text_muted)
            }
            Choice::Nothing | Choice::Load(_) => {
                match ProfileName::parse(&self.name.read(cx).text()) {
                    Err(e @ NameError::TooLong) => (e.to_string(), t.cut),
                    Ok(_) | Err(NameError::Empty) => ("Type a name".to_owned(), t.text_muted),
                }
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(t.space.s6)
            .child(
                TextInput::new(&self.name)
                    .label("File name")
                    .placeholder("Profile name")
                    .leading_icon(Icon::FloppyDisk)
                    .trailing(
                        div()
                            .flex_none()
                            .text_spec(t.role(TextRole::MonoSmall))
                            .child(Purpose::SAVE_SUFFIX),
                    )
                    .on_change(cx.listener(|this, text: &SharedString, _, cx| {
                        this.change(cx, |dialog| dialog.filename = text.to_string());
                    })),
            )
            .child(
                // A long path loses its start: the end says what will be written.
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_spec(t.role(TextRole::Caption))
                    .text_color(color)
                    .child(note),
            )
    }

    fn render_actions(
        &self,
        choice: &Choice,
        error: Option<&str>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let (label, style) = match choice {
            Choice::Overwrite(_) => ("Overwrite", ButtonStyle::Danger),
            Choice::Save(_) => ("Save", ButtonStyle::Primary),
            Choice::Nothing if self.purpose.is_save() => ("Save", ButtonStyle::Primary),
            Choice::Nothing | Choice::Load(_) => ("Load", ButtonStyle::Primary),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .pt(t.space.s4)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(t.space.s6)
                    .text_spec(t.role(TextRole::Help))
                    .text_color(t.cut)
                    .children(
                        error
                            .map(|error| {
                                [
                                    icon(Icon::Warning).into_any_element(),
                                    div()
                                        .debug_selector(|| "file-problem".into())
                                        .truncate()
                                        .child(error.to_owned())
                                        .into_any_element(),
                                ]
                            })
                            .into_iter()
                            .flatten(),
                    ),
            )
            .child(
                Button::new("cancel", "Cancel")
                    .size(ControlSize::H32)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .child(
                div().debug_selector(|| "file-accept".into()).child(
                    Button::new("accept", label)
                        .style(style)
                        .size(ControlSize::H32)
                        .when(*choice == Choice::Nothing, Button::disabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.accept(Accept::Button, window, cx);
                        })),
                ),
            )
    }
}

/// A folder as the path field shows it: `~` for the home folder, which it also accepts.
fn shown_path(dir: &Path) -> String {
    match dir.strip_prefix(home_dir()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.display().to_string(),
    }
}

/// Put what the model has into a field, unless it is there already.
fn refill(field: &Entity<TextInputState>, text: &SharedString, cx: &mut App) {
    if field.read(cx).text() != *text {
        field.update(cx, |field, cx| field.set_text(text.clone(), cx));
    }
}

/// Curve points with the frequency axis as 0 to 1.
pub(crate) fn unit_points(curve: &[CurvePoint]) -> impl Iterator<Item = (f32, f32)> {
    let (low, span) = (ViewRange::FULL.lo(), ViewRange::FULL.span());
    curve
        .iter()
        .map(move |(log_hz, db)| (((log_hz - low) / span) as f32, *db as f32))
}

impl Render for FileBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let root = div()
            .debug_selector(|| "dialog-file-browser".into())
            .flex()
            .flex_col()
            .gap(t.space.s10)
            .h(t.size.file_dialog_h)
            .min_h_0()
            .flex_shrink_1()
            .capture_key_down(cx.listener(Self::key_captured))
            .on_key_down(cx.listener(Self::key_down));
        let cx: &Context<Self> = cx;
        let Some(dialog) = self.app.model(cx).dialog() else {
            return root;
        };
        let (browser, choice) = (&dialog.browser, dialog.choice());
        root.child(self.render_places(browser, window, cx))
            .child(self.render_filter(browser, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(t.space.s10)
                    .child(self.render_list(browser, window, cx))
                    .children(
                        self.purpose
                            .has_preview()
                            .then(|| self.render_preview(browser, cx)),
                    ),
            )
            .children(
                self.purpose
                    .is_save()
                    .then(|| self.render_name(&choice, cx)),
            )
            .child(self.render_actions(&choice, browser.error(), cx))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::model::browser::ExportSource;
    use crate::model::session::Session;
    use crate::pages::setup::Setup;
    use crate::testing;

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Rock")).unwrap();
        fs::write(dir.path().join("Rock").join("in.txt"), "Preamp: -3 dB\n").unwrap();
        fs::write(
            dir.path().join("bass.txt"),
            "Preamp: -3 dB\nFilter 1: ON PK Fc 60 Hz Gain 5 dB Q 1.0\n",
        )
        .unwrap();
        fs::write(dir.path().join("treble.toml"), "preamp_db = -1.0\n").unwrap();
        dir
    }

    fn show_on<'a>(
        cx: &'a mut TestAppContext,
        purpose: &Purpose,
        dir: &Path,
    ) -> (AppHandle, &'a mut VisualTestContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        cx.update(|window, cx| {
            app.update(cx, |session| session.open_files_at(purpose.clone(), dir));
            show(&app, purpose.clone(), window, cx);
        });
        cx.run_until_parked();
        (app, cx)
    }

    fn work(app: &AppHandle, cx: &mut VisualTestContext) {
        cx.update(|_, cx| app.update(cx, Session::run_file_jobs));
        cx.run_until_parked();
    }

    fn at(app: &AppHandle, cx: &mut VisualTestContext) -> (PathBuf, Option<String>) {
        cx.read(|cx| {
            let browser = &app.model(cx).dialog().unwrap().browser;
            let name = browser.selected().map(|item| item.name.clone());
            (browser.cwd().to_owned(), name)
        })
    }

    #[gpui::test]
    fn the_keyboard_walks_filters_and_loads(cx: &mut TestAppContext) {
        let dir = folder();
        let (app, cx) = show_on(cx, &Purpose::LoadPreset, dir.path());
        cx.simulate_keystrokes("down");
        assert_eq!(at(&app, cx).1.as_deref(), Some("Rock"));
        cx.simulate_keystrokes("enter");
        work(&app, cx);
        assert_eq!(at(&app, cx).0, dir.path().join("Rock"));
        cx.simulate_keystrokes("backspace");
        work(&app, cx);
        assert_eq!(at(&app, cx).0, dir.path());

        cx.simulate_keystrokes("t r e");
        assert_eq!(at(&app, cx).1.as_deref(), Some("treble.toml"));
        // Enter comes before the file was looked at, and waits for it.
        cx.simulate_keystrokes("enter");
        work(&app, cx);
        assert!(!testing::shown(cx, "dialog-file-browser"));
        // The sample session refuses, which shows that the model was asked to load.
        let said = cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()));
        assert!(said.unwrap().starts_with("Demo mode"));
    }

    /// Every way to pick `file`: the button, Enter, a double click, its typed path.
    fn stays_open_for(cx: &mut TestAppContext, purpose: &Purpose, dir: &Path, file: &str) {
        let (app, cx) = show_on(cx, purpose, dir);
        let refused = |cx: &mut VisualTestContext, how: &str| {
            work(&app, cx);
            assert!(testing::shown(cx, "dialog-file-browser"), "{how}");
            assert!(testing::shown(cx, "file-problem"), "{how}");
            let said = cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()));
            assert_eq!(said, None, "{how}");
        };
        let typed = dir.join(file).display().to_string();
        cx.update(|_, cx| {
            app.update(cx, |session| {
                let dialog = session.model.dialog_mut().unwrap();
                dialog.browser.go_to_typed(&typed);
            });
        });
        refused(cx, "typed path");
        cx.simulate_input(file);
        // Before and after the file was looked at.
        testing::press(cx, "enter");
        refused(cx, "enter, early");
        testing::press(cx, "enter");
        refused(cx, "enter");
        testing::click(cx, "file-accept");
        assert!(testing::shown(cx, "dialog-file-browser"));
    }

    #[gpui::test]
    fn text_that_is_no_preset_is_not_imported(cx: &mut TestAppContext) {
        let dir = folder();
        fs::write(
            dir.path().join("notes.txt"),
            "hello this is not a preset
",
        )
        .unwrap();
        stays_open_for(cx, &Purpose::LoadPreset, dir.path(), "notes.txt");
    }

    #[gpui::test]
    fn escape_closes_and_the_model_forgets_the_dialog(cx: &mut TestAppContext) {
        let dir = folder();
        let (app, cx) = show_on(cx, &Purpose::LoadPreset, dir.path());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!testing::shown(cx, "dialog-file-browser"));
        assert!(cx.read(|cx| app.model(cx).dialog().is_none()));
    }

    #[gpui::test]
    fn a_bad_typed_path_gives_way_to_the_folder(cx: &mut TestAppContext) {
        let dir = folder();
        let (app, _page, cx) = testing::open(cx, Session::sample(), Setup::new);
        let browser = cx.update(|window, cx| {
            app.update(cx, |session| {
                session.open_files_at(Purpose::LoadPreset, dir.path());
            });
            cx.new(|cx| FileBrowser::new(app.clone(), Purpose::LoadPreset, window, cx))
        });
        work(&app, cx);
        cx.update(|_, cx| {
            browser.update(cx, |browser, cx| {
                browser
                    .path
                    .update(cx, |path, cx| path.set_text("/no/such/folder", cx));
                browser.change(cx, |dialog| dialog.browser.go_to_typed("/no/such/folder"));
            });
        });
        work(&app, cx);
        let text = cx.read(|cx| browser.read(cx).path.read(cx).text());
        assert_eq!(text, shown_path(dir.path()));
    }

    #[gpui::test]
    fn a_double_click_opens_a_folder(cx: &mut TestAppContext) {
        let dir = folder();
        let (app, cx) = show_on(cx, &Purpose::LoadPreset, dir.path());
        let list = testing::bounds(cx, "file-list");
        let height = cx.read(|cx| cx.theme().height.menu_row);
        let second = gpui::point(list.center().x, list.top() + height * 1.5);
        cx.simulate_click(second, Modifiers::none());
        assert_eq!(at(&app, cx).1.as_deref(), Some("Rock"));
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: second,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: second,
            click_count: 2,
            ..Default::default()
        });
        work(&app, cx);
        assert_eq!(at(&app, cx).0, dir.path().join("Rock"));
    }

    #[gpui::test]
    fn an_export_over_a_file_asks_and_no_keeps_the_dialog(cx: &mut TestAppContext) {
        let dir = folder();
        let purpose = Purpose::Export(ExportSource::Live);
        let (app, cx) = show_on(cx, &purpose, dir.path());
        cx.simulate_keystrokes("t r e b l e enter");
        cx.run_until_parked();
        // Escape answers the question; the browser under it stays.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(testing::shown(cx, "dialog-file-browser"));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("tab tab");
        testing::press(cx, "enter");
        cx.run_until_parked();
        assert!(!testing::shown(cx, "dialog-file-browser"));
        let said = cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()));
        assert!(said.unwrap().starts_with("Demo mode"));
        assert_eq!(
            fs::read_to_string(dir.path().join("treble.toml")).unwrap(),
            "preamp_db = -1.0\n"
        );
    }

    #[gpui::test]
    fn the_overwrite_button_does_not_ask_again(cx: &mut TestAppContext) {
        let dir = folder();
        let purpose = Purpose::Export(ExportSource::Live);
        let (_app, cx) = show_on(cx, &purpose, dir.path());
        cx.simulate_keystrokes("t r e b l e");
        cx.run_until_parked();
        testing::click(cx, "file-accept");
        assert!(!testing::shown(cx, "dialog-file-browser"));
    }
}
