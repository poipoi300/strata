// SPDX-License-Identifier: MIT

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use rune::{
    Align, Chord, Color, Cursor, El, GrowthSpec, LiveRegion, PointerPress, ScrollSpec, TextStyle,
    Tx, col, el, icon, row, text,
};
use rune_kit::{Spinner, TableStyle};
use strata_kit::density::{PALETTE_LINE_GAP, PALETTE_RULE, PALETTE_THUMB};
use strata_kit::icons::IconName;
use strata_kit::look::Look;

use super::data::{PaletteItem, RowKind};
use super::intent::{PaletteIntent, Via};
use super::mode::{PaletteMode, ResultKind};
use super::model::Phase;
use super::state::{PaletteState, Polled};
use super::{
    BAR_GAP, BAR_HEIGHT, DETAILS_HEIGHT, FOOTER_GAP, FOOTER_HEIGHT, HEADING_HEIGHT, HINT_GAP,
    HINT_ICON, PAD_X, PANEL_WIDTH, RESULTS_HEIGHT, ROW_GAP, STATUS_PAD_X, STATUS_PAD_Y, field,
    option_key, results_key,
};
use crate::contract::{Entry, EntryId, EntryKind, MatchedText, OwnedGlyph, Point};
use crate::dialog::DialogShell;
use crate::scroll::{BarLook, overlay};
use crate::thumbnails::{Step, ThumbnailStore, entry_glyph, picture};

pub(super) type Emit<S> = Rc<dyn Fn(&mut S, PaletteIntent, &mut Tx)>;
type Visible<S> = Rc<dyn Fn(&mut S, Range<usize>) -> bool>;
/// Where thumbnails come from, and the step they are drawn at.
type Thumbs<S> = (fn(&S) -> &ThumbnailStore, Step);

/// What the result list reads beyond the parts' shared context.
struct List<S> {
    get: fn(&S) -> &PaletteState,
    thumbs: Option<Thumbs<S>>,
    on_visible: Option<Visible<S>>,
}

/// Hands each of `polled`'s intents to the host.
pub(super) fn route<S>(emit: &Emit<S>, s: &mut S, polled: Polled, tx: &mut Tx) {
    for intent in polled.intents {
        emit(s, intent, tx);
    }
}

/// The chords the field answers beyond typing and moving.
#[derive(Clone)]
pub(super) struct FieldKeys {
    pub new_tab: Rc<[Chord]>,
    pub reveal: Rc<[Chord]>,
    /// [`SearchPalette::switch_keys`].
    pub switch: Rc<[Chord]>,
    /// [`SearchPalette::info_keys`].
    pub info: Rc<[Chord]>,
}

/// What the parts share.
pub(super) struct Ctx<S> {
    pub key: String,
    pub access: fn(&mut S) -> &mut PaletteState,
    pub emit: Emit<S>,
    pub keys: FieldKeys,
    /// Whether a middle click opens a result ([`SearchPalette::middle_click_opens`]).
    pub middle_opens: bool,
    /// Whether secondary presses on the field emit [`PaletteIntent::FieldMenu`].
    pub field_menu: bool,
}

pub struct SearchPalette<S> {
    key: String,
    get: fn(&S) -> &PaletteState,
    access: fn(&mut S) -> &mut PaletteState,
    new_tab: Vec<Chord>,
    reveal: Vec<Chord>,
    switch: Vec<Chord>,
    info: Vec<Chord>,
    thumbs: Option<Thumbs<S>>,
    on_visible: Option<Visible<S>>,
    return_focus_on_open: Option<String>,
    reduced_motion: bool,
    middle_opens: bool,
    field_menu: bool,
    emit: Emit<S>,
}

