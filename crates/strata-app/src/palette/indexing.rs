// SPDX-License-Identifier: MIT

//! Ctrl+K's Contents mode indexes the folder it opens over: whatever media-index hasn't indexed
//! there yet, its progress in files and bytes on the folder's heading.
//!
//! The daemon owns each request. Each opening asks it to index the folder without waiting, then
//! follows the request it names, new or joined, by id in `status`. The daemon asks first about
//! more than [`LARGE`] to index, a home folder, the root or a network share; once the user agrees,
//! every window of this process goes ahead with those folders, as the daemon resolved them,
//! until the folder resolves elsewhere.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rune::Tx;
use strata_components::search_palette::{PaletteItem, RowKind};
use strata_core::i18n::{count_u64, file_size, integer, tr};
use strata_fs::services::content_search::{
    Asked, Caution, ContentError, ContentStatus, IndexRun, RequestState,
};
use strata_kit::icons::IconName;

use crate::App;

/// More than this left to index waits until the user agrees (decimal, as sizes show).
pub(super) const LARGE: u64 = 30_000_000_000;
/// How often the followed request is read.
const POLL: Duration = Duration::from_millis(500);
/// How often the daemon is read while the folder waits for the user.
const WAITING: Duration = Duration::from_secs(2);
/// How often the folder's results are searched again while it indexes.
const REFRESH: Duration = Duration::from_secs(2);
/// How many times in a row an opening asks again for a request the daemon lost.
const RETRIES: u8 = 3;

/// The folder's heading.
pub(super) const HERE: &str = ":here";
/// The action that agrees to index a folder the daemon asks about.
pub(super) const AGREE: &str = ":index";

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Folder {
    /// Asking the daemon to index it.
    Checking,
    /// Waiting for the user: what is left to index in `roots`, the folders as the daemon
    /// resolved them, and why the daemon asks.
    Waiting {
        files: u64,
        bytes: u64,
        why: Vec<Caution>,
        roots: Vec<PathBuf>,
    },
    /// Indexing, with the request's progress once it has some.
    Indexing(Option<IndexRun>),
    /// The request is paused: the daemon keeps it until indexing resumes.
    Paused,
    Indexed,
    Failed(String),
}

/// The folder Contents mode opened over, for as long as that opening lasts.
pub(super) struct Here {
    /// The opening, by its [`ticket`]: an answer for another is dropped.
    token: u64,
    /// The folder as the active column lists it: what the daemon is asked to index.
    listed: PathBuf,
    /// The folder as the daemon last resolved it: what its searches keep to.
    resolved: Option<PathBuf>,
    state: Folder,
    /// The request followed, once the daemon named one.
    followed: Option<Followed>,
    /// How many times in a row the opening asked again for a request the daemon lost.
    retries: u8,
    /// Nothing was left to index when the request was made: the folder shows indexed until
    /// the request finds files after all.
    quiet: bool,
}

/// A request the daemon named, followed by its id.
struct Followed {
    id: u64,
    roots: Vec<PathBuf>,
    /// The daemon process it lives in, from the first read after it was named.
    instance: Option<String>,
    /// When the results were last searched again for it, and how many files it had done then.
    refreshed: (Option<Instant>, u64),
}

impl Followed {
    /// Whether the results are due to be searched again for the request at `done` files: every
    /// [`REFRESH`] while its files finish. Counting fewer, it started over.
    fn refresh(&mut self, done: u64, now: Instant) -> bool {
        if done < self.refreshed.1 {
            self.refreshed = (None, 0);
        }
        let (at, before) = self.refreshed;
        let due = done != before && at.is_none_or(|at| now.duration_since(at) >= REFRESH);
        if due {
            self.refreshed = (Some(now), done);
        }
        due
    }
}

