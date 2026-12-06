// SPDX-License-Identifier: MIT

use super::data::{Answer, PaletteItem, PaletteQuery, RowKind};
use super::mode::PaletteMode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// An empty query in a mode that lists nothing for it: the mode's idle text.
    Idle(String),
    /// A query with nothing to show yet: "Searching…".
    Loading(String),
    /// Results show.
    Results,
    /// A finished query found nothing: the mode's no-results text.
    NoResults(String),
    /// The host failed this query ([`super::PaletteState::fail`]).
    Error(String),
    Unavailable(String),
}

impl Phase {
    /// The words the status shows, or `None` while results show.
    pub fn text(&self) -> Option<&str> {
        match self {
            Phase::Idle(t)
            | Phase::Loading(t)
            | Phase::NoResults(t)
            | Phase::Error(t)
            | Phase::Unavailable(t) => Some(t),
            Phase::Results => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Follow {
    /// Nothing to do: no list was showing, or nothing moved.
    Stay,
    /// A new query: back to the top, where its highlighted first result is.
    Top,
    Keep,
    Reveal(usize),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    generation: u64,
    /// The current generation's text.
    asked: String,
    /// The current generation has had an answer.
    answered: bool,
    /// The current generation's last answer was its last.
    done: bool,
    shown: Vec<PaletteItem>,
    /// The (trimmed) text the shown results answer.
    shown_text: Option<String>,
    highlighted: Option<usize>,
    navigated: bool,
    partial: Option<String>,
    error: Option<String>,
    unavailable: Option<String>,
    /// A non-empty query has been asked since the palette opened: idle text says so.
    typed: bool,
    announced: Option<usize>,
}

impl Model {
    pub fn reset(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn shown(&self) -> &[PaletteItem] {
        &self.shown
    }

    pub fn update_items(&mut self, mut f: impl FnMut(usize, &mut PaletteItem)) -> bool {
        let mut changed = false;
        for (index, item) in self.shown.iter_mut().enumerate() {
            let before = item.clone();
            f(index, item);
            if *item != before {
                changed = true;
            }
        }
        changed
    }

    /// The user moved the highlight since the query was asked.
    pub fn navigated(&self) -> bool {
        self.navigated
    }

    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted.filter(|&i| i < self.shown.len())
    }

    pub fn set_highlighted(&mut self, i: Option<usize>) {
        self.highlighted = i.filter(|&i| selectable(&self.shown, i));
    }

    pub fn partial(&self) -> Option<&str> {
        self.partial.as_deref()
    }

    pub fn announced(&self) -> Option<usize> {
        self.announced
    }

    /// Whether the list shown answers the query asked, not the one before it.
    pub(crate) fn answered(&self) -> bool {
        self.answered
    }

    /// Whether the current query is still running: the spinner.
    pub fn busy(&self) -> bool {
        !self.done && self.error.is_none() && self.unavailable.is_none()
    }

    fn idle(text: &str, mode: &PaletteMode) -> bool {
        mode.idle.is_some() && text.trim().is_empty()
    }

    pub fn request(&mut self, text: &str, mode: &PaletteMode) -> PaletteQuery {
        self.generation = self.generation.wrapping_add(1);
        text.clone_into(&mut self.asked);
        self.answered = false;
        self.done = false;
        self.error = None;
        self.navigated = false;
        self.announced = None;
        if text.trim().is_empty() {
            if Self::idle(text, mode) {
                self.clear();
            }
        } else {
            self.typed = true;
        }
        PaletteQuery {
            generation: self.generation,
            text: text.to_owned(),
        }
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.shown_text = None;
        self.highlighted = None;
        self.partial = None;
    }

    pub fn arrive(&mut self, answer: Answer, mode: &PaletteMode) -> Option<Follow> {
        if answer.generation != self.generation || self.unavailable.is_some() {
            return None;
        }
        self.answered = true;
        self.done = answer.done;
        self.error = None;
        if Self::idle(&self.asked, mode) {
            return Some(Follow::Stay);
        }
        let had_list = !self.shown.is_empty();
        let old_highlight = self.highlighted();
        let trimmed = self.asked.trim().to_owned();
        let query_changed = self.shown_text.as_deref() != Some(trimmed.as_str());
        let highlight = if query_changed {
            nearest(&answer.items, 0)
        } else {
            let by_id = self
                .highlighted()
                .and_then(|i| self.shown.get(i))
                .and_then(|old| answer.items.iter().position(|it| it.id == old.id))
                .filter(|&i| selectable(&answer.items, i));
            by_id.or_else(|| nearest(&answer.items, self.highlighted.unwrap_or(0)))
        };
        let changed = self.shown != answer.items || query_changed;
        let n = answer.items.len();
        // Assistive technology hears how many results there are, not rows around them.
        let results = answer
            .items
            .iter()
            .filter(|item| item.kind == RowKind::Result);
        let found = results.count();
        self.shown = answer.items;
        self.shown_text = Some(trimmed);
        self.highlighted = highlight;
        self.partial = answer.partial;
        if answer.done || (self.announced.is_none() && found > 0) {
            self.announced = Some(found);
        }
        // A list that wasn't showing mounts afresh, at its top.
        let follow = if !had_list || n == 0 {
            Follow::Stay
        } else if query_changed {
            Follow::Top
        } else if !self.navigated {
            if changed { Follow::Keep } else { Follow::Stay }
        } else {
            match highlight {
                Some(i) if Some(i) != old_highlight || changed => Follow::Reveal(i),
                _ => Follow::Stay,
            }
        };
        Some(follow)
    }

    /// The host failed the current query.
    pub fn fail(&mut self, generation: u64, message: String) -> bool {
        if generation != self.generation || self.unavailable.is_some() {
            return false;
        }
        self.clear();
        self.answered = true;
        self.done = true;
        self.error = Some(message);
        true
    }

    /// Nothing can be searched until the palette closes.
    pub fn unavailable(&mut self, message: String) {
        self.clear();
        self.done = true;
        self.unavailable = Some(message);
    }

    pub fn step(&mut self, delta: i32) -> bool {
        let n = self.shown.len();
        if n == 0 {
            return false;
        }
        self.navigated = true;
        let next = match self.highlighted() {
            // The next row the highlight can rest on that way, or none: it stays.
            Some(i) => {
                let target = (i as i64 + i64::from(delta)).clamp(0, n as i64 - 1) as usize;
                let toward = |j: &usize| selectable(&self.shown, *j);
                let found = if delta < 0 {
                    (target..i)
                        .rev()
                        .find(toward)
                        .or_else(|| (0..target).rev().find(toward))
                } else {
                    (i + 1..=target)
                        .find(toward)
                        .or_else(|| (target + 1..n).find(toward))
                };
                Some(found.unwrap_or(i))
            }
            None => nearest(&self.shown, 0),
        };
        self.highlighted = next;
        next.is_some()
    }

    /// Highlights the result `id` (a right-click on its row).
    /// The user chose result `id` (a right-click): it keeps the highlight as answers arrive,
    /// as a row reached with the keys does.
    pub fn highlight_id(&mut self, id: &str) -> Option<usize> {
        let i = self.shown.iter().position(|it| it.id == id)?;
        if !selectable(&self.shown, i) {
            return None;
        }
        self.highlighted = Some(i);
        self.navigated = true;
        Some(i)
    }

    pub fn phase(&self, mode: &PaletteMode) -> Phase {
        if let Some(m) = &self.unavailable {
            return Phase::Unavailable(m.clone());
        }
        if let Some(e) = &self.error {
            return Phase::Error(e.clone());
        }
        if let Some(idle) = mode.idle.as_ref().filter(|_| Self::idle(&self.asked, mode)) {
            let t = if self.typed {
                &idle.cleared
            } else {
                &idle.first
            };
            return Phase::Idle(t.clone());
        }
        if !self.shown.is_empty() {
            return Phase::Results;
        }
        if !self.answered || !self.done {
            return Phase::Loading(mode.searching.clone());
        }
        if self.asked.trim().is_empty() {
            Phase::NoResults(mode.no_results_empty.clone())
        } else {
            Phase::NoResults(mode.no_results.clone())
        }
    }
}

/// Whether the highlight can rest on row `i` of `items`.
fn selectable(items: &[PaletteItem], i: usize) -> bool {
    items.get(i).is_some_and(|item| item.kind.selectable())
}

/// The row nearest `i` the highlight can rest on, looking down first.
fn nearest(items: &[PaletteItem], i: usize) -> Option<usize> {
    let i = i.min(items.len().saturating_sub(1));
    (i..items.len())
        .find(|&j| selectable(items, j))
        .or_else(|| (0..i).rev().find(|&j| selectable(items, j)))
}
