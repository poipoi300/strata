// SPDX-License-Identifier: MIT

use std::{cell::Cell, collections::HashMap, rc::Rc};

use rune::{El, Tx};
use strata_components::{
    context_menu::ContextMenuState,
    contract::EntryId,
    search_palette::{
        By, PaletteIntent, PaletteItem, PaletteMode, PaletteState, Polled, RowKind, SearchPalette,
    },
    thumbnails::Ticket,
};
use strata_core::model::FileEntry;
use strata_desktop::keys::{
    Map, Modifiers, Shown,
    bindings::{FOCUS_NEXT, JUMP_TO_FOLDER, SEARCH},
};
use strata_fs::services::{NavigationHistory, SearchItem};

use crate::{
    App,
    commands::{Action, Call, Holds, Keys, Outcome, Situation, Stage},
    filter::session::Session,
    shell,
    slots::{Frame, Ids, Later, Listener, Part, Place, SavedGlyph, Setup, path_customization},
};

mod act;
mod contents;
pub(crate) mod indexing;
mod jump;
pub(crate) mod menu;
mod roots;
mod search;
mod stats;
mod thumbs;
mod visits;

#[cfg(test)]
mod tests;

pub(crate) use contents::status_line as content_status_line;

/// The palette's key: its dialog is `palette-dialog`, its field `palette-field`.
const KEY: &str = "palette";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CloseFocus {
    #[default]
    Idle,
    Open,
    /// Closed before the commit ran `sync_modals`; restore the view if focus landed on `None`.
    AwaitingReturn {
        after_build: u64,
        ring: bool,
    },
}

pub(crate) struct Palette {
    state: PaletteState,
    session: Session,
    /// The palette's generation of the query the field holds, for the answers.
    asked: u64,
    /// Where and how global search runs, snapshotted as Ctrl+K opens ([`search::Snapshot`]).
    search: search::Snapshot,
    /// The search's last answer, which the folder Ctrl+K opened over leads.
    here: search::Here,
    /// The result list's rows in view, as it last reported them.
    visible_rows: std::ops::Range<usize>,
    /// Each result shown, by its id: its path.
    found: HashMap<String, SearchItem>,
    /// Whether Ctrl+K searches file contents ([`contents`]) rather than names.
    contents_open: bool,
    contents: contents::Contents,
    /// The result's menu ([`menu`]).
    menu: ContextMenuState,
    ids: Ids,
    thumbs: thumbs::Thumbs,
    later: Later<App>,
    /// The folders visited, for the jump: the process's one history.
    history: Rc<NavigationHistory>,
    /// This tab's columns whose folders have not finished listing ([`visits`]).
    visits: visits::Visits,
    /// Commit counter incremented in [`build`], so close focus checks wait until `sync_modals` runs.
    builds: Cell<u64>,
    last_open_build: Cell<u64>,
    /// Tracks dismissal so closing after an unmounted opener restores the active file view.
    close_focus: CloseFocus,
}

impl Palette {
    pub(crate) fn collect_ids(&self, out: &mut impl Extend<EntryId>) {
        self.thumbs.collect_ids(out);
    }

    pub(crate) fn cancel_thumbnails(&mut self, tickets: &[Ticket]) {
        self.thumbs.cancel(tickets);
    }
}

/// The search palette's entry for `id`, for thumbnails of search hits.
pub(crate) fn entry(app: &App, id: EntryId) -> Option<&FileEntry> {
    if !app.palette.state.is_open() {
        return None;
    }
    app.palette.thumbs.entry(id)
}

#[cfg(test)]
impl Palette {
    pub(crate) fn state(&self) -> &PaletteState {
        &self.state
    }
}

impl Part for Palette {
    const PLACE: Place<App> = Place::Dialogs(build);

    fn new(setup: &Setup<'_>) -> Self {
        Self {
            state: PaletteState::new(),
            session: Session::default(),
            asked: 0,
            search: search::Snapshot::default(),
            here: search::Here::default(),
            visible_rows: 0..0,
            found: HashMap::new(),
            contents_open: false,
            contents: contents::Contents::default(),
            menu: ContextMenuState::default(),
            ids: setup.ids.clone(),
            thumbs: thumbs::Thumbs::new(setup.later.clone(), setup.worn.clone()),
            later: setup.later.clone(),
            history: NavigationHistory::shared(),
            visits: visits::Visits::default(),
            builds: Cell::new(0),
            last_open_build: Cell::new(0),
            close_focus: CloseFocus::Idle,
        }
    }

