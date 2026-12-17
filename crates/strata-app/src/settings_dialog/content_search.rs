// SPDX-License-Identifier: MIT

//! Settings › General: the switch for Ctrl+K's Contents mode, noting what `media-index`, which
//! answers it, says about itself.

use rune::El;
use strata_core::i18n::tr;
use strata_fs::services::content_search::ContentIndex;

use super::controls::{PageCtx, RowSpec, pref_switch};
use crate::{App, shell, slots::Later};

#[cfg(test)]
mod tests;

pub(super) struct ContentSearchState {
    later: Later<App>,
    index: ContentIndex,
    /// Which opening of Settings asked last: only its answer shows.
    asked: u64,
    /// What the daemon last said, until Settings opens again.
    status: Option<String>,
}

impl ContentSearchState {
    pub(super) fn new(later: Later<App>) -> Self {
        Self {
            later,
            index: ContentIndex::default(),
            asked: 0,
            status: None,
        }
    }
}

/// Asks the daemon how it is, off the UI thread, as Settings opens.
pub(super) fn on_open(app: &mut App) {
    let state = &mut app.settings_dialog.content_search;
    state.status = None;
    state.asked += 1;
    let asked = state.asked;
    let index = state.index.clone();
    let weak = state.later.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let line = match gio::spawn_blocking(move || index.status()).await {
            Ok(status) => crate::palette::content_status_line(&status),
            Err(_) => tr("media-index did not answer."),
        };
        if let Some(later) = weak.upgrade() {
            later.then(move |app: &mut App, _| {
                let state = &mut app.settings_dialog.content_search;
                // An earlier opening's answer, late: the latest one shows.
                if state.asked != asked {
                    return false;
                }
                state.status = Some(line);
                true
            });
            crate::host::queues::wake_pending();
        }
    });
}

pub(super) fn row(ctx: PageCtx<'_>) -> Option<El> {
    let app = ctx.app;
    let checking = tr("Checking media-index…");
    let note = app
        .settings_dialog
        .content_search
        .status
        .as_deref()
        .unwrap_or(&checking);
    pref_switch(
        ctx,
        RowSpec::new(
            "content-search",
            "Search file contents",
            "Search inside files indexed by media-index from global search or the Columns filter.",
        )
        .note(Some(note)),
        shell::preferences(app).content_search,
        |s, v| s.content_search = v,
    )
}
