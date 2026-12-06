// SPDX-License-Identifier: MIT

//! Ctrl+K's Contents mode indexes the folder it opens over: whatever media-index hasn't indexed
//! there yet, its progress in files and bytes on the folder's heading. More than [`LARGE`] to
//! index, a home folder, the root or a network share waits until the user agrees, once a
//! session for each folder.
//!
//! Each read of the daemon says where the folder stands: a request covering it, running or
//! paused, or else what is left to index there. All this process keeps, for all its windows,
//! is what the daemon can't say: the folders the user agreed to index, and this process's own
//! `index_folders` calls, on their way or returned.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rune::Tx;
use strata_components::search_palette::{PaletteItem, RowKind};
use strata_core::i18n::{count_u64, file_size, integer, tr};
use strata_fs::{
    adapters::mount_watch,
    services::content_search::{
        ContentError, ContentEstimate, ContentIndex, ContentStatus, IndexRun, Indexed,
    },
};
use strata_kit::icons::IconName;

use crate::App;

/// More than this left to index waits until the user agrees (decimal, as sizes show).
pub(super) const LARGE: u64 = 30_000_000_000;
/// How often the daemon is read while the folder indexes or is paused.
const POLL: Duration = Duration::from_millis(500);
/// How often the daemon is read while the folder waits for the user.
const WAITING: Duration = Duration::from_secs(1);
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

/// The folder Contents mode opened over, for as long as that opening lasts.
pub(super) struct Here {
    /// The opening, by its [`ticket`]: an answer for another is dropped.
    token: u64,
    /// The folder as the active column lists it: what the daemon is asked about.
    listed: PathBuf,
    /// The folder as the daemon resolved it, once an estimate said: what requests name.
    resolved: Option<PathBuf>,
    state: Folder,
    /// How many index calls had returned ([`Shared::returned`]) when the opening began, and
    /// when the estimate a waiting folder stands on was sent.
    opened: u64,
    estimated: u64,
    /// The opening saw the folder indexing or paused: once indexed, its results are searched
    /// again.
    worked: bool,
    /// This opening's last index call failed: a second failure in a row ends the opening.
    failed: bool,
}

impl Here {
    /// A new opening over `listed`, which stays shown as indexed while it is checked again if
    /// it was: what changed since is indexed without a word.
    fn new(listed: PathBuf, indexed: bool) -> Self {
        Self {
            token: ticket(),
            listed,
            resolved: None,
            state: match indexed {
                true => Folder::Indexed,
                false => Folder::Checking,
            },
            opened: shared(|shared| shared.returned),
            estimated: 0,
            worked: false,
            failed: false,
        }
    }

    /// The folder as requests name it: resolved, or as listed until the daemon says.
    fn folder(&self) -> &Path {
        self.resolved.as_deref().unwrap_or(&self.listed)
    }

    /// A folder waiting for the user needs no new estimate: no index call over it returned
    /// since, and nobody agreed.
    fn holds(&self, shared: &Shared) -> bool {
        let folder = self.folder();
        matches!(self.state, Folder::Waiting { .. })
            && !shared.returned_since(folder, self.estimated)
            && !shared.agreed.contains(folder)
    }
}

#[derive(Default)]
pub(super) struct Indexing {
    here: Option<Here>,
    /// When to read the daemon next.
    due: Option<Instant>,
    /// The opening whose read is on its way: one at a time.
    reading: Option<u64>,
    /// When the folder's results were last searched again, and how many files the followed run
    /// had done then.
    refreshed: Option<(Instant, u64)>,
}

impl Indexing {
    /// The folder Contents mode searches first.
    pub(super) fn folder(&self) -> Option<&Path> {
        self.here.as_ref().map(Here::folder)
    }

    pub(super) fn state(&self) -> Option<&Folder> {
        self.here.as_ref().map(|here| &here.state)
    }
}

