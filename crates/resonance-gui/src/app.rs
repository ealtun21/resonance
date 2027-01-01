//! The app state as gpui sees it: one entity around the [`Session`], a small one for the
//! data that changes 30 times a second, and the [`AppHandle`] every page and dialog gets.

use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, EventEmitter, Subscription, Window};

use crate::model::event::{AppEvent, Changes};
use crate::model::service::ServiceEvent;
use crate::model::session::{Session, Startup};
use crate::model::startup::{self, RunMode};
use crate::model::{MeterFrame, Model};
use crate::theme::{self, ActiveTheme, Theme};

const TICK: Duration = Duration::from_millis(100);

/// Levels, DSP load, spectrum and the clip light. It is its own entity so that a poll of
/// the daemon redraws the meters and nothing else.
#[derive(Default)]
pub(crate) struct Meters {
    pub(crate) frame: MeterFrame,
    /// Clipped within the last 250 ms.
    pub(crate) clipping: bool,
}

impl EventEmitter<Changes> for Session {}

/// The way to the app state. Cheap to clone: every view keeps its own.
#[derive(Clone)]
pub(crate) struct AppHandle {
    session: Entity<Session>,
    meters: Entity<Meters>,
}

impl AppHandle {
    /// Start the session with its background threads, the event pump and the tick, and
    /// (unless the run mode forbids it) the daemon and the tray.
    pub(crate) fn start(startup: &Startup, cx: &mut App) -> Self {
        let (sender, events) = async_channel::unbounded();
        let app = Self::around(Session::start(startup, &sender), cx);
        let started = startup::start_background(startup.run, move |result| {
            // Fails only once the UI is gone, and then nobody is left to tell.
            let _closed =
                sender.send_blocking(AppEvent::Service(ServiceEvent::LaunchStarted(result)));
        });
        match started {
            Ok(()) if startup.run == RunMode::Normal => {
                app.update(cx, |session| session.model.expect_launch_start());
            }
            Ok(()) => {}
            Err(error) => {
                eprintln!("GUI: could not start the daemon in the background: {error}");
            }
        }

        let pump = app.clone();
        cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                cx.update(|cx| {
                    pump.update(cx, |session| {
                        session.apply_event(event);
                        // One redraw for everything that queued up meanwhile.
                        while let Ok(event) = events.try_recv() {
                            session.apply_event(event);
                        }
                    });
                });
            }
        })
        .detach();

        let ticker = app.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                cx.update(|cx| ticker.update(cx, Session::tick));
            }
        })
        .detach();

        let session = app.session.clone();
        cx.on_app_quit(move |cx| {
            // Every way out of the app awaits this: the last commands must reach the daemon.
            session.update(cx, |session, _| {
                session.shutdown();
                session.flush()
            })
        })
        .detach();
        app
    }

    /// For tests: no threads, no pump, no tick. Feed events through [`Self::update`].
    #[cfg(test)]
    pub(crate) fn test(session: Session, cx: &mut App) -> Self {
        Self::around(session, cx)
    }

    fn around(session: Session, cx: &mut App) -> Self {
        let app = Self {
            session: cx.new(|_| session),
            meters: cx.new(|_| Meters::default()),
        };
        app.apply_theme(cx);
        app
    }

    pub(crate) fn read<'a>(&self, cx: &'a App) -> &'a Session {
        self.session.read(cx)
    }

    pub(crate) fn model<'a>(&self, cx: &'a App) -> &'a Model {
        &self.read(cx).model
    }

    /// Make a change. Every view that asked for what it changed is redrawn afterwards.
    /// Not from inside another `update`.
    pub(crate) fn update<R>(&self, cx: &mut App, change: impl FnOnce(&mut Session) -> R) -> R {
        let (result, changes) = self.session.update(cx, |session, _| {
            let result = change(session);
            (result, session.settle())
        });
        self.publish(changes, cx);
        result
    }

    /// Redraw the calling view whenever one of `what` changes.
    pub(crate) fn redraw_on<V: 'static>(&self, what: Changes, cx: &mut Context<V>) {
        cx.subscribe(&self.session, move |_, _, changes: &Changes, cx| {
            if changes.intersects(what) {
                cx.notify();
            }
        })
        .detach();
    }

    /// Run `on_change` with every set of changes (never `Changes::METERS`: observe
    /// [`Self::meters`] for those). Keep the subscription or detach it.
    pub(crate) fn subscribe_in<V: 'static>(
        &self,
        window: &Window,
        cx: &mut Context<V>,
        mut on_change: impl FnMut(&mut V, Changes, &mut Window, &mut Context<V>) + 'static,
    ) -> Subscription {
        cx.subscribe_in(
            &self.session,
            window,
            move |view, _, changes, window, cx| {
                on_change(view, *changes, window, cx);
            },
        )
    }

    /// The meters. A view that shows them calls `cx.observe(app.meters(), |_, _, cx|
    /// cx.notify()).detach()` once and reads `app.meters().read(cx)` when it renders.
    pub(crate) const fn meters(&self) -> &Entity<Meters> {
        &self.meters
    }

    fn publish(&self, changes: Changes, cx: &mut App) {
        if changes.contains(Changes::METERS) {
            let model = self.model(cx);
            let (frame, clipping) = (model.frame().clone(), model.is_clipping());
            self.meters.update(cx, |meters, cx| {
                (meters.frame, meters.clipping) = (frame, clipping);
                cx.notify();
            });
        }
        if changes.contains(Changes::PREFS) {
            self.apply_theme(cx);
        }
        let rest = changes.without(Changes::METERS);
        if !rest.is_empty() {
            self.session.update(cx, |_, cx| cx.emit(rest));
        }
        if changes.contains(Changes::QUIT) {
            cx.quit();
        }
    }

    /// The look the settings ask for: theme and zoom.
    fn apply_theme(&self, cx: &mut App) {
        let wanted = theme_named(&self.model(cx).prefs().theme);
        if theme::current(cx) != wanted {
            theme::set_theme(wanted, cx);
        }
        let scale = self.model(cx).prefs().zoom.scale();
        if cx.theme().scale.total_cmp(&scale).is_ne() {
            theme::set_scale(scale, cx);
        }
    }
}