    fn customized(app: &mut App) {
        refresh_customizations(app);
    }

    fn tab_hidden(app: &mut App, _: &mut Tx) {
        thumbs::deactivate(app);
    }

    fn tab_shown(app: &mut App, _: &mut Tx) {
        refresh_customizations(app);
    }

    fn listen(_: &Setup<'_>) -> Option<Listener<App>> {
        Some(Box::new(|event, _, heard| {
            if let Some(visit) = visits::Visit::of(event) {
                heard.then(move |app: &mut App, _: &mut Tx| {
                    visits::heard(app, visit);
                    false
                });
            }
        }))
    }

    fn poll(app: &mut App, clock: f64, tx: &mut Tx) -> bool {
        let open = app.palette.state.is_open();
        if open {
            app.palette.state.tick();
            if app.palette.contents_open {
                contents::poll(app, tx);
            }
        }
        let thumbs = thumbs::poll(app, clock, tx);
        restore_after_close(app, open, tx) | thumbs
    }

    const COMMANDS: &'static [Action<App>] = &[
        Action::new("search", toggle).command(SEARCH).keys(&[
            Keys::at(
                Stage::WindowCommands,
                &[SEARCH.ignoring(Modifiers::empty())],
            )
            .when(no_text),
            Keys::at(Stage::AfterYield, &[SEARCH.ignoring(Modifiers::empty())]).when(outside_menu),
        ]),
        Action::new("jump-folder", toggle_jump)
            .command(JUMP_TO_FOLDER)
            .keys(&[
                Keys::at(
                    Stage::WindowCommands,
                    &[JUMP_TO_FOLDER.in_map(Map::Default)],
                )
                .when(no_text),
                Keys::at(
                    Stage::DirectCommands,
                    &[JUMP_TO_FOLDER.ignoring(Modifiers::empty())],
                )
                .when(no_text),
                Keys::at(
                    Stage::AfterYield,
                    &[JUMP_TO_FOLDER.ignoring(Modifiers::empty())],
                )
                .when(outside_menu),
            ]),
    ];

    fn keyboard(app: &App) -> Option<Holds> {
        let palette = &app.palette;
        palette.state.is_open().then_some(Holds::Modal {
            field: !palette.menu.is_open(),
        })
    }
}

fn refresh_customizations(app: &mut App) {
    let worn = shell::worn(app).clone();
    app.palette.thumbs.set_worn(&worn);
    if !app.palette.state.is_open() {
        return;
    }
    let preferences = shell::preferences(app);
    let items = app.palette.state.items();
    // Thumbnails follow the result rows alone, not the headings and actions between them.
    let thumbs_match = !jump::is_open(app)
        && app.palette.thumbs.generation() == Some(app.palette.asked)
        && app.palette.thumbs.len() == results_before(items, items.len());
    let mut result = 0;
    let updates: Vec<_> = items
        .iter()
        .map(|item| {
            let custom = app
                .palette
                .found
                .get(&item.id)
                .map(|found| path_customization(preferences, &found.path));
            let at = (item.kind == RowKind::Result).then(|| {
                result += 1;
                result - 1
            });
            let thumb = at
                .filter(|_| thumbs_match)
                .map(|at| app.palette.thumbs.thumbnail_at(at));
            (custom, thumb)
        })
        .collect();
    let mut thumb_changed = false;
    let changed = app.palette.state.update_items(|index, item| {
        let (custom, thumb) = &updates[index];
        if let Some((color, glyph)) = custom {
            item.color = *color;
            item.glyph = glyph.clone().map(SavedGlyph::into_owned_glyph);
        }
        if let Some(next_thumb) = *thumb
            && item.thumb != next_thumb
        {
            item.thumb = next_thumb;
            thumb_changed = true;
        }
    });
    if changed || thumb_changed {
        app.palette.later.then(|_, tx| {
            tx.wake_after(std::time::Duration::ZERO);
            false
        });
        crate::host::queues::wake_pending();
    }
}

/// How many result rows lie before row `row`: a row's place among the results, whose
/// thumbnails [`thumbs`] holds in order.
fn results_before(items: &[PaletteItem], row: usize) -> usize {
    let rows = &items[..row.min(items.len())];
    rows.iter()
        .filter(|item| item.kind == RowKind::Result)
        .count()
}

