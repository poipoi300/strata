// SPDX-License-Identifier: MIT

//! Ctrl+K's Contents mode: what the optional `media-index` daemon found inside files.
//!
//! Each query asks for exact words at once and, once typing pauses, for exact words fused with
//! semantic matches, which replace them. Both run off the UI thread; an answer for any other
//! query, or after the palette left Contents mode, is dropped. Results in the folder the
//! active column lists come first, under its heading, which [`super::indexing`] fills.

use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use rune::Tx;
use strata_components::search_palette::{Answer, Hint, PaletteItem, PaletteMode, RowKind};
use strata_core::i18n::{count_u64, integer, tr};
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
/// The most hits one query shows, in the folder and anywhere.
const LIMIT: usize = 50;
/// The folder's results shown until the user asks for all of them.
const FOLDER_ROWS: usize = 8;

/// The action that shows all of the folder's results.
const MORE: &str = ":more";
/// The heading over results outside the folder.
const ELSEWHERE: &str = ":elsewhere";
/// The note that the folder has no results.
const NONE_HERE: &str = ":none";
/// The note, under the folder's heading, that a query is what searches.
const TYPE: &str = ":type";

#[derive(Default)]
pub(super) struct Contents {
    pub(super) index: ContentIndex,
    /// Each hit shown, by its row's [`id`].
    pub(super) hits: HashMap<String, ContentHit>,
    /// The hybrid search waiting for typing to pause.
    pause: Rc<RefCell<Option<glib::SourceId>>>,
    /// Searches of the field's query on their way.
    searching: usize,
    /// The field's query is to be searched again once those land ([`search_again`]).
    again: bool,
    /// The query whose hybrid search ended, and its failure if it failed: its exact answer, if
    /// late, then no longer replaces the hybrid one, or shows as the final partial results.
    hybrid: (u64, Option<String>),
    /// The query the field holds, trimmed: searched again as its folder indexes.
    text: String,
    /// What the field's query found, as it shows.
    shown: Option<Shown>,
    /// The query that shows all of the folder's results.
    expanded: u64,
    pub(super) indexing: super::indexing::Indexing,
    /// The index details, shown in place of results ([`super::stats`]).
    pub(super) stats: Option<super::stats::Stats>,
}

/// A query's results, and whether they are its last and why they are partial.
struct Shown {
    generation: u64,
    found: Found,
    done: bool,
    partial: Option<String>,
}

/// What a query found in the folder searched first, when there is one, and anywhere.
#[derive(Default)]
struct Found {
    folder: Option<PathBuf>,
    here: Vec<ContentHit>,
    anywhere: Vec<ContentHit>,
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
        "%{keys}  search files and folders"
    };
    Hint::text(with_keys(words, None, Keys::One(FOCUS_NEXT.shown())))
}

/// Ctrl+K's Contents mode, in the catalogs' words.
pub(super) fn mode() -> PaletteMode {
    let prompt = tr("Search file contents…");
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
        // An empty query lists the folder's heading while it indexes, and these words otherwise.
        idle: None,
        searching: tr("Searching…"),
        no_results: tr("No matching passages"),
        no_results_empty: tr("Type to search inside files indexed by media-index"),
        busy: tr("Searching file contents…"),
        partial: tr("Partial results"),
        hints,
        details: Some(tr("Passage")),
        info: Some(tr("Index details")),
        count: super::search::items,
        ..PaletteMode::search::<&str>(&[])
    }
}

/// Contents mode opened: the folder the active column lists indexes.
pub(super) fn opened(app: &mut App) {
    super::indexing::open(app);
}

/// One frame while Contents mode shows.
pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    if app.palette.contents.stats.is_some() {
        super::stats::poll(app, tx);
    } else {
        super::indexing::poll(app, tx);
    }
}

