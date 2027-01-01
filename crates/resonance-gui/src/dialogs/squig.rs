//! The squig.link browser: find a headphone measurement and load it. The list, the status
//! line and the sources footer are shared with the target library dialog.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, Pixels, Render, Role, ScrollStrategy, SharedString, UniformListScrollHandle,
    Window, div, prelude::*,
};
use resonance_reference::download::{ModelEntry, SourceMeta, TargetEntry};

use crate::app::AppHandle;
use crate::icons::{Icon, icon};
use crate::kit::{
    Button, Dialog, DialogAction, Divider, EmptyState, Pill, ScrollArea, SearchBox, SectionHead,
    Select, SelectItem, Spinner, TextInputState, VirtualList, dialog,
};
use crate::model::event::Changes;
use crate::model::reference::{Asker, DownloadOutcome, RefError, ReferenceModel, SourceSelection};
use crate::model::session::Session;
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// Rows Page Up and Page Down move by.
const PAGE_ROWS: usize = 8;
/// Share of the window height a list dialog's content takes, up to its largest size.
const WINDOW_SHARE: f32 = 0.7;

/// Open the measurement browser.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| SquigBrowser::new(app.clone(), window, cx));
    let search = content.read(cx).search.clone();
    let dialog = Dialog::new("Browse measurements")
        .width(cx.theme().size.dialog_wide_w)
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
    search.read(cx).focus_handle().clone().focus(window, cx);
}

// ── Shared with the target library ─────────────────────────────────────────

/// Something the catalogue offers.
#[derive(Clone)]
pub(super) enum Item {
    Model(ModelEntry),
    Target(TargetEntry),
}

impl Item {
    pub(super) fn title(&self) -> &str {
        match self {
            Self::Model(model) => &model.display,
            Self::Target(target) => &target.name,
        }
    }

    fn meta(&self) -> String {
        match self {
            Self::Model(model) => format!("{} · {}", model.source, model.kind),
            Self::Target(target) => target.source.clone(),
        }
    }

    /// Whether both stand for the same file.
    pub(super) fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Model(a), Self::Model(b)) => a.base_url == b.base_url && a.file == b.file,
            (Self::Target(a), Self::Target(b)) => a.base_url == b.base_url && a.name == b.name,
            (Self::Model(_), Self::Target(_)) | (Self::Target(_), Self::Model(_)) => false,
        }
    }
}

/// The rows of a catalogue list, the marked one, and its scroll position.
pub(super) struct Results {
    // Shared with the closure that builds the visible rows, which outlives the render call.
    items: Rc<[Item]>,
    marked: usize,
    scroll: UniformListScrollHandle,
}

