// SPDX-License-Identifier: MIT

//! Where a file chosen from a content search opens: its PDF page or its media time.
//!
//! A hit always loads its file, and its place travels with that one load: the load takes it
//! when it starts (or, deferred while the drawer is suspended, when it does start), and only
//! that load's result opens at it. The place goes when its load ends, whatever it showed, when
//! another file loads, or when the preview lets go of the file.

use strata_core::model::Location;
use strata_fs::services::{PreviewRequestId, content_search::ContentPlace};

use crate::App;

pub(super) struct Jump {
    location: Location,
    place: ContentPlace,
    /// The load carrying the place, once it started.
    request: Option<PreviewRequestId>,
}

/// The next load of `location` opens at `place`.
pub(super) fn arm(app: &mut App, location: Location, place: ContentPlace) {
    app.preview.jump = Some(Jump {
        location,
        place,
        request: None,
    });
}

/// Whether an armed place waits for a load to start.
pub(super) fn waiting(app: &App) -> bool {
    app.preview
        .jump
        .as_ref()
        .is_some_and(|jump| jump.request.is_none())
}

/// A load of `location` starts as `request`, or is deferred (`None`): it carries the place
/// armed for that file, which a load of any other file drops.
pub(super) fn loading(app: &mut App, location: &Location, request: Option<PreviewRequestId>) {
    match &mut app.preview.jump {
        Some(jump) if jump.location == *location => jump.request = request,
        _ => app.preview.jump = None,
    }
}

/// `request` ended: the place it carried, if any.
pub(super) fn take(app: &mut App, request: PreviewRequestId) -> Option<ContentPlace> {
    let carried = app.preview.jump.as_ref()?.request == Some(request);
    carried
        .then(|| app.preview.jump.take())
        .flatten()
        .map(|jump| jump.place)
}

/// The preview let go of its file: no load carries a place.
pub(super) fn forget(app: &mut App) {
    app.preview.jump = None;
}

/// A 1-based page's 0-based index.
pub(super) fn page_index(page: u32) -> Option<usize> {
    usize::try_from(page.saturating_sub(1)).ok()
}
