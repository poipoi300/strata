// SPDX-License-Identifier: MIT

//! What the host hands the palette: results, the queries it answers, and its answers.

use std::ops::Range;

use rune::Color;
use strata_kit::icons::IconName;

use crate::contract::{OwnedGlyph, ThumbKey};

/// What a row is: a result to open, or one of the rows that group and explain results.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum RowKind {
    /// Enter or a click opens it, and the palette closes.
    #[default]
    Result,
    /// Enter or a click asks the host to act on it ([`super::PaletteIntent::Act`]); the palette
    /// stays open.
    Action,
    /// A group's heading, never highlighted: its label, its detail at the end, and how far the
    /// host has got filling the group (0 to 1), while it still is.
    Heading { progress: Option<f32> },
    /// A line that only informs: drawn as a result, never highlighted or opened.
    Note,
}

impl RowKind {
    /// Whether the highlight can rest on it.
    pub fn selectable(self) -> bool {
        matches!(self, RowKind::Result | RowKind::Action)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteItem {
    pub id: String,
    pub kind: RowKind,
    /// The first line: the name.
    pub label: String,
    /// Byte ranges of `label` the query matched, drawn in the accent.
    pub matched: Vec<Range<usize>>,
    pub detail: String,
    /// Byte ranges of `detail` the query matched.
    pub detail_matched: Vec<Range<usize>>,
    /// The row's icon, drawn under the thumbnail while one loads.
    pub icon: IconName,
    pub icon_key: Option<String>,
    /// A custom icon or emoji worn over `icon` / `icon_key`.
    pub glyph: Option<OwnedGlyph>,
    /// A custom colour worn over the default icon colour.
    pub color: Option<Color>,
    pub thumb: Option<ThumbKey>,
    /// Short words at the end of the first line, such as where in the file the result lies.
    pub badge: Option<String>,
    /// The row's accessible name when it isn't `detail`.
    pub access: Option<String>,
    /// Where the result lies, over its whole detail in the mode's detail pane.
    pub path: Option<String>,
}

impl PaletteItem {
    /// A result `id` showing `label` over `detail`, with a file icon.
    pub fn new(id: impl Into<String>, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: RowKind::Result,
            label: label.into(),
            matched: Vec::new(),
            detail: detail.into(),
            detail_matched: Vec::new(),
            icon: IconName::File,
            icon_key: None,
            glyph: None,
            color: None,
            thumb: None,
            badge: None,
            access: None,
            path: None,
        }
    }

    /// A group's heading `id`, reading `label` with `detail` at its end.
    pub fn heading(
        id: impl Into<String>,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self::new(id, label, detail).kind(RowKind::Heading { progress: None })
    }

    /// The same row, of `kind`.
    pub fn kind(mut self, kind: RowKind) -> Self {
        self.kind = kind;
        self
    }

    /// The same result with `ranges` of its label matched.
    pub fn matched(mut self, ranges: impl IntoIterator<Item = Range<usize>>) -> Self {
        self.matched = ranges.into_iter().collect();
        self
    }

    /// The same result with `ranges` of its detail matched.
    pub fn detail_matched(mut self, ranges: impl IntoIterator<Item = Range<usize>>) -> Self {
        self.detail_matched = ranges.into_iter().collect();
        self
    }

    /// The same result with `icon`.
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = icon;
        self
    }

    /// The same result with catalog icon key `key`.
    pub fn icon_key(mut self, key: impl Into<String>) -> Self {
        self.icon_key = Some(key.into());
        self
    }

    /// The same result wearing custom `glyph`.
    pub fn glyph(mut self, glyph: OwnedGlyph) -> Self {
        self.glyph = Some(glyph);
        self
    }

    /// The same result wearing `glyph` when `Some`.
    pub fn maybe_glyph(mut self, glyph: Option<OwnedGlyph>) -> Self {
        self.glyph = glyph;
        self
    }

    /// The same result coloured `color`.
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// The same result coloured `color` when `Some`.
    pub fn maybe_color(mut self, color: Option<Color>) -> Self {
        self.color = color;
        self
    }

    /// The same result with thumbnail key `key`.
    pub fn thumb(mut self, key: ThumbKey) -> Self {
        self.thumb = Some(key);
        self
    }

    /// The same result with `badge` after its label.
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    /// The same result, lying at `path`.
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// The same result named `name` to assistive technology instead of by its detail.
    pub fn access(mut self, name: impl Into<String>) -> Self {
        self.access = Some(name.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteQuery {
    /// Answer with this generation; an answer for any other is dropped.
    pub generation: u64,
    /// The field's text when it asked, untrimmed.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The query's generation.
    pub generation: u64,
    /// Every result so far, best first: each batch replaces the last.
    pub items: Vec<PaletteItem>,
    pub done: bool,
    pub partial: Option<String>,
}

impl Answer {
    /// A batch of `items` for `generation`, with more to come.
    pub fn new(generation: u64, items: Vec<PaletteItem>) -> Self {
        Self {
            generation,
            items,
            done: false,
            partial: None,
        }
    }

    /// The same batch, the last for its query.
    pub fn done(mut self) -> Self {
        self.done = true;
        self
    }

    /// The same batch, partial for `causes`.
    pub fn partial(mut self, causes: impl Into<String>) -> Self {
        self.partial = Some(causes.into());
        self
    }
}