/// What this process knows that the daemon doesn't say, for all its windows (on the UI thread).
/// Folders are as the daemon resolved them.
#[derive(Default)]
struct Shared {
    /// Folders the user agreed to index this session.
    agreed: HashSet<PathBuf>,
    /// Folders with an `index_folders` call of this process's on its way: the daemon may not
    /// list it yet.
    starting: HashSet<PathBuf>,
    /// How many of those calls have returned.
    returned: u64,
    /// When each folder's last call returned, by `returned`, and whether it indexed the folder.
    finished: HashMap<PathBuf, (u64, bool)>,
}

impl Shared {
    fn starting(&self, folder: &Path) -> bool {
        self.starting.iter().any(|asked| overlap(asked, folder))
    }

    /// Whether a call over `folder`, in it or around it, returned after `since`.
    fn returned_since(&self, folder: &Path, since: u64) -> bool {
        let mut finished = self.finished.iter();
        finished.any(|(asked, &(at, _))| at > since && overlap(asked, folder))
    }

    /// Whether a call over `folder` or a folder around it indexed it after `since`.
    fn indexed_since(&self, folder: &Path, since: u64) -> bool {
        let mut finished = self.finished.iter();
        finished.any(|(asked, &(at, done))| done && at > since && folder.starts_with(asked))
    }
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::default();
    static TICKETS: Cell<u64> = const { Cell::new(0) };
}

fn shared<T>(with: impl FnOnce(&mut Shared) -> T) -> T {
    SHARED.with_borrow_mut(with)
}

/// A number nothing else of this process's has: what an answer is matched by.
pub(super) fn ticket() -> u64 {
    TICKETS.with(|next| {
        next.set(next.get() + 1);
        next.get()
    })
}

/// Whether `a` and `b` are one folder, or one holds the other.
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The folder the active column lists, unless it isn't a local path or the daemon can't take
/// it (it isn't UTF-8).
fn current_folder(app: &App) -> Option<PathBuf> {
    let depth = crate::tenxer::focused_listing_depth(app)?;
    let location = app.browser.location_at(depth)?;
    let path = location.native_path()?;
    path.to_str().is_some().then(|| path.to_path_buf())
}

/// Contents mode opened, over the active column's folder: it is read again now, in the same
/// opening while that goes on there, or in a new one.
pub(super) fn open(app: &mut App) {
    let listed = current_folder(app);
    let indexing = &mut app.palette.contents.indexing;
    let Some(listed) = listed else {
        indexing.here = None;
        indexing.due = None;
        return;
    };
    let before = indexing.here.take().filter(|here| here.listed == listed);
    indexing.here = Some(match before {
        Some(here) if !matches!(here.state, Folder::Indexed | Folder::Failed(_)) => here,
        before => {
            indexing.refreshed = None;
            let indexed = before.is_some_and(|here| here.state == Folder::Indexed);
            Here::new(listed, indexed)
        }
    });
    indexing.due = Some(Instant::now());
}

/// What a read found of the folder.
enum Read {
    /// A run indexing it, or a paused request kept for it.
    Running(IndexRun),
    Queued,
    /// Neither, and nothing estimated.
    Neither,
    /// Neither: what is left to index.
    Left(ContentEstimate),
    /// `status` failed: read again while the folder is followed.
    Unread(ContentError),
    /// `estimate` failed.
    Failed(ContentError),
}

/// A request covering `folder` (naming it, a folder in it or one around it) that `status`
/// lists.
fn seen(status: &ContentStatus, folder: &Path) -> Option<Read> {
    let covers = |roots: &[PathBuf]| roots.iter().any(|root| overlap(root, folder));
    if let Some(run) = status.runs.iter().find(|run| covers(&run.roots)) {
        return Some(Read::Running(run.clone()));
    }
    status
        .queued
        .iter()
        .any(|roots| covers(roots))
        .then_some(Read::Queued)
}

