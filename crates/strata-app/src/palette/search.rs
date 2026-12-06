// SPDX-License-Identifier: MIT

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::Duration,
};

use rune::Tx;
use strata_components::search_palette::{
    Answer, Hint, IdleText, PaletteItem, PaletteMode, PaletteQuery, RowKind,
};
use strata_core::i18n::{count, integer, tr};
use strata_desktop::{
    keys::{
        Keys,
        bindings::{DOWN, OPEN_CONTAINING_FOLDER, UP},
        shown,
    },
    settings::Preferences,
};
use strata_fs::{
    adapters::mount_watch,
    services::{SearchItem, SearchLimits},
};
use strata_kit::icons::IconName;

use crate::{
    App,
    filter::{
        limits,
        session::{Batch, Input, Scope},
    },
    location::labels::with_keys,
    shell,
    slots::{SavedGlyph, path_customization},
};

/// Ctrl+K's mode over `roots` ([`super::roots`]), in the catalogs' words.
pub(super) fn mode(roots: &[PathBuf], chooser: bool) -> PaletteMode {
    let locations: Vec<String> = roots
        .iter()
        .map(|root| root.display().to_string())
        .collect();
    let prompt = tr("Search files and folders…");
    let idle = tr("Type to search Home and mounted local drives");
    let no_results = tr("No matching files or folders");
    PaletteMode {
        title: prompt.clone(),
        field_label: prompt.clone(),
        placeholder: prompt,
        description: Some(
            rust_i18n::t!(
                "Search locations:\n%{locations}\nRemote shares are not included.",
                locations = locations.join("\n")
            )
            .into_owned(),
        ),
        list_label: tr("Search results"),
        idle: Some(IdleText {
            first: idle,
            cleared: tr(
                "Type to search Home and mounted local drives\nFuzzy matching · try a name or path fragment",
            ),
        }),
        searching: tr("Searching…"),
        no_results: no_results.clone(),
        no_results_empty: no_results,
        busy: tr("Indexing files…"),
        partial: tr("Partial results"),
        hints: hints(chooser),
        count: items,
        ..PaletteMode::search(&locations)
    }
}

pub(super) fn items(n: usize) -> String {
    count("items", n)
}

/// `search_footer`: the arrows, Enter, and the key for a result's folder.
pub(super) fn hints(chooser: bool) -> Vec<Hint> {
    let enter = if chooser { tr("select") } else { tr("open") };
    vec![
        Hint::text(with_keys(
            "%{keys}  navigate",
            None,
            Keys::Any(shown![UP.alternate(0), DOWN.alternate(0)]),
        )),
        Hint::icon(IconName::Enter, enter),
        Hint::icon(
            IconName::FolderOpen,
            with_keys(
                "%{keys}  open containing folder",
                None,
                Keys::One(OPEN_CONTAINING_FOLDER.shown()),
            ),
        ),
    ]
}

/// The folder's first results shown until the user asks for all of them.
const FOLDER_ROWS: usize = 8;

/// The heading over the folder's results.
const HERE: &str = ":here";
/// The action that shows all of the folder's results.
const MORE: &str = ":more";
/// The heading over results outside the folder.
const ELSEWHERE: &str = ":elsewhere";

/// Search scope, visibility, and limits snapshotted when Ctrl+K opens.
#[derive(Clone, Debug, Default)]
pub(super) struct Snapshot {
    roots: Vec<PathBuf>,
    exclusions: Vec<String>,
    show_hidden: bool,
    limits: SearchLimits,
    /// The folder the active column lists, whose results come first.
    folder: Option<Folder>,
}

/// A folder, as the column lists it and as it resolves (through symbolic links, once
/// [`resolve`] has read that), so results the search found under either path count as in it.
#[derive(Clone, Debug)]
struct Folder {
    listed: PathBuf,
    resolved: Option<PathBuf>,
    /// The Ctrl+K opening the folder was captured for, which its lookup answers.
    opening: u64,
    /// Its lookup has been sent.
    looked_up: bool,
}

thread_local! {
    /// Ctrl+K openings so far, in every window.
    static OPENINGS: Cell<u64> = const { Cell::new(0) };
    /// A folder's lookup is on its way. One runs at a time: a lookup through a share that
    /// stopped answering never returns, and holds a thread of GIO's shared pool.
    static LOOKING_UP: Cell<bool> = const { Cell::new(false) };
}

impl Folder {
    /// The folder the active column lists, when it is a local path.
    fn listed(app: &App) -> Option<Self> {
        let depth = crate::tenxer::focused_listing_depth(app)?;
        let location = app.browser.location_at(depth)?;
        let listed = location.native_path()?.to_path_buf();
        let opening = OPENINGS.get() + 1;
        OPENINGS.set(opening);
        Some(Self {
            listed,
            resolved: None,
            opening,
            looked_up: false,
        })
    }

    /// Whether `path` lies inside the folder (not the folder itself, under either path).
    fn holds(&self, path: &Path) -> bool {
        let paths = || std::iter::once(self.listed.as_path()).chain(self.resolved.as_deref());
        !paths().any(|folder| path == folder) && paths().any(|folder| path.starts_with(folder))
    }

