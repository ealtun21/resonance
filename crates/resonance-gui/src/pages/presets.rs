//! The Presets page. The saved profiles are the list to work in; beside it stand what a
//! profile looks like, what changed since the last save and the A/B slots, then which
//! profile each output device loads, and import and export.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, KeyUpEvent, Pixels, Render, Role, SharedString, Stateful, Window,
    div, prelude::*, px,
};

use super::levels::slot_controls;
use super::{Columns, WidthClass, WindowClass, columns_that_fit, page_frame, section};
use crate::app::AppHandle;
use crate::curve::{Response, ViewRange};
use crate::dialogs::{confirm, file_browser, squig};
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Align, Button, EmptyState, IconButton, ListRow, Menu, MenuItem, MiniPlot, PlotFill,
    ScrollArea, SearchBox, SectionHead, Select, Series, Tag, TagTone, TextInput, TextInputState,
};
use crate::model::actions::DeviceRow;
use crate::model::browser::{ExportSource, Purpose};
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::{DevicePresence, adjustments, bands_meta, device_sub_line, plural_s};
use crate::model::library::{Action, other_slot, slot_name};
use crate::model::prefs::UiMode;
use crate::model::profiles::{Change, NameError, ProfileName, ProfileSummary, SavedProfile};
use crate::model::{Model, SlotContent};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

const CURVE_POINTS: usize = 160;
const NO_PROFILE: &str = "No profile";
/// In one column the list shows this many profiles and scrolls inside.
const LIST_ROWS: f32 = 6.0;
/// From this window height "Import and export" stands under the list of two columns: the
/// list still shows five profiles then.
const IMPORT_UNDER_LIST_H: Pixels = px(720.0);
/// The profile select of a device: this wide, and down to the first in a column under 420.
const DEVICE_SELECT_W: (Pixels, Pixels) = (px(136.0), px(168.0));
/// What the name of a device keeps while its select gives way.
const DEVICE_NAME_W: Pixels = px(140.0);

/// Where "Import and export" stands beside two columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportPlace {
    /// Under the list, at the lower end of its column: it stays there while the list
    /// scrolls, and however many profiles there are.
    UnderList,
    /// At the end of the second column: a low window keeps its height for the list.
    AfterDevices,
}

/// How the page is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One column. The page scrolls, and the list scrolls inside it.
    Single,
    /// The profiles, and beside them everything else in a column that scrolls.
    Two(ImportPlace),
    /// Profiles | preview, changes, A/B | devices, import and export.
    Three,
}

impl Layout {
    fn of(window: &Window, cx: &App) -> Self {
        let most = match WindowClass::of(window, cx).width {
            WidthClass::Compact | WidthClass::Regular => 2,
            WidthClass::Wide => 3,
        };
        let high = window.viewport_size().height >= cx.theme().scaled(IMPORT_UNDER_LIST_H);
        match columns_that_fit(window, cx, most) {
            1 => Self::Single,
            2 if high => Self::Two(ImportPlace::UnderList),
            2 => Self::Two(ImportPlace::AfterDevices),
            _ => Self::Three,
        }
    }
}

/// A row being renamed.
struct Rename {
    from: String,
    input: Entity<TextInputState>,
}

/// The field behind "Save as…".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveField {
    Closed,
    Open,
    /// The name went to the daemon; the field closes once the profile is there.
    Sent,
}

/// The last previewed profile and its drawn curve.
struct Previewed {
    name: String,
    summary: ProfileSummary,
    points: Vec<(f32, f32)>,
}

pub(crate) struct Presets {
    app: AppHandle,
    focus: FocusHandle,
    filter: Entity<TextInputState>,
    save_name: Entity<TextInputState>,
    save_field: SaveField,
    rename: Option<Rename>,
    /// The row the last single click was on: a second click renames that one.
    clicked: Option<String>,
    /// The profile under the pointer; the preview shows it instead of the loaded one.
    hovered: Option<String>,
    previewed: Option<Previewed>,
}

impl Presets {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.subscribe_in(window, cx, |this, changes, _, cx| {
            if changes.contains(Changes::PROFILES) {
                this.close_saved_field(cx);
            }
            if changes.intersects(
                Changes::PROFILES
                    | Changes::MAPPINGS
                    | Changes::STATE
                    | Changes::CONNECTION
                    | Changes::REFERENCE
                    | Changes::PREFS,
            ) {
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        // The key's release goes elsewhere once the page has lost the keyboard.
        cx.on_blur(&focus, window, |this, window, cx| {
            this.stop_hearing(window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.stop_hearing(window, cx);
            }
        })
        .detach();
        Self {
            app,
            focus,
            filter: cx.new(|cx| TextInputState::new(window, cx)),
            save_name: cx.new(|cx| TextInputState::new(window, cx)),
            save_field: SaveField::Closed,
            rename: None,
            clicked: None,
            hovered: None,
            previewed: None,
        }
    }

    fn run(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Model) -> Action,
    ) {
        let action = self.app.update(cx, |session| act(&mut session.model));
        confirm::resolve(&self.app, action, window, cx);
    }

    // ── Saving and renaming ──────────────────────────────────────────────────

    /// Opens the name field with the loaded profile's name in it, selected.
    fn open_save_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.app.model(cx).current_profile().unwrap_or_default();
        let current = current.to_owned();
        self.save_field = SaveField::Open;
        self.save_name.update(cx, |name, cx| {
            name.set_text(current, cx);
            name.focus(window, cx);
            name.select_all(cx);
        });
        cx.notify();
    }

