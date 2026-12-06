// SPDX-License-Identifier: MIT

//! Ctrl+K's Contents mode: what the optional `media-index` daemon found inside files.
//!
//! Each query asks for exact words at once and, once typing pauses, for exact words fused with
//! semantic matches, which replace them. Both run off the UI thread; an answer for any other
//! query, or after the palette left Contents mode, is dropped.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use rune::Tx;
use strata_components::search_palette::{Answer, Hint, IdleText, PaletteItem, PaletteMode};
use strata_core::i18n::{count_u64, tr};
use strata_desktop::{
    keys::{Keys, bindings::FOCUS_NEXT},
    settings::Preferences,
};
use strata_fs::services::content_search::{
    ContentError, ContentHit, ContentIndex, ContentMode, ContentPlace, ContentStatus,
};
use strata_kit::icons::IconName;

use crate::{
    App,
    location::labels::with_keys,
    shell,
    slots::{SavedGlyph, path_customization},
};

/// How long typing pauses before the slower hybrid search runs.
const HYBRID_PAUSE: Duration = Duration::from_millis(250);
/// The most hits one query shows.
const LIMIT: usize = 50;

#[derive(Default)]
pub(super) struct Contents {
    index: ContentIndex,
    /// Each hit shown, by its row's [`id`].
    pub(super) hits: HashMap<String, ContentHit>,
    /// The hybrid search waiting for typing to pause.
    pause: Rc<RefCell<Option<glib::SourceId>>>,
    /// The query whose exact answer shows.
    exact: u64,
    /// The query whose hybrid search ended, and its failure if it failed: its exact answer, if
    /// late, then no longer replaces the hybrid one, or shows as the final partial results.
    hybrid: (u64, Option<String>),
}

impl Contents {
    /// Asks the daemon on `socket` instead of the user's.
    #[cfg(test)]
    pub(super) fn use_socket(&mut self, socket: std::path::PathBuf) {
        self.index = ContentIndex::at(socket);
    }
}

/// The Tab hint: switching to the other scope.
pub(super) fn switch_hint(to_contents: bool) -> Hint {
    let words = if to_contents {
        "%{keys}  search contents"
    } else {
        "%{keys}  search names"
    };
    Hint::text(with_keys(words, None, Keys::One(FOCUS_NEXT.shown())))
}

/// Ctrl+K's Contents mode, in the catalogs' words.
pub(super) fn mode() -> PaletteMode {
    let prompt = tr("Search file contents…");
    let idle = tr("Type to search inside files indexed by media-index");
    let mut hints = super::search::hints(false);
    hints.push(switch_hint(false));
    PaletteMode {
        title: prompt.clone(),
        field_label: prompt.clone(),
        placeholder: prompt,
        description: Some(tr(
            "Searches the text, pages and recordings media-index has indexed.",
        )),
        list_label: tr("Content search results"),
        idle: Some(IdleText {
            first: idle.clone(),
            cleared: idle,
        }),
        searching: tr("Searching…"),
        no_results: tr("No matching passages"),
        no_results_empty: tr("No matching passages"),
        busy: tr("Searching file contents…"),
        partial: tr("Partial results"),
        hints,
        count: super::search::items,
        ..PaletteMode::search::<&str>(&[])
    }
}

/// Runs `text`, the field's query `generation`.
pub(super) fn asked(app: &mut App, generation: u64, text: &str, tx: &mut Tx) {
    app.palette.asked = generation;
    stop_pause(app);
    let text = text.trim().to_owned();
    if text.is_empty() {
        app.palette.contents.hits.clear();
        let answer = Answer::new(generation, Vec::new()).done();
        let _ = app.palette.state.deliver(answer, tx);
        return;
    }
    run(app, generation, text.clone(), ContentMode::Exact);
    let later = app.palette.later.clone();
    let waiting = app.palette.contents.pause.clone();
    let source = glib::timeout_add_local_once(HYBRID_PAUSE, move || {
        waiting.borrow_mut().take();
        later.then(move |app: &mut App, _: &mut Tx| {
            if app.palette.asked == generation && app.palette.contents_open {
                run(app, generation, text, ContentMode::Hybrid);
            }
            false
        });
        crate::host::queues::wake_pending();
    });
    app.palette.contents.pause.replace(Some(source));
}

/// Leaves Contents mode: no answer still on its way shows.
pub(super) fn stop(app: &mut App) {
    stop_pause(app);
    app.palette.contents.hits.clear();
}

fn stop_pause(app: &mut App) {
    if let Some(waiting) = app.palette.contents.pause.borrow_mut().take() {
        waiting.remove();
    }
}

/// Asks the daemon for `text` on a worker thread; the answer lands in [`delivered`].
fn run(app: &mut App, generation: u64, text: String, mode: ContentMode) {
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || index.search(&text, mode, LIMIT, None))
            .await
            .unwrap_or_else(|_| Err(ContentError::Failed(tr("The search stopped unexpectedly"))));
        later
            .then(move |app: &mut App, tx: &mut Tx| delivered(app, (generation, mode), result, tx));
        crate::host::queues::wake_pending();
    });
}

type Found = Result<Vec<ContentHit>, ContentError>;

