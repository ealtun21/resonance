//! The target customizer: tilt, bass, ear gain and treble on top of the selected target.
//! `Customizer` is the view: a popover of the graph card head holds one, [`open`] shows
//! one in a dialog.

use gpui::{
    App, AppContext, Context, Entity, IntoElement, Render, SharedString, Window, div, prelude::*,
    relative,
};

use super::{file_browser, manage_targets};
use crate::app::AppHandle;
use crate::curve::{CurvePoint, ViewRange};
use crate::icons::Icon;
use crate::kit::{
    Button, Dialog, DialogAction, Fill, MiniPlot, NumberField, ScrollArea, Series, Sign, Slider,
    TextInput, TextInputState, ValueRange, dialog, format_number,
};
use crate::model::browser::Purpose;
use crate::model::event::Changes;
use crate::model::reference::Adjustment;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

/// The preview shows this many dB above and below the target's mean level.
const PREVIEW_DB: f32 = 15.0;
const PREVIEW_POINTS: usize = 160;
/// Values this close to zero are not coloured as boost or cut.
const NEUTRAL: f64 = 0.05;

/// Open the target customizer.
pub(crate) fn open(app: &AppHandle, window: &mut Window, cx: &mut App) {
    let content = cx.new(|cx| Customizer::new(app.clone(), window, cx));
    let dialog = Dialog::new("Customize target")
        .content(content)
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
}

const fn range(adjustment: Adjustment) -> ValueRange {
    let (low, high) = adjustment.range();
    let step = match adjustment {
        Adjustment::Tilt => 0.01,
        Adjustment::Bass | Adjustment::Ear | Adjustment::Treble => 0.1,
    };
    ValueRange::new(low, high, step)
}

/// Curve points as the preview draws them: 0..1 across, held inside its dB range.
fn plotted(points: &[CurvePoint]) -> Vec<(f32, f32)> {
    let view = ViewRange::FULL;
    points
        .iter()
        .map(|&(log_f, db)| {
            (
                ((log_f - view.lo()) / view.span()) as f32,
                (db as f32).clamp(-PREVIEW_DB, PREVIEW_DB),
            )
        })
        .collect()
}

pub(crate) struct Customizer {
    app: AppHandle,
    name: Entity<TextInputState>,
}

impl Customizer {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::REFERENCE, cx);
        Self {
            app,
            name: cx.new(|cx| TextInputState::new(window, cx)),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text();
        let saved = self.app.update(cx, |session| {
            let saved = session.reference_mut().save_customized(&name);
            let name = session.report(saved)?;
            session.model.say(format!("Added the target {name}"));
            Some(name)
        });
        if saved.is_some() {
            self.name.update(cx, |name, cx| name.set_text("", cx));
        }
    }

    fn preview(&self, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let reference = self.app.read(cx).reference();
        let preview = reference.customizer_preview(PREVIEW_POINTS);
        let caption = if preview.is_some() {
            format!("Stacking on {}", reference.target_label())
        } else {
            "Select a target to customize".to_owned()
        };
        let plot = MiniPlot::new("preview")
            .h(t.size.vtrack_h)
            .range_db(-PREVIEW_DB, PREVIEW_DB)
            .label("Target before and after customizing")
            .when_some(preview, |plot, preview| {
                plot.series(
                    Series::new(plotted(&preview.base))
                        .dashed()
                        .color(t.neutral.s500),
                )
                .series(Series::new(plotted(&preview.adjusted)))
            });
        div()
            .flex()
            .flex_col()
            .gap(t.space.s4)
            .child(
                div()
                    .truncate()
                    .text_spec(t.role(TextRole::Caption))
                    .child(caption),
            )
            .child(plot)
            // Under the plot: the curves reach its corners.
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_spec(t.role(TextRole::MonoAxis))
                    .child("20 Hz")
                    .child("20 kHz"),
            )
    }

    fn slider(&self, adjustment: Adjustment, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let value = self.app.read(cx).reference().adjustment(adjustment);
        let range = range(adjustment);
        let set = {
            let app = self.app.clone();
            move |value: &f64, _: &mut Window, cx: &mut App| {
                app.update(cx, |session| {
                    session.reference_mut().set_adjustment(adjustment, *value);
                });
            }
        };
        let end = |value: f64| format_number(value, 0, Sign::Always);
        let scale = div()
            .relative()
            .flex()
            .justify_between()
            .mx(t.size.knob / 2.0)
            .text_spec(t.role(TextRole::MonoAxis))
            .child(end(range.min()))
            .child(end(range.max()))
            .child(
                div()
                    .absolute()
                    .left(relative(adjustment.zero_position() as f32))
                    .w_0()
                    .flex()
                    .justify_center()
                    .child(div().flex_none().child("0")),
            );
        div()
            .flex()
            .items_start()
            .gap(t.space.s10)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(t.size.divider * 2.0)
                    .h(t.size.icon_button)
                    .text_spec(t.role(TextRole::Control))
                    .child(adjustment.label()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || format!("adjust-{}", adjustment.label()))
                    .pt((t.size.icon_button - t.size.slider_box) / 2.0)
                    .child(
                        Slider::new(adjustment.label(), value, range)
                            // As long as the scale under it.
                            .max_w_full()
                            .fill(Fill::FromZero)
                            .default_value(0.0)
                            .label(adjustment.label())
                            .on_change(set.clone()),
                    )
                    .child(scale),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(t.size.vtrack_h)
                    .child(
                        NumberField::new((adjustment.label(), 1_usize), value, range)
                            // Only the colour: `format` below writes the sign.
                            .when(value.abs() > NEUTRAL, NumberField::signed)
                            .decimals(match adjustment {
                                Adjustment::Tilt => 2,
                                Adjustment::Bass | Adjustment::Ear | Adjustment::Treble => 1,
                            })
                            .format(move |value| adjustment.format(value))
                            .min_width(t.size.vtrack_h)
                            .label(adjustment.label())
                            .on_change(set),
                    ),
            )
    }

    fn remove(&self, window: &mut Window, cx: &mut App) {
        let reference = self.app.read(cx).reference();
        let label = reference.target_label();
        if let Some(entry) = reference
            .library()
            .into_iter()
            .find(|entry| entry.label == label)
        {
            manage_targets::remove(&self.app, &entry, window, cx);
        }
    }
}

