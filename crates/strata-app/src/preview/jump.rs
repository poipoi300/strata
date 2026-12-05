// SPDX-License-Identifier: MIT

//! Where a file chosen from a content search opens: its PDF page or its media time.

use std::time::Duration;

use strata_core::model::Location;
use strata_fs::services::content_search::ContentPlace;

use crate::App;

/// Opens `location`'s next preview at `place`, or as usual when `None`.
pub(crate) fn arm(app: &mut App, location: Location, place: Option<ContentPlace>) {
    app.preview.jump = place.map(|place| (location, place));
}

/// The 0-based page `location`'s PDF preview opens at, once.
pub(super) fn take_page(app: &mut App, location: &Location) -> Option<usize> {
    match take(app, location)? {
        ContentPlace::Page(page) => usize::try_from(page.saturating_sub(1)).ok(),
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