impl<S: 'static> SearchPalette<S> {
    pub fn new(
        key: impl Into<String>,
        get: fn(&S) -> &PaletteState,
        access: fn(&mut S) -> &mut PaletteState,
    ) -> Self {
        Self {
            key: key.into(),
            get,
            access,
            new_tab: vec![Chord::parse("mod+enter").expect("a chord")],
            reveal: vec![Chord::parse("alt+enter").expect("a chord")],
            switch: Vec::new(),
            info: Vec::new(),
            thumbs: None,
            on_visible: None,
            return_focus_on_open: None,
            reduced_motion: false,
            middle_opens: true,
            field_menu: true,
            emit: Rc::new(|_, _, _| {}),
        }
    }

    pub fn new_tab_keys(mut self, chords: Vec<Chord>) -> Self {
        self.new_tab = chords;
        self
    }

    pub fn reveal_keys(mut self, chords: Vec<Chord>) -> Self {
        self.reveal = chords;
        self
    }

    /// Chords that emit [`PaletteIntent::Switch`] from the field instead of moving focus.
    /// None by default.
    pub fn switch_keys(mut self, chords: Vec<Chord>) -> Self {
        self.switch = chords;
        self
    }

    /// Chords that emit [`PaletteIntent::Info`] from the field, in a mode with an info button
    /// ([`PaletteMode::info`]). None by default.
    pub fn info_keys(mut self, chords: Vec<Chord>) -> Self {
        self.info = chords;
        self
    }

    pub fn thumbnails(mut self, store: fn(&S) -> &ThumbnailStore, step: Step) -> Self {
        self.thumbs = Some((store, step));
        self
    }

    pub fn on_visible(mut self, f: impl Fn(&mut S, Range<usize>) -> bool + 'static) -> Self {
        self.on_visible = Some(Rc::new(f));
        self
    }

    pub fn return_focus_on_open(mut self, key: impl Into<String>) -> Self {
        self.return_focus_on_open = Some(key.into());
        self
    }

    pub fn middle_click_opens(mut self, opens: bool) -> Self {
        self.middle_opens = opens;
        self
    }

    pub fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    /// Whether secondary presses on the field emit [`PaletteIntent::FieldMenu`] instead of
    /// reaching Rune's native field menu (`App::on_field_menu`). Enabled by default.
    pub fn field_menu(mut self, emit: bool) -> Self {
        self.field_menu = emit;
        self
    }

    /// Where the palette's intents go.
    pub fn on_intent(mut self, f: impl Fn(&mut S, PaletteIntent, &mut Tx) + 'static) -> Self {
        self.emit = Rc::new(f);
        self
    }

    /// Pushes the palette onto `layer`, the overlays `rune_kit::root` mounts, while open.
    pub fn build(self, look: &Look, s: &S, layer: &mut Vec<El>) {
        let state = (self.get)(s);
        if !state.is_open() {
            return;
        }
        state.handler.set(self.emit.clone());
        if *state.key.borrow() != self.key {
            state.key.replace(self.key.clone());
        }
        if *state.return_to.borrow() != self.return_focus_on_open {
            state.return_to.replace(self.return_focus_on_open.clone());
        }
        let cx = Ctx {
            key: self.key.clone(),
            access: self.access,
            emit: self.emit.clone(),
            keys: FieldKeys {
                new_tab: self.new_tab.into(),
                reveal: self.reveal.into(),
                switch: self.switch.into(),
                info: self.info.into(),
            },
            middle_opens: self.middle_opens,
            field_menu: self.field_menu,
        };
        let mode = state.mode();
        let title = mode.map_or(String::new(), |m| m.title.clone());
        let access = self.access;
        let emit = self.emit.clone();
        let mut shell = DialogShell::new(self.key.clone(), title, |_: &mut S| {})
            .on_dismiss_tx(move |s: &mut S, tx: &mut Tx| {
                let polled = access(s).dismissed();
                route(&emit, s, polled, tx);
            })
            .open(true)
            .width(PANEL_WIDTH)
            .reduced_motion(self.reduced_motion);
        if let Some(mode) = mode {
            let phase = state.phase().unwrap_or(Phase::Results);
            let editable = !matches!(phase, Phase::Unavailable(_));
            shell = shell
                .child(bar(&cx, look, state, mode, &phase, editable))
                .child(body(
                    &cx,
                    look,
                    state,
                    mode,
                    &phase,
                    List {
                        get: self.get,
                        thumbs: self.thumbs,
                        on_visible: self.on_visible,
                    },
                ));
            if let Some(name) = &mode.details {
                shell = shell.child(details(&cx, look, state, name));
            }
            shell = shell.child(footer(&cx, look, state, mode));
        }
        shell.build(look, layer);
    }
}

