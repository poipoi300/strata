// SPDX-License-Identifier: MIT

//! Ctrl+K's index details, in place of Contents mode's results (its info button, or
//! [`INFO_KEY`]): what media-index has indexed and what it is doing, read again every second
//! while shown. Typing, Tab, or the button or key again goes back to the search.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rune::Tx;
use strata_components::search_palette::{Answer, Hint, PaletteItem, PaletteMode, RowKind};
use strata_core::i18n::{count_u64, integer, tr};
use strata_desktop::keys::{Binding, Key, Keys, bindings::FOCUS_NEXT};
use strata_fs::services::content_search::{ContentError, ContentIndex, ContentStatus, Removed};
use strata_kit::icons::IconName;

use crate::{App, location::labels::with_keys};

/// The key that shows the index details, and goes back.
pub(super) const INFO_KEY: Binding = Binding::ctrl(Key::i);

/// How often the details are read again while shown.
const READ_EVERY: Duration = Duration::from_secs(1);
/// The most failures listed.
const FAILURES: usize = 50;

const STATE: &str = ":state";
const PAUSE: &str = ":pause";
const RESUME: &str = ":resume";
const INDEXED: &str = ":indexed";
const FOLDERS: &str = ":folders";
const FAILED: &str = ":failed";
/// Each indexed folder's row is this and its path.
const FOLDER: &str = ":folder:";
/// The note, under an indexed folder's row, that the daemon refused to remove it.
const REFUSED: &str = ":refused";

pub(super) struct Stats {
    /// The query Contents mode held, for going back to it.
    text: String,
    /// The details' query.
    generation: u64,
    /// When to read the details next.
    due: Option<Instant>,
    /// The read on its way, by its [`super::indexing::ticket`].
    reading: Option<u64>,
    /// The indexed folders shown, by their row's id.
    folders: HashMap<String, PathBuf>,
    /// The indexed folders an unfinished request covers or lies in, as last read: the daemon
    /// won't remove them until it ends.
    busy: HashSet<PathBuf>,
    /// The folder the daemon last refused to remove, for a request the details hadn't read yet.
    refused: Option<PathBuf>,
}

/// The details' mode, in the catalogs' words.
pub(super) fn mode() -> PaletteMode {
    let title = tr("Index details");
    let prompt = tr("Type to search contents…");
    let mut hints = super::search::hints(false);
    hints.truncate(2);
    hints.push(Hint::text(with_keys(
        "%{keys}  back to search",
        None,
        Keys::One(FOCUS_NEXT.shown()),
    )));
    let nothing = tr("media-index has nothing indexed yet.");
    PaletteMode {
        title: title.clone(),
        field_label: prompt.clone(),
        placeholder: prompt,
        description: Some(tr(
            "What media-index has indexed, and what it is doing now.",
        )),
        list_label: title,
        idle: None,
        searching: tr("Asking media-index…"),
        no_results: nothing.clone(),
        no_results_empty: nothing,
        busy: tr("Asking media-index…"),
        hints,
        details: None,
        info: Some(tr("Back to search")),
        count: super::search::items,
        ..PaletteMode::search::<&str>(&[])
    }
}

/// The info button or key: the details, or back to the search from them.
pub(super) fn toggle(app: &mut App, tx: &mut Tx) {
    if !app.palette.contents_open || !app.palette.state.is_open() {
        return;
    }
    if app.palette.contents.stats.is_some() {
        close(app, None, tx);
        return;
    }
    let text = app.palette.state.edit.text.clone();
    super::contents::stop_results(app);
    app.palette.contents.stats = Some(Stats {
        text,
        generation: 0,
        due: None,
        reading: None,
        folders: HashMap::new(),
        busy: HashSet::new(),
        refused: None,
    });
    app.palette.state.edit.replace_text("");
    let polled = app.palette.state.switch_mode(mode());
    super::route(app, polled, tx);
}

/// Back to the search, for `text` or the query it held.
pub(super) fn close(app: &mut App, text: Option<String>, tx: &mut Tx) {
    let Some(stats) = app.palette.contents.stats.take() else {
        return;
    };
    let text = text.unwrap_or(stats.text);
    app.palette.state.edit.replace_text(&text);
    let polled = app.palette.state.switch_mode(super::contents::mode());
    super::route(app, polled, tx);
}

/// The field's query `generation`: typing goes back to the search.
pub(super) fn asked(app: &mut App, generation: u64, text: &str, tx: &mut Tx) {
    if !text.trim().is_empty() {
        close(app, Some(text.to_owned()), tx);
        return;
    }
    app.palette.asked = generation;
    if let Some(stats) = app.palette.contents.stats.as_mut() {
        stats.generation = generation;
        stats.due = Some(Instant::now());
    }
    tx.wake_after(Duration::ZERO);
}