#[derive(Default)]
pub(super) struct Indexing {
    here: Option<Here>,
    /// When to call the daemon next.
    due: Option<Instant>,
    /// The opening whose call is on its way: one at a time.
    calling: Option<u64>,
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

/// What the user agreed to index, for all this process's windows (on the UI thread).
#[derive(Default)]
struct Consents {
    /// The folders, as the daemon resolved them, the user agreed to index this session.
    agreed: HashSet<BTreeSet<PathBuf>>,
    /// The folders the daemon last named for each folder as listed.
    named: HashMap<PathBuf, Vec<PathBuf>>,
}

thread_local! {
    static CONSENTS: RefCell<Consents> = RefCell::default();
    static TICKETS: Cell<u64> = const { Cell::new(0) };
}

fn consents<T>(with: impl FnOnce(&mut Consents) -> T) -> T {
    CONSENTS.with_borrow_mut(with)
}

fn set(roots: &[PathBuf]) -> BTreeSet<PathBuf> {
    roots.iter().cloned().collect()
}

/// A number nothing else of this process's has: what an answer is matched by.
pub(super) fn ticket() -> u64 {
    TICKETS.with(|next| {
        next.set(next.get() + 1);
        next.get()
    })
}

impl Here {
    /// The folder as its searches keep to: resolved, or as listed until the daemon says.
    fn folder(&self) -> &Path {
        self.resolved.as_deref().unwrap_or(&self.listed)
    }

    /// The daemon named `roots` for the folder.
    fn named(&mut self, roots: &[PathBuf]) {
        self.resolved = roots.first().cloned();
        consents(|consents| consents.named.insert(self.listed.clone(), roots.to_vec()));
    }

    /// The daemon answered the opening's ask, which `confirmed` the folders named: when to call
    /// it next.
    fn asked(&mut self, asked: Asked, confirmed: Option<&[PathBuf]>) -> Option<Duration> {
        match asked {
            Asked::Consent(consent) => {
                self.named(&consent.roots);
                let roots = set(&consent.roots);
                let agreed = consents(|consents| consents.agreed.contains(&roots));
                // Agreed meanwhile, here or in another window: asked again, confirmed.
                if agreed && confirmed.is_none_or(|confirmed| set(confirmed) != roots) {
                    return Some(Duration::ZERO);
                }
                self.state = Folder::Waiting {
                    files: consent.pending_files,
                    bytes: consent.pending_bytes,
                    why: consent.why,
                    roots: consent.roots,
                };
                Some(WAITING)
            }
            Asked::Request(request) => {
                self.named(&request.roots);
                self.quiet = request.pending_files == Some(0);
                self.state = match request.state {
                    RequestState::Paused => Folder::Paused,
                    _ if self.quiet => Folder::Indexed,
                    _ => Folder::Indexing(None),
                };
                self.followed = Some(Followed {
                    id: request.id,
                    roots: request.roots,
                    instance: None,
                    refreshed: (None, 0),
                });
                Some(Duration::ZERO)
            }
            Asked::ShuttingDown => self.lost(POLL),
        }
    }

    /// The daemon lost the followed request, or is shutting down: asked again `after`, at most
    /// [`RETRIES`] times in a row; then the folder fails.
    fn lost(&mut self, after: Duration) -> Option<Duration> {
        self.followed = None;
        if self.retries >= RETRIES {
            self.state = Folder::Failed(tr("Could not index"));
            return None;
        }
        self.retries += 1;
        Some(after)
    }

    /// A `status` read while the folder waits for the user, who may have agreed in another
    /// window: a request for the folders the row shows, which another window started, is
    /// followed; their consent, given in another window, asks again, confirmed. Otherwise the
    /// daemon is read again: asking would walk the whole folder each time.
    fn waited(&mut self, status: &ContentStatus, now: Instant) -> (Option<Duration>, bool) {
        let Folder::Waiting { roots, .. } = &self.state else {
            // Agreed while the read was on its way: the daemon is asked.
            return (Some(Duration::ZERO), false);
        };
        let roots = set(roots);
        let mut requests = status.requests.iter();
        let started =
            requests.find(|request| request.state.unfinished() && set(&request.run.roots) == roots);
        if let Some(request) = started {
            self.followed = Some(Followed {
                id: request.id,
                roots: request.run.roots.clone(),
                instance: None,
                refreshed: (None, 0),
            });
            return self.read(status, now);
        }
        if consents(|consents| consents.agreed.contains(&roots)) {
            self.state = Folder::Indexing(None);
            return (Some(Duration::ZERO), false);
        }
        (Some(WAITING), false)
    }

    /// How often the daemon is read as the folder stands.
    fn every(&self) -> Duration {
        match self.state {
            Folder::Waiting { .. } => WAITING,
            _ => POLL,
        }
    }