/// The search bar: the search icon, the field in its combobox group, the spinner.
fn bar<S: 'static>(
    cx: &Ctx<S>,
    look: &Look,
    state: &PaletteState,
    mode: &PaletteMode,
    phase: &Phase,
    editable: bool,
) -> El {
    let k = &look.kit;
    let combobox = row()
        .key(format!("{}-combobox", cx.key))
        .role("combobox")
        .label(mode.field_label.clone())
        .expanded(*phase == Phase::Results)
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .child(field::field(cx, look, state, mode, editable));
    let mut bar = row()
        .key(format!("{}-bar", cx.key))
        .w_full()
        .h(BAR_HEIGHT)
        .px(PAD_X)
        .gap(BAR_GAP)
        .items_center()
        .child(
            icon(look.icon(IconName::Search), look.icon_size.lg)
                .color(k.c.icon_accent)
                .a11y_hidden(),
        )
        .child(combobox);
    if let Some(name) = &mode.info {
        bar = bar.child(info_button(cx, look, name));
    }
    if state.busy() {
        bar = bar.child(
            el().key(format!("{}-busy", cx.key))
                .role("progressbar")
                .label(mode.busy.clone())
                // The wrapper carries the name; the spinner itself says nothing more.
                .child(
                    Spinner::new()
                        .size(look.icon_size.md)
                        .color(k.c.icon_accent)
                        .build(k)
                        .a11y_hidden(),
                ),
        );
    }
    col().w_full().child(bar).child(rule(k.c.border_base))
}

/// The info button ([`PaletteMode::info`]): a quiet icon the field keeps its keyboard over.
fn info_button<S: 'static>(cx: &Ctx<S>, look: &Look, name: &str) -> El {
    let k = &look.kit;
    let (access, emit) = (cx.access, cx.emit.clone());
    row()
        .key(format!("{}-info", cx.key))
        .role("button")
        .label(name.to_owned())
        .help(name.to_owned())
        .size(INFO_BUTTON, INFO_BUTTON)
        .center()
        .radius(look.round(INFO_RADIUS))
        .cursor(Cursor::Pointer)
        .hover(k.c.hover)
        .press(k.c.pressed)
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut S, tx: &mut Tx| {
            let polled = access(s).info();
            route(&emit, s, polled, tx);
        })
        .child(
            icon(look.icon(IconName::Info), look.icon_size.md)
                .color(k.c.icon_muted)
                .a11y_hidden(),
        )
}

const INFO_BUTTON: f32 = 28.0;
const INFO_RADIUS: f32 = 6.0;
/// A heading's progress track.
const TRACK: f32 = 2.0;

/// The detail pane ([`PaletteMode::details`]): the highlighted result's path over its whole
/// detail, scrolled from the top for each result.
fn details<S: 'static>(cx: &Ctx<S>, look: &Look, state: &PaletteState, name: &str) -> El {
    let k = &look.kit;
    let item = state
        .highlighted_item()
        .filter(|item| item.kind == RowKind::Result);
    let mut lines = col()
        .w_full()
        .min_w(0.0)
        .px(PAD_X)
        .py(look.space.sm)
        .gap(look.space.xxs);
    if let Some(item) = item {
        if let Some(path) = &item.path {
            lines = lines.child(
                text(path.clone())
                    .font(k.ty.small)
                    .color(k.c.text_weak)
                    .truncate_middle(),
            );
        }
        lines = lines.child(
            MatchedText::new(item.detail.clone(), item.detail_matched.iter().cloned())
                .font(k.ty.ui_compact)
                .color(k.c.text_base)
                .build(k)
                .w_full(),
        );
    }
    let scrolled = item.map_or_else(String::new, |item| escape(&item.id));
    col()
        .key(format!("{}-details", cx.key))
        .role("region")
        .label(name.to_owned())
        .w_full()
        .h(DETAILS_HEIGHT)
        .child(rule(k.c.border_base))
        .child(
            col()
                .key(format!("{}-details-{scrolled}", cx.key))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(lines),
        )
}

/// A 1 pt rule across the panel.
fn rule(color: Color) -> El {
    el().w_full().h(1.0).fill(color)
}