    fn close_save_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_field = SaveField::Closed;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.save_name.read(cx).text();
        self.save_field = SaveField::Sent;
        self.run(window, cx, |model| model.save_profile(&name));
    }

    fn close_saved_field(&mut self, cx: &App) {
        let model = self.app.model(cx);
        let name = ProfileName::parse(&self.save_name.read(cx).text()).ok();
        if self.save_field == SaveField::Sent
            && !model.is_dirty()
            && name.is_some_and(|name| model.current_profile() == Some(name.as_str()))
        {
            self.save_field = SaveField::Closed;
        }
    }

    fn start_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInputState::new(window, cx).with_text(name.to_owned()));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(cx);
        });
        self.rename = Some(Rename {
            from: name.to_owned(),
            input,
        });
        cx.notify();
    }

    /// A name that cannot be used stays in the field, with what is wrong under it.
    fn commit_rename(&mut self, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(problem) = ProfileName::parse(to) {
            self.app
                .update(cx, |session| session.model.say_error(problem.to_string()));
            return;
        }
        if let Some(Rename { from, .. }) = self.rename.take() {
            window.focus(&self.focus, cx);
            if from != to {
                self.run(window, cx, |model| model.rename_profile(&from, to));
            }
        }
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.rename = None;
        cx.notify();
    }

    // ── A/B ──────────────────────────────────────────────────────────────────

    fn start_hearing(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx, Model::start_peek);
    }

    fn stop_hearing(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.model(cx).is_peeking() {
            self.run(window, cx, Model::end_peek);
        }
    }

    /// Space, only while the page itself has the keyboard: on a button it is a click.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key != "space" || key.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        cx.stop_propagation();
        if !event.is_held && !self.app.model(cx).is_peeking() {
            self.start_hearing(window, cx);
        }
    }

    fn key_up(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "space" {
            self.stop_hearing(window, cx);
        }
    }

    // ── Profiles ─────────────────────────────────────────────────────────────

    /// The heading with the counter and "Save as…", the filter or the name field in its
    /// place, the line about unsaved changes, and the rows. Only the rows scroll.
    fn render_profiles(&self, layout: Layout, margin: Pixels, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let all = model.profiles();
        let shown: Vec<&String> = all
            .iter()
            .filter(|name| name.to_lowercase().contains(&query))
            .collect();
        let found = (!query.is_empty()).then_some(shown.len());
        let rows = match (all.is_empty(), shown.is_empty()) {
            (true, _) => EmptyState::new(Icon::Bookmarks, "No profiles yet")
                .hint("Save the current sound, or load a preset file.")
                .into_any_element(),
            (false, true) => EmptyState::new(Icon::Funnel, "No profile matches")
                .hint("Clear the filter to see all of them.")
                .into_any_element(),
            (false, false) => {
                // shortcut: every row is built on each redraw; use VirtualList when people
                // keep several hundred profiles.
                let last = shown.len() - 1;
                div()
                    .flex()
                    .flex_col()
                    .children(
                        shown
                            .iter()
                            .enumerate()
                            .map(|(index, name)| self.render_profile(name, index == last, cx)),
                    )
                    .into_any_element()
            }
        };
        let head = SectionHead::new("Profiles")
            .note(counter(found, all.len()))
            .action(
                div().debug_selector(|| "save-current".into()).child(
                    Button::new("save-current", "Save as…")
                        .primary()
                        .icon(Icon::FloppyDisk)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_save_field(window, cx);
                        })),
                ),
            );
        let field = match self.save_field {
            SaveField::Closed => SearchBox::new(&self.filter)
                .placeholder("Filter profiles")
                .on_change(cx.listener(|_, _: &SharedString, _, cx| cx.notify()))
                .into_any_element(),
            SaveField::Open | SaveField::Sent => self.render_save_field(cx).into_any_element(),
        };
        let list = ScrollArea::new("profile-list")
            .border_t(t.size.border)
            .border_color(t.border);
        let list = match layout {
            Layout::Single => list
                .flex_none()
                .max_h(t.height.row_two_line * LIST_ROWS + t.size.border)
                .child(rows),
            // What the column has left above "Import and export", which keeps its place.
            Layout::Two(ImportPlace::UnderList) => list.flex_1().min_h_0().child(rows),
            // Down to the lower edge of the page: a row cut there says that there is more.
            Layout::Two(ImportPlace::AfterDevices) | Layout::Three => list
                .flex_1()
                .min_h_0()
                .mb(-margin)
                .child(div().pb(margin).child(rows)),
        };
        div()
            .debug_selector(|| "profiles".into())
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_none().mt(t.space.s12).child(field))
            .child(
                div()
                    .flex_none()
                    .mt(t.space.s8)
                    // With no profile yet there is nothing to be unsaved against; what
                    // becomes of a typed name is still said.
                    .children(
                        (!all.is_empty() || self.save_field != SaveField::Closed)
                            .then(|| self.render_unsaved(cx)),
                    ),
            )
            .child(list)
    }

    /// The name field behind "Save as…". It stands in the filter's place, so that opening
    /// it moves no row.
    fn render_save_field(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let valid = ProfileName::parse(&self.save_name.read(cx).text()).is_ok();
        div()
            .debug_selector(|| "save-field".into())
            .flex()
            .items_center()
            .gap(t.space.s8)
            .child(
                TextInput::new(&self.save_name)
                    .flex_1()
                    .min_w_0()
                    .label("Profile name")
                    .placeholder("Profile name")
                    .on_change(cx.listener(|this, _: &SharedString, _, cx| {
                        this.save_field = SaveField::Open;
                        cx.notify();
                    }))
                    .on_submit(cx.listener(|this, _: &SharedString, window, cx| {
                        this.save(window, cx);
                    }))
                    .on_cancel({
                        let this = cx.weak_entity();
                        move |window, cx| {
                            // Gone means the window is closing.
                            let _gone =
                                this.update(cx, |this, cx| this.close_save_field(window, cx));
                        }
                    }),
            )
            .child(
                Button::new("save", "Save")
                    .primary()
                    .tooltip("Save the current sound as a profile with this name")
                    .when(!valid, Button::disabled)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(
                IconButton::new("save-cancel", Icon::X, "Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.close_save_field(window, cx))),
            )
    }

    /// What becomes of the name in the save field: what is wrong with it, or what it is
    /// saved as.
    fn save_note(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let typed = self.save_name.read(cx).text();
        if let Some(problem) = too_long(&typed, t) {
            return problem;
        }
        let hint = ProfileName::parse(&typed).ok().and_then(|name| {
            let profiles = self.app.model(cx).profiles();
            if profiles.iter().any(|profile| name.same_file(profile)) {
                Some(format!(
                    "\u{201c}{name}\u{201d} exists: you are asked before it is replaced"
                ))
            } else {
                cleaned_note(&typed, &name)
            }
        });
        note(
            hint.unwrap_or_else(|| "Enter saves, Escape cancels".to_owned()),
            t,
        )
    }

    /// The line under the field: "Unsaved changes to X", which leads to the name field.
    /// It is always there, so that the rows below do not move when a click loads one of
    /// them. While a name is typed it says what becomes of that name.
    fn render_unsaved(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let line = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .min_h(ControlSize::default().height(t))
            .px(t.space.s12);
        if self.save_field != SaveField::Closed {
            return line.child(self.save_note(cx).flex_1().min_w_0());
        }
        let model = self.app.model(cx);
        let dirty = model.is_dirty();
        let text = match (model.current_profile(), dirty) {
            (Some(name), true) => format!("Unsaved changes to {name}"),
            (Some(_), false) => "No unsaved changes".to_owned(),
            (None, true) => "Unsaved changes, not saved as a profile yet".to_owned(),
            (None, false) => "No profile loaded".to_owned(),
        };
        line.when(dirty, |line| {
            line.debug_selector(|| "unsaved".into())
                .bg(Tint::Hover.of(t.highlight))
        })
        .child(
            div()
                .flex_none()
                .size(t.size.dot)
                .rounded_full()
                .bg(if dirty { t.highlight } else { t.neutral.s700 }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::Help))
                .text_color(if dirty { t.text } else { t.text_muted })
                .child(text),
        )
        .child(
            Button::new("save-edits", "Save")
                .ghost()
                .size(ControlSize::H28)
                .tooltip("Save the current sound as a profile")
                .when(!dirty, Button::disabled)
                .on_click(cx.listener(|this, _, window, cx| this.open_save_field(window, cx))),
        )
    }

    fn render_profile(&self, name: &str, last: bool, cx: &Context<Self>) -> AnyElement {
        if let Some(rename) = self.rename.as_ref().filter(|rename| rename.from == name) {
            return Self::render_rename(rename, last, cx).into_any_element();
        }
        let t = cx.theme();
        let model = self.app.model(cx);
        let active = model.current_profile() == Some(name);
        let mapped = model.devices_mapped_to(name).len();
        let measured = self.app.read(cx).reference().has_profile_measurement(name);
        let tag = match (active, mapped) {
            (true, 0) => Some("active".to_owned()),
            (true, _) => Some("active · auto-loads".to_owned()),
            (false, 0) => None,
            (false, n) => Some(format!("mapped to {n} device{}", plural_s(n))),
        };
        let owned = SharedString::from(name.to_owned());
        let row = ListRow::new(ElementId::Name(owned.clone()), owned.clone())
            .icon(if active {
                Icon::BookmarkSimpleFill
            } else {
                Icon::BookmarkSimple
            })
            .meta(profile_meta(
                model.saved_profile(name),
                measured,
                self.app.read(cx).mode(),
            ))
            .when(active, ListRow::active)
            .when(last, ListRow::last)
            .when_some(tag, |row, tag| row.trailing(note(tag, t).flex_none()))
            .trailing(
                self.profile_menu(
                    "menu",
                    IconButton::new("more", Icon::DotsThree, "Profile actions").small(),
                    &owned,
                    cx,
                )
                .align(Align::End),
            )
            .on_click(cx.listener({
                let name = owned.clone();
                move |this, event, window, cx| this.profile_clicked(&name, event, window, cx)
            }));
        let row = self.profile_menu("context", row, &owned, cx).context();
        let wrapper = div()
            .id(ElementId::Name(format!("hover-{name}").into()))
            .debug_selector(|| format!("profile-{name}"))
            .flex_none()
            .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                let here = this.hovered.as_deref() == Some(owned.as_ref());
                match (*inside, here) {
                    (true, false) => this.hovered = Some(owned.to_string()),
                    (false, true) => this.hovered = None,
                    (true, true) | (false, false) => return,
                }
                cx.notify();
            }))
            .child(row);
        let hint = "Click to load, double-click to rename, right-click for more";
        kit::with_tooltip(wrapper, Some(hint.into()), cx).into_any_element()
    }

    /// A click loads, a double click renames.
    fn profile_clicked(
        &mut self,
        name: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count() >= 2 {
            let first = self.clicked.take();
            self.start_rename(first.as_deref().unwrap_or(name), window, cx);
            return;
        }
        self.clicked = Some(name.to_owned());
        if !event.is_keyboard() {
            // So that Space is for listening, not for loading again.
            window.focus(&self.focus, cx);
        }
        self.run(window, cx, |model| model.load_profile(name));
    }

    /// What can be done with a profile: behind its "…" button, and on a right click.
    fn profile_menu(
        &self,
        id: &'static str,
        trigger: impl IntoElement,
        name: &SharedString,
        cx: &Context<Self>,
    ) -> Menu {
        let act = |act: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| {
            let (this, name) = (cx.weak_entity(), name.clone());
            move |window: &mut Window, cx: &mut App| {
                // Gone means the window is closing.
                let _gone = this.update(cx, |this, cx| act(this, &name, window, cx));
            }
        };
        let app = self.app.clone();
        let exported = name.to_string();
        Menu::new(id, trigger)
            .item(MenuItem::new("Load").icon(Icon::FolderOpen).on_click(act(
                |this, name, window, cx| {
                    this.run(window, cx, |model| model.load_profile(name));
                },
            )))
            .item(
                MenuItem::new("Rename")
                    .icon(Icon::Pencil)
                    .on_click(act(Self::start_rename)),
            )
            .item(
                MenuItem::new("Duplicate")
                    .icon(Icon::CopySimple)
                    .on_click(act(|this, name, window, cx| {
                        this.run(window, cx, |model| model.duplicate_profile(name));
                    })),
            )
            .item(
                MenuItem::new("Export…")
                    .icon(Icon::Export)
                    .on_click(move |window, cx| {
                        let source = ExportSource::Saved(exported.clone());
                        file_browser::open(&app, Purpose::Export(source), window, cx);
                    }),
            )
            .separator()
            .item(
                MenuItem::new("Delete")
                    .icon(Icon::Trash)
                    .danger()
                    .on_click(act(|this, name, window, cx| {
                        this.run(window, cx, |model| model.delete_profile(name));
                    })),
            )
    }

    /// The row of a profile that is being renamed: the field stands where the name stood
    /// and the row keeps its height.
    fn render_rename(rename: &Rename, last: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let typed = rename.input.read(cx).text();
        let hint = match ProfileName::parse(&typed) {
            Ok(name) => cleaned_note(&typed, &name),
            Err(problem) => Some(problem.to_string()),
        }
        .unwrap_or_else(|| "Enter renames, Escape cancels".to_owned());
        let cancel = {
            let this = cx.weak_entity();
            move |cx: &mut App| {
                // Gone means the window is closing.
                let _gone = this.update(cx, Self::cancel_rename);
            }
        };
        let on_blur = cancel.clone();
        div()
            .debug_selector(|| "rename-field".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .min_h(t.height.row_two_line)
            .px(t.space.s12)
            .bg(t.accent_tint(Tint::Hover))
            .when(!last, |row| {
                row.border_b(t.size.border).border_color(t.border)
            })
            .child(icon(Icon::Pencil).size(t.size.icon_lg).color(t.accent))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    // Room for the field's focus ring above the note.
                    .gap(t.space.s4)
                    .child(
                        TextInput::new(&rename.input)
                            .size(ControlSize::H28)
                            .label("New name")
                            .placeholder("Profile name")
                            .on_change(cx.listener(|_, _: &SharedString, _, cx| cx.notify()))
                            .on_submit(cx.listener(|this, to: &SharedString, window, cx| {
                                this.commit_rename(to, window, cx);
                            }))
                            .on_cancel(move |_, cx| cancel(cx))
                            .on_blur(move |_, _, cx| on_blur(cx)),
                    )
                    .child(too_long(&typed, t).unwrap_or_else(|| note(hint, t))),
            )
    }

    // ── Import and export ────────────────────────────────────────────────────

    fn render_import(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let files = |purpose: Purpose| {
            let app = self.app.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                file_browser::open(&app, purpose.clone(), window, cx);
            }
        };
        let app = self.app.clone();
        let [preset_hint, load_hint, export_hint] = file_words(self.app.read(cx).mode());
        let rows = [
            import_row(
                "load-preset",
                Icon::FileArrowDown,
                "Load a preset file",
                preset_hint,
                window,
                cx,
            )
            .on_click(files(Purpose::LoadPreset)),
            import_row(
                "squig",
                Icon::GlobeHemisphereWest,
                "AutoEq / squig.link…",
                "search headphone measurements",
                window,
                cx,
            )
            .on_click(move |_, window, cx| squig::open(&app, window, cx)),
            import_row(
                "load-profile",
                Icon::FolderOpen,
                "Load profile",
                load_hint,
                window,
                cx,
            )
            .on_click(files(Purpose::LoadProfile)),
            import_row(
                "export-profile",
                Icon::Export,
                "Export profile",
                export_hint,
                window,
                cx,
            )
            .on_click(files(Purpose::Export(ExportSource::Live))),
        ];
        section(SectionHead::new("Import and export"), cx)
            .debug_selector(|| "import".into())
            .flex_none()
            .child(div().flex().flex_col().children(rows))
    }

    // ── Preview ──────────────────────────────────────────────────────────────

    /// The profile the preview is about: the one under the pointer, or the loaded one.
    fn preview_name(&self, model: &Model) -> Option<String> {
        self.hovered
            .as_ref()
            .filter(|name| model.profiles().contains(name))
            .cloned()
            .or_else(|| model.current_profile().map(str::to_owned))
    }

    /// Samples the curve again only when the profile or its file changed.
    fn refresh_preview(&mut self, cx: &App) {
        let model = self.app.model(cx);
        let wanted = self.preview_name(model);
        let saved = wanted.as_deref().and_then(|name| model.saved_profile(name));
        let (Some(name), Some(SavedProfile::Ready(summary))) = (wanted, saved) else {
            self.previewed = None;
            return;
        };
        if let Some(have) = &self.previewed
            && have.name == name
            && have.summary == *summary
        {
            return;
        }
        let Some(rate) = model.state().map(|state| state.sample_rate) else {
            return;
        };
        let curve = Response::of(&summary.bands, rate).trace(ViewRange::FULL, CURVE_POINTS);
        self.previewed = Some(Previewed {
            name,
            summary: summary.clone(),
            points: file_browser::unit_points(&curve).collect(),
        });
    }

    /// The preview: its heading, which is the profile's name, and what stands under it,
    /// the plot with the facts or the reason there is none.
    fn render_preview(&self, layout: Layout, cx: &Context<Self>) -> (Div, Vec<AnyElement>) {
        let t = cx.theme();
        let model = self.app.model(cx);
        let name = self.preview_name(model);
        let body = match (&self.previewed, &name) {
            (Some(shown), _) => {
                let summary = &shown.summary;
                let bands = summary.band_count();
                let measured = self
                    .app
                    .read(cx)
                    .reference()
                    .has_profile_measurement(&shown.name);
                let mode = self.app.read(cx).mode();
                let (count, phase) = match mode {
                    UiMode::Simple => (adjustments(bands), None),
                    UiMode::Advanced => (
                        format!("{bands} band{}", plural_s(bands)),
                        Some(summary.phase.label().to_owned()),
                    ),
                };
                let facts = [
                    Some(count),
                    Some(format!("preamp {}", format::gain(summary.preamp_db))),
                    phase,
                    summary
                        .convolution
                        .as_ref()
                        .map(|_| convolution_words(mode).to_owned()),
                    (!summary.enabled).then(|| "power off".to_owned()),
                ];
                // The plot takes the spare height of its column between these two; in one
                // column it has the lower one.
                let (least, most) = (t.size.preview_plot_h, t.size.plot_max_h);
                let plot = div()
                    .debug_selector(|| "preview-plot".into())
                    .map(|frame| match layout {
                        Layout::Single => frame.flex_none().h(least),
                        // The spare height of the column, within limits.
                        Layout::Two(_) | Layout::Three => frame
                            .flex_grow(1.0)
                            .flex_shrink_0()
                            .flex_basis(least)
                            .max_h(most),
                    })
                    .child(
                        MiniPlot::new("curve")
                            .h_full()
                            .series(
                                Series::new(shown.points.iter().copied())
                                    .fill(PlotFill::ToZero, t.accent_tint(Tint::CurveFill)),
                            )
                            .label(format!("Response of {}", shown.name)),
                    );
                let facts = div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_x(t.space.s16)
                    .gap_y(t.space.s4)
                    .text_spec(t.role(TextRole::Help))
                    .children(facts.into_iter().flatten())
                    .children(measured.then(|| {
                        div()
                            .text_color(t.accent_ramp.s200)
                            .child(measurement_words(mode))
                    }));
                vec![plot.into_any_element(), facts.into_any_element()]
            }
            (None, Some(name)) => vec![match model.saved_profile(name) {
                Some(SavedProfile::Unreadable { reason }) => {
                    EmptyState::new(Icon::Warning, "This profile cannot be read")
                        .hint(reason.clone())
                        .into_any_element()
                }
                Some(SavedProfile::Ready(_)) | None => {
                    EmptyState::new(Icon::ChartLine, "Reading the profile…").into_any_element()
                }
            }],
            (None, None) => vec![
                EmptyState::new(Icon::ChartLine, "No profile loaded")
                    .hint("Point at a profile to see its curve.")
                    .into_any_element(),
            ],
        };
        let named = name.is_some();
        let title = SharedString::from(name.unwrap_or_else(|| "Preview".to_owned()));
        // Not a `SectionHead`: that one does not cut its title, and a name can be long.
        let shown = div()
            .id("name")
            .debug_selector(|| "preview-name".into())
            .min_w_0()
            .truncate()
            .text_spec(t.role(TextRole::Heading))
            .role(Role::Label)
            .aria_label(title.clone())
            .child(title.clone());
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .h(ControlSize::default().height(t))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(t.space.s8)
                    .min_w_0()
                    .child(kit::with_tooltip(shown, named.then_some(title), cx))
                    .children(named.then(|| note("preview", t).flex_none())),
            );
        (head, body)
    }

    // ── A/B section ──────────────────────────────────────────────────────────

    fn render_compare(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let there = slot_name(other_slot(model.edited_slot()));
        let slots = slot_controls(&self.app, Some(&self.focus), cx);
        let hint = match model.slot_content(other_slot(model.edited_slot())) {
            SlotContent::Empty => slots.hint,
            SlotContent::Stored | SlotContent::Unknown => {
                format!("{} · hold Space to hear {there}", slots.hint)
            }
        };
        div()
            .debug_selector(|| "compare".into())
            .flex()
            .flex_col()
            .flex_none()
            .child(
                SectionHead::new("A/B compare").action(
                    div()
                        .flex()
                        .items_center()
                        .gap(t.space.s8)
                        .child(slots.switch)
                        .child(slots.store),
                ),
            )
            .child(note(hint, t))
    }

    // ── Changes since last save ──────────────────────────────────────────────

    /// What differs from the profile's file: a line each, or one quiet line when nothing
    /// does.
    fn render_changes(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let head = || SectionHead::new("Changes since last save");
        let quiet = |text: &'static str| {
            div()
                .flex()
                .flex_col()
                .child(head())
                .child(div().text_spec(t.role(TextRole::Help)).child(text))
        };
        match model.recent_changes() {
            None => quiet("Load or save a profile to see what changes."),
            Some(changes) if changes.is_empty() => quiet(model.no_changes_text()),
            Some(changes) => section(head(), cx).child(
                div()
                    .flex()
                    .flex_col()
                    .children(changes.into_iter().map(|change| change_row(change, t))),
            ),
        }
        .debug_selector(|| "changes".into())
        .flex_none()
    }

    // ── Devices ──────────────────────────────────────────────────────────────

    fn render_devices(&self, cx: &Context<Self>) -> Div {
        let t = cx.theme();
        let model = self.app.model(cx);
        let devices = model.devices();
        let rate = model.state().map_or(0.0, |state| state.sample_rate);
        let rows = if devices.is_empty() {
            vec![
                div()
                    .border_t(t.size.border)
                    .border_color(t.border)
                    .child(EmptyState::line("No devices seen yet."))
                    .into_any_element(),
            ]
        } else {
            devices
                .into_iter()
                .map(|device| {
                    Self::render_device(device, model.profiles(), rate, cx).into_any_element()
                })
                .collect()
        };
        section(
            SectionHead::new("Devices").note("the profile each one loads"),
            cx,
        )
        .debug_selector(|| "devices".into())
        .flex_none()
        .child(div().flex().flex_col().children(rows))
    }

    fn render_device(
        device: DeviceRow,
        profiles: &[String],
        rate: f64,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let DeviceRow {
            node,
            label,
            presence,
            profile,
        } = device;
        // A mapping can name a profile that is gone; it still shows.
        let gone = profile
            .clone()
            .filter(|name| !profiles.iter().any(|profile| profile == name));
        let choices: Vec<String> = profiles.iter().cloned().chain(gone).collect();
        let selected = profile.map_or(0, |name| {
            choices
                .iter()
                .position(|choice| *choice == name)
                .map_or(0, |index| index + 1)
        });
        let items = std::iter::once(NO_PROFILE.to_owned()).chain(choices.iter().cloned());
        let map = {
            let (node, choices) = (node.clone(), choices.clone());
            cx.listener(move |this, index: &usize, _, cx| {
                let profile = index
                    .checked_sub(1)
                    .and_then(|index| choices.get(index))
                    .cloned();
                this.app.update(cx, |session| match profile {
                    Some(profile) => session.model.map_device(node.clone(), profile),
                    None => session.model.unmap_device(node.clone()),
                });
            })
        };
        let live = presence == DevicePresence::Active;
        // The dot says only whether the device is there; the tag says which one plays.
        let dot = div()
            .flex_none()
            .size(t.size.dot)
            .rounded_full()
            .map(|dot| match presence {
                DevicePresence::Active | DevicePresence::Present => dot.bg(t.neutral.s500),
                DevicePresence::Absent => dot.border(t.size.border).border_color(t.neutral.s500),
            });
        let forget = {
            let node = node.clone();
            IconButton::new("forget", Icon::X, "Forget this device")
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.app
                        .update(cx, |session| session.model.forget_device(node.clone()));
                }))
        };
        let (narrow, wide) = (t.scaled(DEVICE_SELECT_W.0), t.scaled(DEVICE_SELECT_W.1));
        div()
            .id(ElementId::Name(format!("device-{node}").into()))
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .min_h(t.height.row_two_line)
            .px(t.space.s12)
            .border_t(t.size.border)
            .border_color(t.border)
            .child(dot)
            .child(
                icon(super::mixer::output_icon(&node, &label))
                    .size(t.size.icon_lg)
                    .color(t.neutral.s500),
            )
            .child(
                div()
                    .id("name")
                    .debug_selector(|| "device-name".into())
                    .flex()
                    .flex_col()
                    // The select gives way first, down to its narrow width, then the name.
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(t.scaled(DEVICE_NAME_W))
                    .min_w_0()
                    // The name is cut off in a narrow row.
                    .map(|name| kit::with_tooltip(name, Some(label.clone().into()), cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(t.space.s8)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_spec(t.role(TextRole::RowTitle))
                                    .when(presence == DevicePresence::Absent, |name| {
                                        name.text_color(t.text_muted)
                                    })
                                    .child(label.clone()),
                            )
                            .children(live.then(|| {
                                div()
                                    .debug_selector(|| "device-active".into())
                                    .child(Tag::new("active").tone(TagTone::Boost))
                            })),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_spec(t.role(TextRole::RowMeta))
                            .child(device_sub_line(&node, presence, rate)),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "device-profile".into())
                    .flex()
                    .ml(t.space.s4)
                    .flex_grow(0.0)
                    .flex_shrink(1000.0)
                    .flex_basis(wide)
                    .min_w(narrow)
                    .child(
                        Select::new("profile", Some(selected))
                            .label(format!("Profile for {label}"))
                            .items(items)
                            .flex_1()
                            .min_w_0()
                            .on_change(map),
                    ),
            )
            .child(
                // Kept for the device in use too, so that the selects line up.
                div()
                    .flex_none()
                    .w(t.size.icon_button_small)
                    .children((!live).then_some(forget)),
            )
    }
}

