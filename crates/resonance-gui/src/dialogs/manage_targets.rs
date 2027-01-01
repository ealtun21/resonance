//! The target library: download target curves, turn measurements into targets, and remove
//! or restore what is there.

use std::collections::VecDeque;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Render, SharedString,
    Window, div, prelude::*,
};
use resonance_reference::reference::LibEntry;

use super::squig::{
    Item, Results, content_height, counted, forget_status, models, no_results, refresh_button,
    report, request_catalogue, sources_footer, status_line,
};
use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{
    Button, Dialog, DialogAction, EmptyState, IconButton, ListRow, ScrollArea, SearchBox,
    Segmented, Spinner, Tag, TagTone, TextInputState, dialog,
};
use crate::model::event::Changes;
use crate::model::reference::Asker;
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

/// Open the target library.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| ManageTargets::new(app.clone(), window, cx));
    let focus = {
        let view = content.read(cx);
        view.search().map_or_else(
            || view.focus.clone(),
            |search| search.read(cx).focus_handle().clone(),
        )
    };
    let dialog = Dialog::new("Manage targets")
        .width(cx.theme().size.dialog_wide_w)
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
    focus.focus(window, cx);
}

/// Hide a built-in target at once; ask before a user's file is deleted for good.
pub(super) fn remove(app: &AppHandle, entry: &LibEntry, window: &mut Window, cx: &mut App) {
    let take_out = {
        let (app, label) = (app.clone(), entry.label.clone());
        move |_: &mut Window, cx: &mut App| {
            app.update(cx, |session| {
                let removed = session.reference_mut().remove_target(&label);
                session.report(removed);
            });
        }
    };
    if entry.builtin {
        take_out(window, cx);
        return;
    }
    let question = Dialog::new("Delete target")
        .message(format!(
            "Delete \u{201c}{}\u{201d}? Its curve file is removed and cannot be restored.",
            entry.label
        ))
        .action(DialogAction::cancel("Cancel"))
        .action(DialogAction::destroy("Delete").on_click(take_out));
    dialog::open(question, window, cx);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Targets,
    Measurements,
    Yours,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Targets, Self::Measurements, Self::Yours];

    const fn label(self) -> &'static str {
        match self {
            Self::Targets => "Target curves",
            Self::Measurements => "Measurements",
            Self::Yours => "Your targets",
        }
    }

    const fn hint(self) -> &'static str {
        match self {
            Self::Targets => "Browse squig.link target curves to add to your library",
            Self::Measurements => "Add a headphone/IEM measurement as a target (L+R averaged)",
            Self::Yours => "Your current library: remove targets or reset to defaults",
        }
    }
}

/// The tab and the searches as they were left: the library opens with them again.
#[derive(Clone)]
struct LastView {
    tab: Tab,
    targets: SharedString,
    models: SharedString,
}

impl gpui::Global for LastView {}

pub(crate) struct ManageTargets {
    app: AppHandle,
    focus: FocusHandle,
    tab: Tab,
    /// The search fields of the first two tabs; each keeps its text.
    targets: Entity<TextInputState>,
    models: Entity<TextInputState>,
    results: Results,
    /// Downloads asked for here, oldest first, the order they arrive in.
    adding: VecDeque<Item>,
    /// Those that are done.
    added: Vec<Item>,
}

/// What the library has of the catalogue.
struct Owned {
    /// The names of the user's own targets.
    library: Vec<String>,
    /// What this dialog downloaded.
    added: Vec<Item>,
}

impl Owned {
    fn has(&self, item: &Item) -> bool {
        // As the library names it, also when a built-in target has that name already.
        let name = item.title().replace(['/', '\\'], "_");
        let name = name.trim();
        let there = self
            .library
            .iter()
            .any(|label| label.strip_suffix(" (added)").unwrap_or(label) == name);
        there
            && match item {
                Item::Target(_) => true,
                // Several sources measure the same model: the name does not say which it was.
                Item::Model(_) => self.added.iter().any(|added| added.is(item)),
            }
    }
}

