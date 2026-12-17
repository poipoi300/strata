// SPDX-License-Identifier: MIT

use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use rune::Tx;
use strata_components::contract::EntryId;
use strata_core::i18n::tr;
use strata_fs::services::{
    SearchItem,
    content_search::{ContentError, ContentHit, ContentIndex, ContentMode, MAX_CONTENT_HITS},
};

use super::{HitsUpdate, OpenIn, Where, build_hits, take_reveal};
use crate::{
    App,
    listing::{Column, Edit, Load},
    palette::indexing::{self, Indexing, Owner},
    shell,
    slots::Later,
};

#[cfg(test)]
mod tests;
mod view;
pub(crate) use view::controls;
pub(super) use view::{band, control_focused};

#[derive(Default)]
pub(super) struct Contents {
    index: ContentIndex,
    indexing: Indexing,
    query: Query,
}

#[derive(Default)]
struct Query {
    /// The edit currently on its way. Progress refreshes coalesce for that edit.
    pending: Option<u64>,
    again: bool,
    passages: HashMap<EntryId, String>,
    error: Option<String>,
    partial: bool,
}

pub(super) fn active(app: &App) -> bool {
    app.filter.contents.indexing.folder().is_some()
}

pub(super) fn pending(app: &App) -> bool {
    app.filter.contents.query.pending.is_some()
}

fn folder(app: &App) -> Option<&Path> {
    let open = app.filter.open_in.as_ref()?;
    let path = open.folder.native_path()?;
    (open.place == Where::Columns && path.to_str().is_some()).then_some(path)
}

pub(super) fn available(app: &App) -> bool {
    let prefs = shell::preferences(app);
    prefs.content_search
        && !prefs.tenxer_mode
        && !app.browser.is_chooser_mode()
        && folder(app).is_some()
}

pub(super) fn clear_query(app: &mut App) {
    app.filter.contents.query = Query::default();
}

pub(super) fn close(app: &mut App) {
    app.filter.contents.indexing.close();
}

pub(super) fn toggle(app: &mut App, tx: &mut Tx) {
    if !available(app) {
        return;
    }
    if active(app) {
        return_to_names(app, tx);
    } else {
        let listed = folder(app).map(Path::to_path_buf);
        app.filter.contents.indexing.open(listed);
        restart(app, tx);
    }
    super::focus_open_field(app, tx);
}

pub(super) fn return_to_names(app: &mut App, tx: &mut Tx) {
    close(app);
    restart(app, tx);
}

fn restart(app: &mut App, tx: &mut Tx) {
    super::stop(app);
    app.filter.state.restart();
    let text = app.filter.state.text().to_owned();
    if text.trim().is_empty() {
        return;
    }
    if let Some(open) = app.filter.open_in.clone() {
        super::show_empty_hits(app, &open, tx);
        crate::preview::refresh_listing(app);
    }
    super::schedule(app, text);
}

pub(crate) fn index_parts(app: &mut App) -> (&mut Indexing, &ContentIndex, &Later<App>) {
    let contents = &mut app.filter.contents;
    (&mut contents.indexing, &contents.index, &app.filter.later)
}

pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    if active(app) {
        indexing::drive(app, Owner::ColumnFilter, tx);
    }
}

pub(crate) fn index_updated(app: &mut App, refresh: bool, tx: &mut Tx) -> bool {
    if !app.filter.contents.indexing.wants_consent() && tx.focused() == Some(view::CONSENT) {
        focus_field(app, tx);
    }
    if refresh && app.filter.scheduled_edit.is_none() {
        let text = app.filter.state.text().to_owned();
        search(app, &text);
    }
    true
}

fn focus_field(app: &mut App, tx: &mut Tx) {
    app.filter.state.focus_field();
    tx.focus(super::bar(app).field_key(), false);
}

#[derive(Clone)]
struct Request {
    edit: u64,
    text: String,
    listed: PathBuf,
    root: PathBuf,
}

struct Found {
    files: Vec<(SearchItem, Option<String>)>,
    partial: bool,
}

pub(super) fn search(app: &mut App, text: &str) {
    let (Some(listed), Some(root)) = (folder(app), app.filter.contents.indexing.folder()) else {
        return;
    };
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let request = Request {
        edit: app.filter.edits,
        text: text.to_owned(),
        listed: listed.to_path_buf(),
        root: root.to_path_buf(),
    };
    let contents = &mut app.filter.contents;
    if contents.query.pending == Some(request.edit) {
        contents.query.again = true;
        return;
    }
    contents.query.pending = Some(request.edit);
    contents.query.again = false;
    contents.query.error = None;
    let index = contents.index.clone();
    let later = app.filter.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let input = request.clone();
        let result = gio::spawn_blocking(move || {
            index
                .search(
                    &input.text,
                    ContentMode::Semantic,
                    MAX_CONTENT_HITS,
                    Some(&input.root),
                )
                .map(|hits| ranked(hits, &input))
        })
        .await
        .unwrap_or_else(|_| Err(ContentError::Failed(tr("The search stopped unexpectedly"))));
        later.then(move |app: &mut App, tx: &mut Tx| delivered(app, request, result, tx));
        crate::host::queues::wake_pending();
    });
}

