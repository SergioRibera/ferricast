//! The reception editor: every element of the reception screen moved,
//! restyled, added or removed in place, on the screen itself.
//!
//! [`EditorState`] holds the layouts being edited; [`Editor`] draws the
//! guides, the outlines, the toolbar and the inspector over the screen.

mod chrome;
mod fonts;
mod inspector;
mod overlay;
mod snap;

use freya::prelude::{Key, NamedKey};

use crate::config::Reception;
use crate::config::Waiting;
use crate::config::layout::{self, Align, Anchor, Layout, Placement, remember_colour};
use crate::theme::Rgba;

pub use overlay::{Editor, Inputs};

/// How many steps Ctrl+Z can go back.
const HISTORY: usize = 100;

/// Both layouts and the recent colours, as edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub gallery: Layout,
    pub clock: Layout,
    pub recent: Vec<Rgba>,
}

impl Draft {
    #[must_use]
    pub fn of(reception: &Reception) -> Self {
        Self {
            gallery: reception.gallery_layout.clone(),
            clock: reception.clock_layout.clone(),
            recent: reception.recent_colours.clone(),
        }
    }

    #[must_use]
    pub const fn layout(&self, mode: Waiting) -> &Layout {
        match mode {
            Waiting::Gallery => &self.gallery,
            Waiting::Clock => &self.clock,
        }
    }

    const fn layout_mut(&mut self, mode: Waiting) -> &mut Layout {
        match mode {
            Waiting::Gallery => &mut self.gallery,
            Waiting::Clock => &mut self.clock,
        }
    }
}

/// A floating panel of the editor that is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Popover {
    #[default]
    None,
    Add,
    Font,
    Weight,
    Time,
    Date,
    Colour,
}

/// How the editor should open: which layout, which element selected and
/// which panel open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub mode: Option<Waiting>,
    pub selected: Option<u32>,
    pub popover: Popover,
}

/// An element the Add menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewElement {
    Text,
    Time,
    Date,
    Name,
    Status,
    Credit,
}

impl NewElement {
    pub const ALL: [Self; 6] = [
        Self::Text,
        Self::Time,
        Self::Date,
        Self::Name,
        Self::Status,
        Self::Credit,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Time => "Time",
            Self::Date => "Date",
            Self::Name => "This computer's name",
            Self::Status => "Ready to cast",
            Self::Credit => "Photo credit",
        }
    }

    /// What the menu shows on the right: a token, or a hint.
    #[must_use]
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Text => "Your own words",
            Self::Time => "{time}",
            Self::Date => "{date}",
            Self::Name => "{name}",
            Self::Status => "{status}",
            Self::Credit => "{credit}",
        }
    }

    const fn content(self) -> &'static str {
        match self {
            Self::Text => "Your own words",
            other => other.hint(),
        }
    }

    const fn size(self) -> f32 {
        match self {
            Self::Text | Self::Name => 36.,
            Self::Time => 40.,
            Self::Date | Self::Status => 18.,
            Self::Credit => 16.,
        }
    }
}

/// What a key did in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// The editor used it.
    Handled,
    /// Leave the editor, keeping the edits.
    Done,
    /// Not the editor's: the screen may use it.
    Pass,
}

/// The editor while it is open.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorState {
    /// Which layout is edited and shown.
    pub mode: Waiting,
    pub draft: Draft,
    pub selected: Option<u32>,
    pub snap: bool,
    pub popover: Popover,
    history: Vec<Draft>,
}

impl EditorState {
    /// Edit `reception`'s layouts, starting as `request` asks.
    #[must_use]
    pub fn open(reception: &Reception, request: Request) -> Self {
        let draft = Draft::of(reception);
        let mode = request.mode.unwrap_or(reception.waiting);
        let selected = request
            .selected
            .filter(|id| draft.layout(mode).get(*id).is_some());
        Self {
            mode,
            draft,
            selected,
            snap: true,
            popover: request.popover,
            history: Vec::new(),
        }
    }