impl ManageTargets {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        request_catalogue(&app, cx);
        // However the dialog went away, a failure it showed is no news outside it.
        cx.on_release(|this, cx| forget_status(&this.app, cx))
            .detach();
        app.subscribe_in(window, cx, |this, changes, _, cx| {
            if changes.contains(Changes::REFERENCE) {
                this.reference_changed(cx);
            }
        })
        .detach();
        let mut dialog = Self {
            app,
            focus: cx.focus_handle(),
            tab: Tab::Targets,
            targets: cx.new(|cx| TextInputState::new(window, cx)),
            models: cx.new(|cx| TextInputState::new(window, cx)),
            results: Results::new(),
            adding: VecDeque::new(),
            added: Vec::new(),
        };
        if let Some(last) = cx.try_global::<LastView>().cloned() {
            dialog.tab = last.tab;
            for (search, text) in [
                (&dialog.targets, last.targets),
                (&dialog.models, last.models),
            ] {
                search.update(cx, |search, cx| {
                    search.set_text(text, cx);
                    search.offer(cx);
                });
            }
        }
        let items = dialog.matching(cx);
        dialog.results.refresh(items.into_iter());
        dialog
    }

    /// The search field of the current tab.
    const fn search(&self) -> Option<&Entity<TextInputState>> {
        match self.tab {
            Tab::Targets => Some(&self.targets),
            Tab::Measurements => Some(&self.models),
            Tab::Yours => None,
        }
    }

    fn query(&self, cx: &App) -> SharedString {
        self.search()
            .map_or_default(|search| search.read(cx).text())
    }

    fn matching(&self, cx: &App) -> Vec<Item> {
        let query = self.query(cx);
        let reference = self.app.read(cx).reference();
        match self.tab {
            Tab::Targets => reference
                .browse_targets(&query)
                .cloned()
                .map(Item::Target)
                .collect(),
            Tab::Measurements => models(reference, &query)
                .into_iter()
                .cloned()
                .map(Item::Model)
                .collect(),
            Tab::Yours => Vec::new(),
        }
    }

    fn reference_changed(&mut self, cx: &mut Context<Self>) {
        let waiting = self.app.read(cx).reference().targets_on_their_way();
        while self.adding.len() > waiting {
            self.added.extend(self.adding.pop_front());
        }
        let items = self.matching(cx);
        self.results.refresh(items.into_iter());
        cx.notify();
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let last = LastView {
            tab: self.tab,
            targets: self.targets.read(cx).text(),
            models: self.models.read(cx).text(),
        };
        cx.set_global(last);
        forget_status(&self.app, cx);
        let items = self.matching(cx);
        self.results.replace(items.into_iter());
        cx.notify();
    }

    fn show_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = Tab::ALL.get(index) {
            self.tab = *tab;
            self.search_changed(cx);
            // With the pointer the next thing is to type; the keyboard stays on the tabs.
            if !window.last_input_was_keyboard()
                && let Some(search) = self.search().cloned()
            {
                search.read(cx).focus_handle().clone().focus(window, cx);
            }
        }
    }

    fn owned(&self, cx: &App) -> Owned {
        let library = self.app.read(cx).reference().library();
        Owned {
            library: library
                .into_iter()
                .filter(|entry| !entry.builtin)
                .map(|entry| entry.label)
                .collect(),
            added: self.added.clone(),
        }
    }

    fn add(&mut self, item: &Item, cx: &mut Context<Self>) {
        if self.adding.iter().any(|adding| adding.is(item)) || self.owned(cx).has(item) {
            return;
        }
        // Queued first: the request itself already announces a change.
        self.adding.push_back(item.clone());
        let sent = report(&self.app, cx, |reference| match item {
            Item::Model(model) => reference.fetch_measurement_as_target(model),
            Item::Target(target) => reference.fetch_target(target),
        });
        if !sent {
            self.adding.pop_back();
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on_list = self.focus.is_focused(window)
            || self
                .search()
                .is_some_and(|search| search.read(cx).focus_handle().is_focused(window));
        if !on_list || event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "enter" {
            cx.stop_propagation();
            if let Some(item) = self.results.marked().cloned() {
                self.add(&item, cx);
            }
        } else if self.results.key(key) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn catalogue(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let query = self.query(cx);
        let (nothing, tooltip) = match self.tab {
            Tab::Targets | Tab::Yours => (
                "No target curves. Switch on more sources below, or press Refresh",
                "Add this target curve to your library",
            ),
            Tab::Measurements => (
                "Type to search, or switch on more sources below",
                "Add this measurement (L+R averaged) as a target",
            ),
        };
        if self.results.len() == 0 {
            return no_results(&self.app, &query, nothing, cx);
        }
        let adding: Vec<Item> = self.adding.iter().cloned().collect();
        let owned = self.owned(cx);
        let this = cx.weak_entity();
        let on_add = this.clone();
        self.results
            .list(
                move |index, item, _| {
                    if adding.iter().any(|adding| adding.is(item)) {
                        return Some(Spinner::new().into_any_element());
                    }
                    if owned.has(item) {
                        let tag = Tag::new("added").tone(TagTone::Boost);
                        return Some(tag.into_any_element());
                    }
                    let (this, item) = (on_add.clone(), item.clone());
                    let add = Button::new(("add", index), "Add")
                        .icon(Icon::Plus)
                        .size(ControlSize::H28)
                        .tooltip(tooltip)
                        .on_click(move |_, _, cx| {
                            // Fails only when the dialog has closed meanwhile.
                            let _closed = this.update(cx, |this, cx| this.add(&item, cx));
                        });
                    Some(
                        div()
                            .flex_none()
                            .debug_selector(move || format!("add-{index}"))
                            .child(add)
                            .into_any_element(),
                    )
                },
                move |index, _, cx| {
                    let _closed = this.update(cx, |this, cx| {
                        this.results.mark(index);
                        cx.notify();
                    });
                },
            )
            .into_any_element()
    }

    fn library(&self, cx: &App) -> gpui::AnyElement {
        let entries = self.app.read(cx).reference().library();
        if entries.is_empty() {
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(EmptyState::new(
                    Icon::Target,
                    "no targets: add some from the other tabs",
                ))
                .into_any_element();
        }
        let last = entries.len() - 1;
        let rows = entries.into_iter().enumerate().map(|(index, entry)| {
            let (tag, tooltip) = if entry.builtin {
                ("built in", "Hide this built-in / generated target")
            } else {
                ("added", "Delete this user target file")
            };
            let title = entry.label.clone();
            let app = self.app.clone();
            let remove_button = IconButton::new(("remove", index), Icon::X, tooltip)
                .small()
                .danger()
                .on_click(move |_, window, cx| {
                    let entry = LibEntry {
                        label: entry.label.clone(),
                        builtin: entry.builtin,
                    };
                    remove(&app, &entry, window, cx);
                });
            ListRow::new(("target", index), title)
                .trailing(Tag::new(tag))
                .trailing(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("remove-{index}"))
                        .child(remove_button),
                )
                .when(index == last, ListRow::last)
        });
        ScrollArea::new("library")
            .flex_1()
            .min_h_0()
            .children(rows)
            .into_any_element()
    }
}