fn ranked(mut hits: Vec<ContentHit>, request: &Request) -> Found {
    let partial = hits.len() >= MAX_CONTENT_HITS;
    hits.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.path.cmp(&right.path))
    });
    let resolved = request.listed.canonicalize().ok();
    let mut passages = HashMap::new();
    for hit in &hits {
        if let Some(snippet) = &hit.snippet {
            passages
                .entry(hit.path.as_path())
                .or_insert(snippet.text.as_str());
        }
    }

    let mut seen = HashSet::new();
    let files = hits
        .iter()
        .filter_map(|hit| {
            let relative = hit.path.strip_prefix(&request.root).ok()?;
            if relative.as_os_str().is_empty()
                || !relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                return None;
            }
            let path = request.listed.join(relative);
            if !seen.insert(path.clone()) {
                return None;
            }
            let target = path.canonicalize().ok()?;
            if !target.starts_with(resolved.as_ref()?) || target != hit.path.canonicalize().ok()? {
                return None;
            }
            let item = SearchItem::indexed_file(path, &request.listed)?;
            let passage = passages
                .get(hit.path.as_path())
                .map(|text| (*text).to_owned());
            Some((item, passage))
        })
        .collect();
    Found { files, partial }
}

fn delivered(
    app: &mut App,
    request: Request,
    result: Result<Found, ContentError>,
    tx: &mut Tx,
) -> bool {
    if !active(app) || request.edit != app.filter.edits {
        return false;
    }
    let contents = &mut app.filter.contents;
    contents.query.pending = None;
    let again = std::mem::take(&mut contents.query.again);
    let changed_root = contents.indexing.folder() != Some(&request.root);
    let changed = !changed_root && show(app, &request.text, result, tx);
    if again || changed_root {
        search(app, &request.text);
    }
    changed
}

fn show(app: &mut App, text: &str, result: Result<Found, ContentError>, tx: &mut Tx) -> bool {
    let Some(open) = app.filter.open_in.clone() else {
        return false;
    };
    let found = match result {
        Ok(found) => found,
        Err(error) => {
            let message = match error {
                ContentError::Offline(_) => {
                    tr("media-index is not running.\nStart it to search inside files.")
                }
                ContentError::Failed(detail) => {
                    rust_i18n::t!("Content search failed: %{error}", error = detail).into_owned()
                }
            };
            app.filter.contents.query.error = Some(message);
            Found {
                files: Vec::new(),
                partial: false,
            }
        }
    };
    let (items, passages) = visible(app, &open, found.files);
    app.filter.contents.query.passages = passages;
    app.filter.contents.query.partial = found.partial;
    app.filter.pane.recursive = app.filter.include_subfolders;
    show_hits(app, &open, text, items, tx);
    true
}

fn show_hits(app: &mut App, open: &OpenIn, text: &str, items: Vec<SearchItem>, tx: &mut Tx) {
    let (rows, found) = build_hits(open.place.listing(app, open.depth), &app.filter.ids, &items);
    let clear = app.filter.state.shown(text);
    let mut hits = Column::new(open.folder.clone(), true, None);
    hits.apply(Edit::Replace(rows));
    hits.set_load(Load::Listed);
    app.filter.items = items;
    app.filter.found = found;
    open.show_hits(app, HitsUpdate::plain(hits, clear), tx);
    crate::preview::refresh_listing(app);
    if let Some(index) = take_reveal(app) {
        open.place.reveal_index(app, open.depth, index, tx);
    }
}

fn visible(
    app: &App,
    open: &OpenIn,
    files: Vec<(SearchItem, Option<String>)>,
) -> (Vec<SearchItem>, HashMap<EntryId, String>) {
    let root = open
        .folder
        .native_path()
        .expect("the content filter has a native folder");
    let hidden = app
        .browser
        .column_preferences(open.depth)
        .unwrap_or_else(|| app.browser.preferences())
        .show_hidden;
    let mut passages = HashMap::new();
    let mut items = Vec::new();
    for (item, passage) in files {
        if !in_scope(&item.path, root, app.filter.include_subfolders, hidden) {
            continue;
        }
        let entry = super::hits::entry_of(&item);
        if app.browser.allows_entry(&entry) {
            if let Some(passage) = passage {
                passages.insert(app.filter.ids.of(&entry.location), passage);
            }
            items.push(item);
        }
    }
    (items, passages)
}

fn in_scope(path: &Path, root: &Path, recursive: bool, show_hidden: bool) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    (recursive || relative.components().count() == 1)
        && (show_hidden
            || !relative
                .components()
                .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b".")))
}

pub(super) fn empty_status(app: &App) -> Option<String> {
    let contents = &app.filter.contents;
    if contents.indexing.wants_consent() {
        return None;
    }
    if let Some(error) = &contents.query.error {
        return Some(error.clone());
    }
    if contents.query.pending.is_some() || app.filter.scheduled_edit.is_some() {
        return Some(tr("Searching file contents…"));
    }
    (!contents.query.partial).then(|| tr("No matching passages"))
}