    /// The layout being edited.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        self.draft.layout(self.mode)
    }

    /// The selected element.
    #[must_use]
    pub fn element(&self) -> Option<&layout::Element> {
        self.selected.and_then(|id| self.layout().get(id))
    }

    /// Change the draft, so Ctrl+Z can take it back.
    pub fn change(&mut self, change: impl FnOnce(&mut Draft)) {
        let before = self.draft.clone();
        change(&mut self.draft);
        if self.draft != before {
            self.history.push(before);
            if self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
    }

    /// Remember the draft as it is, before a change made in steps (a drag).
    pub fn checkpoint(&mut self) {
        self.history.push(self.draft.clone());
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }

    /// Change the selected element in place, without a history step.
    pub fn tweak(&mut self, change: impl FnOnce(&mut layout::Element)) {
        let mode = self.mode;
        if let Some(id) = self.selected
            && let Some(element) = self.draft.layout_mut(mode).get_mut(id)
        {
            change(element);
        }
    }

    /// Change the selected element.
    pub fn change_selected(&mut self, change: impl FnOnce(&mut layout::Element)) {
        let (mode, Some(id)) = (self.mode, self.selected) else {
            return;
        };
        self.change(|draft| {
            if let Some(element) = draft.layout_mut(mode).get_mut(id) {
                change(element);
            }
        });
    }

    /// Select `id` (or nothing), closing any panel.
    pub fn select(&mut self, id: Option<u32>) {
        if self.selected != id {
            self.set_popover(Popover::None);
        }
        self.selected = id;
    }

    /// Open `popover` (or close them all). Closing the colour picker
    /// remembers the colour it left.
    pub fn set_popover(&mut self, popover: Popover) {
        if self.popover == Popover::Colour
            && popover != Popover::Colour
            && let Some(colour) = self.element().map(|e| e.colour)
        {
            remember_colour(&mut self.draft.recent, colour);
        }
        self.popover = popover;
    }

    /// Show and edit the other layout.
    pub fn switch(&mut self, mode: Waiting) {
        if self.mode != mode {
            self.select(None);
            self.mode = mode;
        }
    }

    /// Add `kind` centred in the safe area and select it.
    pub fn add(&mut self, kind: NewElement) {
        let mode = self.mode;
        let id = self.layout().next_id();
        self.change(|draft| {
            draft.layout_mut(mode).elements.push(layout::Element {
                id,
                content: kind.content().to_owned(),
                size: kind.size(),
                align: Align::Centre,
                placement: Placement {
                    anchor: Anchor::Centre,
                    x: 0.,
                    y: 0.,
                },
                ..layout::Element::default()
            });
        });
        self.popover = Popover::None;
        self.selected = Some(id);
    }

    /// Remove the selected element.
    pub fn remove_selected(&mut self) {
        let (mode, Some(id)) = (self.mode, self.selected) else {
            return;
        };
        self.change(|draft| draft.layout_mut(mode).elements.retain(|e| e.id != id));
        self.select(None);
    }

    /// Move the selected element by shares of the screen.
    pub fn nudge(&mut self, dx: f32, dy: f32) {
        self.change_selected(|e| {
            e.placement.x += dx;
            e.placement.y += dy;
        });
    }

    /// Put the edited layout back to how ferricast ships it.
    pub fn reset(&mut self) {
        let mode = self.mode;
        self.change(|draft| {
            *draft.layout_mut(mode) = match mode {
                Waiting::Gallery => Layout::gallery(),
                Waiting::Clock => Layout::clock(),
            };
        });
        self.select(None);
    }

    /// Take back the last change.
    pub fn undo(&mut self) {
        if let Some(previous) = self.history.pop() {
            self.draft = previous;
            if self.element().is_none() {
                self.select(None);
            }
        }
    }

    /// The draft to keep, with the open colour picker's colour remembered.
    #[must_use]
    pub fn finish(mut self) -> Draft {
        self.set_popover(Popover::None);
        self.draft
    }

    /// Handle a key; `typing` while a text field has the keyboard.
    pub fn on_key(&mut self, key: &Key, shift: bool, ctrl: bool, typing: bool) -> KeyOutcome {
        let step = if shift { 0.05 } else { 0.01 };
        match key {
            Key::Named(NamedKey::Escape) => {
                if self.popover != Popover::None {
                    self.set_popover(Popover::None);
                } else if self.selected.is_some() {
                    self.select(None);
                } else {
                    return KeyOutcome::Done;
                }
            }
            _ if typing => return KeyOutcome::Pass,
            Key::Character(c) if c.eq_ignore_ascii_case("z") && ctrl => self.undo(),
            Key::Character(c) if c.eq_ignore_ascii_case("e") && !ctrl => return KeyOutcome::Done,
            Key::Named(NamedKey::Delete | NamedKey::Backspace) => self.remove_selected(),
            Key::Named(NamedKey::ArrowLeft) => self.nudge(-step, 0.),
            Key::Named(NamedKey::ArrowRight) => self.nudge(step, 0.),
            Key::Named(NamedKey::ArrowUp) => self.nudge(0., -step),
            Key::Named(NamedKey::ArrowDown) => self.nudge(0., step),
            _ => return KeyOutcome::Pass,
        }
        KeyOutcome::Handled
    }
}