    fn name(&self) -> String {
        let name = self.listed.file_name().unwrap_or(self.listed.as_os_str());
        name.to_string_lossy().into_owned()
    }
}

/// The search's last answer for the query the field holds, which the folder's results lead.
#[derive(Default)]
pub(super) struct Here {
    last: Option<Shown>,
    /// The query that shows all of the folder's results.
    expanded: u64,
}

struct Shown {
    generation: u64,
    items: Vec<SearchItem>,
    done: bool,
    partial: Option<String>,
}

/// Forgets the search's last answer.
pub(super) fn stop(app: &mut App) {
    app.palette.here.last = None;
}

/// Reads where the folder Ctrl+K opened over resolves, off the UI thread, once a name search
/// needs it: a symbolic link can lead onto a share that answers slowly, if at all. While
/// another folder's lookup runs, this one waits for it to end or for the next query.
fn resolve(app: &mut App) {
    let Some(folder) = app.palette.search.folder.as_mut() else {
        return;
    };
    if folder.looked_up || LOOKING_UP.get() {
        return;
    }
    folder.looked_up = true;
    let (listed, opening) = (folder.listed.clone(), folder.opening);
    if mount_watch::latest().is_remote_share(&listed) {
        return;
    }
    LOOKING_UP.set(true);
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let asked = listed.clone();
        let resolved = gio::spawn_blocking(move || std::fs::canonicalize(asked).ok())
            .await
            .ok()
            .flatten()
            .filter(|resolved| *resolved != listed);
        LOOKING_UP.set(false);
        later.then(move |app: &mut App, tx: &mut Tx| looked_up(app, opening, resolved, tx));
        crate::host::queues::wake_pending();
    });
}

/// Opening `opening`'s folder resolves to `resolved`: its results regroup. An older opening's
/// answer is dropped, and the current one's lookup, if it waited, is sent.
pub(super) fn looked_up(
    app: &mut App,
    opening: u64,
    resolved: Option<PathBuf>,
    tx: &mut Tx,
) -> bool {
    let Some(folder) = app.palette.search.folder.as_mut() else {
        return false;
    };
    if folder.opening != opening {
        if app.palette.here.last.is_some() {
            resolve(app);
        }
        return false;
    }
    if resolved.is_none() {
        return false;
    }
    folder.resolved = resolved;
    let changed = show(app, tx);
    if changed {
        tx.wake_after(Duration::ZERO);
    }
    changed
}

impl Snapshot {
    pub(super) fn capture(app: &App) -> Self {
        let preferences = shell::preferences(app);
        Self {
            roots: super::roots::global_search_roots(),
            exclusions: preferences.search_exclusions.clone(),
            show_hidden: app.browser.preferences().show_hidden,
            limits: limits(preferences),
            folder: Folder::listed(app),
        }
    }

    pub(super) fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    fn input(&self) -> Input {
        Input {
            scope: Scope::Trees {
                roots: self.roots.clone(),
                exclusions: self.exclusions.clone(),
            },
            show_hidden: self.show_hidden,
        }
    }
}

pub(super) fn asked(app: &mut App, query: &PaletteQuery) {
    app.palette.asked = query.generation;
    let input = app.palette.search.input();
    let limits = app.palette.search.limits;
    let later = app.palette.later.clone();
    let deliver = move |batch: Batch| {
        later.then(move |app: &mut App, tx: &mut Tx| delivered(app, batch, tx));
    };
    let text = query.text.trim();
    stop(app);
    if text.is_empty() {
        super::thumbs::clear(app);
        app.palette.session.prepare(input, limits, deliver);
        app.palette.session.expect("");
        return;
    }
    resolve(app);
    app.palette.session.update(input, text, limits, deliver);
}

/// A batch for the query the field holds: every result so far, done once the index is read.
fn delivered(app: &mut App, batch: Batch, tx: &mut Tx) -> bool {
    if !app.palette.state.is_open() || batch.generation != app.palette.session.generation() {
        return false;
    }
    let (found, extended) = if app.browser.is_chooser_mode() {
        crate::filter::eligible_results(&app.browser, &app.palette.session, &batch)
    } else {
        (batch.items, false)
    };
    app.palette.here.last = Some(Shown {
        generation: app.palette.asked,
        items: found,
        done: !batch.indexing && !extended,
        partial: batch
            .coverage
            .is_partial()
            .then(|| batch.coverage.message()),
    });
    let changed = show(app, tx);
    if changed {
        tx.wake_after(Duration::ZERO);
    }
    changed
}

/// "Show N more" chosen: the folder's other results show, unless the row is from an answer
/// the field's query has replaced.
pub(super) fn act(app: &mut App, id: &str, tx: &mut Tx) {
    let generation = app.palette.asked;
    let current =
        (app.palette.here.last.as_ref()).is_some_and(|last| last.generation == generation);
    if id == MORE && current {
        app.palette.here.expanded = generation;
        show(app, tx);
    }
}