/// A quiet side note.
fn note(text: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .text_spec(t.role(TextRole::Caption))
        .child(text.into())
}

/// Says so when the typed name does not fit a file.
fn too_long(typed: &str, t: &Tokens) -> Option<Div> {
    let problem = ProfileName::parse(typed).err()?;
    (problem == NameError::TooLong).then(|| {
        note(problem.to_string(), t)
            .debug_selector(|| "name-problem".into())
            .text_color(t.cut)
    })
}

/// Says so when the daemon's rule turns the typed name into another one.
fn cleaned_note(typed: &str, name: &ProfileName) -> Option<String> {
    (typed.trim() != name.as_str()).then(|| format!("Will be saved as \u{201c}{name}\u{201d}"))
}

/// The note beside "Profiles": how many there are, or how many of them the filter found.
fn counter(found: Option<usize>, all: usize) -> String {
    match found {
        Some(found) => format!("{found} of {all}"),
        None => format!("{all} profile{}", plural_s(all)),
    }
}

/// "with your headphone measurement" or, for those who know what it is, the exact term.
const fn measurement_words(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Simple => "with your headphone measurement",
        UiMode::Advanced => "measurement bundled",
    }
}

const fn convolution_words(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Simple => "with a room effect",
        UiMode::Advanced => "convolution IR",
    }
}

