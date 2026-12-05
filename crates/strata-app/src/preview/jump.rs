// SPDX-License-Identifier: MIT

//! Where a file chosen from a content search opens: its PDF page or its media time.

use std::time::Duration;

use rune::Tx;
use strata_core::model::Location;
use strata_fs::services::content_search::ContentPlace;

use super::Viewer;
use crate::App;

/// Shows `location`'s preview at `place`: a PDF or clip already showing it moves there, and a
/// preview still to load opens there. `None` shows it as usual.
pub(crate) fn arm(app: &mut App, location: Location, place: Option<ContentPlace>, tx: &mut Tx) {
    app.preview.jump = None;
    let Some(place) = place else {
        return;
    };
    let viewer = matches!(app.preview.viewer, Viewer::Pdf(_) | Viewer::Media(_));
    let shown = viewer
        && !app.preview.loader.is_active()
        && app
            .preview
            .current
            .as_ref()
            .is_some_and(|current| current.location == location);
    if shown {
        move_to(app, place, tx);
    } else {
        app.preview.jump = Some((location, place));
    }
}

/// The shown viewer goes to `place`, when it has one.
fn move_to(app: &mut App, place: ContentPlace, tx: &mut Tx) {
    match place {
        ContentPlace::Page(page) => {
            if let (Viewer::Pdf(pdf), Some(index)) = (&mut app.preview.viewer, page_index(page)) {
                pdf.state.jump_to_page(index, tx);
            }
        }
        ContentPlace::Time(at) => super::media::go_to(app, at, tx),
    }
}

/// The load a place was armed for ended, or the preview let go of its file: the place is
/// dropped, whatever showed.
pub(super) fn forget(app: &mut App) {
    app.preview.jump = None;
}

/// A preview of `location` starts loading: a place armed for another file is dropped.
pub(super) fn loading(app: &mut App, location: &Location) {
    if app
        .preview
        .jump
        .as_ref()
        .is_some_and(|(armed, _)| armed != location)
    {
        app.preview.jump = None;
    }
}

/// The 0-based page `location`'s PDF preview opens at, once.
pub(super) fn take_page(app: &mut App, location: &Location) -> Option<usize> {
    match take(app, location)? {
        ContentPlace::Page(page) => page_index(page),
        ContentPlace::Time(_) => None,
    }
}

/// Where `location`'s media preview starts playing, once.
pub(super) fn take_time(app: &mut App, location: &Location) -> Option<Duration> {
    match take(app, location)? {
        ContentPlace::Time(at) => Some(at),
        ContentPlace::Page(_) => None,
    }
}

/// The armed place, which only the file it was armed for may use: any other preview that
/// takes it disarms it.
fn take(app: &mut App, location: &Location) -> Option<ContentPlace> {
    let (armed, place) = app.preview.jump.take()?;
    (armed == *location).then_some(place)
}

/// A 1-based page's 0-based index.
fn page_index(page: u32) -> Option<usize> {
    usize::try_from(page.saturating_sub(1)).ok()
}