fn no_text(_: &App, at: &Situation) -> bool {
    !at.text()
}

fn outside_menu(_: &App, at: &Situation) -> bool {
    at.holds() != Some(Holds::Menu)
}

/// The palette, while open, over every other dialog.
fn build(app: &App, frame: &mut Frame<'_, App>) -> Option<El> {
    let build_id = app.palette.builds.get().wrapping_add(1);
    app.palette.builds.set(build_id);
    if app.palette.state.is_open() {
        app.palette.last_open_build.set(build_id);
    }
    app.palette.thumbs.set_scale(frame.cx.env().scale);
    let step = app.palette.thumbs.step(&app.look);
    let mut palette = SearchPalette::new(
        KEY,
        |app: &App| &app.palette.state,
        |app: &mut App| &mut app.palette.state,
    )
    .thumbnails(shell::thumbnails, step)
    .on_visible(|app: &mut App, rows| {
        app.palette.visible_rows = rows.clone();
        let items = app.palette.state.items();
        let range = results_before(items, rows.start)..results_before(items, rows.end);
        if app.palette.thumbs.see(range) {
            app.palette.later.then(|_, tx| {
                tx.wake_after(std::time::Duration::ZERO);
                false
            });
            crate::host::queues::wake_pending();
        }
        false
    })
    .new_tab_keys(Vec::new())
    .switch_keys(switch_keys(app))
    .info_keys(
        crate::shortcuts::binding_chord(stats::INFO_KEY)
            .into_iter()
            .collect(),
    )
    .middle_click_opens(false)
    .reduced_motion(frame.cx.is_reduced_motion())
    .field_menu(false)
    .on_intent(heard);
    if let Some(return_to) = shell::view_focus(app) {
        palette = palette.return_focus_on_open(return_to);
    }
    palette.build(&app.look, app, frame.layer);
    None
}

fn toggle(app: &mut App, _: &Call<'_>, tx: &mut Tx) -> Outcome {
    if app.palette.menu.is_open() {
        return Outcome::Ran;
    }
    if !app.palette.state.is_open() {
        if app.chooser.is_confined() {
            return Outcome::Declined;
        }
        leave_location_edit(app, tx);
        app.palette.search = search::Snapshot::capture(app);
        app.palette.contents_open = switchable(app) && shell::preferences(app).search_contents;
        if app.palette.contents_open {
            contents::opened(app);
        }
    }
    let polled = app.palette.state.toggle(global_mode(app));
    route(app, polled, tx);
    Outcome::Ran
}

/// Whether Ctrl+K can search file contents: Settings allow it, and it isn't choosing files.
fn switchable(app: &App) -> bool {
    shell::preferences(app).content_search && !app.browser.is_chooser_mode()
}

/// Ctrl+K's mode for the scope it searches.
fn global_mode(app: &App) -> PaletteMode {
    if app.palette.contents_open {
        return contents::mode();
    }
    let mut mode = search::mode(app.palette.search.roots(), app.browser.is_chooser_mode());
    if switchable(app) {
        mode.hints.push(contents::switch_hint(true));
    }
    mode
}

/// The keys that switch Ctrl+K between names and contents: the focus-next key, Tab.
fn switch_keys(app: &App) -> Vec<rune::Chord> {
    if !switchable(app) || jump::is_open(app) {
        return Vec::new();
    }
    Shown::Command(FOCUS_NEXT)
        .bindings(Map::active())
        .into_iter()
        .filter_map(crate::shortcuts::binding_chord)
        .collect()
}

/// Tab in Ctrl+K: search the other scope for the same text, and open in it next time.
fn switch(app: &mut App, tx: &mut Tx) {
    if !switchable(app) || jump::is_open(app) || !app.palette.state.is_open() {
        return;
    }
    let to_contents = !app.palette.contents_open;
    shell::saved(app).change(|p| p.search_contents = to_contents);
    search_in(app, to_contents, tx);
}

/// Another window changed the settings: an open Ctrl+K follows whether it may search contents.
/// Contents goes back to names, with the same text, when it may not, and the Tab hint shows
/// only while Tab switches.
pub(crate) fn sync_preferences(app: &mut App, tx: &mut Tx) {
    if !app.palette.state.is_open() || jump::is_open(app) {
        return;
    }
    if app.palette.contents_open && !switchable(app) {
        search_in(app, false, tx);
    } else if app.palette.contents.stats.is_none() {
        let _ = app.palette.state.set_hints(global_mode(app).hints);
    }
}

