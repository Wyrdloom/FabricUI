//! Signals that wait for the area's state (`FabricArea`'s `when_free` and `drain`): a GTK signal
//! can come while a frame holds the state (the app's closure moving GTK's focus, sending the area
//! an event or drawing it), and taking the state then would panic in a GTK handler, which aborts.
//! What comes then waits, and goes on in the order it came once the state is let go. No GTK here,
//! so the order is checked without it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// What `Waiting::offer` says to do with a signal's handling.
#[derive(Debug, PartialEq)]
pub(crate) enum Offer<T> {
    /// Run it now.
    Now(T),
    /// It waits; `ask_drain`: ask for an idle callback to `drain` (none is asked for yet).
    Waits { ask_drain: bool },
}

/// Signals' handling waiting for the state, in the order they came.
pub(crate) struct Waiting<T> {
    later: RefCell<VecDeque<T>>,
    /// `later` is being handled.
    draining: Cell<bool>,
    /// An idle callback is asked for to handle `later`.
    drain_asked: Cell<bool>,
}

impl<T> Default for Waiting<T> {
    fn default() -> Waiting<T> {
        Waiting { later: RefCell::default(), draining: Cell::new(false), drain_asked: Cell::new(false) }
    }
}

#[cfg_attr(not(all(target_os = "linux", feature = "gtk")), allow(dead_code))]
impl<T> Waiting<T> {
    /// A signal's handling `item` came, the state `held` or not: run now when nothing holds it and
    /// nothing that came before waits, else after what came before. While what waited is handled,
    /// a signal one of them sets off is part of it: run now.
    pub fn offer(&self, held: bool, item: T) -> Offer<T> {
        let behind = !self.draining.get() && !self.later.borrow().is_empty();
        if !held && !behind {
            return Offer::Now(item);
        }
        self.later.borrow_mut().push_back(item);
        Offer::Waits { ask_drain: !self.drain_asked.replace(true) }
    }

    /// The idle callback asked for came.
    pub fn drain_came(&self) {
        self.drain_asked.set(false);
    }

    /// Runs what waits, in order, while the state is free (`free`). Those left (the state held
    /// again, by a dialog's loop run from the app's closure) wait for the end of the frame holding
    /// it. A drain inside one (`run` draining again) does nothing.
    pub fn drain(&self, free: impl Fn() -> bool, mut run: impl FnMut(T)) {
        if self.draining.replace(true) {
            return;
        }
        while free() {
            let Some(item) = self.later.borrow_mut().pop_front() else { break };
            run(item);
        }
        self.draining.set(false);
    }

    /// Whether anything waits.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.later.borrow().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// The area: its state held while a frame runs, and what was handled, in order.
    #[derive(Default)]
    struct Area {
        held: Cell<bool>,
        waiting: Waiting<&'static str>,
        handled: RefCell<Vec<&'static str>>,
        drains_asked: Cell<u32>,
        /// Handling this one sends another signal, as an app's focus change does.
        sets_off: RefCell<Option<(&'static str, &'static str)>>,
    }

    impl Area {
        fn signal(self: &Rc<Self>, what: &'static str) {
            match self.waiting.offer(self.held.get(), what) {
                Offer::Now(what) => self.handle(what),
                Offer::Waits { ask_drain } => self.drains_asked.set(self.drains_asked.get() + u32::from(ask_drain)),
            }
        }

        fn handle(self: &Rc<Self>, what: &'static str) {
            self.handled.borrow_mut().push(what);
            let next = self.sets_off.borrow().filter(|(by, _)| *by == what).map(|(_, next)| next);
            if let Some(next) = next {
                self.signal(next);
            }
        }

        /// The frame ends (or the idle callback comes): what waited goes on.
        fn drain(self: &Rc<Self>) {
            let me = self.clone();
            self.waiting.drain(|| !self.held.get(), move |what| me.handle(what));
        }
    }

    /// Signals that come while a frame runs wait for it, and then go on in the order they came,
    /// with one idle callback asked for however many wait.
    #[test]
    fn signals_that_come_while_a_frame_runs_wait_for_it_and_go_on_in_order() {
        let area = Rc::new(Area::default());
        area.signal("before");
        assert_eq!(*area.handled.borrow(), ["before"], "nothing held: handled at once");
        area.held.set(true);
        for what in ["focus out", "focus in", "key a", "draw"] {
            area.signal(what);
        }
        assert_eq!(*area.handled.borrow(), ["before"], "none taken while the frame runs");
        assert_eq!(area.drains_asked.get(), 1, "one idle callback asked for");
        area.held.set(false);
        area.drain();
        assert_eq!(*area.handled.borrow(), ["before", "focus out", "focus in", "key a", "draw"]);
        assert!(area.waiting.is_empty());
    }

    /// A signal that comes with the state free while others still wait goes behind them, not
    /// before.
    #[test]
    fn a_signal_never_goes_ahead_of_those_waiting() {
        let area = Rc::new(Area::default());
        area.held.set(true);
        area.signal("first");
        area.held.set(false);
        area.signal("second");
        assert!(area.handled.borrow().is_empty(), "waits behind the first");
        area.drain();
        assert_eq!(*area.handled.borrow(), ["first", "second"]);
    }

    /// What a waiting signal's handling sets off is part of it: handled at once, in its place.
    #[test]
    fn a_signal_set_off_while_waiting_ones_are_handled_goes_on_in_its_place() {
        let area = Rc::new(Area::default());
        *area.sets_off.borrow_mut() = Some(("click", "focus"));
        area.held.set(true);
        area.signal("click");
        area.signal("key");
        area.held.set(false);
        area.drain();
        assert_eq!(*area.handled.borrow(), ["click", "focus", "key"]);
    }

    /// Held again partway (a dialog's loop run from the app's closure), the rest waits for the
    /// end of the frame holding it; and the idle callback is asked for again once it came.
    #[test]
    fn what_waits_stops_when_the_state_is_held_again() {
        let area = Rc::new(Area::default());
        area.held.set(true);
        area.signal("a");
        area.signal("b");
        area.held.set(false);
        let me = area.clone();
        area.waiting.drain(|| !area.held.get(), |what| {
            me.handled.borrow_mut().push(what);
            me.held.set(true);
        });
        assert_eq!(*area.handled.borrow(), ["a"]);
        area.waiting.drain_came();
        area.signal("c");
        assert_eq!(area.drains_asked.get(), 2, "asked again after the first came");
        area.held.set(false);
        area.drain();
        assert_eq!(*area.handled.borrow(), ["a", "b", "c"]);
    }
}