    /// The opening's ask failed: asked again while the opening recovers a lost request, at most
    /// [`RETRIES`] times in a row; otherwise the folder fails.
    fn not_asked(&mut self, error: &ContentError) -> Option<Duration> {
        if self.retries == 0 || self.retries >= RETRIES {
            self.state = Folder::Failed(failure(error));
            return None;
        }
        self.retries += 1;
        Some(POLL)
    }

    /// A `status` read: the followed request as it stands. When to call the daemon next, and
    /// whether to search the results again.
    fn read(&mut self, status: &ContentStatus, now: Instant) -> (Option<Duration>, bool) {
        let Some(followed) = self.followed.as_mut() else {
            return self.waited(status, now);
        };
        let instance = followed
            .instance
            .get_or_insert_with(|| status.instance.clone());
        let found = (*instance == status.instance).then(|| {
            let mut requests = status.requests.iter();
            requests.find(|request| {
                request.id == followed.id && set(&request.run.roots) == set(&followed.roots)
            })
        });
        let Some(request) = found.flatten() else {
            // The daemon restarted, or forgot it.
            return (self.lost(Duration::ZERO), false);
        };
        self.retries = 0;
        let run = &request.run;
        match request.state {
            RequestState::Waiting | RequestState::Running => {
                let progress =
                    request.state == RequestState::Running && !run.scanning && run.total_files > 0;
                self.quiet &= !progress;
                self.state = match self.quiet {
                    true => Folder::Indexed,
                    false => Folder::Indexing(progress.then(|| run.clone())),
                };
                (Some(POLL), followed.refresh(run.done_files, now))
            }
            RequestState::Paused => {
                self.state = Folder::Paused;
                (Some(POLL), false)
            }
            // What shows may predate its end, even one another window started.
            RequestState::Done => {
                self.state = Folder::Indexed;
                (None, true)
            }
            RequestState::Failed => {
                let mut words = tr("Could not index");
                if let Some(error) = request.error.as_deref().filter(|error| !error.is_empty()) {
                    words = format!("{words} · {error}");
                }
                self.state = Folder::Failed(words);
                // Cancelled as the daemon shut down, maybe: read on, and asked again once it
                // restarted.
                let cancelled = request.error.as_deref() == Some("cancelled");
                (cancelled.then_some(POLL), false)
            }
        }
    }
}

/// The folder the active column lists, unless it isn't a local path or the daemon can't take
/// it (it isn't UTF-8).
fn current_folder(app: &App) -> Option<PathBuf> {
    let depth = crate::tenxer::focused_listing_depth(app)?;
    let location = app.browser.location_at(depth)?;
    let path = location.native_path()?;
    path.to_str().is_some().then(|| path.to_path_buf())
}

/// Contents mode opened over the active column's folder: a new opening asks the daemon now,
/// showing the folder indexed, indexing or paused as the last one over it did until it answers.
/// Only the daemon's answer asks the user.
pub(super) fn open(app: &mut App) {
    let listed = current_folder(app);
    let indexing = &mut app.palette.contents.indexing;
    let Some(listed) = listed else {
        indexing.here = None;
        indexing.due = None;
        return;
    };
    let before = indexing.here.take().filter(|here| here.listed == listed);
    let state = before.map(|here| here.state).filter(|state| {
        matches!(
            state,
            Folder::Indexed | Folder::Indexing(_) | Folder::Paused
        )
    });
    let resolved = consents(|consents| consents.named.get(&listed)?.first().cloned());
    indexing.here = Some(Here {
        token: ticket(),
        listed,
        resolved,
        state: state.unwrap_or(Folder::Checking),
        followed: None,
        retries: 0,
        quiet: false,
    });
    indexing.due = Some(Instant::now());
}

/// What a call to the daemon answered.
enum Answer {
    /// To an ask, which confirmed these folders.
    Asked(Result<Asked, ContentError>, Option<Vec<PathBuf>>),
    Read(Result<ContentStatus, ContentError>),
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

/// One frame while Contents mode shows: asks the daemon to index the folder, or reads `status`
/// for the request it named or while the folder waits for the user, when due.
pub(super) fn poll(app: &mut App, tx: &mut Tx) {
    let indexing = &mut app.palette.contents.indexing;
    let (Some(here), Some(due)) = (&indexing.here, indexing.due) else {
        return;
    };
    if indexing.calling == Some(here.token) {
        return;
    }
    let now = Instant::now();
    if now < due {
        tx.wake_after(due - now);
        return;
    }
    let token = here.token;
    // The folders the user agreed to, if the daemon last named those.
    let waiting = matches!(here.state, Folder::Waiting { .. });
    let ask = (here.followed.is_none() && !waiting).then(|| {
        let confirmed = consents(|consents| {
            let named = consents.named.get(&here.listed)?;
            consents.agreed.contains(&set(named)).then(|| named.clone())
        });
        (here.listed.clone(), confirmed)
    });
    indexing.due = None;
    indexing.calling = Some(token);
    let index = app.palette.contents.index.clone();
    let later = app.palette.later.clone();
    glib::MainContext::default().spawn_local(async move {
        let asking = ask.as_ref().map(|(_, confirmed)| confirmed.clone());
        let answer = gio::spawn_blocking(move || match ask {
            Some((listed, confirmed)) => {
                let asked = index.request_index(&listed, LARGE, confirmed.as_deref());
                Answer::Asked(asked, confirmed)
            }
            None => Answer::Read(index.status()),
        })
        .await
        .unwrap_or_else(|_| match asking {
            Some(confirmed) => Answer::Asked(Err(stopped()), confirmed),
            None => Answer::Read(Err(stopped())),
        });
        later.then(move |app: &mut App, tx: &mut Tx| landed(app, token, answer, tx));
        crate::host::queues::wake_pending();
    });
}

/// The daemon answered the opening `token`'s call.
fn landed(app: &mut App, token: u64, answer: Answer, tx: &mut Tx) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    if indexing.calling == Some(token) {
        indexing.calling = None;
    }
    let Some(here) = indexing.here.as_mut().filter(|here| here.token == token) else {
        // Another opening's answer: this one's call may be due.
        if indexing.due.is_some() {
            tx.wake_after(Duration::ZERO);
        }
        return false;
    };
    let searched = here.folder().to_path_buf();
    let now = Instant::now();
    let (next, refresh) = match answer {
        Answer::Asked(Ok(asked), confirmed) => (here.asked(asked, confirmed.as_deref()), false),
        Answer::Asked(Err(error), _) => (here.not_asked(&error), false),
        Answer::Read(Ok(status)) => here.read(&status, now),
        // The request goes on as far as anyone knows.
        Answer::Read(Err(_)) => (Some(here.every()), false),
    };
    // Results searched under the listed path move to the resolved one.
    let search = refresh || here.folder() != searched;
    indexing.due = next.map(|after| now + after);
    if let Some(after) = next {
        tx.wake_after(after);
    }
    if search {
        super::contents::search_again(app);
    }
    super::contents::shown_again(app, tx)
}

/// The user agreed to index the folder the daemon asked about: it is asked again, confirming
/// the folders it named.
pub(super) fn agree(app: &mut App, tx: &mut Tx) -> bool {
    let indexing = &mut app.palette.contents.indexing;
    let Some(here) = indexing.here.as_mut() else {
        return false;
    };
    let Folder::Waiting { roots, .. } = &here.state else {
        return false;
    };
    let roots = set(roots);
    consents(|consents| consents.agreed.insert(roots));
    here.state = Folder::Indexing(None);
    indexing.due = Some(Instant::now());
    tx.wake_after(Duration::ZERO);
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
    let Folder::Waiting {
        files, bytes, why, ..
    } = &here.state
    else {
        return vec![heading];
    };
    let label = rust_i18n::t!(
        "Index %{files} (%{size}) in %{folder}",
        files = count_u64("files", *files),
        size = file_size(*bytes),
        folder = name
    );
    // The gravest reason, as the daemon lists them.
    let detail = match why.first() {
        Some(Caution::Root) => tr("The whole file system"),
        Some(Caution::Home) => tr("Your whole home folder"),
        Some(Caution::Network) => tr("A network share: every file is read over the network"),
        Some(Caution::Size) => tr("A large folder: indexing may take a long time"),
        None => String::new(),
    };
    let agree = PaletteItem::new(AGREE, label, detail)
        .kind(RowKind::Action)
        .icon(IconName::Play)
        .icon_key(IconName::Play.id());
    vec![heading, agree]
}
