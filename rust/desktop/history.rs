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

    /// Forgets places in this direction that can't be opened any more, such as a deleted
    /// server, so one of them doesn't block every step behind it.
    pub fn skip(&mut self, back: bool, open: impl Fn(&Place) -> bool) {
        let steps = if back {
            &mut self.back
        } else {
            &mut self.forward
        };
        while steps
            .last()
            .is_some_and(|place| self.current.as_ref() == Some(place) || !open(place))
        {
            steps.pop();
        }
    }

    pub fn peek(&self, back: bool) -> Option<&Place> {
        if back {
            self.back.last()
        } else {
            self.forward.last()
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn cancelled_server_switch_keeps_the_history_step_available() {
        let mut history = History::default();
        let a = Place {
            page: Page::Server,
            server: Some("a".into()),
            tab: Tab::Files,
        };
        let b = Place {
            page: Page::Server,
            server: Some("b".into()),
            tab: Tab::Overview,
        };
        history.visit(a.clone());
        history.visit(b.clone());

        assert!(history.peek(true) == Some(&a));
        assert!(history.current.as_ref() == Some(&b));
        assert!(history.peek(false).is_none());
        assert!(history.peek(true) == Some(&a));

        assert!(history.step(true) == Some(a));
        assert!(history.peek(false) == Some(&b));
    }

    #[::core::prelude::v1::test]
    fn going_back_skips_a_deleted_server() {
        let place = |page, server: Option<&str>| Place {
            page,
            server: server.map(str::to_owned),
            tab: Tab::Overview,
        };
        let home = place(Page::Dashboard, None);
        let list = place(Page::Servers, None);
        let mut history = History::default();
        history.visit(home.clone());
        history.visit(list.clone());
        history.visit(place(Page::Server, Some("gone")));
        history.visit(list);

        history.skip(true, |place| place.server.as_deref() != Some("gone"));
        assert!(history.peek(true) == Some(&home));
    }
}
