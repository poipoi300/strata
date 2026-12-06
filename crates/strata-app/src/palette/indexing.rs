// SPDX-License-Identifier: MIT

//! Ctrl+K's Contents mode indexes the folder it opens over: whatever media-index hasn't indexed
//! there yet, its progress in files and bytes on the folder's heading. More than [`LARGE`] to
//! index, a home folder, the root or a network share waits until the user agrees, once a
//! session for each folder.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rune::Tx;
use strata_components::search_palette::{PaletteItem, RowKind};
use strata_core::i18n::{count_u64, file_size, integer, tr};
use strata_fs::services::content_search::{
    ContentError, ContentEstimate, ContentIndex, ContentStatus, IndexRun, Indexed,
};
use strata_kit::icons::IconName;

use strata_fs::adapters::mount_watch;

use crate::App;

/// More than this left to index waits until the user agrees (decimal, as sizes show).
pub(super) const LARGE: u64 = 30_000_000_000;
/// How often the daemon's progress is read while the folder indexes.
const POLL: Duration = Duration::from_millis(500);
/// How often the folder's results are searched again while it indexes.
const REFRESH: Duration = Duration::from_secs(2);

/// The folder's heading.
pub(super) const HERE: &str = ":here";
/// The action that starts indexing a folder that waits for the user.
pub(super) const AGREE: &str = ":index";

/// Why a folder waits until the user agrees to index it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    Large,
    Home,
    Root,
    Remote,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Folder {
    /// Asking the daemon what is left to index there.
    Checking,
    /// Waiting for the user: what is left to index, and why it waits.
    Waiting {
        files: u64,
        bytes: u64,
        why: Why,
    },
    /// Indexing, with the daemon's progress once it reports some.
    Indexing(Option<IndexRun>),
    /// Indexing is paused: the daemon keeps the folder's request until it resumes.
    Paused,
    Indexed,
    Failed(String),
}

#[derive(Clone, Debug)]
pub(super) struct Here {
    /// The folder, resolved as media-index stores it.
    pub(super) folder: PathBuf,
    pub(super) state: Folder,
}

#[derive(Default)]
pub(super) struct Indexing {
    pub(super) here: Option<Here>,
    /// The check of the folder on its way, by its [`ticket`]: an answer to any other is obsolete.
    checking: Option<u64>,
    /// When to read the daemon's progress next, while the folder indexes or is paused.
    due: Option<Instant>,
    /// The progress read on its way, by its [`ticket`].
    reading: Option<u64>,
    /// When the folder's results were last searched again, and how many files were done then.
    refreshed: Option<(Instant, u64)>,
}

/// What this process asked of the daemon, for all its windows and tabs (on the UI thread).
#[derive(Default)]
struct Asked {
    /// Folders asked to be indexed whose request hasn't answered yet.
    indexing: HashSet<PathBuf>,
    /// Folders the user agreed to index this session.
    agreed: HashSet<PathBuf>,
}

thread_local! {
    static ASKED: RefCell<Asked> = RefCell::default();
    static TICKETS: Cell<u64> = const { Cell::new(0) };
}

/// A number no other request of this process's has: what an answer is matched by.
pub(super) fn ticket() -> u64 {
    TICKETS.with(|next| {
        next.set(next.get() + 1);
        next.get()
    })
}

fn asked(folder: &Path) -> bool {
    ASKED.with_borrow(|asked| asked.indexing.contains(folder))
}

impl Indexing {
    /// The folder Contents mode searches first.
    pub(super) fn folder(&self) -> Option<&Path> {
        self.here.as_ref().map(|here| here.folder.as_path())
    }

    pub(super) fn state(&self) -> Option<&Folder> {
        self.here.as_ref().map(|here| &here.state)
    }
}

/// The folder the active column lists, resolved, unless it isn't a local path or the daemon
/// can't take it (it isn't UTF-8).
fn current_folder(app: &App) -> Option<PathBuf> {
    let depth = crate::tenxer::focused_listing_depth(app)?;
    let location = app.browser.location_at(depth)?;
    let path = location.native_path()?;
    // A share answers slowly, if at all: its path stays as the mount table has it.
    let folder = if mount_watch::latest().is_remote_share(path) {
        path.to_path_buf()
    } else {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    };
    folder.to_str().is_some().then_some(folder)
}