/// Runs `text`, the field's query `generation`.
pub(super) fn asked(app: &mut App, generation: u64, text: &str, tx: &mut Tx) {
    if app.palette.contents.stats.is_some() {
        super::stats::asked(app, generation, text, tx);
        return;
    }
    app.palette.asked = generation;
    stop_pause(app);
    let text = text.trim().to_owned();
    let contents = &mut app.palette.contents;
    contents.text.clone_from(&text);
    contents.shown = None;
    (contents.searching, contents.again) = (0, false);
    if text.is_empty() {
        let folder = app
            .palette
            .contents
            .indexing
            .folder()
            .map(Path::to_path_buf);
        app.palette.contents.shown = Some(Shown {
            generation,
            found: Found {
                folder,
                ..Found::default()
            },
            done: true,
            partial: None,
        });
        shown_again(app, tx);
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
    stop_results(app);
    app.palette.contents.stats = None;
}

/// Drops the query's results: no answer still on its way shows.
pub(super) fn stop_results(app: &mut App) {
    stop_pause(app);
    let contents = &mut app.palette.contents;
    contents.hits.clear();
    contents.shown = None;
    (contents.searching, contents.again) = (0, false);
}

/// An action row chosen.
pub(super) fn act(app: &mut App, id: &str, tx: &mut Tx) {
    if app.palette.contents.stats.is_some() {
        super::stats::act(app, id, tx);
        return;
    }
    match id {
        super::indexing::AGREE => {
            super::indexing::agree(app, tx);
        }
        MORE => {
            app.palette.contents.expanded = app.palette.asked;
            shown_again(app, tx);
        }
        _ => {}
    }
}

/// Searches the field's query again, as its folder indexes: hybrid once its hybrid search
/// answered, exact before (the hybrid search to come replaces it) or once it failed. One search
/// at a time: wanted while one is on its way, it runs once that lands, so the last answer is
/// the latest.
pub(super) fn search_again(app: &mut App) {
    let palette = &mut app.palette;
    let generation = palette.asked;
    let current = palette.state.is_open() && palette.contents_open;
    let contents = &mut palette.contents;
    if !current || contents.stats.is_some() || contents.text.is_empty() {
        return;
    }
    if contents.searching > 0 {
        contents.again = true;
        return;
    }
    let mode = match contents.hybrid {
        (asked, None) if asked == generation => ContentMode::Hybrid,
        _ => ContentMode::Exact,
    };
    let text = contents.text.clone();
    run(app, generation, text, mode);
}

/// Cancels the hybrid search waiting for typing to pause; whether one waited.
fn stop_pause(app: &mut App) -> bool {
    let waiting = app.palette.contents.pause.borrow_mut().take();
    waiting.map(glib::SourceId::remove).is_some()
}

/// Asks the daemon for `text`, in the folder and anywhere, on a worker thread; the answer lands
/// in [`delivered`].
fn run(app: &mut App, generation: u64, text: String, mode: ContentMode) {
    app.palette.contents.searching += 1;
    let index = app.palette.contents.index.clone();
    let folder = app
        .palette
        .contents
        .indexing
        .folder()
        .map(Path::to_path_buf);
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || {
            let here = match &folder {
                Some(folder) => index.search(&text, mode, LIMIT, Some(folder))?,
                None => Vec::new(),
            };
            let anywhere = index.search(&text, mode, LIMIT, None)?;
            Ok(Found {
                folder,
                here,
                anywhere,
            })
        })
        .await
        .unwrap_or_else(|_| Err(ContentError::Failed(tr("The search stopped unexpectedly"))));
        later
            .then(move |app: &mut App, tx: &mut Tx| delivered(app, (generation, mode), result, tx));
        crate::host::queues::wake_pending();
    });
}

fn delivered(
    app: &mut App,
    (generation, mode): (u64, ContentMode),
    found: Result<Found, ContentError>,
    tx: &mut Tx,
) -> bool {
    let palette = &mut app.palette;
    let current = palette.state.is_open()
        && palette.contents_open
        && palette.contents.stats.is_none()
        && palette.asked == generation;
    if !current {
        return false;
    }
    let contents = &mut palette.contents;
    contents.searching = contents.searching.saturating_sub(1);
    let superseded = mode == ContentMode::Exact && contents.hybrid == (generation, None);
    let changed = !superseded && answered(app, (generation, mode), found, tx);
    let contents = &mut app.palette.contents;
    if contents.searching == 0 && std::mem::take(&mut contents.again) {
        search_again(app);
    }
    changed
}

fn answered(
    app: &mut App,
    (generation, mode): (u64, ContentMode),
    found: Result<Found, ContentError>,
    tx: &mut Tx,
) -> bool {
    match found {
        Ok(found) => show(app, (generation, mode), found, tx),
        Err(ContentError::Offline(_)) => {
            let message = tr("media-index is not running.\nStart it to search inside files.");
            if stop_pause(app) {
                // The query's hybrid search won't run: an exact answer, once the daemon is
                // back and the folder's indexing searches again, is its last.
                app.palette.contents.hybrid = (generation, Some(message.clone()));
            }
            match mode {
                ContentMode::Exact => app.palette.state.fail(generation, message),
                ContentMode::Hybrid | ContentMode::Semantic => failed(app, generation, message, tx),
            }
        }
        // The hybrid search still answers.
        Err(ContentError::Failed(_)) if mode == ContentMode::Exact => false,
        Err(ContentError::Failed(detail)) => {
            let message = rust_i18n::t!("Content search failed: %{error}", error = detail);
            failed(app, generation, message.into_owned(), tx)
        }
    }
}

fn show(app: &mut App, (generation, mode): (u64, ContentMode), found: Found, tx: &mut Tx) -> bool {
    let contents = &mut app.palette.contents;
    let (done, partial) = match mode {
        ContentMode::Exact => match &contents.hybrid {
            (asked, Some(failure)) if *asked == generation => (true, Some(failure.clone())),
            _ => (false, None),
        },
        ContentMode::Hybrid | ContentMode::Semantic => {
            contents.hybrid = (generation, None);
            (true, None)
        }
    };
    contents.shown = Some(Shown {
        generation,
        found,
        done,
        partial,
    });
    shown_again(app, tx)
}

