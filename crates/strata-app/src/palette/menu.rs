// SPDX-License-Identifier: MIT

use std::{path::Path, rc::Rc};

use rune::{El, Tx};
use strata_components::{
    context_menu::{ContextMenu, Item, MenuIntent, MenuModel, MenuTarget, Section},
    contract::Point,
};
use strata_core::i18n::tr;
use strata_desktop::keys::{self, Keys, bindings::OPEN_CONTAINING_FOLDER};
use strata_kit::icons::IconName;

use crate::{
    App,
    commands::Holds,
    slots::{Frame, Part, Place, Setup},
};

/// The menu's key: its surface is `palette-menu-menu`, its row `palette-menu-item-open-containing-folder`.
const KEY: &str = "palette-menu";

/// The row's action.
const REVEAL: &str = "open-containing-folder";
/// An indexed folder's row's action, in the index details.
const REMOVE: &str = "remove-from-index";

/// The part: the menu's state is the palette's (`app.palette.menu`).
pub(crate) struct PaletteMenu;

impl Part for PaletteMenu {
    const PLACE: Place<App> = Place::Dialogs(build);

    fn new(_: &Setup<'_>) -> Self {
        Self
    }

    fn keyboard(app: &App) -> Option<Holds> {
        app.palette.menu.is_open().then_some(Holds::Menu)
    }
}

/// A right-click on the result `id`, now highlighted, at `at`.
pub(super) fn open(app: &mut App, id: &str, at: Point) {
    let target = MenuTarget::Other(Rc::new(id.to_owned()));
    if let Some(folder) = super::stats::folder(app, id) {
        let model = folder_menu(app, &folder);
        app.palette.menu.open(target, at, model);
        return;
    }
    let has_folder = Path::new(id)
        .parent()
        .is_some_and(|folder| !folder.as_os_str().is_empty());
    let row = Item::new(REVEAL, tr("Open containing folder"))
        .icon(IconName::FolderOpen)
        .shortcut(keys::label(&Keys::One(OPEN_CONTAINING_FOLDER.shown())))
        .enabled(has_folder);
    let model = MenuModel::new().section(Section::new([row]));
    app.palette.menu.open(target, at, model);
}

/// The menu of an indexed folder's row: removing it from the index, which the daemon refuses
/// while a request covers the folder.
fn folder_menu(app: &App, folder: &Path) -> MenuModel {
    let row = Item::new(REMOVE, tr("Remove from index"))
        .icon(IconName::Trash)
        .enabled(!super::stats::busy_folder(app, folder));
    MenuModel::new().section(Section::new([row]))
}

/// The index details were read again: an indexed folder's open menu follows them, and closes
/// once its row is gone. Whether it changed.
pub(super) fn follow(app: &mut App) -> bool {
    let Some(MenuTarget::Other(target)) = app.palette.menu.target() else {
        return false;
    };
    let id = target.downcast_ref::<String>();
    let Some(id) = id.filter(|id| super::stats::folder_row(id)).cloned() else {
        return false;
    };
    let Some(folder) = super::stats::folder(app, &id) else {
        // The folder left the index, in another window or another client.
        app.palette.menu.close();
        return true;
    };
    let model = folder_menu(app, &folder);
    if app.palette.menu.model() == Some(&model) {
        return false;
    }
    app.palette.menu.update_model(model);
    true
}

fn build(app: &App, frame: &mut Frame<'_, App>) -> Option<El> {
    let menu = ContextMenu::new(
        KEY,
        |app: &App| &app.palette.menu,
        |app: &mut App| &mut app.palette.menu,
    )
    .name(tr("Context menu"))
    .on_intent(chosen)
    .build(app, &app.look, frame.layer);
    Some(menu)
}

/// The row was chosen; the menu has closed. The palette reveals the result and closes, or the
/// indexed folder leaves the index.
fn chosen(app: &mut App, intent: MenuIntent, tx: &mut Tx) {
    let MenuIntent::Activate { target, action } = intent;
    let MenuTarget::Other(target) = target else {
        return;
    };
    let Some(id) = target.downcast_ref::<String>() else {
        return;
    };
    if &*action == REMOVE {
        super::stats::remove(app, id);
        return;
    }
    if &*action != REVEAL {
        return;
    }
    let polled = app.palette.state.reveal(id, tx);
    super::route(app, polled, tx);
}
