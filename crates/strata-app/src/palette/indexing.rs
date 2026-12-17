// SPDX-License-Identifier: MIT

//! Contents search indexes the folder it opens over and follows its progress in files and bytes.
//!
//! The daemon owns each request. Each opening asks it to index the folder without waiting, then
//! follows the request it names, new or joined, by id in `status`: only the daemon's answer to
//! the opening's own ask says which folders and request it stands for. The daemon asks first
//! about more than [`LARGE`] to index, a home folder, the root or a network share; once the user
//! agrees, every window of this process confirms those folders, as the daemon resolved them,
//! when it names them.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rune::Tx;
use strata_components::search_palette::{PaletteItem, RowKind};
use strata_core::i18n::{count_u64, file_size, integer, tr};
use strata_fs::services::content_search::{
    Asked, Caution, ContentError, ContentIndex, ContentStatus, IndexRun, RequestState,
};
use strata_kit::icons::IconName;

use crate::{App, slots::Later};

#[cfg(test)]
mod tests;

/// More than this left to index waits until the user agrees (decimal, as sizes show).
pub(super) const LARGE: u64 = 30_000_000_000;
/// How often the followed request is read.
const POLL: Duration = Duration::from_millis(500);
/// How often the daemon is read while the folder waits for the user.
const WAITING: Duration = Duration::from_secs(2);
/// How often the folder's results are searched again while it indexes.
const REFRESH: Duration = Duration::from_secs(2);
/// How many times in a row an opening asks again for a followed request the daemon lost.
const RETRIES: u8 = 3;
/// How long an opening waits for a restarting daemon to answer an ask.
const RECOVER: Duration = Duration::from_secs(10);
/// First pause before asking a restarting daemon again, doubling up to [`BACKOFF_MAX`].
const BACKOFF: Duration = Duration::from_millis(250);
/// Longest pause between asks while waiting for a restarting daemon.
const BACKOFF_MAX: Duration = Duration::from_secs(2);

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
    /// The folders the daemon named in its last answer to the opening's ask: what the folder's
    /// searches keep to, and what agreeing confirms.
    roots: Option<Vec<PathBuf>>,
    state: Folder,
    /// The next call asks the daemon to index the folder; otherwise it reads `status`.
    ask: bool,
    /// The unfinished requests for the folders the consent row shows, by their daemon's instance
    /// and id, that had the opening ask again while the row showed: once each.
    prompted: HashSet<(String, u64)>,
    /// The ask the consent row answers confirmed the folders it shows: the user's consent to
    /// them, given since in another window, doesn't ask again.
    row_confirmed: bool,
    /// The request followed, once the daemon named one.
    followed: Option<Followed>,
    /// How many times in a row the opening asked again for a followed request the daemon lost.
    retries: u8,
    /// Active time-bounded backoff while waiting for a restarting daemon to answer an ask.
    recovery: Option<Recovery>,
    /// Nothing was left to index when the opening's ask made its request: the folder shows
    /// indexed until the request finds files after all.
    quiet: bool,
}

/// Time-bounded backoff while waiting for a restarting daemon to answer an ask.
struct Recovery {
    /// When the opening gives up waiting for the daemon to come back.
    deadline: Instant,
    /// Pause before the next ask, doubling up to [`BACKOFF_MAX`].
    backoff: Duration,
}

impl Recovery {
    fn start(now: Instant) -> Self {
        Self {
            deadline: now + RECOVER,
            backoff: BACKOFF,
        }
    }

    /// How long to wait before the next ask, or `None` once the window has elapsed.
    fn next(&mut self, now: Instant) -> Option<Duration> {
        let remaining = self.deadline.checked_duration_since(now)?;
        if remaining.is_zero() {
            return None;
        }
        let wait = self.backoff.min(remaining);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
        Some(wait)
    }
}

/// A request the daemon named, followed by its id.
struct Followed {
    id: u64,
    roots: Vec<PathBuf>,
    /// The daemon process it lives in, from the first read after it was named.
    instance: Option<String>,
    /// The files it had done at the last read, and those seen done since it was followed.
    done: (u64, u64),
    /// When the results were last searched again for it, and how many files were seen done then.
    refreshed: (Option<Instant>, u64),
}

impl Followed {
    /// Whether the results are due to be searched again for the request at `done` files: every
    /// [`REFRESH`] while files finish. Counting fewer, it started over (a resume walks anew):
    /// only what it gains counts.
    fn refresh(&mut self, done: u64, now: Instant) -> bool {
        let (last, seen) = self.done;
        self.done = (done, seen + done.saturating_sub(last));
        let (at, before) = self.refreshed;
        let due = self.done.1 > before && at.is_none_or(|at| now.duration_since(at) >= REFRESH);
        if due {
            self.refreshed = (Some(now), self.done.1);
        }
        due
    }
}