impl Render for ManageTargets {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let selected = Tab::ALL.iter().position(|tab| *tab == self.tab);
        let tabs = Tab::ALL
            .iter()
            .fold(
                Segmented::new("tabs", selected.unwrap_or_default()),
                |tabs, tab| tabs.option(tab.label()),
            )
            .label("What to show")
            .full_width()
            .on_change(cx.listener(|this, index: &usize, window, cx| {
                this.show_tab(*index, window, cx);
            }));
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .map(|row| {
                if let Some(search) = self.search() {
                    let placeholder = match self.tab {
                        Tab::Targets | Tab::Yours => "Target curve name",
                        Tab::Measurements => "Headphone or IEM name",
                    };
                    row.child(
                        SearchBox::new(search)
                            .placeholder(placeholder)
                            .size(ControlSize::H32)
                            .flex_1()
                            .min_w_0()
                            .on_change(cx.listener(|this, _, _, cx| this.search_changed(cx))),
                    )
                    .child(refresh_button(&self.app, cx))
                } else {
                    let label = match self.app.read(cx).reference().hidden_target_count() {
                        0 => "Reset to defaults".to_owned(),
                        hidden => format!("Reset to defaults ({hidden} hidden)"),
                    };
                    let app = self.app.clone();
                    row.child(
                        div().debug_selector(|| "reset-library".into()).child(
                            Button::new("reset", label)
                                .icon(Icon::ArrowCounterClockwise)
                                .size(ControlSize::H32)
                                .tooltip("Un-hide every built-in / generated target")
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |session| {
                                        session.reference_mut().reset_library();
                                    });
                                }),
                        ),
                    )
                }
            });
        let count = match self.tab {
            Tab::Targets => counted(self.results.len(), "target curve"),
            Tab::Measurements => counted(self.results.len(), "measurement"),
            Tab::Yours => String::new(),
        };
        let body = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .debug_selector(|| "dialog-manage-targets".into())
            .flex()
            .flex_col()
            .gap(t.space.s8)
            .h(content_height(window, cx))
            // Where the window is lower still, every tab shrinks alike.
            .min_h_0()
            .child(div().flex_none().child(tabs))
            .child(
                div()
                    .flex_none()
                    .text_spec(t.role(TextRole::Help))
                    .child(self.tab.hint()),
            )
            .child(controls)
            .child(status_line(&self.app, Asker::Targets, count, cx));
        match self.tab {
            Tab::Targets | Tab::Measurements => body
                .child(self.catalogue(cx))
                .child(sources_footer(&self.app, window, cx)),
            Tab::Yours => body.child(self.library(cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext, px, size};

    use resonance_reference::download::{ModelEntry, TargetEntry};

    use super::{Item, ManageTargets, Owned, Tab, open};
    use crate::dialogs::squig::tests::{asked, hear_catalogue, session};
    use crate::pages::equalize::reference::ReferenceBar;
    use crate::testing;

    #[gpui::test]
    fn targets_are_asked_for_once_each(cx: &mut TestAppContext) {
        let (session, requests) = session();
        let (app, _page, cx) = testing::open(cx, session, ManageTargets::new);
        cx.simulate_resize(size(px(900.0), px(800.0)));
        hear_catalogue(&app, cx);
        testing::click(cx, "add-1");
        testing::click(cx, "add-0");
        let asked = asked(&requests);
        assert!(asked.contains(&"target JM-1".to_owned()), "{asked:?}");
        assert_eq!(asked.len(), 2, "{asked:?}");
    }

    #[test]
    fn what_the_library_has_is_not_offered_again() {
        let target = |name: &str| {
            Item::Target(TargetEntry {
                source: "Lab".to_owned(),
                name: name.to_owned(),
                base_url: "https://example.invalid/".to_owned(),
            })
        };
        let model = |source: &str| {
            Item::Model(ModelEntry {
                source: source.to_owned(),
                display: "Aria".to_owned(),
                file: "Aria".to_owned(),
                base_url: format!("https://{source}.invalid/"),
                kind: "IEMs".to_owned(),
            })
        };
        let mut owned = Owned {
            library: ["Free Field", "Diffuse Field (added)", "A_B", "Aria"]
                .map(str::to_owned)
                .into(),
            added: vec![model("lab")],
        };
        for name in ["Free Field", "Diffuse Field", "A/B"] {
            assert!(owned.has(&target(name)), "{name}");
        }
        assert!(!owned.has(&target("JM-1")));
        // The same model from another source is another curve.
        assert!(owned.has(&model("lab")) && !owned.has(&model("other")));
        owned.library.clear();
        assert!(!owned.has(&target("Free Field")) && !owned.has(&model("lab")));
    }

    #[gpui::test]
    fn the_tab_row_stays_put_on_every_tab(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        for (width, height) in [(700.0, 500.0), (900.0, 700.0), (1400.0, 900.0)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.update(|window, cx| open(&app, window, cx));
            cx.run_until_parked();
            hear_catalogue(&app, cx);
            let first = testing::bounds(cx, "dialog-manage-targets");
            // The tabs have the focus after the search field: walk them by keyboard.
            cx.simulate_keystrokes("shift-tab right");
            for _ in 0..2 {
                cx.run_until_parked();
                assert_eq!(testing::bounds(cx, "dialog-manage-targets"), first);
                cx.simulate_keystrokes("right");
            }
            cx.update(crate::kit::dialog::close);
        }
    }

    #[gpui::test]
    fn the_tab_and_searches_come_back(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, page, cx) = testing::open(cx, session, ManageTargets::new);
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.models
                    .update(cx, |search, cx| search.set_text("hd 600", cx));
                page.show_tab(Tab::Measurements as usize, window, cx);
            });
        });
        let again = cx.update(|window, cx| cx.new(|cx| ManageTargets::new(app, window, cx)));
        cx.read(|cx| {
            let again = again.read(cx);
            assert_eq!(again.tab, Tab::Measurements);
            assert_eq!(again.models.read(cx).text(), "hd 600");
        });
    }

    #[gpui::test]
    fn a_built_in_target_hides_and_comes_back(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, page, cx) = testing::open(cx, session, ManageTargets::new);
        cx.simulate_resize(size(px(900.0), px(900.0)));
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.show_tab(Tab::Yours as usize, window, cx);
            });
        });
        cx.run_until_parked();
        let hidden = |cx: &gpui::VisualTestContext| {
            cx.read(|cx| app.read(cx).reference().hidden_target_count())
        };
        assert_eq!(hidden(cx), 0);
        testing::click(cx, "remove-0");
        assert_eq!(hidden(cx), 1);
        testing::click(cx, "reset-library");
        assert_eq!(hidden(cx), 0);
    }
}