/// One frame while the details show: reads them when due.
pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    let Some(stats) = app.palette.contents.stats.as_mut() else {
        return;
    };
    let Some(due) = stats.due.filter(|_| stats.reading.is_none()) else {
        return;
    };
    let now = Instant::now();
    if now < due {
        tx.wake_after(due - now);
        return;
    }
    let ticket = super::indexing::ticket();
    stats.reading = Some(ticket);
    stats.due = None;
    let generation = stats.generation;
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || index.status())
            .await
            .unwrap_or_else(|_| Err(ContentError::Failed(tr("The search stopped unexpectedly"))));
        later.then(move |app: &mut App, tx: &mut Tx| read(app, (ticket, generation), result, tx));
        crate::host::queues::wake_pending();
    });
}

fn read(
    app: &mut App,
    (ticket, generation): (u64, u64),
    status: Result<ContentStatus, ContentError>,
    tx: &mut Tx,
) -> bool {
    let Some(stats) = app.palette.contents.stats.as_mut() else {
        return false;
    };
    if stats.reading != Some(ticket) {
        return false;
    }
    stats.reading = None;
    if stats.generation != generation {
        // Read for an earlier query: the current one may be due.
        if stats.due.is_some() {
            tx.wake_after(Duration::ZERO);
        }
        return false;
    }
    stats.due = Some(Instant::now() + READ_EVERY);
    let changed = match status {
        Ok(status) => {
            let (items, folders) = items(&status, stats.refused.as_deref());
            stats.folders = folders;
            stats.busy = busy(&status);
            let answer = Answer::new(generation, items).done();
            let shown = app.palette.state.deliver(answer, tx).changed;
            super::menu::follow(app) | shown
        }
        Err(ContentError::Offline(_)) => {
            let message = tr("media-index is not running.\nStart it to search inside files.");
            app.palette.state.fail(generation, message)
        }
        Err(ContentError::Failed(detail)) => {
            let message = rust_i18n::t!("media-index did not answer: %{error}", error = detail);
            app.palette.state.fail(generation, message.into_owned())
        }
    };
    tx.wake_after(READ_EVERY);
    changed
}

/// The indexed folder row `id` stands for.
pub(super) fn folder(app: &App, id: &str) -> Option<PathBuf> {
    let stats = app.palette.contents.stats.as_ref()?;
    stats.folders.get(id).cloned()
}

/// Whether `id` names an indexed folder's row, shown or not.
pub(super) fn folder_row(id: &str) -> bool {
    id.starts_with(FOLDER)
}

/// Whether an unfinished request covers the indexed `folder`, or lies in it.
pub(super) fn busy_folder(app: &App, folder: &Path) -> bool {
    let stats = app.palette.contents.stats.as_ref();
    stats.is_some_and(|stats| stats.busy.contains(folder))
}

/// The indexed folders `status` has an unfinished request for, in them or around them.
fn busy(status: &ContentStatus) -> HashSet<PathBuf> {
    let runs = status.runs.iter().flat_map(|run| &run.roots);
    let requests = status.requests.iter();
    let unfinished = requests.filter(|request| request.state.unfinished());
    let requested: Vec<&PathBuf> = runs
        .chain(status.queued.iter().flatten())
        .chain(unfinished.flat_map(|request| &request.run.roots))
        .collect();
    let overlaps = |root: &&PathBuf| {
        requested
            .iter()
            .any(|asked| root.starts_with(asked) || asked.starts_with(root))
    };
    status.roots.iter().filter(overlaps).cloned().collect()
}

/// Pause or resume chosen.
pub(super) fn act(app: &mut App, id: &str, _: &mut Tx) {
    let pause = match id {
        PAUSE => true,
        RESUME => false,
        _ => return,
    };
    ask(app, move |index| {
        let _ = match pause {
            true => index.pause(),
            false => index.resume(),
        };
        None
    });
}

/// The indexed folder row `id`'s folder leaves the index.
pub(super) fn remove(app: &mut App, id: &str) {
    let Some(folder) = folder(app, id) else {
        return;
    };
    if let Some(stats) = app.palette.contents.stats.as_mut() {
        stats.refused = None;
    }
    ask(app, move |index| {
        let refused = index.remove_folder(&folder) == Ok(Removed::Busy);
        refused.then_some(folder)
    });
}

/// Asks the daemon `asked` off the UI thread, then reads the details again; `asked` gives the
/// folder the daemon refused to remove, if it did.
fn ask(app: &mut App, asked: impl FnOnce(&ContentIndex) -> Option<PathBuf> + Send + 'static) {
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let refused = gio::spawn_blocking(move || asked(&index))
            .await
            .unwrap_or_default();
        later.then(move |app: &mut App, tx: &mut Tx| {
            if let Some(stats) = app.palette.contents.stats.as_mut() {
                if refused.is_some() {
                    stats.refused = refused;
                }
                stats.due = Some(Instant::now());
                tx.wake_after(Duration::ZERO);
            }
            false
        });
        crate::host::queues::wake_pending();
    });
}