/// The open Ctrl+K searches contents, or names, for the text it holds.
fn search_in(app: &mut App, to_contents: bool, tx: &mut Tx) {
    if to_contents {
        app.palette.session.cancel();
        search::stop(app);
        app.palette.found.clear();
        thumbs::clear(app);
        contents::opened(app);
    } else {
        contents::stop(app);
    }
    app.palette.contents_open = to_contents;
    let polled = app.palette.state.switch_mode(global_mode(app));
    route(app, polled, tx);
}

fn toggle_jump(app: &mut App, _: &Call<'_>, tx: &mut Tx) -> Outcome {
    if app.palette.menu.is_open() {
        return Outcome::Ran;
    }
    if !app.palette.state.is_open() {
        leave_location_edit(app, tx);
    }
    let polled = app.palette.state.toggle(jump::mode());
    route(app, polled, tx);
    Outcome::Ran
}

fn leave_location_edit(app: &mut App, tx: &mut Tx) {
    if !app.location.is_editing() {
        return;
    }
    crate::location::end_edit(app, tx);
    if let Some(view) = shell::view_focus(app) {
        tx.focus(view, true);
    }
}

fn restore_after_close(app: &mut App, open: bool, tx: &mut Tx) -> bool {
    if open {
        app.palette.close_focus = CloseFocus::Open;
        return false;
    }
    let current_build = app.palette.builds.get();
    match app.palette.close_focus {
        CloseFocus::Idle => false,
        CloseFocus::Open => {
            let ring = tx.focus_visible() || tx.by_keys();
            if current_build != app.palette.last_open_build.get() {
                app.palette.close_focus = CloseFocus::Idle;
                return tx.focused().is_none() && focus_view(app, ring, tx);
            }
            app.palette.close_focus = CloseFocus::AwaitingReturn {
                after_build: current_build,
                ring,
            };
            tx.wake_after(std::time::Duration::ZERO);
            false
        }
        CloseFocus::AwaitingReturn { after_build, ring } => {
            if current_build == after_build {
                tx.wake_after(std::time::Duration::ZERO);
                return false;
            }
            app.palette.close_focus = CloseFocus::Idle;
            tx.focused().is_none() && focus_view(app, ring, tx)
        }
    }
}

fn focus_view(app: &App, ring: bool, tx: &mut Tx) -> bool {
    let Some(view) = shell::view_focus(app) else {
        return false;
    };
    tx.focus(view, ring);
    true
}

fn route(app: &mut App, polled: Polled, tx: &mut Tx) {
    for intent in polled.intents {
        heard(app, intent, tx);
    }
}

/// What the palette asks.
fn heard(app: &mut App, intent: PaletteIntent, tx: &mut Tx) {
    match intent {
        PaletteIntent::Query(query) if jump::is_open(app) => jump::asked(app, &query, tx),
        PaletteIntent::Query(query) if app.palette.contents_open => {
            contents::asked(app, query.generation, &query.text, tx);
        }
        PaletteIntent::Query(query) => search::asked(app, &query),
        PaletteIntent::Switch if app.palette.contents.stats.is_some() => {
            stats::close(app, None, tx);
        }
        PaletteIntent::Switch => switch(app, tx),
        PaletteIntent::Info => stats::toggle(app, tx),
        PaletteIntent::Act { id } if app.palette.contents_open => contents::act(app, &id, tx),
        PaletteIntent::Act { id } => search::act(app, &id, tx),
        PaletteIntent::Open { id, .. } => act::open(app, &id, tx),
        PaletteIntent::Reveal { id } => act::reveal(app, &id, tx),
        PaletteIntent::ResultMenu { id, at } => {
            search::chose(app, &id);
            menu::open(app, &id, at);
        }
        PaletteIntent::Closed { by } => closed(app, by),
        _ => {}
    }
}

/// The palette closed: its search stops, and its menu goes with it. Ctrl+K sets its scope
/// again as it opens; any other mode searches no contents.
fn closed(app: &mut App, by: By) {
    app.palette.session.cancel();
    search::stop(app);
    app.palette.found.clear();
    contents::stop(app);
    app.palette.contents_open = false;
    app.palette.menu.close();
    thumbs::clear(app);
    if matches!(by, By::Open | By::Reveal) {
        app.palette.close_focus = CloseFocus::Idle;
    }
}
