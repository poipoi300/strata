// SPDX-License-Identifier: MIT

use std::{cell::RefCell, rc::Rc};

use gtk::prelude::*;

use crate::{
    app::{Browser, BrowserEvent},
    model::{EntryKind, FileEntry, Location, MetadataValue},
    services::{NavigationHistory, SearchItem, content_search::ContentHit},
    ui::{
        browser::BrowserView, preferences::PreferenceManager, preview::PreviewDrawer,
        search::SearchDialog,
    },
};

use super::WindowContent;

pub(super) fn install(
    window: &gtk::ApplicationWindow,
    content: &WindowContent,
    preferences: &Rc<PreferenceManager>,
) {
    let controller = content.browser.browser();
    let history = NavigationHistory::shared();
    install_history_recorder(&controller, &history);
    let preview = content.preview.clone();
    let search_preferences = preferences.clone();
    let activated_browser = content.browser.downgrade();
    let activate = Rc::new(move |item| {
        if let Some(browser) = activated_browser.upgrade() {
            activate_result(&browser, &preview, &search_preferences, item);
        }
    });
    let dismissed_root = content.blurred_root.downgrade();
    let dismissed_button = content.header.search.downgrade();
    let dismiss = Rc::new(move || {
        if let Some(root) = dismissed_root.upgrade() {
            root.set_blurred(false);
        }
        if let Some(button) = dismissed_button.upgrade() {
            button.remove_css_class("active");
        }
    });
    let browser = content.browser.downgrade();
    let preview = content.preview.clone();
    let reveal = Rc::new(move |item: SearchItem| {
        preview.clear_target();
        if let Some(browser) = browser.upgrade() {
            browser.reveal_location(Location::local(item.path));
        }
    });
    let content_browser = content.browser.downgrade();
    let content_preview = content.preview.clone();
    let content_preferences = preferences.clone();
    let activate_content = Rc::new(move |hit: ContentHit| {
        if let Some(browser) = content_browser.upgrade() {
            activate_content_result(&browser, &content_preview, &content_preferences, hit);
        }
    });
    let reveal_content_browser = content.browser.downgrade();
    let reveal_content_preview = content.preview.clone();
    let reveal_content = Rc::new(move |path: std::path::PathBuf| {
        reveal_content_preview.clear_target();
        if let Some(browser) = reveal_content_browser.upgrade() {
            browser.reveal_location(Location::local(path));
        }
    });
    let dialog = SearchDialog::new(activate, reveal, dismiss);
    dialog.set_content_handlers(activate_content, reveal_content);
    content.overlay.add_overlay(&dialog.widget());
    let toggle = toggle_handler(dialog.clone(), content, preferences);
    let clicked_search = toggle.clone();
    content.header.search.connect_clicked(move |_| {
        if crate::ui::tenxer_mode::chrome_suppressed() {
            return;
        }
        clicked_search();
    });
    let own_layer = dialog.widget();
    super::add_guarded_window_action(
        window,
        &content.actions,
        "search",
        &content.browser,
        Some(own_layer.clone()),
        move || toggle(),
    );

    let jump = folder_jump_handler(dialog, content, history);
    super::add_guarded_window_action(
        window,
        &content.actions,
        "jump-folder",
        &content.browser,
        Some(own_layer),
        move || jump(),
    );
}

#[derive(Default)]
struct VisitRecorder {
    // Failed loads stay pending so a later successful retry records the visit.
    pending: Vec<Option<Location>>,
}

impl VisitRecorder {
    fn handle(&mut self, event: &BrowserEvent) -> Option<std::path::PathBuf> {
        match event {
            BrowserEvent::Reset => self.pending.clear(),
            BrowserEvent::ColumnsTruncated { len, .. } => self.pending.truncate(*len),
            BrowserEvent::ColumnAdded { depth, location } => {
                if self.pending.len() <= *depth {
                    self.pending.resize(depth + 1, None);
                }
                self.pending[*depth] = Some(location.clone());
            }
            BrowserEvent::LoadFinished { depth, .. } => {
                return self
                    .pending
                    .get_mut(*depth)
                    .and_then(Option::take)
                    .and_then(|location| location.native_path().map(std::path::Path::to_path_buf));
            }
            _ => {}
        }
        None
    }
}