/// The body: the results, or the state's words.
fn body<S: 'static>(
    cx: &Ctx<S>,
    look: &Look,
    state: &PaletteState,
    mode: &PaletteMode,
    phase: &Phase,
    list: List<S>,
) -> El {
    let k = &look.kit;
    let frame = col()
        .key(format!("{}-body", cx.key))
        .w_full()
        .h(RESULTS_HEIGHT)
        .shrink()
        .min_h(0.0);
    let status_key = format!("{}-status", cx.key);
    let Some(words) = phase.text() else {
        let heard = state.announced().map(mode.count).unwrap_or_default();
        let count = el()
            .key(status_key)
            .role("status")
            .live_region(LiveRegion::Polite)
            .label(heard)
            .absolute(0.0, 0.0)
            .w(0.0)
            .h(0.0);
        return frame
            .child(results(cx, look, state, mode, list))
            .child(count);
    };
    let mut lines = col()
        .key(status_key)
        .role("status")
        .live_region(LiveRegion::Polite)
        .label(words.to_owned())
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(look.space.xxs);
    for line in words.lines() {
        lines = lines.child(
            text(line.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_weak)
                .wrap()
                .align(Align::Center)
                .a11y_hidden(),
        );
    }
    frame.child(
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .px(STATUS_PAD_X)
            .py(STATUS_PAD_Y)
            .center()
            .child(lines),
    )
}

/// The result list: virtual rows built by index, each a memo keyed by its result.
fn results<S: 'static>(
    cx: &Ctx<S>,
    look: &Look,
    state: &PaletteState,
    mode: &PaletteMode,
    list: List<S>,
) -> El {
    let List {
        get,
        thumbs,
        on_visible,
    } = list;
    let rows_key = format!("{}-rows", cx.key);
    let viewport_key = results_key(&cx.key);
    let shared = Rc::new(Rows {
        key: cx.key.clone(),
        look: look.clone(),
        look_key: look_key(look),
        kind: mode.kind,
        get,
        access: cx.access,
        thumbs: thumbs.filter(|_| mode.kind == ResultKind::Files),
        middle_opens: cx.middle_opens,
    });
    let (key_rows, build_rows) = (shared.clone(), shared);
    let mut list = col()
        .key(rows_key)
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            state.items().len(),
            look.row.palette,
            move |_: &S, i| option_key(&key_rows.key, i).into(),
            move |s: &S, i| build_rows.row(s, i),
        )
        .virtual_rows_version(cx.key.as_str());
    if let Some(f) = on_visible {
        list = list.on_visible_rows(move |s: &mut S, r| f(s, r));
    }
    let viewport = col()
        .key(viewport_key.clone())
        .role("listbox")
        .label(mode.list_label.clone())
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset({
            let (bar, feed) = (state.bar.watch(), state.feed.watch());
            move |p| {
                bar(p);
                feed(p);
            }
        })
        // Rows keep the field's keyboard when pressed.
        .preserve_focus_on_press(true)
        .child(list);
    let bar = state.bar.build::<S>(
        &format!("{}-scrollbar", cx.key),
        &viewport_key,
        BarLook::app(look),
    );
    state.bar.area(overlay(viewport, [bar]))
}

/// What a row reads, shared by the list's key and build closures.
struct Rows<S> {
    key: String,
    look: Look,
    look_key: u64,
    kind: ResultKind,
    get: fn(&S) -> &PaletteState,
    access: fn(&mut S) -> &mut PaletteState,
    thumbs: Option<Thumbs<S>>,
    middle_opens: bool,
}

