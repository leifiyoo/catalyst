//! Back and forward through pages, for the mouse's side buttons, like a browser.

use super::{Page, Tab};

/// Enough to get back to a page: which one, and for a server which one and which tab.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub page: Page,
    pub server: Option<String>,
    pub tab: Tab,
}

/// Steps kept each way; older ones fall off so a long session stays small.
const LIMIT: usize = 50;

#[derive(Default)]
pub(super) struct History {
    back: Vec<Place>,
    forward: Vec<Place>,
    current: Option<Place>,
    /// Set while a back or forward step is being applied, so it isn't recorded as a visit.
    pub replaying: bool,
}

impl History {
    /// Records where the user is now. A new place clears the forward steps.
    pub fn visit(&mut self, place: Place) {
        if self.replaying {
            self.current = Some(place);
            return;
        }
        if self.current.as_ref() == Some(&place) {
            return;
        }
        if let Some(previous) = self.current.replace(place) {
            if self.back.len() == LIMIT {
                self.back.remove(0);
            }
            self.back.push(previous);
        }
        self.forward.clear();
    }

    /// The place one step back (or forward), moving the current place the other way.
    pub fn step(&mut self, back: bool) -> Option<Place> {
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let place = from.pop()?;
        if let Some(current) = self.current.take() {
            if to.len() == LIMIT {
                to.remove(0);
            }
            to.push(current);
        }
        self.current = Some(place.clone());
        Some(place)
    }
}