/// The theme a stored or typed name means: "Breeze Dark", "breeze-dark" and "breezedark"
/// are the same. A name nobody knows gives the default look.
fn theme_named(name: &str) -> Theme {
    let key = |text: &str| -> String {
        text.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|letter| letter.to_ascii_lowercase())
            .collect()
    };
    let wanted = key(name);
    Theme::ALL
        .into_iter()
        .find(|theme| key(theme.label()) == wanted)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::prefs::{Page, Prefs, UiMode};
    use gpui::TestAppContext;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn themes_are_found_by_loose_names() {
        assert_eq!(theme_named("Breeze Dark"), Theme::BreezeDark);
        assert_eq!(theme_named("breeze-dark"), Theme::BreezeDark);
        assert_eq!(theme_named("Native (auto)"), Theme::NativeAuto);
        assert_eq!(theme_named("light"), Theme::Light);
        assert_eq!(theme_named("no such look"), Theme::default());
    }

    #[test]
    fn labels_round_trip() {
        for theme in Theme::ALL {
            assert_eq!(theme_named(theme.label()), theme);
        }
    }

    #[test]
    fn old_saved_labels_still_import() {
        for (label, theme) in [
            // The default before Ember: a settings file that names it keeps it.
            ("Nocturne", Theme::Nocturne),
            ("Native (auto)", Theme::NativeAuto),
            ("Native Dark", Theme::NativeDark),
            ("Native Light", Theme::NativeLight),
            ("Breeze Dark", Theme::BreezeDark),
            ("Gruvbox", Theme::Gruvbox),
            ("Nord", Theme::Nord),
            ("Matrix", Theme::Matrix),
            ("Light", Theme::Light),
            ("Matugen (auto)", Theme::MatugenAuto),
        ] {
            assert_eq!(theme_named(label), theme);
        }
        assert_eq!(Theme::default(), Theme::Ember);
        assert_eq!(theme_named(&Prefs::default().theme), Theme::Ember);
    }

    struct Watcher;

    impl gpui::Render for Watcher {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            gpui::Empty
        }
    }

    #[gpui::test]
    fn a_change_reaches_only_those_who_asked_for_it(cx: &mut TestAppContext) {
        let app = cx.update(|cx| AppHandle::test(Session::sample(), cx));
        let seen = Rc::new(Cell::new(Changes::NONE));
        let meters = Rc::new(Cell::new(0));
        let (_watcher, cx) = cx.add_window_view(|window, cx| {
            let seen = Rc::clone(&seen);
            app.subscribe_in(window, cx, move |_, changes, _, _| {
                seen.set(seen.get() | changes);
            })
            .detach();
            let meters = Rc::clone(&meters);
            cx.observe(app.meters(), move |_, _, _| meters.set(meters.get() + 1))
                .detach();
            Watcher
        });

        cx.update(|_, cx| app.update(cx, |session| session.go_to(Page::Mixer)));
        cx.run_until_parked();
        assert_eq!(seen.get(), Changes::PREFS);
        assert_eq!(meters.get(), 0);
        assert_eq!(cx.read(|cx| app.read(cx).page()), Page::Mixer);

        // A meter frame redraws the meters and is not announced to the pages.
        seen.set(Changes::NONE);
        cx.update(|_, cx| app.publish(Changes::METERS, cx));
        cx.run_until_parked();
        assert_eq!(seen.get(), Changes::NONE);
        assert_eq!(meters.get(), 1);
    }

    #[gpui::test]
    fn the_theme_follows_the_settings(cx: &mut TestAppContext) {
        let app = cx.update(|cx| {
            theme::init(Theme::default(), cx).expect("fonts");
            AppHandle::test(Session::sample(), cx)
        });
        cx.update(|cx| {
            app.update(cx, |session| {
                session
                    .model
                    .update_prefs(|prefs| "Nord".clone_into(&mut prefs.theme));
                session.set_mode(UiMode::Advanced);
            });
        });
        assert_eq!(cx.read(theme::current), Theme::Nord);
    }
}