fn install_history_recorder(controller: &Rc<Browser>, history: &Rc<NavigationHistory>) {
    let recorder = Rc::new(RefCell::new(VisitRecorder::default()));
    let history = history.clone();
    controller.observe(move |event| {
        if let Some(path) = recorder.borrow_mut().handle(event) {
            history.record(&path);
        }
    });
}

fn toggle_handler(
    dialog: SearchDialog,
    content: &WindowContent,
    preferences: &Rc<PreferenceManager>,
) -> Rc<dyn Fn()> {
    let button = content.header.search.downgrade();
    let root = content.blurred_root.downgrade();
    let preferences = preferences.clone();
    Rc::new(move || {
        let (Some(button), Some(root)) = (button.upgrade(), root.upgrade()) else {
            return;
        };
        if dialog.is_visible() {
            dialog.hide();
            return;
        }
        let roots = super::super::devices::global_search_roots();
        button.add_css_class("active");
        root.set_blurred(true);
        dialog.show(roots, preferences.sort_preferences().show_hidden);
    })
}

fn folder_jump_handler(
    dialog: SearchDialog,
    content: &WindowContent,
    history: Rc<NavigationHistory>,
) -> Rc<dyn Fn()> {
    let button = content.header.search.downgrade();
    let root = content.blurred_root.downgrade();
    Rc::new(move || {
        let (Some(button), Some(root)) = (button.upgrade(), root.upgrade()) else {
            return;
        };
        if dialog.is_visible() {
            dialog.hide();
            return;
        }
        button.remove_css_class("active");
        root.set_blurred(true);
        dialog.show_history(history.clone());
    })
}

fn activate_result(
    browser: &BrowserView,
    preview: &PreviewDrawer,
    preferences: &PreferenceManager,
    item: SearchItem,
) {
    let controller = browser.browser();
    let location = Location::local(item.path.clone());
    if item.is_directory {
        preview.clear_target();
        controller.navigate(location);
        return;
    }
    // The drawer turns on before the reveal, so the revealed selection re-targets it.
    if preferences.search_open_files_directly() {
        controller.open_location(location.clone());
    } else {
        preview.show(
            FileEntry {
                location: location.clone(),
                native_name: item.path.file_name().unwrap_or_default().to_os_string(),
                thumbnail_path: None,
                display_name: item.name,
                kind: EntryKind::File,
                size: MetadataValue::Unknown,
                modified_unix_seconds: MetadataValue::Unknown,
                created_unix_seconds: MetadataValue::Unknown,
                recent_unix_seconds: MetadataValue::Unknown,
                is_hidden: false,
                mode: MetadataValue::Unknown,
                image_dimensions: MetadataValue::Unknown,
                child_count: MetadataValue::Unknown,
                duration_seconds: MetadataValue::Unknown,
                listable: MetadataValue::Unknown,
                recent_uri: None,
            },
            controller.active_depth(),
        );
    }
    browser.reveal_location(location);
}

fn activate_content_result(
    browser: &BrowserView,
    preview: &PreviewDrawer,
    preferences: &PreferenceManager,
    hit: ContentHit,
) {
    let controller = browser.browser();
    let location = Location::local(hit.path.clone());
    let start_position = hit.start_position();
    if preferences.search_open_files_directly() {
        let parent = browser.widget();
        crate::ui::browser::open_location_target(
            &location,
            start_position,
            hit.page,
            &parent,
            &controller,
        );
    } else {
        preview.show_at(
            FileEntry {
                location: location.clone(),
                native_name: hit.path.file_name().unwrap_or_default().to_os_string(),
                thumbnail_path: None,
                display_name: hit.name,
                kind: EntryKind::File,
                size: MetadataValue::Unknown,
                modified_unix_seconds: MetadataValue::Unknown,
                created_unix_seconds: MetadataValue::Unknown,
                recent_unix_seconds: MetadataValue::Unknown,
                is_hidden: false,
                mode: MetadataValue::Unknown,
                image_dimensions: MetadataValue::Unknown,
                child_count: MetadataValue::Unknown,
                duration_seconds: MetadataValue::Unknown,
                listable: MetadataValue::Unknown,
                recent_uri: None,
            },
            controller.active_depth(),
            hit.page,
            start_position,
        );
    }
    browser.reveal_location(location);
}