impl Render for Customizer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let has_target = self
            .app
            .read(cx)
            .reference()
            .customizer_preview(2)
            .is_some();
        let sliders = Adjustment::ALL.map(|adjustment| self.slider(adjustment, cx));
        let hint: SharedString =
            "Stacks on the selected target. Save bakes it into the library.".into();
        let name = TextInput::new(&self.name)
            .placeholder("Target name")
            .label("Name of the saved target")
            .flex_1()
            .min_w_0()
            .on_submit(cx.listener(|this, _, _, cx| this.save(cx)));
        let save = Button::new("save", "Save")
            .primary()
            .icon(Icon::FloppyDisk)
            .tooltip("Bake the customized curve into the target library")
            .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
            .when(!has_target, Button::disabled);
        let reset = Button::new("reset", "Reset")
            .tooltip("Zero all four adjustments")
            .on_click(cx.listener(|this, _, _, cx| {
                this.app
                    .update(cx, |session| session.reference_mut().reset_adjustments());
            }));
        let import = Button::new("import", "Import target file…")
            .icon(Icon::FileArrowDown)
            .tooltip("Import a target curve from a local .txt/.csv file")
            .on_click(cx.listener(|this, _, window, cx| {
                file_browser::open(&this.app, Purpose::ImportTarget, window, cx);
            }));
        let remove = has_target.then(|| {
            Button::new("remove", "Remove this target")
                .danger()
                .tooltip("Delete (user curve) or hide (built-in) the selected target")
                .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))
        });
        let content = div()
            .debug_selector(|| "dialog-customize".into())
            .flex()
            .flex_col()
            .gap(t.space.s12)
            .p(t.size.focus_ring + t.size.focus_offset)
            // The scrollbar gets its own lane.
            .pr(t.space.s10)
            .child(div().text_spec(t.role(TextRole::Help)).child(hint))
            .child(self.preview(cx))
            .child(div().flex().flex_col().gap(t.space.s6).children(sliders))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    .child(name)
                    .child(div().debug_selector(|| "customize-save".into()).child(save))
                    .child(
                        div()
                            .debug_selector(|| "customize-reset".into())
                            .child(reset),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(t.space.s8)
                    .child(import)
                    .children(remove),
            );
        // Scrolls where the window is lower than the content. The room of the focus ring
        // and the lane of the scrollbar lie in the padding of what holds it, so the text
        // starts under the title and the fields end where the title's row does.
        ScrollArea::new("customizer-scroll")
            .min_h_0()
            .ml(-(t.size.focus_ring + t.size.focus_offset))
            .mr(-t.space.s10)
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, point, px, size};
    use resonance_reference::reference::TargetSel;

    use super::Customizer;
    use crate::model::reference::Adjustment;
    use crate::model::session::Session;
    use crate::testing;

    #[gpui::test]
    fn a_slider_bends_the_preview_and_reset_undoes_it(cx: &mut TestAppContext) {
        let mut session = Session::sample();
        session.reference_mut().select_target(TargetSel::Ultra);
        let (app, _page, cx) = testing::open(cx, session, Customizer::new);
        cx.simulate_resize(size(px(900.0), px(900.0)));
        let bass = |cx: &gpui::VisualTestContext| {
            cx.read(|cx| app.read(cx).reference().adjustment(Adjustment::Bass))
        };
        assert!(bass(cx).abs() < f64::EPSILON);
        let track = testing::bounds(cx, "adjust-Bass");
        cx.simulate_click(
            point(
                track.origin.x + track.size.width * 0.8,
                track.origin.y + px(8.0),
            ),
            Modifiers::none(),
        );
        assert!(bass(cx) > 6.0, "{}", bass(cx));
        let bent = cx.read(|cx| {
            let preview = app.read(cx).reference().customizer_preview(32);
            preview.is_some_and(|preview| preview.base != preview.adjusted)
        });
        assert!(bent);
        testing::click(cx, "customize-reset");
        assert!(bass(cx).abs() < f64::EPSILON);
    }
}