/// The hybrid search failed with `message`: the exact hits stand as partial results, or the
/// failure shows until they come.
fn failed(app: &mut App, generation: u64, message: String, tx: &mut Tx) -> bool {
    let contents = &mut app.palette.contents;
    contents.hybrid = (generation, Some(message.clone()));
    let shown = contents.shown.as_mut();
    let Some(shown) = shown.filter(|shown| shown.generation == generation) else {
        return app.palette.state.fail(generation, message);
    };
    shown.done = true;
    shown.partial = Some(message);
    shown_again(app, tx)
}

/// Shows the field's query's results again, with the folder's indexing as it now stands.
pub(super) fn shown_again(app: &mut App, tx: &mut Tx) -> bool {
    let palette = &app.palette;
    let current = palette.state.is_open() && palette.contents_open;
    let shown = palette.contents.shown.as_ref();
    let Some(shown) = shown.filter(|shown| current && shown.generation == palette.asked) else {
        return false;
    };
    let mut answer = Answer::new(shown.generation, Vec::new());
    if shown.done {
        answer = answer.done();
    }
    if let Some(partial) = &shown.partial {
        answer = answer.partial(partial.clone());
    }
    let (items, hits) = rows(app, shown);
    answer.items = items;
    app.palette.contents.hits = hits;
    let changed = app.palette.state.deliver(answer, tx).changed;
    if changed {
        tx.wake_after(Duration::ZERO);
    }
    changed
}

/// The rows a query's results show as, and the hit behind each result row.
struct Rows<'a> {
    items: Vec<PaletteItem>,
    hits: HashMap<String, ContentHit>,
    preferences: &'a Preferences,
}

impl Rows<'_> {
    fn hit(&mut self, hit: &ContentHit) {
        let place = id(hit);
        let mut row = place.clone();
        // Passages at one place (a text file's, which have none) count up: `.2`, `.3`.
        for n in 2.. {
            if !self.hits.contains_key(&row) {
                break;
            }
            row = format!("{place}.{n}");
        }
        self.items.push(item(row.clone(), hit, self.preferences));
        self.hits.insert(row, hit.clone());
    }
}

/// `shown`'s rows: the folder's heading over its first results, then the rest under their
/// own; or every result, without a folder.
fn rows(app: &App, shown: &Shown) -> (Vec<PaletteItem>, HashMap<String, ContentHit>) {
    use super::indexing::Folder;

    let contents = &app.palette.contents;
    let found = &shown.found;
    let mut rows = Rows {
        items: Vec::new(),
        hits: HashMap::new(),
        preferences: shell::preferences(app),
    };
    let Some(folder) = &found.folder else {
        found.anywhere.iter().for_each(|hit| rows.hit(hit));
        return (rows.items, rows.hits);
    };
    let quiet = contents.text.is_empty();
    rows.items.extend(super::indexing::rows(app, quiet));
    if quiet {
        // Under a heading that still has something to say, what to do next.
        if !rows.items.is_empty() {
            let words = tr("Type to search inside files indexed by media-index");
            let hint = PaletteItem::new(TYPE, words, "")
                .kind(RowKind::Note)
                .icon(IconName::Search)
                .icon_key(IconName::Search.id());
            rows.items.push(hint);
        }
        return (rows.items, rows.hits);
    }
    let cut = match contents.expanded == shown.generation {
        true => found.here.len(),
        false => found.here.len().min(FOLDER_ROWS),
    };
    found.here[..cut].iter().for_each(|hit| rows.hit(hit));
    if cut < found.here.len() {
        let more = rust_i18n::t!(
            "Show %{count} more",
            count = integer((found.here.len() - cut) as u64)
        );
        let row = PaletteItem::new(MORE, more, "")
            .kind(RowKind::Action)
            .icon(IconName::Down)
            .icon_key(IconName::Down.id());
        rows.items.push(row);
    }
    let searched = matches!(
        contents.indexing.state(),
        Some(Folder::Indexed | Folder::Indexing(_) | Folder::Paused)
    );
    if found.here.is_empty() && searched {
        let none = tr("No matching passages in this folder");
        rows.items
            .push(PaletteItem::new(NONE_HERE, none, "").kind(RowKind::Note));
    }
    let elsewhere: Vec<_> = found
        .anywhere
        .iter()
        .filter(|hit| !hit.path.starts_with(folder))
        .collect();
    if !elsewhere.is_empty() {
        rows.items
            .push(PaletteItem::heading(ELSEWHERE, tr("Elsewhere"), ""));
        elsewhere.into_iter().for_each(|hit| rows.hit(hit));
    }
    (rows.items, rows.hits)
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
        .path(path.clone())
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