/// The hints on "Load a preset file", "Load profile" and "Export profile": where the file
/// comes from or goes to or, for those who know them, the file types.
const fn file_words(mode: UiMode) -> [&'static str; 3] {
    match mode {
        UiMode::Simple => [
            "from FxSound, EqualizerAPO, AutoEq or REW",
            "from a file",
            "to a file",
        ],
        UiMode::Advanced => [".fac · APO .txt · REW", ".toml", ".toml"],
    }
}

fn profile_meta(saved: Option<&SavedProfile>, measured: bool, mode: UiMode) -> String {
    let summary = match saved {
        Some(SavedProfile::Ready(summary)) => summary,
        Some(SavedProfile::Unreadable { .. }) => return "cannot be read".to_owned(),
        None => return "…".to_owned(),
    };
    let bands = summary.band_count();
    let filters = match (bands, &summary.convolution) {
        (0, None) => Some("effects only".to_owned()),
        (0, Some(_)) => None,
        (_, _) => Some(match mode {
            UiMode::Simple => adjustments(bands),
            UiMode::Advanced => format!("{} preamp", bands_meta(bands, summary.preamp_db)),
        }),
    };
    let ir = summary.convolution.as_ref();
    [
        filters,
        ir.map(|_| convolution_words(mode).to_owned()),
        measured.then(|| measurement_words(mode).to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// One thing that differs from the saved profile: what it is, and its value then and now.
fn change_row(change: Change, t: &Tokens) -> impl IntoElement + use<> {
    let (label, from, to) = match change {
        Change::Edited { label, from, to } => (label, from, to),
        Change::Added { label, value } => (label, "added".to_owned(), value),
        Change::Removed { label, value } => (label, value, "removed".to_owned()),
    };
    let value = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .text_spec(t.role(TextRole::MonoSmall))
            .child(text)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s8)
        .min_h(t.height.row_compact)
        .px(t.space.s12)
        .border_t(t.size.border)
        .border_color(t.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::Control))
                .child(label),
        )
        .child(value(from).text_color(t.text_muted))
        .child(
            icon(Icon::ArrowRight)
                .size(t.size.icon_xs)
                .color(t.neutral.s500),
        )
        .child(value(to).text_color(t.accent_ramp.s200))
}