/// Where the folder Ctrl+K opened over resolves, once [`resolve`] has read it.
#[cfg(test)]
pub(super) fn resolved(app: &App) -> Option<&Path> {
    app.palette.search.folder.as_ref()?.resolved.as_deref()
}

/// The search answering `items` for the field's query, as one of its batches does.
#[cfg(test)]
pub(super) fn answer(app: &mut App, items: Vec<SearchItem>, done: bool, tx: &mut Tx) -> bool {
    let generation = app.palette.asked;
    let partial = None;
    app.palette.here.last = Some(Shown {
        generation,
        items,
        done,
        partial,
    });
    show(app, tx)
}

/// The search's last answer: results in the folder first, under its heading, then the rest
/// under theirs; or every result as ranked, when none lies in the folder.
fn show(app: &mut App, tx: &mut Tx) -> bool {
    let generation = app.palette.asked;
    let here = &app.palette.here;
    let Some(last) = here
        .last
        .as_ref()
        .filter(|last| last.generation == generation)
    else {
        return false;
    };
    let folder = app.palette.search.folder.as_ref();
    let (inside, outside): (Vec<&SearchItem>, Vec<&SearchItem>) = match folder {
        Some(folder) => last.items.iter().partition(|item| folder.holds(&item.path)),
        None => (Vec::new(), last.items.iter().collect()),
    };
    let mut results: Vec<&SearchItem> = Vec::with_capacity(last.items.len());
    // The rows around results, by the result they go before.
    let mut around: Vec<(usize, PaletteItem)> = Vec::new();
    if let (Some(folder), false) = (folder, inside.is_empty()) {
        let label = rust_i18n::t!("In %{folder}", folder = folder.name());
        around.push((0, PaletteItem::heading(HERE, label, "")));
        let cut = match here.expanded == generation {
            true => inside.len(),
            false => inside.len().min(FOLDER_ROWS),
        };
        results.extend(inside[..cut].iter().copied());
        if cut < inside.len() {
            let more = integer((inside.len() - cut) as u64);
            let row = PaletteItem::new(MORE, rust_i18n::t!("Show %{count} more", count = more), "")
                .kind(RowKind::Action)
                .icon(IconName::Down)
                .icon_key(IconName::Down.id());
            around.push((cut, row));
        }
        if !outside.is_empty() {
            around.push((cut, PaletteItem::heading(ELSEWHERE, tr("Elsewhere"), "")));
        }
        results.extend(outside);
    } else {
        results.extend(last.items.iter());
    }
    let (done, partial) = (last.done, last.partial.clone());
    let found: Vec<SearchItem> = results.into_iter().cloned().collect();
    app.palette.found = found.iter().map(|item| (id(item), item.clone())).collect();
    let preferences = shell::preferences(app);
    let mut around = around.into_iter().peekable();
    let mut items = Vec::with_capacity(found.len() + around.len());
    for (index, result) in found.iter().enumerate() {
        while let Some((_, row)) = around.next_if(|(at, _)| *at == index) {
            items.push(row);
        }
        items.push(item(result, preferences));
    }
    items.extend(around.map(|(_, row)| row));
    // The rows in view keep their place, but the results among them may have moved.
    let rows = app.palette.visible_rows.clone();
    let range = super::results_before(&items, rows.start)..super::results_before(&items, rows.end);
    super::thumbs::replace(app, &found, generation, range.clone());
    let results = items.iter_mut().filter(|item| item.kind == RowKind::Result);
    for (index, item) in results.enumerate() {
        item.thumb = app.palette.thumbs.thumbnail_at(index);
    }
    let _ = app.palette.thumbs.see(range);
    // The folder's results lead once they appear, unless the user chose another row.
    let first = |items: &[PaletteItem]| items.first().is_some_and(|item| item.id == HERE);
    let appeared = first(&items) && !first(app.palette.state.items());
    let mut answer = Answer::new(generation, items);
    if done {
        answer = answer.done();
    }
    if let Some(partial) = partial {
        answer = answer.partial(partial);
    }
    let changed = app.palette.state.deliver(answer, tx).changed;
    if appeared && !app.palette.state.navigated() {
        app.palette.state.set_highlighted(Some(1));
    }
    changed
}

pub(super) fn id(item: &SearchItem) -> String {
    item.path.to_string_lossy().into_owned()
}

/// `result_row`: the name over the full path, which names the row; no characters marked.
pub(super) fn item(found: &SearchItem, preferences: &Preferences) -> PaletteItem {
    let icon = match found.is_directory {
        true => IconName::Folder,
        false => IconName::File,
    };
    let icon_key = match found.is_directory {
        true => crate::entry_icon::FOLDER,
        false => crate::entry_icon::icon_for_name(&found.name),
    };
    let (color, glyph) = path_customization(preferences, &found.path);
    let path = id(found);
    PaletteItem::new(path.clone(), found.name.clone(), path)
        .icon(icon)
        .icon_key(icon_key)
        .maybe_color(color)
        .maybe_glyph(glyph.map(SavedGlyph::into_owned_glyph))
}