impl Results {
    pub(super) fn new() -> Self {
        Self {
            items: Rc::new([]),
            marked: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn get(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }

    /// The row Enter acts on.
    pub(super) fn marked(&self) -> Option<&Item> {
        self.get(self.marked)
    }

    pub(super) const fn mark(&mut self, index: usize) {
        self.marked = index;
    }

    /// New rows for the same query: the mark stays.
    pub(super) fn refresh(&mut self, items: impl Iterator<Item = Item>) {
        self.items = items.collect();
        self.marked = self.marked.min(self.len().saturating_sub(1));
    }

    /// Rows for another query: back to the top.
    pub(super) fn replace(&mut self, items: impl Iterator<Item = Item>) {
        self.items = items.collect();
        self.marked = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// Moves the mark for a list key; `false` for any other key.
    pub(super) fn key(&mut self, key: &str) -> bool {
        let last = self.len().saturating_sub(1);
        self.marked = match key {
            "up" => self.marked.saturating_sub(1),
            "down" => (self.marked + 1).min(last),
            "pageup" => self.marked.saturating_sub(PAGE_ROWS),
            "pagedown" => (self.marked + PAGE_ROWS).min(last),
            _ => return false,
        };
        self.scroll
            .scroll_to_item(self.marked, ScrollStrategy::Nearest);
        true
    }

    /// The list. `trailing` builds the right end of a row, `on_click` gets its index.
    pub(super) fn list(
        &self,
        trailing: impl Fn(usize, &Item, &App) -> Option<AnyElement> + 'static,
        on_click: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> VirtualList {
        let (items, marked) = (Rc::clone(&self.items), self.marked);
        let on_click = Rc::new(on_click);
        VirtualList::new("results", self.len(), move |range, _, cx| {
            range
                .filter_map(|index| Some((index, items.get(index)?)))
                .map(|(index, item)| {
                    let on_click = Rc::clone(&on_click);
                    row(index, item, index == marked, cx)
                        .children(trailing(index, item, cx))
                        .on_click(move |_, window, cx| on_click(index, window, cx))
                })
                .collect()
        })
        .track(&self.scroll)
        .flex_1()
        .min_h_0()
    }
}

fn row(index: usize, item: &Item, marked: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = cx.theme();
    let title = SharedString::from(item.title().to_owned());
    let (hover, tint) = (t.accent_tint(Tint::Hover), t.accent_tint(Tint::Active));
    div()
        .id(("result", index))
        .debug_selector(move || format!("result-{index}"))
        .role(Role::ListItem)
        .aria_label(title.clone())
        .aria_selected(marked)
        .w_full()
        .h(t.height.menu_row_two_line)
        .flex()
        .items_center()
        .gap(t.space.s10)
        .pl(t.space.s10)
        .pr(t.space.s12)
        .rounded(t.radius.control)
        .cursor_pointer()
        .map(|row| {
            if marked {
                row.bg(tint)
            } else {
                row.hover(|s| s.bg(hover))
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_spec(t.role(TextRole::RowTitle))
                        .child(title),
                )
                .child(
                    div()
                        .truncate()
                        .text_spec(t.role(TextRole::RowMeta))
                        .child(item.meta()),
                ),
        )
}

/// The models a query finds, best match first: "hd650" and "hd 650" find the same. All of
/// them for an empty query.
pub(super) fn models<'a>(reference: &'a ReferenceModel, query: &str) -> Vec<&'a ModelEntry> {
    if query.trim().is_empty() {
        reference.browse_models(query).collect()
    } else {
        reference.search_models(query, usize::MAX)
    }
}

/// Ask for the catalogue when a dialog opens, which starts without old messages.
pub(super) fn request_catalogue(app: &AppHandle, cx: &mut App) {
    forget_status(app, cx);
    report(app, cx, ReferenceModel::ensure_catalogue);
}

/// What was said about the last search says nothing about the next one.
pub(super) fn forget_status(app: &AppHandle, cx: &mut App) {
    app.update(cx, Session::forget_download_status);
}

/// Run a downloader request; `false` when it failed, which a toast then says.
pub(super) fn report(
    app: &AppHandle,
    cx: &mut App,
    request: impl FnOnce(&mut ReferenceModel) -> Result<(), RefError>,
) -> bool {
    app.update(cx, |session| {
        let sent = request(session.reference_mut());
        session.report(sent).is_some()
    })
}

/// The height of a list dialog's content.
pub(super) fn content_height(window: &Window, cx: &App) -> Pixels {
    (window.viewport_size().height * WINDOW_SHARE).min(cx.theme().size.dialog_tall_h)
}

pub(super) fn refresh_button(app: &AppHandle, cx: &App) -> impl IntoElement + use<> {
    let busy = app.read(cx).reference().is_downloading();
    let app = app.clone();
    let button = Button::new("refresh", "Refresh")
        .icon(Icon::ArrowsClockwise)
        .size(ControlSize::H32)
        .tooltip("Re-fetch source indexes from squig.link")
        .on_click(move |_, _, cx| {
            // The old message is not what this run found.
            forget_status(&app, cx);
            report(&app, cx, ReferenceModel::refresh_catalogue);
        })
        .when(busy, Button::disabled);
    div()
        .flex()
        .flex_none()
        .debug_selector(|| "refresh".into())
        .child(button)
}

/// "1 measurement", "2003 measurements".
pub(super) fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

/// What the downloader is doing or said last to this dialog, and a count.
pub(super) fn status_line(
    app: &AppHandle,
    asker: Asker,
    count: String,
    cx: &App,
) -> impl IntoElement + use<> {
    let t = cx.theme();
    let reference = app.read(cx).reference();
    let busy = reference.is_downloading();
    let said = reference.download_status(asker);
    let failed = said.is_some_and(|said| said.outcome == DownloadOutcome::Failed);
    let text = match said {
        Some(said) => said.text.clone(),
        None if busy => "Loading…".to_owned(),
        None => String::new(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s8)
        .h(t.size.slider_box)
        .text_spec(t.role(TextRole::Caption))
        .children(busy.then(Spinner::new))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .debug_selector(|| "download-status".into())
                .when(failed, |line| line.text_color(t.cut))
                .child(text),
        )
        .child(div().flex_none().child(count))
}

/// What a list without rows says.
pub(super) fn no_results(
    app: &AppHandle,
    query: &str,
    nothing: &'static str,
    cx: &App,
) -> AnyElement {
    let t = cx.theme();
    let reference = app.read(cx).reference();
    let content = if reference.catalogue().is_none() && reference.is_downloading() {
        div()
            .flex()
            .items_center()
            .gap(t.space.s8)
            .text_spec(t.role(TextRole::Body))
            .child(Spinner::new())
            .child("Loading the lists…")
            .into_any_element()
    } else if reference.catalogue().is_some_and(|c| c.sources.is_empty()) {
        // Not even the list of sites came, so there is nothing to enable or to search.
        let text = "No lists yet. Check the internet connection, then press Refresh";
        div()
            .debug_selector(|| "no-lists".into())
            .child(EmptyState::new(Icon::Globe, text))
            .into_any_element()
    } else if query.trim().is_empty() || reference.catalogue().is_none() {
        EmptyState::new(Icon::Globe, nothing).into_any_element()
    } else {
        EmptyState::new(
            Icon::MagnifyingGlass,
            format!("Nothing matches \u{201c}{}\u{201d}", query.trim()),
        )
        .hint("Try another name, or switch on more sources below")
        .into_any_element()
    };
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .debug_selector(|| "no-results".into())
        .child(content)
        .into_any_element()
}

/// The enabled sources first, each half by name: they are the ones in sight.
fn ordered(sources: &[SourceMeta]) -> Vec<&SourceMeta> {
    let mut sources: Vec<_> = sources.iter().collect();
    sources.sort_by_cached_key(|source| (!source.enabled, source.name.to_lowercase()));
    sources
}

/// The squig.link sites to search, each switched on or off. A low window folds them away,
/// so the list above keeps its height.
pub(super) fn sources_footer(
    app: &AppHandle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let low = window.viewport_size().height < cx.theme().size.dialog_tall_h;
    let unfolded = window.use_keyed_state("sources-unfolded", cx, |_, _| false);
    let open = !low || *unfolded.read(cx);
    let t = cx.theme();
    let sources = app
        .read(cx)
        .reference()
        .catalogue()
        .map_or(&[][..], |catalogue| &catalogue.sources);
    let select = |id: &'static str, tooltip: &'static str, selection: SourceSelection| {
        let app = app.clone();
        Button::new(id, id)
            .ghost()
            .size(ControlSize::H28)
            .tooltip(tooltip)
            .on_click(move |_, _, cx| {
                report(&app, cx, |reference| reference.select_sources(selection));
            })
    };
    let chips = ordered(sources).into_iter().map(|source| {
        let (app, id) = (app.clone(), source.id.clone());
        let label = if source.enabled && !source.loaded {
            format!("{}…", source.name)
        } else {
            source.name.clone()
        };
        Pill::new(SharedString::from(source.id.clone()), label, source.enabled)
            .size(ControlSize::H28)
            .tooltip("Toggle this squig.link source on/off")
            .on_change(move |_, _, cx| {
                report(&app, cx, |reference| reference.toggle_source(&id));
            })
    });
    let enabled = sources.iter().filter(|source| source.enabled).count();
    let count = format!("{enabled} of {}", sources.len());
    let title = if low {
        let toggle = Button::new("sources-toggle", format!("Sources ({count})"))
            .ghost()
            .size(ControlSize::H28)
            .icon(if open { Icon::CaretUp } else { Icon::CaretDown })
            .tooltip("Show or hide the squig.link sources")
            .on_click(move |_, _, cx| {
                unfolded.update(cx, |unfolded, cx| {
                    *unfolded = !*unfolded;
                    cx.notify();
                });
            });
        div()
            .flex()
            .debug_selector(|| "sources-toggle".into())
            .child(toggle)
            .into_any_element()
    } else {
        SectionHead::new("Sources").note(count).into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(t.space.s8)
        .child(Divider::horizontal())
        .child(
            div()
                .flex()
                .items_center()
                .gap(t.space.s4)
                .child(div().flex_1().flex().child(title))
                .child(select(
                    "All",
                    "Enable every squig.link source",
                    SourceSelection::All,
                ))
                .child(select(
                    "None",
                    "Disable every source",
                    SourceSelection::None,
                ))
                .child(select(
                    "Default",
                    "Restore the built-in default source selection",
                    SourceSelection::Default,
                )),
        )
        .children((open && !sources.is_empty()).then(|| {
            ScrollArea::new("sources").h(t.height.input * 3.0).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(t.space.s6)
                    .p(t.size.focus_ring + t.size.focus_offset)
                    .children(chips),
            )
        }))
}

// ── Browse measurements ────────────────────────────────────────────────────

pub(crate) struct SquigBrowser {
    app: AppHandle,
    focus: FocusHandle,
    search: Entity<TextInputState>,
    /// Show the models of this source only.
    source: Option<String>,
    results: Results,
    /// The row whose measurement was asked for last.
    fetching: Option<Item>,
    /// Measurements fetched before the dialog opened: one more closes it.
    fetched_before: u64,
}

/// What was searched for last: the browser opens with it again.
#[derive(Clone)]
struct LastQuery(String);

impl gpui::Global for LastQuery {}

impl SquigBrowser {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        request_catalogue(&app, cx);
        // However the dialog went away, a failure it showed is no news outside it.
        cx.on_release(|this, cx| forget_status(&this.app, cx))
            .detach();
        app.subscribe_in(window, cx, |this, changes, window, cx| {
            if changes.contains(Changes::REFERENCE) {
                this.reference_changed(window, cx);
            }
        })
        .detach();
        let mut browser = Self {
            focus: cx.focus_handle(),
            search: cx.new(|cx| TextInputState::new(window, cx)),
            source: None,
            results: Results::new(),
            fetching: None,
            fetched_before: app.read(cx).reference().measurements_fetched(),
            app,
        };
        if let Some(LastQuery(query)) = cx.try_global().cloned() {
            browser.search.update(cx, |search, cx| {
                search.set_text(query, cx);
                search.offer(cx);
            });
        }
        let items = browser.matching(cx);
        browser.results.refresh(items.into_iter());
        browser
    }

    fn matching(&self, cx: &App) -> Vec<Item> {
        let query = self.search.read(cx).text();
        models(self.app.read(cx).reference(), &query)
            .into_iter()
            .filter(|model| {
                self.source
                    .as_ref()
                    .is_none_or(|source| *source == model.source)
            })
            .cloned()
            .map(Item::Model)
            .collect()
    }

    fn reference_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reference = self.app.read(cx).reference();
        if reference.measurements_fetched() > self.fetched_before {
            dialog::close(window, cx);
            return;
        }
        if !reference.is_fetching_measurement() {
            self.fetching = None;
        }
        if self
            .source
            .as_ref()
            .is_some_and(|name| !self.sources(cx).contains(name))
        {
            self.source = None;
        }
        let items = self.matching(cx);
        self.results.refresh(items.into_iter());
        cx.notify();
    }

    /// The sources that have models in the list.
    fn sources(&self, cx: &App) -> Vec<String> {
        self.app
            .read(cx)
            .reference()
            .catalogue()
            .iter()
            .flat_map(|catalogue| &catalogue.sources)
            .filter(|source| source.enabled)
            .map(|source| source.name.clone())
            .collect()
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().to_string();
        cx.set_global(LastQuery(query));
        forget_status(&self.app, cx);
        let items = self.matching(cx);
        self.results.replace(items.into_iter());
        cx.notify();
    }

    fn fetch(&mut self, index: usize, cx: &mut Context<Self>) {
        self.results.mark(index);
        let Some(item) = self.results.get(index).cloned() else {
            return;
        };
        let Item::Model(model) = &item else {
            return;
        };
        if report(&self.app, cx, |reference| {
            reference.fetch_measurement(model)
        }) {
            self.fetching = Some(item);
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        // A focused button or source pill answers Enter itself.
        let on_list =
            self.focus.is_focused(window) || self.search.read(cx).focus_handle().is_focused(window);
        let key = event.keystroke.key.as_str();
        if on_list && key == "enter" {
            cx.stop_propagation();
            self.fetch(self.results.marked, cx);
        } else if on_list && self.results.key(key) {
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for SquigBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let sources = self.sources(cx);
        let selected = self
            .source
            .as_ref()
            .and_then(|source| sources.iter().position(|name| name == source))
            .map_or(0, |index| index + 1);
        let filter = Select::new("source", Some(selected))
            .label("Source")
            .leading_icon(Icon::Funnel)
            .searchable()
            .w(t.size.menu_min_w)
            .item(SelectItem::new("All sources"))
            .items(sources.clone())
            .on_change(cx.listener(move |this, index: &usize, window, cx| {
                this.source = index
                    .checked_sub(1)
                    .and_then(|index| sources.get(index).cloned());
                this.search_changed(cx);
                let search = this.search.read(cx).focus_handle().clone();
                window.focus(&search, cx);
            }));
        let query = self.search.read(cx).text();
        let list = if self.results.len() == 0 {
            no_results(
                &self.app,
                &query,
                "No models. Switch on a source below, or press Refresh",
                cx,
            )
        } else {
            let (fetching, marked) = (self.fetching.clone(), self.results.marked);
            let this = cx.weak_entity();
            self.results
                .list(
                    move |index, item, cx| {
                        let t = cx.theme();
                        if fetching.as_ref().is_some_and(|fetching| fetching.is(item)) {
                            Some(Spinner::new().into_any_element())
                        } else if index == marked {
                            let glyph = icon(Icon::DownloadSimple).size(t.size.icon_md);
                            Some(glyph.color(t.accent).into_any_element())
                        } else {
                            None
                        }
                    },
                    move |index, _, cx| {
                        // Fails only when the dialog has closed meanwhile.
                        let _closed = this.update(cx, |this, cx| this.fetch(index, cx));
                    },
                )
                .into_any_element()
        };
        let count = counted(self.results.len(), "measurement");
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .debug_selector(|| "dialog-squig".into())
            .flex()
            .flex_col()
            .gap(t.space.s8)
            .h(content_height(window, cx))
            // Where the window is lower still, every tab shrinks alike.
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(t.space.s8)
                    .child(
                        SearchBox::new(&self.search)
                            .placeholder("Headphone or IEM name")
                            .size(ControlSize::H32)
                            .flex_1()
                            .min_w_0()
                            .on_change(cx.listener(|this, _, _, cx| this.search_changed(cx))),
                    )
                    .child(filter)
                    .child(refresh_button(&self.app, cx)),
            )
            .child(status_line(&self.app, Asker::Measurements, count, cx))
            .child(list)
            .child(sources_footer(&self.app, window, cx))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::mpsc::Receiver;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use resonance_ipc::curve::RefCurve;
    use resonance_reference::download::{
        Catalog, DlCmd, DlEvent, Fetched, ModelEntry, SourceMeta, TargetEntry,
    };

    use super::{Asker, DownloadOutcome, counted, open, ordered};
    use crate::app::AppHandle;
    use crate::model::event::AppEvent;
    use crate::model::reference::RefEvent;
    use crate::model::session::Session;
    use crate::pages::equalize::reference::ReferenceBar;
    use crate::testing;

    /// A session whose downloads go to the receiver, never to a thread.
    pub(in crate::dialogs) fn session() -> (Session, Receiver<DlCmd>) {
        let mut session = Session::sample();
        let requests = session.reference_mut().fake_downloader();
        (session, requests)
    }

    pub(in crate::dialogs) fn hear(app: &AppHandle, event: DlEvent, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session.apply_event(AppEvent::Reference(RefEvent::Download(event)));
            });
        });
        cx.run_until_parked();
    }

    pub(in crate::dialogs) fn hear_catalogue(app: &AppHandle, cx: &mut VisualTestContext) {
        let model = |display: &str| ModelEntry {
            source: "Lab".to_owned(),
            display: display.to_owned(),
            file: display.to_owned(),
            base_url: "https://example.invalid/".to_owned(),
            kind: "Headphones".to_owned(),
        };
        let target = |name: &str| TargetEntry {
            source: "Lab".to_owned(),
            name: name.to_owned(),
            base_url: "https://example.invalid/".to_owned(),
        };
        let catalogue = Catalog {
            sources: vec![SourceMeta {
                id: "lab".to_owned(),
                name: "Lab".to_owned(),
                enabled: true,
                loaded: true,
            }],
            models: ["Aria", "Sennheiser HD600", "Sennheiser HD650"]
                .map(model)
                .into(),
            targets: ["Free Field", "JM-1"].map(target).into(),
        };
        hear(app, DlEvent::Catalog(catalogue), cx);
        hear(app, DlEvent::Busy(false), cx);
    }

    /// The names of the measurements and targets asked for since the last call.
    pub(in crate::dialogs) fn asked(requests: &Receiver<DlCmd>) -> Vec<String> {
        requests
            .try_iter()
            .filter_map(|request| match request {
                DlCmd::Fetch(model) => Some(format!("fetch {}", model.display)),
                DlCmd::FetchTarget(target) => Some(format!("target {}", target.name)),
                DlCmd::AddMeasurementTarget(model) => Some(format!("add {}", model.display)),
                DlCmd::Init
                | DlCmd::Refresh
                | DlCmd::SetEnabled(..)
                | DlCmd::SetAll(_)
                | DlCmd::SetDefault => None,
            })
            .collect()
    }

    #[test]
    fn counts_agree_with_their_noun() {
        assert_eq!(counted(1, "target curve"), "1 target curve");
        assert_eq!(counted(0, "measurement"), "0 measurements");
    }

    #[test]
    fn enabled_sources_come_first_and_the_rest_by_name() {
        let source = |name: &str, enabled| SourceMeta {
            id: name.to_owned(),
            name: name.to_owned(),
            enabled,
            loaded: enabled,
        };
        let sources = [
            source("zed", false),
            source("Bee", true),
            source("Arc", false),
            source("aden", true),
        ];
        let names: Vec<_> = ordered(&sources)
            .iter()
            .map(|source| source.name.as_str())
            .collect();
        assert_eq!(names, ["aden", "Bee", "Arc", "zed"]);
    }

    #[gpui::test]
    fn a_low_window_folds_the_sources(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        cx.simulate_resize(size(px(700.0), px(500.0)));
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        hear_catalogue(&app, cx);
        assert!(testing::shown(cx, "sources-toggle"));
        cx.simulate_resize(size(px(900.0), px(700.0)));
        assert!(!testing::shown(cx, "sources-toggle"));
    }

    #[gpui::test]
    fn typing_filters_and_enter_fetches_the_marked_row(cx: &mut TestAppContext) {
        let (session, requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        cx.simulate_resize(size(px(900.0), px(700.0)));
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        hear_catalogue(&app, cx);
        assert!(testing::shown(cx, "result-2"));
        cx.simulate_input("hd 6");
        assert!(testing::shown(cx, "result-1"));
        assert!(!testing::shown(cx, "result-2"));
        cx.simulate_keystrokes("down enter");
        assert_eq!(asked(&requests), ["fetch Sennheiser HD650"]);
        cx.simulate_input("zzz");
        assert!(testing::shown(cx, "no-results"));
        cx.update(|window, cx| {
            crate::kit::dialog::close(window, cx);
            open(&app, window, cx);
        });
        cx.run_until_parked();
        assert!(testing::shown(cx, "no-results"), "the search is kept");
        // It is there to be typed over, also by someone who clicks into the field first.
        let row = testing::bounds(cx, "refresh").center().y;
        let field = testing::bounds(cx, "download-status").left() + px(60.0);
        cx.simulate_click(point(field, row), Modifiers::none());
        cx.simulate_input("hd 6");
        assert!(testing::shown(cx, "result-1") && !testing::shown(cx, "no-results"));
    }

    #[gpui::test]
    fn each_dialog_shows_its_own_messages_and_a_new_search_starts_clean(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        cx.simulate_resize(size(px(1200.0), px(900.0)));
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        hear_catalogue(&app, cx);
        let said = |cx: &mut VisualTestContext, asker| {
            cx.read(|cx| {
                let said = app.read(cx).reference().download_status(asker);
                said.map(|said| said.text.clone())
            })
        };
        let in_the_bar = |cx: &mut VisualTestContext| {
            cx.read(|cx| app.model(cx).status().map(|status| status.text.clone()))
        };
        let fail = |cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("enter");
            let said = "fetch failed: could not reach Lab".to_owned();
            hear(&app, DlEvent::Status(said), cx);
            hear(&app, DlEvent::Busy(false), cx);
        };
        // Without an answer from the site, another entry is no way out.
        let told =
            "fetch failed: could not reach Lab. Check the internet connection, or try again later.";
        fail(cx);
        assert_eq!(said(cx, Asker::Measurements).as_deref(), Some(told));
        assert_eq!(in_the_bar(cx).as_deref(), Some(told));
        assert_eq!(said(cx, Asker::Targets), None);
        // The next search, a refresh and the closed dialog each end it, in the status bar too.
        cx.simulate_input("s");
        assert_eq!(said(cx, Asker::Measurements), None);
        assert_eq!(in_the_bar(cx), None);
        fail(cx);
        assert_eq!(in_the_bar(cx).as_deref(), Some(told));
        testing::click(cx, "refresh");
        assert_eq!(said(cx, Asker::Measurements), None);
        assert_eq!(in_the_bar(cx), None);
        hear(&app, DlEvent::Busy(false), cx);
        fail(cx);
        cx.update(crate::kit::dialog::close);
        cx.run_until_parked();
        assert_eq!(in_the_bar(cx), None);
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        assert_eq!(said(cx, Asker::Measurements), None);
    }

    #[gpui::test]
    fn lists_that_did_not_come_point_at_the_connection(cx: &mut TestAppContext) {
        let (session, _requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        cx.simulate_resize(size(px(1200.0), px(900.0)));
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        let nothing = Catalog {
            sources: Vec::new(),
            models: Vec::new(),
            targets: Vec::new(),
        };
        hear(&app, DlEvent::Busy(true), cx);
        hear(&app, DlEvent::Status("site list: io: down".to_owned()), cx);
        hear(&app, DlEvent::Catalog(nothing), cx);
        hear(&app, DlEvent::Busy(false), cx);
        // There is no source to enable, and the line above the list is an error.
        assert!(testing::shown(cx, "no-lists"));
        let said = cx.read(|cx| {
            let said = app
                .read(cx)
                .reference()
                .download_status(Asker::Measurements);
            said.map(|said| (said.text.clone(), said.outcome))
        });
        let failed = ("site list: io: down".to_owned(), DownloadOutcome::Failed);
        assert_eq!(said, Some(failed));

        testing::click(cx, "refresh");
        hear_catalogue(&app, cx);
        assert!(!testing::shown(cx, "no-lists") && testing::shown(cx, "result-1"));
    }

    #[gpui::test]
    fn a_click_fetches_and_the_dialog_closes_when_it_arrives(cx: &mut TestAppContext) {
        let (session, requests) = session();
        let (app, _bar, cx) = testing::open(cx, session, ReferenceBar::new);
        cx.simulate_resize(size(px(1200.0), px(900.0)));
        cx.update(|window, cx| open(&app, window, cx));
        cx.run_until_parked();
        hear_catalogue(&app, cx);
        testing::click(cx, "result-1");
        assert_eq!(asked(&requests), ["fetch Sennheiser HD600"]);

        hear(&app, DlEvent::Status("no channel data".to_owned()), cx);
        hear(&app, DlEvent::Busy(false), cx);
        assert!(
            testing::shown(cx, "dialog-squig"),
            "a failure keeps it open"
        );
        assert!(testing::shown(cx, "download-status"));

        testing::click(cx, "result-1");
        let fetched = Fetched {
            name: "Sennheiser HD600".to_owned(),
            iem: false,
            left: RefCurve::from_points(vec![(20.0, 80.0), (20_000.0, 80.0)]),
            right: None,
        };
        hear(&app, DlEvent::Fetched(fetched), cx);
        hear(&app, DlEvent::Busy(false), cx);
        assert!(!testing::shown(cx, "dialog-squig"));
        assert_eq!(
            cx.read(|cx| app
                .read(cx)
                .reference()
                .measurement_name()
                .map(str::to_owned)),
            Some("Sennheiser HD600".to_owned())
        );
    }
}