/// Contents mode opened, over the active column's folder: its indexing starts, or goes on.
pub(super) fn open(app: &mut App) {
    let folder = current_folder(app);
    let indexing = &mut app.palette.contents.indexing;
    let Some(folder) = folder else {
        indexing.here = None;
        indexing.checking = None;
        return;
    };
    let same = indexing.here.as_ref().filter(|here| here.folder == folder);
    if same.is_some() && indexing.checking.is_some() {
        // Its check is on its way.
        return;
    }
    let state = match same.map(|here| &here.state) {
        Some(Folder::Indexing(_) | Folder::Paused) => {
            indexing.due = Some(Instant::now());
            return;
        }
        Some(Folder::Waiting { .. }) => return,
        // What changed since is indexed without a word.
        Some(Folder::Indexed) => Folder::Indexed,
        _ if asked(&folder) => {
            indexing.here = Some(Here {
                folder,
                state: Folder::Indexing(None),
            });
            indexing.checking = None;
            indexing.due = Some(Instant::now());
            return;
        }
        _ => Folder::Checking,
    };
    indexing.here = Some(Here {
        folder: folder.clone(),
        state,
    });
    indexing.due = None;
    check(app, folder);
}

/// Where the daemon is with a folder: a run indexing it, a paused request kept for it, or
/// neither.
enum Seen {
    Running(IndexRun),
    Queued,
    Neither,
}

/// Where `status` has the daemon with `folder`.
fn seen(status: &ContentStatus, folder: &Path) -> Seen {
    let covers = |roots: &[PathBuf]| roots.iter().any(|root| folder.starts_with(root));
    if let Some(run) = status.runs.iter().find(|run| covers(&run.roots)) {
        return Seen::Running(run.clone());
    }
    match status.queued.iter().any(|roots| covers(roots)) {
        true => Seen::Queued,
        false => Seen::Neither,
    }
}

/// What the daemon says of a folder: a request already for it, or what is left to index.
enum Checked {
    Seen(Seen),
    Left(ContentEstimate),
}

fn check(app: &mut App, folder: PathBuf) {
    let ticket = ticket();
    app.palette.contents.indexing.checking = Some(ticket);
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let asked = folder.clone();
        let result = gio::spawn_blocking(move || match seen(&index.status()?, &asked) {
            Seen::Neither => index.estimate(&asked).map(Checked::Left),
            seen => Ok(Checked::Seen(seen)),
        })
        .await
        .unwrap_or_else(|_| Err(stopped()));
        later.then(move |app: &mut App, tx: &mut Tx| checked(app, ticket, &folder, result, tx));
        crate::host::queues::wake_pending();
    });
}

fn stopped() -> ContentError {
    ContentError::Failed(tr("The search stopped unexpectedly"))
}

/// The heading's words for a daemon that failed.
fn failure(error: &ContentError) -> String {
    match error {
        ContentError::Offline(_) => tr("media-index is not running."),
        ContentError::Failed(detail) => {
            rust_i18n::t!("media-index did not answer: %{error}", error = detail).into_owned()
        }
    }
}

fn checked(
    app: &mut App,
    ticket: u64,
    folder: &Path,
    result: Result<Checked, ContentError>,
    tx: &mut Tx,
) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    if indexing.checking != Some(ticket) {
        return false;
    }
    indexing.checking = None;
    let Some(here) = indexing.here.as_mut().filter(|here| here.folder == folder) else {
        return false;
    };
    let now = match result {
        Err(error) => {
            here.state = Folder::Failed(failure(&error));
            false
        }
        Ok(Checked::Seen(Seen::Running(run))) => {
            here.state = Folder::Indexing(Some(run));
            indexing.due = Some(Instant::now());
            false
        }
        Ok(Checked::Seen(Seen::Queued)) => {
            here.state = Folder::Paused;
            indexing.due = Some(Instant::now());
            false
        }
        // `check` asks for an estimate instead.
        Ok(Checked::Seen(Seen::Neither)) => false,
        Ok(Checked::Left(left)) if left.pending_files == 0 => {
            here.state = Folder::Indexed;
            false
        }
        Ok(Checked::Left(left)) => match why(folder, left.pending_bytes) {
            Some(why) if !ASKED.with_borrow(|asked| asked.agreed.contains(folder)) => {
                here.state = Folder::Waiting {
                    files: left.pending_files,
                    bytes: left.pending_bytes,
                    why,
                };
                false
            }
            _ => true,
        },
    };
    if now {
        start(app, folder.to_path_buf());
    }
    super::contents::shown_again(app, tx)
}