/// Keep `draft` as the reception screen's layouts.
pub fn save(draft: Draft) {
    crate::window::settings::edit_settings(move |s| {
        s.reception.gallery_layout = draft.gallery;
        s.reception.clock_layout = draft.clock;
        s.reception.recent_colours = draft.recent;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> EditorState {
        EditorState::open(&Reception::default(), Request::default())
    }

    #[test]
    fn added_elements_are_centred_selected_and_undoable() {
        let mut editor = editor();
        editor.add(NewElement::Time);
        let added = editor.element().expect("selected").clone();
        assert_eq!(added.id, 6);
        assert_eq!(added.content, "{time}");
        assert_eq!(added.placement.anchor, Anchor::Centre);
        assert_ne!(editor.draft, Draft::of(&Reception::default()));
        editor.undo();
        assert_eq!(editor.draft, Draft::of(&Reception::default()));
        assert_eq!(editor.element(), None);
    }

    #[test]
    fn keys_move_remove_and_leave() {
        let mut editor = editor();
        editor.select(Some(3));
        let x = editor.element().expect("name").placement.x;
        let right = Key::Named(NamedKey::ArrowRight);
        assert_eq!(
            editor.on_key(&right, true, false, false),
            KeyOutcome::Handled
        );
        let moved = editor.element().expect("name").placement.x;
        assert!((moved - x - 0.05).abs() < 1e-6);
        // A field with the keyboard keeps its arrows.
        assert_eq!(editor.on_key(&right, false, false, true), KeyOutcome::Pass);
        let delete = Key::Named(NamedKey::Delete);
        editor.on_key(&delete, false, false, false);
        assert!(editor.layout().get(3).is_none());
        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(
            editor.on_key(&escape, false, false, false),
            KeyOutcome::Done
        );
        let z = Key::Character("z".into());
        editor.on_key(&z, false, true, false);
        assert!(editor.layout().get(3).is_some());
    }

    #[test]
    fn closing_the_colour_picker_remembers_the_colour() {
        let mut editor = editor();
        editor.select(Some(1));
        editor.set_popover(Popover::Colour);
        let red = Rgba::new(255, 0, 0, 255);
        editor.tweak(|e| e.colour = red);
        let draft = editor.finish();
        assert_eq!(draft.recent[0], red);
    }

    #[test]
    fn reset_restores_the_shipped_layout_of_the_shown_mode() {
        let mut editor = editor();
        editor.switch(Waiting::Clock);
        editor.select(Some(1));
        editor.remove_selected();
        assert_eq!(editor.layout().elements.len(), 2);
        editor.reset();
        assert_eq!(*editor.layout(), Layout::clock());
        assert_eq!(editor.draft.gallery, Layout::gallery());
    }
}
