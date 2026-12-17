// SPDX-License-Identifier: MIT

use rune::{El, LiveRegion, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Progress};
use strata_core::i18n::tr;
use strata_desktop::keys::{self, Keys, bindings::FILTER_CONTENTS};

use crate::{App, buttons};

const TOGGLE: &str = "filter-content-toggle";
pub(super) const CONSENT: &str = "filter-content-consent";

// The consent control can still own focus between agreeing and mounting the next frame.
pub(in crate::filter) fn control_focused(focused: Option<&str>) -> bool {
    matches!(focused, Some(TOGGLE | CONSENT))
}

pub(crate) fn controls(app: &App, depth: usize) -> impl Iterator<Item = String> {
    let mounted = super::active(app) && super::super::is_open_in_column(app, depth);
    [
        mounted.then_some(TOGGLE),
        (mounted && app.filter.contents.indexing.wants_consent()).then_some(CONSENT),
    ]
    .into_iter()
    .flatten()
    .map(str::to_owned)
}

pub(in crate::filter) fn band(app: &App, field: El) -> El {
    if !super::available(app) {
        return field;
    }
    let look = &app.look;
    let toggle = Button::new(tr("Contents"))
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .pressed(super::active(app))
        .shortcut(keys::label(&Keys::One(FILTER_CONTENTS.shown())))
        .show_shortcut()
        .on_press_tx(super::toggle)
        .build(&look.kit)
        .help("");
    col()
        .w_full()
        .min_w(0.0)
        .child(field)
        .child(
            row()
                .w_full()
                .px(look.space.sm)
                .child(buttons::on_return(TOGGLE, toggle).tab_index(-1)),
        )
        .children(details(app))
}

fn details(app: &App) -> Option<El> {
    if !super::active(app) {
        return None;
    }
    let look = &app.look;
    let contents = &app.filter.contents;
    let summary = contents.indexing.summary(true).map(|(label, progress)| {
        let track = progress.map(|value| Progress::new(Some(value)).build(&look.kit));
        col()
            .key("filter-content-index")
            .role("status")
            .label(label.clone())
            .live_region(LiveRegion::Polite)
            .gap(look.space.xs)
            .child(words(app, label).a11y_hidden())
            .children(track)
    });
    let consent = contents.indexing.consent().map(|(label, reason)| {
        let button = Button::new(&label)
            .control_size(ControlSize::ExtraLarge)
            .label_with(move |font, ink| {
                text(label)
                    .font(font)
                    .color(ink)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap_anywhere()
                    .max_lines(2)
                    .align(rune::Align::Center)
            })
            .on_press_tx(agree)
            .build(&look.kit)
            .w_full()
            .description(reason.clone());
        col()
            .gap(look.space.xs)
            .child(words(app, reason).a11y_hidden())
            .child(buttons::on_return(CONSENT, button).tab_index(-1))
    });
    let passage = selected_passage(app).map(|snippet| {
        col()
            .key("filter-content-passage")
            .role("status")
            .label(snippet)
            .live_region(LiveRegion::Polite)
            .gap(look.space.xs)
            .child(words(app, tr("Passage")).a11y_hidden())
            .child(
                words(app, snippet.to_owned())
                    .color(look.kit.c.text_base)
                    .max_lines(3)
                    .a11y_hidden(),
            )
    });
    let partial = contents
        .query
        .partial
        .then(|| words(app, tr("Partial results")));
    Some(
        col()
            .w_full()
            .min_w(0.0)
            .px(look.space.sm)
            .pb(look.space.xs)
            .gap(look.space.xs)
            .children(summary)
            .children(consent)
            .children(partial)
            .children(passage),
    )
}

fn agree(app: &mut App, tx: &mut Tx) {
    if app.filter.contents.indexing.agree(tx) {
        super::focus_field(app, tx);
    }
}

fn selected_passage(app: &App) -> Option<&str> {
    let results = super::super::results(app);
    let selected = results.selection;
    let id = selected
        .cursor()
        .filter(|id| selected.contains(results.source, *id))
        .or_else(|| selected.selected_ids(results.source).into_iter().next())?;
    app.filter
        .contents
        .query
        .passages
        .get(&id)
        .map(String::as_str)
}

fn words(app: &App, label: String) -> El {
    text(label)
        .font(app.look.kit.ty.small)
        .color(app.look.kit.c.text_muted)
        .wrap_anywhere()
        .w_full()
}