impl<S: 'static> Rows<S> {
    fn row(&self, s: &S, i: usize) -> El {
        let state = (self.get)(s);
        let item = &state.items()[i];
        let active = state.highlighted() == Some(i);
        let thumb = self
            .thumbs
            .and_then(|(store, step)| Some((store(s), step, item.thumb?)))
            .filter(|(store, _, _)| store.enabled() && item.glyph.is_none());
        let mut h = DefaultHasher::new();
        hash_item(item, &mut h);
        active.hash(&mut h);
        self.look_key.hash(&mut h);
        if let Some((store, step, key)) = thumb {
            store.version(key).hash(&mut h);
            step.hash(&mut h);
        }
        // The memo follows the result, not its place, so a row a batch moves isn't built again.
        let memo = format!("{}-result-{}", self.key, item.id);
        rune::memo::memo_with_hash(memo, h.finish(), || match item.kind {
            RowKind::Heading { progress } => heading_row(self, item, progress),
            RowKind::Note => note_row(self, item),
            RowKind::Result | RowKind::Action => {
                let pic = thumb.map(|(store, _, key)| store.thumb(key));
                result_row(self, item, active, pic.as_ref(), &state.handler)
            }
        })
    }
}

type RowPress<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
type RowMenu<S> = Rc<dyn Fn(&mut S, PointerPress, &mut Tx)>;

struct RowActions<S> {
    press: RowPress<S>,
    middle: RowPress<S>,
    menu: RowMenu<S>,
}

fn row_actions<S: 'static>(
    rows: &Rows<S>,
    id: &str,
    handler: &super::state::HandlerSlot,
) -> RowActions<S> {
    let access = rows.access;
    let middle_opens = rows.middle_opens;
    let press = {
        let (slot, open_id) = (handler.clone(), id.to_owned());
        Rc::new(move |s: &mut S, tx: &mut Tx| {
            let polled = access(s).choose(&open_id, false, Via::Click, tx);
            if let Some(emit) = slot.get::<Emit<S>>() {
                route(&emit, s, polled, tx);
            }
        })
    };
    let middle = {
        let (slot, open_id) = (handler.clone(), id.to_owned());
        Rc::new(move |s: &mut S, tx: &mut Tx| {
            if !middle_opens {
                return;
            }
            let polled = access(s).choose(&open_id, true, Via::Middle, tx);
            if let Some(emit) = slot.get::<Emit<S>>() {
                route(&emit, s, polled, tx);
            }
        })
    };
    let menu = {
        let (slot, menu_id) = (handler.clone(), id.to_owned());
        Rc::new(move |s: &mut S, p: PointerPress, tx: &mut Tx| {
            let polled = access(s).menu(&menu_id, Point::new(p.x, p.y));
            if let Some(emit) = slot.get::<Emit<S>>() {
                route(&emit, s, polled, tx);
            }
        })
    };
    RowActions {
        press,
        middle,
        menu,
    }
}

fn row_content<S>(
    rows: &Rows<S>,
    item: &PaletteItem,
    active: bool,
    thumb: Option<&crate::thumbnails::Thumb>,
) -> El {
    let look = &rows.look;
    let k = &look.kit;
    let fallback = match (rows.kind, item.icon) {
        (ResultKind::Folders, IconName::File) => IconName::Folder,
        (_, name) => name,
    };
    let kind = if rows.kind == ResultKind::Folders || fallback == IconName::Folder {
        EntryKind::Folder
    } else {
        EntryKind::File
    };
    let icon_key = item
        .icon_key
        .as_deref()
        .filter(|key| look.icon_named(key).is_some())
        .unwrap_or_else(|| fallback.id());
    let entry = Entry::new(EntryId::new(0), &item.label, kind, icon_key)
        .maybe_glyph(item.glyph.as_ref().map(OwnedGlyph::as_glyph))
        .maybe_color(item.color);
    let icon_el = entry_glyph(look, entry, look.icon_size.lg, k.c.icon_accent);
    let pic = match thumb {
        Some(t) => picture(t, icon_el, PALETTE_THUMB, PALETTE_THUMB),
        None => row()
            .w(PALETTE_THUMB)
            .h(PALETTE_THUMB)
            .center()
            .a11y_hidden()
            .child(icon_el),
    };
    let name_font = TextStyle {
        weight: k.ty.ui_medium.weight,
        ..k.ty.ui_compact
    };
    let name = MatchedText::new(item.label.clone(), item.matched.iter().cloned())
        .font(name_font)
        .color(k.c.text_base)
        .truncate(true)
        .build(k);
    let name = match &item.badge {
        Some(badge) => row()
            .w_full()
            .min_w(0.0)
            .gap(look.space.sm)
            .items_center()
            .child(name.shrink().min_w(0.0))
            .child(
                text(badge.clone())
                    .font(k.ty.small)
                    .color(k.c.text_accent)
                    .a11y_hidden(),
            ),
        None => name,
    };
    let path_color = if active {
        k.c.text_muted
    } else {
        k.c.text_weak
    };
    let path = MatchedText::new(item.detail.clone(), item.detail_matched.iter().cloned())
        .font(k.ty.small)
        .color(path_color)
        .build(k)
        .truncate_middle();
    let mut content = row()
        .w_full()
        .h(look.row.palette - PALETTE_RULE)
        .px(PAD_X)
        .gap(ROW_GAP)
        .items_center()
        .child(pic)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(PALETTE_LINE_GAP)
                .child(name)
                .child(path),
        );
    if active {
        let selected = TableStyle::from_kit(k).selected;
        content = content.fill(selected).outline(1.0, -1.0, k.c.border_focus);
    }
    content
}