/// A kind of file media-index indexes, in the catalogs' words.
fn kind_name(kind: &str) -> String {
    match kind {
        "image" => tr("Images"),
        "pdf" => tr("PDFs"),
        "document" => tr("Documents"),
        "audio" => tr("Audio"),
        "video" => tr("Videos"),
        "text" => tr("Text"),
        "code" => tr("Code"),
        other => other.to_owned(),
    }
}

fn kind_icon(kind: &str) -> IconName {
    match kind {
        "image" => IconName::Pictures,
        "audio" => IconName::Music,
        "video" => IconName::Videos,
        "document" | "text" => IconName::FileText,
        "code" => IconName::FileCode,
        _ => IconName::File,
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The details' rows, and the folder behind each folder row. `refused`: the folder the daemon
/// refused to remove.
fn items(
    status: &ContentStatus,
    refused: Option<&Path>,
) -> (Vec<PaletteItem>, HashMap<String, PathBuf>) {
    let paused = status.state == "paused";
    let state = match status.state.as_str() {
        "running" => tr("Indexing"),
        "paused" => tr("Paused"),
        _ => tr("Idle"),
    };
    let mut about = vec![state];
    about.extend(status.model.clone());
    match status.gpu_resident {
        Some(true) => about.push(tr("Model loaded on the GPU")),
        Some(false) => about.push(tr("Model not loaded")),
        None => {}
    }
    let mut items = vec![PaletteItem::heading(
        STATE,
        "media-index",
        about.join(" · "),
    )];
    let (id, label, icon) = match paused {
        true => (RESUME, tr("Resume indexing"), IconName::Play),
        false => (PAUSE, tr("Pause indexing"), IconName::Pause),
    };
    items.push(
        PaletteItem::new(id, label, "")
            .kind(RowKind::Action)
            .icon(icon)
            .icon_key(icon.id()),
    );
    for (n, run) in status.runs.iter().enumerate() {
        let folders: Vec<_> = run.roots.iter().map(|root| name_of(root)).collect();
        let label = rust_i18n::t!("In %{folder}", folder = folders.join(", "));
        // A run still walking its folders has no totals yet.
        let (detail, progress) = match run.scanning {
            true => (tr("Indexing…"), 0.0),
            false => (
                super::indexing::progress(run),
                super::indexing::fraction(run),
            ),
        };
        items.push(
            PaletteItem::heading(format!(":run:{n}"), label, detail).kind(RowKind::Heading {
                progress: Some(progress),
            }),
        );
    }
    let files = count_u64("files", status.indexed_files);
    items.push(PaletteItem::heading(INDEXED, tr("Indexed"), files));
    let mut kinds: Vec<_> = status.counts_by_kind.iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (kind, n) in kinds {
        let icon = kind_icon(kind);
        items.push(
            PaletteItem::new(
                format!(":kind:{kind}"),
                kind_name(kind),
                count_u64("files", *n),
            )
            .kind(RowKind::Note)
            .icon(icon)
            .icon_key(icon.id()),
        );
    }
    let mut folders = HashMap::new();
    let count = integer(status.roots.len() as u64);
    items.push(PaletteItem::heading(FOLDERS, tr("Folders"), count));
    for root in &status.roots {
        let id = format!("{FOLDER}{}", root.to_string_lossy());
        let path = root.to_string_lossy().into_owned();
        items.push(
            PaletteItem::new(id.clone(), name_of(root), path.clone())
                .icon(IconName::Folder)
                .icon_key(crate::entry_icon::FOLDER)
                .access(path),
        );
        folders.insert(id, root.clone());
        if refused == Some(root.as_path()) {
            let note = tr("Not removed: media-index was indexing this folder");
            items.push(
                PaletteItem::new(REFUSED, note, "")
                    .kind(RowKind::Note)
                    .icon(IconName::Warning)
                    .icon_key(IconName::Warning.id()),
            );
        }
    }
    if !status.failed.is_empty() {
        let files = count_u64("files", status.failed.len() as u64);
        items.push(PaletteItem::heading(FAILED, tr("Could not index"), files));
        for (path, why) in status.failed.iter().take(FAILURES) {
            let shown = path.to_string_lossy().into_owned();
            items.push(
                PaletteItem::new(format!(":failed:{shown}"), name_of(path), why.clone())
                    .kind(RowKind::Note)
                    .icon(IconName::Warning)
                    .icon_key(IconName::Warning.id())
                    .access(format!("{shown}, {why}")),
            );
        }
        if status.failed.len() > FAILURES {
            let more = status.failed.len() - FAILURES;
            let label = rust_i18n::t!("and %{count} more", count = integer(more as u64));
            items.push(PaletteItem::new(":failed:more", label, "").kind(RowKind::Note));
        }
    }
    (items, folders)
}