/// Why `folder`, with `bytes` left to index, waits until the user agrees, if it does.
fn why(folder: &Path, bytes: u64) -> Option<Why> {
    let home = std::fs::canonicalize(glib::home_dir()).unwrap_or_else(|_| glib::home_dir());
    if folder.parent().is_none() {
        Some(Why::Root)
    } else if folder == home {
        Some(Why::Home)
    } else if mount_watch::latest().is_remote_share(folder) {
        Some(Why::Remote)
    } else {
        (bytes > LARGE).then_some(Why::Large)
    }
}

/// Asks the daemon to index `folder`, unless this process already has; its progress is read
/// until the request answers.
fn start(app: &mut App, folder: PathBuf) {
    let indexing = &mut app.palette.contents.indexing;
    if let Some(here) = indexing.here.as_mut().filter(|here| here.folder == folder) {
        here.state = Folder::Indexing(None);
    }
    indexing.due = Some(Instant::now());
    // A read sent before the request says nothing of it.
    indexing.reading = None;
    indexing.refreshed = None;
    if !ASKED.with_borrow_mut(|asked| asked.indexing.insert(folder.clone())) {
        return;
    }
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let asked = folder.clone();
        let result = gio::spawn_blocking(move || index.index(&asked))
            .await
            .unwrap_or_else(|_| Err(stopped()));
        // Here rather than in `indexed`, which a closed window never runs.
        ASKED.with_borrow_mut(|asked| asked.indexing.remove(&folder));
        later.then(move |app: &mut App, tx: &mut Tx| indexed(app, &folder, result, tx));
        crate::host::queues::wake_pending();
    });
}

/// The daemon answered the request to index `folder`: it is indexed, or the request waits
/// for indexing to resume.
fn indexed(
    app: &mut App,
    folder: &Path,
    result: Result<Indexed, ContentError>,
    tx: &mut Tx,
) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    let Some(here) = indexing.here.as_mut().filter(|here| here.folder == folder) else {
        return false;
    };
    match result {
        Ok(Indexed::Paused) => {
            here.state = Folder::Paused;
            indexing.due = Some(Instant::now());
            return super::contents::shown_again(app, tx);
        }
        Ok(Indexed::Done) => here.state = Folder::Indexed,
        Err(error) => here.state = Folder::Failed(failure(&error)),
    }
    indexing.due = None;
    super::contents::search_again(app);
    super::contents::shown_again(app, tx)
}

/// The user agreed to index the folder that waited.
pub(super) fn agree(app: &mut App, tx: &mut Tx) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    let Some(here) = indexing.here.as_ref() else {
        return false;
    };
    if !matches!(here.state, Folder::Waiting { .. }) {
        return false;
    }
    let folder = here.folder.clone();
    ASKED.with_borrow_mut(|asked| asked.agreed.insert(folder.clone()));
    start(app, folder);
    super::contents::shown_again(app, tx)
}

/// One frame while Contents mode shows: reads the daemon's progress when due.
pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    let indexing = &mut app.palette.contents.indexing;
    let (Some(due), Some(folder)) = (indexing.due, indexing.folder().map(Path::to_path_buf)) else {
        return;
    };
    if indexing.reading.is_some() {
        return;
    }
    let now = Instant::now();
    if now < due {
        tx.wake_after(due - now);
        return;
    }
    let ticket = ticket();
    indexing.reading = Some(ticket);
    indexing.due = None;
    // While this process's request is on its way, the daemon may keep it (paused) just after
    // answering this read: a read without it says nothing of whether the folder is indexed.
    let ours = asked(&folder);
    let index: ContentIndex = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || index.status())
            .await
            .unwrap_or_else(|_| Err(stopped()));
        let seen = result.map(|status| match seen(&status, &folder) {
            Seen::Neither if ours => None,
            seen => Some(seen),
        });
        later.then(move |app: &mut App, tx: &mut Tx| read(app, ticket, &folder, seen, tx));
        crate::host::queues::wake_pending();
    });
}