#[derive(Default)]
pub(crate) struct Indexing {
    here: Option<Here>,
    /// When to call the daemon next.
    due: Option<Instant>,
    /// The opening whose call is on its way: one at a time.
    calling: Option<u64>,
}

impl Indexing {
    /// The folder Contents mode searches first.
    pub(crate) fn folder(&self) -> Option<&Path> {
        self.here.as_ref().map(Here::folder)
    }

    pub(super) fn state(&self) -> Option<&Folder> {
        self.here.as_ref().map(|here| &here.state)
    }

    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }
}

thread_local! {
    /// The folders, as the daemon resolved them, the user agreed to index this session, for all
    /// this process's windows.
    static AGREED: RefCell<HashSet<BTreeSet<PathBuf>>> = RefCell::default();
    static TICKETS: Cell<u64> = const { Cell::new(0) };
}

fn agreed(roots: &BTreeSet<PathBuf>) -> bool {
    AGREED.with_borrow(|agreed| agreed.contains(roots))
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
    /// The folder as its searches keep to: as the daemon resolved it for this opening, or as
    /// listed until it says.
    fn folder(&self) -> &Path {
        let roots = self.roots.as_deref().and_then(<[PathBuf]>::first);
        roots.unwrap_or(&self.listed)
    }

    /// The folders the opening confirms when it asks: those the daemon named, if the user
    /// agreed to them.
    fn confirmed(&self) -> Option<Vec<PathBuf>> {
        let roots = self.roots.as_ref()?;
        agreed(&set(roots)).then(|| roots.clone())
    }

    /// The daemon answered the opening's ask, which `confirmed` the folders named: when to call
    /// it next.
    fn asked(
        &mut self,
        asked: Asked,
        confirmed: Option<&[PathBuf]>,
        now: Instant,
    ) -> Option<Duration> {
        self.ask = false;
        match asked {
            Asked::Consent(consent) => {
                // The daemon answered: whatever broke off before is over.
                self.retries = 0;
                self.recovery = None;
                self.roots = Some(consent.roots.clone());
                let roots = set(&consent.roots);
                let these = confirmed.is_some_and(|confirmed| set(confirmed) == roots);
                // Agreed, here or in another window, to folders this ask didn't confirm: asked
                // again, confirming them. An ask that confirmed others found the folder moved:
                // while it keeps moving, it is asked about at the consent row's pace.
                if agreed(&roots) && !these {
                    self.ask = true;
                    return Some(if confirmed.is_some() {
                        WAITING
                    } else {
                        Duration::ZERO
                    });
                }
                self.row_confirmed = these;
                self.state = Folder::Waiting {
                    files: consent.pending_files,
                    bytes: consent.pending_bytes,
                    why: consent.why,
                    roots: consent.roots,
                };
                Some(WAITING)
            }
            Asked::Request(request) => {
                // The daemon answered so restart recovery is over; `retries` clears in `read`
                // once `status` confirms the followed request survived.
                self.recovery = None;
                self.roots = Some(request.roots.clone());
                // A request joined may have found more than the estimate.
                self.quiet = !request.joined && request.pending_files == Some(0);
                self.state = match request.state {
                    RequestState::Paused => Folder::Paused,
                    _ if self.quiet => Folder::Indexed,
                    _ => Folder::Indexing(None),
                };
                self.followed = Some(Followed {
                    id: request.id,
                    roots: request.roots,
                    instance: None,
                    done: (0, 0),
                    refreshed: (None, 0),
                });
                Some(Duration::ZERO)
            }
            Asked::ShuttingDown | Asked::Interrupted => self.recover(now, || tr("Could not index")),
        }
    }

    /// Waits for a restarting daemon until the recovery window elapses, backing off between asks
    /// while keeping `"Checking what to index…"` on the heading; once the window elapses, fails
    /// the folder with `message`.
    fn recover(&mut self, now: Instant, message: impl FnOnce() -> String) -> Option<Duration> {
        self.followed = None;
        let recovery = self.recovery.get_or_insert_with(|| Recovery::start(now));
        if let Some(wait) = recovery.next(now) {
            self.ask = true;
            self.state = Folder::Checking;
            return Some(wait);
        }
        self.recovery = None;
        self.ask = false;
        self.state = Folder::Failed(message());
        None
    }

    /// The daemon lost the followed request: asked again at once, at most [`RETRIES`] times in a
    /// row; then the folder fails.
    fn lost(&mut self) -> Option<Duration> {
        self.followed = None;
        if self.retries >= RETRIES {
            self.recovery = None;
            self.ask = false;
            self.state = Folder::Failed(tr("Could not index"));
            return None;
        }
        self.ask = true;
        self.retries += 1;
        Some(Duration::ZERO)
    }

    /// A `status` read while the folder waits for the user. A request for the folders the row
    /// shows, seen for the first time, has the daemon asked again, once each: only its answer
    /// says whether the opening joins that request. So has the user's consent to them, given in
    /// another window, unless the row's ask confirmed them already. Otherwise the daemon is read
    /// again: an ask would walk the whole folder.
    fn waited(&mut self, status: &ContentStatus) -> Option<Duration> {
        let Folder::Waiting { roots, .. } = &self.state else {
            // Agreed while the read was on its way.
            return Some(Duration::ZERO);
        };
        let roots = set(roots);
        let requests = status.requests.iter();
        let started = requests
            .filter(|request| request.state.unfinished() && set(&request.run.roots) == roots);
        let prompts = started.map(|request| (status.instance.clone(), request.id));
        let new = prompts.fold(false, |any, prompt| self.prompted.insert(prompt) | any);
        self.ask = new || (agreed(&roots) && !self.row_confirmed);
        Some(if self.ask { Duration::ZERO } else { WAITING })
    }

    /// How often the daemon is read as the folder stands.
    fn every(&self) -> Duration {
        match self.state {
            Folder::Waiting { .. } => WAITING,
            _ => POLL,
        }
    }

    /// The opening's ask failed. The daemon not running while the opening recovers from a
    /// shutdown, a cut-off ask, or a lost followed request is waited on with backoff until the
    /// recovery window elapses. An absent daemon on a fresh ask, a refusal, or an unreadable
    /// reply fails the folder at once.
    fn not_asked(&mut self, error: &ContentError, now: Instant) -> Option<Duration> {
        let restarting = matches!(error, ContentError::Offline(_))
            && (self.recovery.is_some() || self.retries > 0);
        if restarting {
            return self.recover(now, || failure(error));
        }
        self.recovery = None;
        self.ask = false;
        self.state = Folder::Failed(failure(error));
        None
    }

    /// A `status` read: the followed request as it stands. When to call the daemon next, and
    /// whether to search the results again.
    fn read(&mut self, status: &ContentStatus, now: Instant) -> (Option<Duration>, bool) {
        let Some(followed) = self.followed.as_mut() else {
            return (self.waited(status), false);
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
            return (self.lost(), false);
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
            // Files done before the pause count as any others.
            RequestState::Paused => {
                self.state = Folder::Paused;
                (Some(POLL), followed.refresh(run.done_files, now))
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
/// Only the daemon's answer asks the user, or says which folders the opening searches.
pub(super) fn open(app: &mut App) {
    let listed = current_folder(app);
    app.palette.contents.indexing.open(listed);
}

impl Indexing {
    pub(crate) fn open(&mut self, listed: Option<PathBuf>) {
        let Some(listed) = listed else {
            self.close();
            return;
        };
        let before = self.here.take().filter(|here| here.listed == listed);
        let state = before.map(|here| here.state).filter(|state| {
            matches!(
                state,
                Folder::Indexed | Folder::Indexing(_) | Folder::Paused
            )
        });
        self.here = Some(Here {
            token: ticket(),
            listed,
            roots: None,
            ask: true,
            prompted: HashSet::new(),
            row_confirmed: false,
            state: state.unwrap_or(Folder::Checking),
            followed: None,
            retries: 0,
            recovery: None,
            quiet: false,
        });
        self.due = Some(Instant::now());
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Owner {
    Palette,
    ColumnFilter,
}

impl Owner {
    fn parts(self, app: &mut App) -> (&mut Indexing, &ContentIndex, &Later<App>) {
        match self {
            Self::Palette => (
                &mut app.palette.contents.indexing,
                &app.palette.contents.index,
                &app.palette.later,
            ),
            Self::ColumnFilter => crate::filter::contents::index_parts(app),
        }
    }

    fn updated(self, app: &mut App, search: bool, tx: &mut Tx) -> bool {
        match self {
            Self::Palette => {
                if search {
                    super::contents::search_again(app);
                }
                super::contents::shown_again(app, tx)
            }
            Self::ColumnFilter => crate::filter::contents::index_updated(app, search, tx),
        }
    }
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
    drive(app, Owner::Palette, tx);
}

pub(crate) fn drive(app: &mut App, owner: Owner, tx: &mut Tx) {
    let (indexing, index, later) = owner.parts(app);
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
    let ask = here.ask.then(|| (here.listed.clone(), here.confirmed()));
    indexing.due = None;
    indexing.calling = Some(token);
    let index = index.clone();
    let later = later.clone();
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
        later.then(move |app: &mut App, tx: &mut Tx| landed(app, owner, token, answer, tx));
        crate::host::queues::wake_pending();
    });
}

/// The daemon answered the opening `token`'s call.
fn landed(app: &mut App, owner: Owner, token: u64, answer: Answer, tx: &mut Tx) -> bool {
    let (indexing, _, _) = owner.parts(app);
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
        Answer::Asked(Ok(asked), confirmed) => {
            (here.asked(asked, confirmed.as_deref(), now), false)
        }
        Answer::Asked(Err(error), _) => (here.not_asked(&error, now), false),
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
    owner.updated(app, search, tx)
}

/// The user agreed to index the folder the daemon asked about: it is asked again, confirming
/// the folders it named.
pub(super) fn agree(app: &mut App, tx: &mut Tx) -> bool {
    app.palette.contents.indexing.agree(tx) && super::contents::shown_again(app, tx)
}

impl Indexing {
    pub(crate) fn agree(&mut self, tx: &mut Tx) -> bool {
        let Some(here) = self.here.as_mut() else {
            return false;
        };
        let Folder::Waiting { roots, .. } = &here.state else {
            return false;
        };
        let roots = set(roots);
        AGREED.with_borrow_mut(|agreed| agreed.insert(roots));
        (here.state, here.ask) = (Folder::Indexing(None), true);
        self.due = Some(Instant::now());
        tx.wake_after(Duration::ZERO);
        true
    }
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
pub(crate) fn progress(run: &IndexRun) -> String {
    rust_i18n::t!(
        "%{done} of %{files} · %{done_size} of %{size}",
        done = integer(run.done_files),
        files = count_u64("files", run.total_files),
        done_size = file_size(run.done_bytes),
        size = file_size(run.total_bytes)
    )
    .into_owned()
}

/// The consent row's label: names the folder when nothing is pending, otherwise counts what is.
fn consent_label(files: u64, bytes: u64, folder: &str) -> String {
    if files == 0 {
        rust_i18n::t!("Index everything in %{folder}", folder = folder).into_owned()
    } else {
        rust_i18n::t!(
            "Index %{files} (%{size}) in %{folder}",
            files = count_u64("files", files),
            size = file_size(bytes),
            folder = folder
        )
        .into_owned()
    }
}

/// The consent row's detail: the gravest reason, as the daemon lists them.
fn consent_detail(why: &[Caution]) -> String {
    match why.first() {
        Some(Caution::Root) => tr("The whole file system"),
        Some(Caution::Home) => tr("Your whole home folder"),
        Some(Caution::Network) => tr("A network share: every file is read over the network"),
        Some(Caution::Size) => tr("A large folder: indexing may take a long time"),
        None => String::new(),
    }
}

/// The rows that head the folder's results: its heading, and the action to agree to index it
/// while it waits. `quiet` leaves the heading out once there is nothing to say (an empty query).
pub(super) fn rows(app: &App, quiet: bool) -> Vec<PaletteItem> {
    let indexing = &app.palette.contents.indexing;
    let Some(here) = &indexing.here else {
        return Vec::new();
    };
    let Some((detail, progress)) = indexing.summary(quiet) else {
        return Vec::new();
    };
    let label = rust_i18n::t!("In %{folder}", folder = folder_name(&here.listed));
    let heading = PaletteItem::heading(HERE, label, detail).kind(RowKind::Heading { progress });
    let Some((label, detail)) = indexing.consent() else {
        return vec![heading];
    };
    let agree = PaletteItem::new(AGREE, label, detail)
        .kind(RowKind::Action)
        .icon(IconName::Play)
        .icon_key(IconName::Play.id());
    vec![heading, agree]
}

impl Indexing {
    pub(crate) fn summary(&self, quiet: bool) -> Option<(String, Option<f32>)> {
        Some(match self.state()? {
            Folder::Checking => (tr("Checking what to index…"), None),
            Folder::Waiting { .. } => (tr("Not indexed"), None),
            Folder::Indexing(None) => (tr("Indexing…"), Some(0.0)),
            Folder::Indexing(Some(run)) => (
                rust_i18n::t!("Indexing %{progress}", progress = progress(run)).into_owned(),
                Some(fraction(run)),
            ),
            Folder::Paused => (tr("Paused"), None),
            Folder::Indexed if quiet => return None,
            Folder::Indexed => (String::new(), None),
            Folder::Failed(message) => (message.clone(), None),
        })
    }

    pub(crate) fn wants_consent(&self) -> bool {
        matches!(self.state(), Some(Folder::Waiting { .. }))
    }

    pub(crate) fn consent(&self) -> Option<(String, String)> {
        let here = self.here.as_ref()?;
        let Folder::Waiting {
            files, bytes, why, ..
        } = &here.state
        else {
            return None;
        };
        let name = folder_name(&here.listed);
        Some((consent_label(*files, *bytes, &name), consent_detail(why)))
    }
}