/// A row that opens something to import from or export to: what it does at the left, and
/// at the right the files it is about.
fn import_row(
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    hint: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let focus = kit::focus_handle(&id.into(), window, cx);
    let t = cx.theme();
    let fill = t.accent_tint(Tint::Hover);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .relative()
        .track_focus(&focus)
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s12)
        .h(ControlSize::H36.height(t))
        .px(t.space.s12)
        .border_t(t.size.border)
        .border_color(t.border)
        .cursor_pointer()
        .hover(|s| s.bg(fill))
        .role(Role::Button)
        .aria_label(label)
        .child(icon(glyph).size(t.size.icon_lg).color(t.neutral.s500))
        .child(
            div()
                .flex_none()
                .text_spec(t.role(TextRole::RowTitle))
                .child(label),
        )
        // In a narrow column the hint gives way, not the label.
        .child(note(hint, t).flex_1().min_w_0().truncate().text_right())
        .children(kit::focus_ring(&focus, t.radius.small, window, cx))
}

/// A column that starts with the preview and gives its plot the spare height: it is at
/// least as high as the area it scrolls in. `rest` are the sections under the preview.
fn preview_column(
    (head, body): (Div, Vec<AnyElement>),
    rest: impl IntoIterator<Item = Div>,
    margin: Pixels,
    t: &Tokens,
) -> Div {
    // Sections stand further apart than the parts of one.
    let (between, apart) = (t.space.s12, t.space.section - t.space.s12);
    div()
        .flex()
        .flex_col()
        .min_h_full()
        .gap(between)
        .pb(margin)
        .child(head)
        .children(body)
        .children(rest.into_iter().map(|section| section.mt(apart)))
}