fn result_row<S: 'static>(
    rows: &Rows<S>,
    item: &PaletteItem,
    active: bool,
    thumb: Option<&crate::thumbnails::Thumb>,
    handler: &super::state::HandlerSlot,
) -> El {
    #[cfg(test)]
    super::tests::ROW_BUILDS.with(|n| n.set(n.get() + 1));
    let look = &rows.look;
    let k = &look.kit;
    let actions = row_actions(rows, &item.id, handler);
    let (press_box, press_opt) = (actions.press.clone(), actions.press);
    let menu_box = actions.menu;
    let middle = actions.middle;
    let pressable = col()
        .key(format!("result-{}", escape(&item.id)))
        // A layout box to assistive technology: the option around it is the row.
        .role("none")
        .w_full()
        .h_full()
        .hover(k.c.hover)
        .preserve_focus_on_press(true)
        .on_background_press_tx(move |s, tx| press_box(s, tx))
        .on_middle_press(move |s, tx| middle(s, tx))
        .on_secondary_press(move |s, p, tx| menu_box(s, p, tx))
        .child(row_content(rows, item, active, thumb))
        .child(rule(k.c.border_muted));
    col()
        .role("option")
        .label(row_name(item))
        .focus_selected(active)
        .w_full()
        .h(look.row.palette)
        .preserve_focus_on_press(true)
        // Secondary press stays on the inner pointer box so `active_descendant` does not steal
        // `Menu` / `Shift+F10` from the focused search field's text-editing menu.
        .on_press_tx(move |s, tx| press_opt(s, tx))
        .child(pressable)
}

/// A row's accessible name, unless it sets its own: a result's detail (Strata names a result by
/// its full path), or the label then the detail of any other row.
fn row_name(item: &PaletteItem) -> String {
    if let Some(name) = &item.access {
        return name.clone();
    }
    match item.kind {
        RowKind::Result => item.detail.clone(),
        _ if item.detail.is_empty() => item.label.clone(),
        _ => format!("{}, {}", item.label, item.detail),
    }
}

