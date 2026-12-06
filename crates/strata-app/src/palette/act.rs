// SPDX-License-Identifier: MIT

use rune::Tx;
use strata_core::model::Location;
use strata_fs::services::content_search::ContentHit;

use crate::{App, filter, preview, shell};

pub(super) fn open(app: &mut App, id: &str, tx: &mut Tx) {
    if let Some(folder) = super::stats::folder(app, id) {
        shell::publish(app);
        preview::clear_search_target(app, tx);
        app.browser.navigate(Location::local(folder));
        shell::settle(app, tx);
        return;
    }
    if let Some(hit) = app.palette.contents.hits.get(id).cloned() {
        open_hit(app, hit, tx);
        return;
    }
    let Some(found) = app.palette.found.get(id).cloned() else {
        return;
    };
    if app.browser.is_chooser_mode() {
        chooser_result(app, &found, true, tx);
        return;
    }
    let location = Location::local(found.path.clone());
    shell::publish(app);
    if found.is_directory {
        preview::clear_search_target(app, tx);
        app.browser.navigate(location);
    } else {
        // Turn the drawer on before revealing so the revealed selection re-targets it.
        if shell::preferences(app).search_open_files_directly {
            app.browser.open_location(location.clone());
        } else {
            preview::show_search_file(app, &found.path, found.name, tx);
        }
        reveal_location(app, location, tx);
    }
    shell::settle(app, tx);
}

/// A content-search hit: shown, or opened outside, at the page or time that matched.
fn open_hit(app: &mut App, hit: ContentHit, tx: &mut Tx) {
    let location = Location::local(hit.path.clone());
    shell::publish(app);
    if shell::preferences(app).search_open_files_directly {
        crate::open_with::arm(app, location.clone(), hit.place);
        app.browser.open_location(location.clone());
    } else {
        let name = location.display_name();
        preview::show_search_hit(app, &hit.path, name, hit.place, tx);
    }
    reveal_location(app, location, tx);
    shell::settle(app, tx);
}

pub(super) fn reveal(app: &mut App, id: &str, tx: &mut Tx) {
    if let Some(hit) = app.palette.contents.hits.get(id) {
        let location = Location::local(hit.path.clone());
        shell::publish(app);
        preview::clear_search_target(app, tx);
        reveal_location(app, location, tx);
        shell::settle(app, tx);
        return;
    }
    let Some(found) = app.palette.found.get(id).cloned() else {
        return;
    };
    if app.browser.is_chooser_mode() {
        chooser_result(app, &found, false, tx);
        return;
    }
    shell::publish(app);
    preview::clear_search_target(app, tx);
    reveal_location(app, Location::local(found.path), tx);
    shell::settle(app, tx);
}

fn chooser_result(
    app: &mut App,
    found: &strata_fs::services::SearchItem,
    enter_folders: bool,
    tx: &mut Tx,
) {
    if !app.browser.allows_entry(&filter::entry_of(found)) {
        return;
    }
    let location = Location::local(found.path.clone());
    shell::publish(app);
    preview::clear_search_target(app, tx);
    if enter_folders && found.is_directory {
        app.browser.navigate(location);
    } else {
        reveal_location(app, location, tx);
    }
    shell::settle(app, tx);
}

fn reveal_location(app: &mut App, location: Location, tx: &mut Tx) {
    let Some(folder) = location.parent() else {
        return;
    };
    if let Some(depth) = app.browser.open_depth(&folder) {
        filter::clear_for_reveal(app, depth, tx);
    }
    app.browser.reveal_locations(folder, vec![location]);
}