/// Reads the daemon off the UI thread about `folder`, as requests name it so far and as the
/// column lists it; estimates what is left there if `estimate` and no request covers it. What
/// it found, and the folder as the daemon resolved it, once an estimate said.
fn read(
    index: &ContentIndex,
    (folder, listed): (PathBuf, PathBuf),
    estimate: bool,
) -> (Option<PathBuf>, Read) {
    let status = match index.status() {
        Ok(status) => status,
        Err(error) => return (None, Read::Unread(error)),
    };
    if let Some(read) = seen(&status, &folder) {
        return (None, read);
    }
    if !estimate {
        return (None, Read::Neither);
    }
    let left = match index.estimate(&listed) {
        Ok(left) => left,
        Err(error) => return (None, Read::Failed(error)),
    };
    let resolved = left.roots.first().cloned().unwrap_or(listed);
    // Requests name the folder as resolved: the first read may have missed one.
    if resolved != folder {
        match index.status().map(|status| seen(&status, &resolved)) {
            Ok(Some(read)) => return (Some(resolved), read),
            Ok(None) => {}
            Err(error) => return (Some(resolved), Read::Unread(error)),
        }
    }
    (Some(resolved), Read::Left(left))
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

/// One frame while Contents mode shows: reads the daemon when due.
pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    let indexing = &mut app.palette.contents.indexing;
    let (Some(here), Some(due)) = (&indexing.here, indexing.due) else {
        return;
    };
    if indexing.reading == Some(here.token) {
        return;
    }
    let now = Instant::now();
    if now < due {
        tx.wake_after(due - now);
        return;
    }
    let asked = (here.folder().to_path_buf(), here.listed.clone());
    let (since, estimate) = shared(|shared| {
        let estimate = !shared.starting(&asked.0) && !here.holds(shared);
        (shared.returned, estimate)
    });
    let token = here.token;
    indexing.due = None;
    indexing.reading = Some(token);
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let (resolved, found) = gio::spawn_blocking(move || read(&index, asked, estimate))
            .await
            .unwrap_or_else(|_| (None, Read::Failed(stopped())));
        later.then(move |app: &mut App, tx: &mut Tx| {
            landed(app, (token, since), resolved, found, tx)
        });
        crate::host::queues::wake_pending();
    });
}

/// The read for the opening `token`, sent once `since` index calls had returned, found `read`
/// of the folder, resolved as `resolved` if an estimate said.
fn landed(
    app: &mut App,
    (token, since): (u64, u64),
    resolved: Option<PathBuf>,
    read: Read,
    tx: &mut Tx,
) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    if indexing.reading == Some(token) {
        indexing.reading = None;
    }
    let Some(here) = indexing.here.as_mut().filter(|here| here.token == token) else {
        // Another opening's read: this one's may be due.
        if indexing.due.is_some() {
            tx.wake_after(Duration::ZERO);
        }
        return false;
    };
    let searched = here.folder().to_path_buf();
    here.resolved = resolved.or(here.resolved.take());
    // Results searched under the listed path move to the resolved one.
    let mut search = here.folder() != searched;
    let mut start = false;
    let now = Instant::now();
    let following = matches!(
        here.state,
        Folder::Waiting { .. } | Folder::Indexing(_) | Folder::Paused
    );
    indexing.due = match read {
        Read::Running(run) => {
            // A run followed anew, a resumed one among them, counts its files from its start.
            let same = matches!(&here.state, Folder::Indexing(Some(old)) if old.roots == run.roots);
            if !same {
                indexing.refreshed = None;
            }
            let due = indexing.refreshed.is_none_or(|(at, done)| {
                run.done_files != done && now.duration_since(at) >= REFRESH
            });
            if due {
                indexing.refreshed = Some((now, run.done_files));
                search = true;
            }
            here.state = Folder::Indexing(Some(run));
            here.worked = true;
            Some(now + POLL)
        }
        Read::Queued => {
            here.state = Folder::Paused;
            here.worked = true;
            Some(now + POLL)
        }
        // This process's call is on its way, which the daemon may not list yet.
        Read::Neither | Read::Left(_) if shared(|shared| shared.starting(here.folder())) => {
            here.state = Folder::Indexing(None);
            here.worked = true;
            Some(now + POLL)
        }
        Read::Neither if shared(|shared| here.holds(shared)) => Some(now + WAITING),
        // An estimate is due.
        Read::Neither => Some(now),
        Read::Left(left) => {
            let folder = here.folder();
            let (stale, indexed, agreed) = shared(|shared| {
                (
                    shared.returned_since(folder, since),
                    shared.indexed_since(folder, here.opened),
                    shared.agreed.contains(folder),
                )
            });
            if stale {
                // An index call over the folder returned since the estimate was asked for.
                Some(now)
            } else if left.pending_files == 0 || indexed {
                here.state = Folder::Indexed;
                search |= here.worked;
                None
            } else {
                match why(here, left.pending_bytes) {
                    Some(why) if !agreed => {
                        here.state = Folder::Waiting {
                            files: left.pending_files,
                            bytes: left.pending_bytes,
                            why,
                        };
                        here.estimated = since;
                        Some(now + WAITING)
                    }
                    _ => {
                        start = true;
                        None
                    }
                }
            }
        }
        Read::Unread(_) if following => Some(now + POLL),
        Read::Unread(error) | Read::Failed(error) => {
            here.state = Folder::Failed(failure(&error));
            None
        }
    };
    if start {
        self::start(app);
    }
    if search {
        super::contents::search_again(app);
    }
    super::contents::shown_again(app, tx)
}