/// Where the daemon is with `folder`, from the progress read `ticket`: none when it can't
/// tell.
fn read(
    app: &mut App,
    ticket: u64,
    folder: &Path,
    seen: Result<Option<Seen>, ContentError>,
    tx: &mut Tx,
) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    if indexing.reading != Some(ticket) {
        return false;
    }
    indexing.reading = None;
    let here = indexing.here.as_mut().filter(|here| {
        here.folder == folder && matches!(here.state, Folder::Indexing(_) | Folder::Paused)
    });
    let Some(here) = here else {
        // Another folder's read: the one now shown may be due.
        if indexing.due.is_some() {
            tx.wake_after(Duration::ZERO);
        }
        return false;
    };
    let mut search = false;
    match seen {
        Ok(Some(Seen::Running(run))) => {
            let now = Instant::now();
            search = indexing.refreshed.is_none_or(|(at, done)| {
                run.done_files > done && now.duration_since(at) >= REFRESH
            });
            if search {
                indexing.refreshed = Some((now, run.done_files));
            }
            here.state = Folder::Indexing(Some(run));
        }
        Ok(Some(Seen::Queued)) => here.state = Folder::Paused,
        // Another window's request, or a resumed one, now over.
        Ok(Some(Seen::Neither)) if !asked(folder) => {
            here.state = Folder::Indexed;
            search = true;
        }
        // The daemon hasn't started this process's request yet, or just ended it.
        Ok(_) | Err(_) => {}
    }
    if matches!(here.state, Folder::Indexing(_) | Folder::Paused) {
        indexing.due = Some(Instant::now() + POLL);
    }
    if search {
        super::contents::search_again(app);
    }
    super::contents::shown_again(app, tx)
}

/// The folder's last path component, or the whole path for the root.
fn folder_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// How far `run` has got, by bytes, or by files when it has none.
pub(super) fn fraction(run: &IndexRun) -> f32 {
    let (done, total) = if run.total_bytes > 0 {
        (run.done_bytes, run.total_bytes)
    } else {
        (run.done_files, run.total_files)
    };
    if total == 0 {
        0.0
    } else {
        (done as f64 / total as f64) as f32
    }
}

/// A run's progress in files and bytes: `120 of 450 files · 1.2 GB of 3.4 GB`.
pub(super) fn progress(run: &IndexRun) -> String {
    rust_i18n::t!(
        "%{done} of %{files} · %{done_size} of %{size}",
        done = integer(run.done_files),
        files = count_u64("files", run.total_files),
        done_size = file_size(run.done_bytes),
        size = file_size(run.total_bytes)
    )
    .into_owned()
}

/// The rows that head the folder's results: its heading, and the action to agree to index it
/// while it waits. `quiet` leaves the heading out once there is nothing to say (an empty query).
pub(super) fn rows(app: &App, quiet: bool) -> Vec<PaletteItem> {
    let Some(here) = &app.palette.contents.indexing.here else {
        return Vec::new();
    };
    let name = folder_name(&here.folder);
    let (detail, progress) = match &here.state {
        Folder::Checking => (tr("Checking what to index…"), None),
        Folder::Waiting { .. } => (tr("Not indexed"), None),
        Folder::Indexing(None) => (tr("Indexing…"), Some(0.0)),
        // Its totals are not known yet.
        Folder::Indexing(Some(run)) if run.scanning => (tr("Indexing…"), Some(0.0)),
        Folder::Indexing(Some(run)) => (
            rust_i18n::t!("Indexing %{progress}", progress = progress(run)).into_owned(),
            Some(fraction(run)),
        ),
        Folder::Paused => (tr("Paused"), None),
        Folder::Indexed if quiet => return Vec::new(),
        Folder::Indexed => (String::new(), None),
        Folder::Failed(message) => (message.clone(), None),
    };
    let label = rust_i18n::t!("In %{folder}", folder = name);
    let heading = PaletteItem::heading(HERE, label, detail).kind(RowKind::Heading { progress });
    let Folder::Waiting { files, bytes, why } = here.state else {
        return vec![heading];
    };
    let label = rust_i18n::t!(
        "Index %{files} (%{size}) in %{folder}",
        files = count_u64("files", files),
        size = file_size(bytes),
        folder = name
    );
    let detail = match why {
        Why::Large => tr("A large folder: indexing may take a long time"),
        Why::Home => tr("Your whole home folder"),
        Why::Root => tr("The whole file system"),
        Why::Remote => tr("A network share: every file is read over the network"),
    };
    let agree = PaletteItem::new(AGREE, label, detail)
        .kind(RowKind::Action)
        .icon(IconName::Play)
        .icon_key(IconName::Play.id());
    vec![heading, agree]
}