fn delivered(
    app: &mut App,
    (generation, mode): (u64, ContentMode),
    found: Found,
    tx: &mut Tx,
) -> bool {
    let palette = &app.palette;
    let current = palette.state.is_open() && palette.contents_open && palette.asked == generation;
    let superseded = mode == ContentMode::Exact && palette.contents.hybrid == (generation, None);
    if !current || superseded {
        return false;
    }
    let changed = match found {
        Ok(hits) => show(app, (generation, mode), hits, tx),
        Err(ContentError::Offline(_)) => {
            stop_pause(app);
            let message = tr("media-index is not running.\nStart it to search inside files.");
            match mode {
                ContentMode::Exact => app.palette.state.fail(generation, message),
                ContentMode::Hybrid => failed(app, generation, message, tx),
            }
        }
        // The hybrid search still answers.
        Err(ContentError::Failed(_)) if mode == ContentMode::Exact => false,
        Err(ContentError::Failed(detail)) => {
            let message = rust_i18n::t!("Content search failed: %{error}", error = detail);
            failed(app, generation, message.into_owned(), tx)
        }
    };
    if changed {
        tx.wake_after(Duration::ZERO);
    }
    changed
}

fn show(
    app: &mut App,
    (generation, mode): (u64, ContentMode),
    hits: Vec<ContentHit>,
    tx: &mut Tx,
) -> bool {
    let preferences = shell::preferences(app);
    let mut shown = HashMap::new();
    let mut items = Vec::new();
    for hit in hits {
        let place = id(&hit);
        let mut row = place.clone();
        // Passages at one place (a text file's, which have none) count up: `.2`, `.3`.
        for n in 2.. {
            if !shown.contains_key(&row) {
                break;
            }
            row = format!("{place}.{n}");
        }
        items.push(item(row.clone(), &hit, preferences));
        shown.insert(row, hit);
    }
    let contents = &mut app.palette.contents;
    contents.hits = shown;
    let mut answer = Answer::new(generation, items);
    match mode {
        ContentMode::Exact => {
            contents.exact = generation;
            if let (asked, Some(failure)) = &contents.hybrid
                && *asked == generation
            {
                answer = answer.done().partial(failure.clone());
            }
        }
        ContentMode::Hybrid => {
            contents.hybrid = (generation, None);
            answer = answer.done();
        }
    }
    app.palette.state.deliver(answer, tx).changed
}

/// The hybrid search failed with `message`: the exact hits stand as partial results, or the
/// failure shows until they come.
fn failed(app: &mut App, generation: u64, message: String, tx: &mut Tx) -> bool {
    app.palette.contents.hybrid = (generation, Some(message.clone()));
    if app.palette.contents.exact != generation {
        return app.palette.state.fail(generation, message);
    }
    let shown = app.palette.state.items().to_vec();
    let answer = Answer::new(generation, shown).done().partial(message);
    app.palette.state.deliver(answer, tx).changed
}

/// The id of a hit's row, before any count: its path and place. The place, after the last `#`,
/// holds neither a `#` nor a `.`, so ids of different places never meet.
fn id(hit: &ContentHit) -> String {
    let path = hit.path.to_string_lossy();
    match hit.place {
        Some(ContentPlace::Page(page)) => format!("{path}#page={page}"),
        Some(ContentPlace::Time(at)) => format!("{path}#t={}", at.as_millis()),
        None => format!("{path}#"),
    }
}

/// Where in its file a hit lies, as its row shows it: `p. 4`, `1:25` or `1:02:03`.
pub(super) fn badge(place: ContentPlace) -> String {
    match place {
        ContentPlace::Page(page) => rust_i18n::t!("p. %{page}", page = page).into_owned(),
        ContentPlace::Time(at) => {
            let total = at.as_secs();
            let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
            if hours > 0 {
                format!("{hours}:{minutes:02}:{seconds:02}")
            } else {
                format!("{minutes}:{seconds:02}")
            }
        }
    }
}

/// A hit's row `id`: its name and place over the passage that matched, named by its path.
fn item(id: String, hit: &ContentHit, preferences: &Preferences) -> PaletteItem {
    let path = hit.path.to_string_lossy().into_owned();
    let name = hit
        .path
        .file_name()
        .map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
    let (detail, marks) = match &hit.snippet {
        Some(snippet) => (snippet.text.clone(), snippet.marks.clone()),
        None => (path.clone(), Vec::new()),
    };
    let (color, glyph) = path_customization(preferences, &hit.path);
    let badge = hit.place.map(badge);
    let access = match &badge {
        Some(badge) => format!("{path}, {badge}"),
        None => path.clone(),
    };
    let item = PaletteItem::new(id, name.clone(), detail)
        .detail_matched(marks)
        .icon(IconName::File)
        .icon_key(crate::entry_icon::icon_for_name(&name))
        .maybe_color(color)
        .maybe_glyph(glyph.map(SavedGlyph::into_owned_glyph))
        .access(access);
    match badge {
        Some(badge) => item.badge(badge),
        None => item,
    }
}

/// What Settings say about the daemon, from its `status` answer.
pub(crate) fn status_line(status: &Result<ContentStatus, ContentError>) -> String {
    match status {
        Ok(status) => rust_i18n::t!(
            "media-index is running: %{files} indexed.",
            files = count_u64("files", status.indexed_files)
        )
        .into_owned(),
        Err(ContentError::Offline(_)) => tr("media-index is not running."),
        Err(ContentError::Failed(detail)) => {
            rust_i18n::t!("media-index did not answer: %{error}", error = detail).into_owned()
        }
    }
}