/// Why the folder `here`, with `bytes` left to index, waits until the user agrees, if it does:
/// as the column lists it or as the daemon resolved it.
fn why(here: &Here, bytes: u64) -> Option<Why> {
    let (listed, folder) = (here.listed.as_path(), here.folder());
    let mounts = mount_watch::latest();
    if listed.parent().is_none() || folder.parent().is_none() {
        Some(Why::Root)
    } else if [listed, folder].contains(&glib::home_dir().as_path()) {
        Some(Why::Home)
    } else if mounts.is_remote_share(listed) || mounts.is_remote_share(folder) {
        Some(Why::Remote)
    } else {
        (bytes > LARGE).then_some(Why::Large)
    }
}

/// Asks the daemon to index the folder, as the column lists it; the daemon is read until the
/// call returns.
fn start(app: &mut App) {
    let indexing = &mut app.palette.contents.indexing;
    let Some(here) = indexing.here.as_mut() else {
        return;
    };
    here.state = Folder::Indexing(None);
    here.worked = true;
    indexing.due = Some(Instant::now() + POLL);
    let (token, listed, folder) = (here.token, here.listed.clone(), here.folder().to_path_buf());
    shared(|shared| shared.starting.insert(folder.clone()));
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || index.index(&listed))
            .await
            .unwrap_or_else(|_| Err(stopped()));
        // Here rather than in `ended`, which a closed window never runs.
        shared(|shared| {
            shared.starting.remove(&folder);
            shared.returned += 1;
            let done = result == Ok(Indexed::Done);
            shared.finished.insert(folder, (shared.returned, done));
        });
        later.then(move |app: &mut App, tx: &mut Tx| ended(app, token, result, tx));
        crate::host::queues::wake_pending();
    });
}

/// The opening `token`'s index call returned: the daemon is read again now.
fn ended(app: &mut App, token: u64, result: Result<Indexed, ContentError>, tx: &mut Tx) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    let Some(here) = indexing.here.as_mut().filter(|here| here.token == token) else {
        return false;
    };
    match result {
        // Twice in a row: not again until Contents opens anew.
        Err(error) if here.failed => {
            here.state = Folder::Failed(failure(&error));
            indexing.due = None;
            return super::contents::shown_again(app, tx);
        }
        // A daemon that went away fails a call too: the next read starts it again.
        Err(_) => here.failed = true,
        Ok(_) => here.failed = false,
    }
    indexing.due = Some(Instant::now());
    tx.wake_after(Duration::ZERO);
    false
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
    let folder = here.folder().to_path_buf();
    let changed = shared(|shared| {
        shared.agreed.insert(folder.clone());
        shared.starting(&folder) || shared.returned_since(&folder, here.estimated)
    });
    if changed {
        // Another window's call over the folder: what is left is read again.
        indexing.due = Some(Instant::now());
        tx.wake_after(Duration::ZERO);
        return false;
    }
    start(app);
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
    let name = folder_name(&here.listed);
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