/// A group's heading: its label, its detail at the end, and its progress track while it fills.
/// An option that can't be chosen, so assistive technology reads it in the list's order.
fn heading_row<S>(rows: &Rows<S>, item: &PaletteItem, progress: Option<f32>) -> El {
    let look = &rows.look;
    let k = &look.kit;
    let label_font = TextStyle {
        weight: k.ty.ui_medium.weight,
        ..k.ty.small
    };
    let line = row()
        .w_full()
        .min_w(0.0)
        .grow(1.0)
        .px(PAD_X)
        .gap(look.space.sm)
        .items_center()
        .child(
            text(item.label.clone())
                .font(label_font)
                .color(k.c.text_muted)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(el().grow(1.0))
        .child(
            text(item.detail.clone())
                .font(k.ty.small)
                .color(k.c.text_weak)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    let track = match progress {
        Some(done) => {
            let done = if done.is_finite() {
                done.clamp(0.0, 1.0)
            } else {
                0.0
            };
            row()
                .key(format!("{}-progress-{}", rows.key, escape(&item.id)))
                .w_full()
                .h(TRACK)
                .fill(k.c.border_muted)
                .child(el().h_full().grow(done).fill(k.c.icon_accent))
                .child(el().h_full().grow(1.0 - done))
        }
        None => el().w_full().h(TRACK),
    };
    col()
        .role("option")
        .label(row_name(item))
        .disabled(true)
        .w_full()
        .h(HEADING_HEIGHT)
        .fill(k.c.surface_weak)
        .child(line)
        .child(track)
}

/// A line that only informs: a result's look, with nothing to press.
fn note_row<S>(rows: &Rows<S>, item: &PaletteItem) -> El {
    let k = &rows.look.kit;
    col()
        .role("option")
        .label(row_name(item))
        .disabled(true)
        .w_full()
        .h(rows.look.row.palette)
        .child(row_content(rows, item, false, None))
        .child(rule(k.c.border_muted))
}

fn escape(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for c in id.chars() {
        match c {
            '%' => out.push_str("%25"),
            '/' => out.push_str("%2F"),
            c => out.push(c),
        }
    }
    out
}

/// The footer: the key hints, then the partial-results notice at its end.
fn footer<S: 'static>(cx: &Ctx<S>, look: &Look, state: &PaletteState, mode: &PaletteMode) -> El {
    let k = &look.kit;
    let mut hints = row()
        .key(format!("{}-footer", cx.key))
        .w_full()
        .min_h(FOOTER_HEIGHT)
        .px(PAD_X)
        .py(look.space.sm)
        .gaps(look.space.sm, FOOTER_GAP)
        .items_center()
        .flex_wrap()
        .fill(k.c.surface_weak);
    for hint in &mode.hints {
        // Under flex-wrap, each hint wraps onto its own line at natural width before shrinking;
        // `.shrink()` only caps a single hint wider than the entire footer row.
        let mut h = row().gap(HINT_GAP).items_center().min_w(0.0).shrink();
        if let Some(name) = hint.icon {
            h = h.child(
                icon(look.icon(name), HINT_ICON)
                    .color(k.c.icon_accent)
                    .a11y_hidden(),
            );
        }
        hints = hints.child(
            h.child(
                text(hint.text.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .truncate(),
            ),
        );
    }
    if let Some(causes) = state.partial() {
        hints = hints.child(el().grow(1.0)).child(
            row()
                .key(format!("{}-partial", cx.key))
                .role("note")
                .label(mode.partial.clone())
                .description(causes.to_owned())
                .gap(HINT_GAP)
                .items_center()
                .min_w(0.0)
                .shrink()
                .child(
                    icon(look.icon(IconName::Warning), HINT_ICON + 1.0)
                        .color(k.c.text_accent)
                        .a11y_hidden(),
                )
                .child(
                    text(mode.partial.clone())
                        .font(k.ty.small)
                        .color(k.c.text_accent)
                        .truncate()
                        .a11y_hidden(),
                ),
        );
    }
    col().w_full().child(rule(k.c.border_base)).child(hints)
}

/// Everything in a result item that affects its rendered row, as memo hash input.
fn hash_item(item: &PaletteItem, h: &mut impl Hasher) {
    item.id.hash(h);
    item.label.hash(h);
    item.matched.hash(h);
    item.detail.hash(h);
    item.detail_matched.hash(h);
    item.icon.hash(h);
    item.icon_key.hash(h);
    item.glyph.hash(h);
    item.color
        .map(|c| [c.r, c.g, c.b, c.a].map(f32::to_bits))
        .hash(h);
    item.thumb.hash(h);
    item.badge.hash(h);
    item.access.hash(h);
    item.path.hash(h);
    match item.kind {
        RowKind::Heading { progress } => (2u8, progress.map(f32::to_bits)).hash(h),
        kind => (kind == RowKind::Action, kind == RowKind::Note).hash(h),
    }
}

/// Everything in the look a row reads, as a memo version.
fn look_key(look: &Look) -> u64 {
    let mut h = DefaultHasher::new();
    look.kit.c.hash(&mut h);
    look.kit.ty.hash(&mut h);
    look.space.hash(&mut h);
    look.icon_size.hash(&mut h);
    look.row.hash(&mut h);
    look.icons.name.hash(&mut h);
    (look.icons.icon as usize).hash(&mut h);
    (look.icons.named as usize).hash(&mut h);
    h.finish()
}