impl Focusable for Presets {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Presets {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_preview(cx);
        let import = self.render_import(window, cx);
        let cx: &Context<Self> = cx;
        let t = cx.theme();
        let layout = Layout::of(window, cx);
        let margin = WindowClass::of(window, cx).margin(t);
        let profiles = self.render_profiles(layout, margin, cx);
        let preview = self.render_preview(layout, cx);
        let (changes, compare) = (self.render_changes(cx), self.render_compare(cx));
        let devices = self.render_devices(cx);
        let page = div()
            .track_focus(&self.focus)
            .key_context("Presets")
            .debug_selector(|| "page-presets".into())
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .size_full();
        let sections = || div().flex().flex_col().gap(t.space.section);
        // Down to the lower edge of the page: a row cut there says that there is more.
        let scroll = |id: &'static str| ScrollArea::new(id).flex_1().min_h_0().mb(-margin);
        match layout {
            Layout::Single => {
                let (head, body) = preview;
                let preview = div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s12)
                    .child(head)
                    .children(body);
                page.child(
                    ScrollArea::new("presets").size_full().child(
                        div().p(margin).child(
                            Columns::new().column(
                                sections()
                                    .child(profiles)
                                    .child(preview)
                                    .child(changes)
                                    .child(compare)
                                    .child(devices)
                                    .child(import),
                            ),
                        ),
                    ),
                )
            }
            Layout::Two(place) => {
                let (left, rest) = match place {
                    ImportPlace::UnderList => (
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(profiles.flex_1().min_h_0())
                            .child(import.mt(t.space.section)),
                        vec![changes, compare, devices],
                    ),
                    ImportPlace::AfterDevices => (
                        profiles.flex_1().min_h_0(),
                        vec![changes, compare, devices, import],
                    ),
                };
                let side = preview_column(preview, rest, margin, t);
                page.child(
                    page_frame(window, cx).child(
                        Columns::new()
                            .column(left)
                            .column(scroll("presets-side").child(side)),
                    ),
                )
            }
            Layout::Three => {
                let middle = preview_column(preview, [changes, compare], margin, t);
                let side = sections().pb(margin).child(devices).child(import);
                page.child(
                    page_frame(window, cx).child(
                        Columns::new()
                            .column(profiles.flex_1().min_h_0())
                            .column(scroll("presets-preview").child(middle))
                            .column(scroll("presets-side").child(side)),
                    ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::model::demo;
    use crate::model::event::AppEvent;
    use crate::model::session::Session;
    use crate::model::tone::{EditPhase, ToneSlot};
    use crate::model::worker::DaemonEvent;
    use crate::testing;

    fn said(app: &AppHandle, cx: &mut VisualTestContext) -> Option<String> {
        cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
    }

    #[gpui::test]
    fn both_modes_map_profiles_to_devices(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        for mode in [UiMode::Simple, UiMode::Advanced] {
            cx.update(|_, cx| app.update(cx, |session| session.set_mode(mode)));
            cx.run_until_parked();
            assert!(testing::shown(cx, "devices"));
        }
    }

    #[test]
    fn simple_mode_describes_a_profile_in_plain_words() {
        let mut summary = ProfileSummary::from(&demo::state());
        summary.bands.truncate(2);
        summary.preamp_db = -6.5;
        let profile = SavedProfile::Ready(summary);
        assert_eq!(
            profile_meta(Some(&profile), true, UiMode::Simple),
            "2 adjustments · with your headphone measurement"
        );
        assert_eq!(
            profile_meta(Some(&profile), true, UiMode::Advanced),
            "2 bands · \u{2212}6.5 dB preamp · measurement bundled"
        );
    }

    #[test]
    fn the_counter_and_the_notes_are_worded_plainly() {
        assert_eq!(counter(None, 5), "5 profiles");
        assert_eq!(counter(None, 1), "1 profile");
        assert_eq!(counter(Some(0), 5), "0 of 5");
        let name = ProfileName::parse("a/b").unwrap();
        assert_eq!(
            cleaned_note("a/b", &name).as_deref(),
            Some("Will be saved as \u{201c}a_b\u{201d}")
        );
        assert_eq!(NO_PROFILE, "No profile");
    }

    #[test]
    fn simple_mode_names_no_file_types_on_the_import_rows() {
        for jargon in [".fac", ".txt", ".toml"] {
            assert!(
                file_words(UiMode::Simple)
                    .iter()
                    .all(|words| !words.contains(jargon))
            );
            assert!(
                file_words(UiMode::Advanced)
                    .iter()
                    .any(|words| words.contains(jargon))
            );
        }
    }

    fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        cx.run_until_parked();
    }

    /// What changed stands in another column than the list, so it cannot move the list;
    /// with three columns it cannot move the devices either.
    #[gpui::test]
    fn changes_since_the_last_save_move_no_profile(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let places = |cx: &mut VisualTestContext| {
            ["profiles", "profile-Bass Heavy", "devices", "changes"]
                .map(|part| testing::bounds(cx, part))
        };
        resize(cx, 1336.0, 822.0);
        let two = places(cx);
        resize(cx, 1600.0, 1000.0);
        let three = places(cx);
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session.model.set_preamp(-3.0);
                for slot in ToneSlot::ALL {
                    session.set_tone(slot, 2.0, EditPhase::Commit);
                }
            });
        });
        cx.run_until_parked();
        let after = places(cx);
        assert!(
            after[3].size.height > three[3].size.height,
            "the changes are listed"
        );
        assert_eq!(after[..3], three[..3]);
        resize(cx, 1336.0, 822.0);
        assert_eq!(places(cx)[..2], two[..2]);
    }

    #[gpui::test]
    fn the_window_decides_the_columns_and_the_place_of_import(cx: &mut TestAppContext) {
        let (_app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let parts = |cx: &mut VisualTestContext| {
            [
                "profiles",
                "preview-name",
                "changes",
                "compare",
                "devices",
                "import",
            ]
            .map(|part| testing::bounds(cx, part))
        };
        // Headings of neighbouring columns stand on one line.
        let on_one_line = |cx: &mut VisualTestContext| {
            let heights = ["save-current", "preview-name"].map(|part| testing::bounds(cx, part));
            assert_eq!(heights[0].center().y, heights[1].center().y);
        };
        // One column, in the order of the page.
        resize(cx, 720.0, 480.0);
        let [profiles, preview, changes, compare, ..] = parts(cx);
        assert_eq!(preview.left(), profiles.left());
        assert!(preview.top() > profiles.bottom());
        assert!(changes.top() > preview.bottom() && compare.top() > changes.bottom());
        // Two columns in a low window: the list has the whole height of its column.
        resize(cx, 900.0, 600.0);
        let [profiles, preview, _, compare, devices, _] = parts(cx);
        on_one_line(cx);
        assert!(preview.left() > profiles.right());
        assert_eq!(devices.left(), preview.left());
        assert!(devices.top() > compare.bottom());
        assert_eq!(profiles.bottom(), gpui::px(600.0 - 16.0));
        // In a higher one import and export stand under the list.
        resize(cx, 1240.0, 760.0);
        let [profiles, preview, _, _, devices, import] = parts(cx);
        assert_eq!(import.left(), profiles.left());
        assert_eq!(import.top() - profiles.bottom(), gpui::px(32.0));
        assert_eq!(devices.left(), preview.left());
        // Three columns: devices and import have the third.
        resize(cx, 1600.0, 1000.0);
        let [profiles, preview, _, compare, devices, import] = parts(cx);
        assert!(preview.left() > profiles.right() && devices.left() > preview.right());
        assert_eq!(compare.left(), preview.left());
        assert_eq!(import.left(), devices.left());
        assert_eq!(devices.top(), profiles.top());
        on_one_line(cx);
    }

    #[gpui::test]
    fn the_preview_plot_takes_the_spare_height_within_limits(cx: &mut TestAppContext) {
        let (_app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let plot = |cx: &mut VisualTestContext| testing::bounds(cx, "preview-plot").size.height;
        let (least, most) = (gpui::px(110.0), gpui::px(320.0));
        resize(cx, 720.0, 480.0);
        assert_eq!(plot(cx), least);
        resize(cx, 900.0, 600.0);
        assert_eq!(plot(cx), least);
        resize(cx, 1240.0, 760.0);
        assert!(plot(cx) > least && plot(cx) < most, "{:?}", plot(cx));
        // The column ends at the lower edge of the page area.
        assert_eq!(
            testing::bounds(cx, "devices").bottom(),
            gpui::px(760.0 - 24.0)
        );
        resize(cx, 1600.0, 1000.0);
        assert_eq!(plot(cx), most);
    }

    /// Many profiles: the list scrolls in its column and everything around it stays.
    #[gpui::test]
    fn a_long_list_scrolls_between_its_heading_and_import(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let parts = |cx: &mut VisualTestContext| {
            ["save-current", "import", "profile-Bass Heavy"].map(|part| testing::bounds(cx, part))
        };
        resize(cx, 1240.0, 760.0);
        let [_, few, last] = parts(cx);
        assert_eq!(few.bottom(), gpui::px(760.0 - 24.0));
        assert!(last.bottom() < few.top());
        cx.update(|_, cx| {
            app.update(cx, |session| {
                // The model sorts them: "Bass Heavy" stays the first.
                let names = demo::profiles()
                    .into_iter()
                    .chain((0..30).map(|index| format!("Profile {index}")))
                    .collect();
                let event = DaemonEvent::Profiles { names, saved: None };
                session.apply_event(AppEvent::Daemon(event));
            });
        });
        cx.run_until_parked();
        let [save, import, first] = parts(cx);
        assert_eq!(import, few);
        assert!(save.bottom() < first.top());
        // The rows end at the list's lower edge, 32 above "Import and export".
        let end = testing::bounds(cx, "profiles").bottom();
        assert_eq!(import.top() - end, gpui::px(32.0));
        assert!(testing::bounds(cx, "profile-Vocal Forward").top() > end);
        // In one column the list shows six rows and scrolls inside the page.
        resize(cx, 720.0, 480.0);
        let shown = testing::bounds(cx, "profiles").bottom()
            - testing::bounds(cx, "profile-Bass Heavy").top();
        assert_eq!(shown, gpui::px(52.0) * LIST_ROWS);
    }

    #[gpui::test]
    fn naming_and_renaming_move_no_row(cx: &mut TestAppContext) {
        let (_app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let row = |cx: &mut VisualTestContext| testing::bounds(cx, "profile-Vocal Forward");
        let before = row(cx);
        testing::click(cx, "save-current");
        assert!(testing::shown(cx, "save-field"));
        assert_eq!(row(cx), before);
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            page.update(cx, |page, cx| page.start_rename("Late Night", window, cx));
        });
        cx.run_until_parked();
        assert!(testing::shown(cx, "rename-field"));
        assert_eq!(row(cx), before);
    }

    #[gpui::test]
    fn the_device_in_use_is_tagged_and_a_narrow_column_narrows_the_select_first(
        cx: &mut TestAppContext,
    ) {
        let (_app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let widths = |cx: &mut VisualTestContext| {
            ["device-name", "device-profile"].map(|part| testing::bounds(cx, part).size.width)
        };
        let (narrow, wide) = DEVICE_SELECT_W;
        resize(cx, 1240.0, 760.0);
        assert!(testing::shown(cx, "device-active"));
        let [name, select] = widths(cx);
        assert!(name > DEVICE_NAME_W);
        assert_eq!(select, wide);
        // The narrowest two columns (wider here than in the app, which has the rail).
        resize(cx, 865.0, 600.0);
        let [name, select] = widths(cx);
        assert_eq!(name, DEVICE_NAME_W);
        assert!(narrow <= select && select < wide, "{select:?}");
    }

    #[gpui::test]
    fn the_name_field_starts_with_the_loaded_profile_and_saves(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        assert!(!testing::shown(cx, "save-field"));
        testing::click(cx, "save-current");
        assert!(testing::shown(cx, "save-field"));
        let name = page.read_with(cx, |page, cx| page.save_name.read(cx).text());
        assert_eq!(name.as_ref(), "Reference");
        cx.simulate_keystrokes("escape");
        assert!(!testing::shown(cx, "save-field"));
        testing::click(cx, "save-current");
        cx.simulate_keystrokes("n e w enter");
        cx.run_until_parked();
        // The sample session refuses, which shows that the model was asked to save.
        assert!(said(&app, cx).unwrap().starts_with("Demo mode"));
    }

    #[gpui::test]
    fn a_name_that_is_too_long_is_said_under_the_field(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        testing::click(cx, "save-current");
        assert!(!testing::shown(cx, "name-problem"));
        let type_long = |field: &Entity<TextInputState>, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                field.update(cx, |field, cx| field.set_text("a".repeat(251), cx));
                page.update(cx, |_, cx| cx.notify());
            });
            cx.run_until_parked();
        };
        let field = page.read_with(cx, |page, _| page.save_name.clone());
        type_long(&field, cx);
        assert!(testing::shown(cx, "name-problem"));

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            page.update(cx, |page, cx| page.start_rename("Late Night", window, cx));
        });
        cx.run_until_parked();
        assert!(!testing::shown(cx, "name-problem"));
        let field = page.read_with(cx, |page, _| page.rename.as_ref().unwrap().input.clone());
        type_long(&field, cx);
        assert!(testing::shown(cx, "name-problem"));
        // Enter leaves it there to be made shorter.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(testing::shown(cx, "rename-field") && testing::shown(cx, "name-problem"));
        let problem = NameError::TooLong.to_string();
        assert_eq!(said(&app, cx), Some(problem));
        cx.update(|_, cx| field.update(cx, |field, cx| field.set_text("short", cx)));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(!testing::shown(cx, "rename-field"));
        assert!(said(&app, cx).unwrap().starts_with("Demo mode"));
    }

    #[gpui::test]
    fn a_double_click_renames_and_escape_or_a_click_away_cancels(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let start = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                page.update(cx, |page, cx| page.start_rename("Late Night", window, cx));
            });
            cx.run_until_parked();
            assert!(testing::shown(cx, "rename-field"));
        };
        start(cx);
        cx.simulate_keystrokes("escape");
        assert!(!testing::shown(cx, "rename-field"));
        start(cx);
        let away = testing::bounds(cx, "preview-name").center();
        cx.simulate_click(away, Modifiers::none());
        cx.run_until_parked();
        assert!(!testing::shown(cx, "rename-field"));
        assert_eq!(said(&app, cx), None);
        start(cx);
        cx.simulate_keystrokes("x enter");
        cx.run_until_parked();
        assert!(!testing::shown(cx, "rename-field"));
        assert!(said(&app, cx).unwrap().starts_with("Demo mode"));
    }

    /// A second click at the same place, whatever is there now.
    fn click_again(cx: &mut VisualTestContext, at: gpui::Point<Pixels>) {
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            click_count: 2,
            ..Default::default()
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_first_profile_name_is_checked_too(cx: &mut TestAppContext) {
        let (_app, page, cx) = testing::open(cx, Session::offline(), Presets::new);
        testing::click(cx, "save-current");
        let field = page.read_with(cx, |page, _| page.save_name.clone());
        cx.update(|_, cx| {
            field.update(cx, |field, cx| field.set_text("a".repeat(251), cx));
            page.update(cx, |_, cx| cx.notify());
        });
        cx.run_until_parked();
        assert!(testing::shown(cx, "name-problem"));
    }

    #[gpui::test]
    fn a_double_click_renames_the_row_of_its_first_click(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::offline(), Presets::new);
        let feed = |event: DaemonEvent, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                app.update(cx, |session| session.apply_event(AppEvent::Daemon(event)));
            });
            cx.run_until_parked();
        };
        let loads = |name: &str| {
            let mut state = demo::state();
            state.current_preset = Some(name.to_owned());
            DaemonEvent::State(Box::new(state))
        };
        let names = |names: Vec<String>| DaemonEvent::Profiles {
            // Every file holds the sound that `loads` reports.
            saved: Some(
                names
                    .iter()
                    .map(|name| {
                        let sound = ProfileSummary::from(&demo::state());
                        (name.clone(), SavedProfile::Ready(sound))
                    })
                    .collect(),
            ),
            names,
        };
        feed(loads("Reference"), cx);
        feed(names(demo::profiles()), cx);
        let clean = testing::bounds(cx, "profile-Late Night");
        cx.update(|_, cx| app.update(cx, |session| session.model.set_preamp(-3.0)));
        cx.run_until_parked();
        assert!(testing::shown(cx, "unsaved"));
        assert_eq!(testing::bounds(cx, "profile-Late Night"), clean);

        testing::click(cx, "profile-Late Night");
        feed(loads("Late Night"), cx);
        assert!(!testing::shown(cx, "unsaved"));
        assert_eq!(testing::bounds(cx, "profile-Late Night"), clean);
        // Even if another program adds a profile between the clicks.
        let mut more = demo::profiles();
        more.insert(0, "A new one".to_owned());
        feed(names(more), cx);
        assert_ne!(testing::bounds(cx, "profile-Late Night"), clean);
        click_again(cx, clean.center());
        let renamed = page.read_with(cx, |page, _| page.rename.as_ref().map(|r| r.from.clone()));
        assert_eq!(renamed.as_deref(), Some("Late Night"));
    }

    #[gpui::test]
    fn a_long_profile_name_stays_inside_the_preview_column(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(700.0)));
        cx.update(|_, cx| {
            app.update(cx, |session| {
                let long = "n".repeat(200);
                session.apply_event(AppEvent::Daemon(DaemonEvent::Profiles {
                    names: vec![long.clone()],
                    saved: None,
                }));
                let mut state = demo::state();
                state.current_preset = Some(long);
                session.connect(state);
            });
        });
        cx.run_until_parked();
        let name = testing::bounds(cx, "preview-name");
        assert!(name.size.width > gpui::px(100.0));
        // The page margin of a window this narrow is 16.
        assert!(name.right() <= gpui::px(900.0 - 16.0), "{name:?}");
        assert!(name.left() > testing::bounds(cx, "profiles").right());
    }

    #[gpui::test]
    fn each_import_row_opens_a_dialog_with_its_name(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        for (button, title) in [
            ("load-preset", "Load preset"),
            ("load-profile", "Load profile"),
        ] {
            testing::click(cx, button);
            let shown = cx.read(|cx| app.model(cx).dialog().unwrap().purpose().title());
            assert_eq!(shown, title);
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_right_click_opens_the_menu_of_its_row_and_loads_nothing(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
        cx.run_until_parked();
        let right_click = |row: &'static str, cx: &mut VisualTestContext| {
            let at = testing::bounds(cx, row).center();
            cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
            cx.run_until_parked();
        };
        // The second press closes the first menu and opens its own.
        right_click("profile-Reference", cx);
        right_click("profile-Late Night", cx);
        assert_eq!(said(&app, cx), None, "a right click must not load");
        // The second item is Rename.
        cx.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        let renamed = page.read_with(cx, |page, _| page.rename.as_ref().map(|r| r.from.clone()));
        assert_eq!(renamed.as_deref(), Some("Late Night"));
        assert_eq!(said(&app, cx), None);
    }

    #[gpui::test]
    fn the_preview_follows_the_pointer(cx: &mut TestAppContext) {
        let (_app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let name = |cx: &mut VisualTestContext| {
            page.read_with(cx, |page, _| {
                page.previewed.as_ref().map(|shown| shown.name.clone())
            })
        };
        assert_eq!(name(cx).as_deref(), Some("Reference"));
        let row = testing::bounds(cx, "profile-Late Night").center();
        cx.simulate_mouse_move(row, None, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(name(cx).as_deref(), Some("Late Night"));
    }

    #[gpui::test]
    fn space_asks_for_a_stored_sound_first(cx: &mut TestAppContext) {
        let (app, page, cx) = testing::open(cx, Session::sample(), Presets::new);
        cx.update(|window, cx| {
            let focus = page.focus_handle(cx);
            window.focus(&focus, cx);
        });
        testing::press(cx, "space");
        assert_eq!(
            said(&app, cx).as_deref(),
            Some("B is empty: store a sound in it first")
        );
    }

    /// Both pages build their A/B controls from these.
    #[gpui::test]
    fn the_slot_controls_follow_the_slots(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), Presets::new);
        let hint = |cx: &mut VisualTestContext| cx.read(|cx| slot_controls(&app, None, cx).hint);
        assert_eq!(
            hint(cx),
            "B is empty · store the current sound there to compare"
        );
        let fill = |to, cx: &mut VisualTestContext| {
            cx.update(|_, cx| app.update(cx, |session| session.model.fake_slot(to)));
        };
        fill(SlotContent::Unknown, cx);
        assert_eq!(
            hint(cx),
            "A = current edits · B may hold a sound from before"
        );
        fill(SlotContent::Stored, cx);
        assert_eq!(hint(cx), "A = current edits · B = stored sound");
    }
}
