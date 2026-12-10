//! What a window's bridge to screen readers keeps between AccessKit's adapter and the frames (the
//! `accesskit` feature): whether a screen reader is listening, its requests waiting for a frame,
//! and the text runs of the tree last sent (to read its text selections back). AccessKit's
//! adapters call its handlers on a thread of their own, so it's shared; `wake` asks the window for
//! a frame then. `winit_input::AccessKitWinit` bridges a winit window with it, and `fabric_gtk` a
//! GTK one (each platform adapter takes the handlers from `handler`).

use crate::access::{AccessRequest, TextRuns};
use crate::context::FrameOutput;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A window's screen reader bridge: see the module.
#[derive(Clone)]
pub struct AccessBridge {
    shared: Arc<Shared>,
}

struct Shared {
    requests: Mutex<Vec<AccessRequest>>,
    runs: Mutex<TextRuns>,
    active: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn requests(&self) -> std::sync::MutexGuard<'_, Vec<AccessRequest>> {
        self.requests.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Adds a screen reader's request to those waiting for a frame. They keep coming while no frame
/// runs (the window minimised, or hidden on macOS, where it isn't asked to redraw), so at most
/// `MAX_ACCESS_REQUESTS` wait: the oldest go.
fn push_request(waiting: &mut Vec<AccessRequest>, r: AccessRequest) {
    waiting.push(r);
    let over = waiting.len().saturating_sub(crate::input::MAX_ACCESS_REQUESTS);
    waiting.drain(..over);
}

impl AccessBridge {
    /// A bridge that calls `wake` (from AccessKit's thread) when a frame is wanted: a screen
    /// reader started listening, or asked for something.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> AccessBridge {
        let shared = Shared { requests: Mutex::default(), runs: Mutex::default(), active: AtomicBool::new(false), wake: Box::new(wake) };
        AccessBridge { shared: Arc::new(shared) }
    }

    /// A handler for AccessKit's adapter: activation (the first tree is sent by the next frame),
    /// actions (queued for a frame) and deactivation all in one.
    pub fn handler(&self) -> AccessHandler {
        AccessHandler(self.shared.clone())
    }

    /// The screen readers' requests since they were last taken, oldest first, for a frame's input
    /// (`UiInput::events` as `InputEvent::Access`, or `WinitInput::access_request`).
    pub fn take_requests(&self) -> Vec<AccessRequest> {
        std::mem::take(&mut *self.shared.requests())
    }

    /// Whether a screen reader (or other assistive technology) is listening.
    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::SeqCst)
    }

    /// A frame's tree as AccessKit's, for the adapter's `update_if_active`: its text runs are kept
    /// to read the screen reader's text selections in. `origin` is where the UI is drawn in the
    /// window, in points.
    pub fn tree(&self, out: &FrameOutput, pixels_per_point: f32, origin: crate::geom::Vec2) -> accesskit::TreeUpdate {
        *self.shared.runs.lock().unwrap_or_else(|e| e.into_inner()) = out.access.text_runs();
        out.access.to_accesskit(pixels_per_point, origin)
    }
}

/// AccessKit's handlers for an `AccessBridge` (`AccessBridge::handler`): it can be sent to the
/// adapter's thread.
pub struct AccessHandler(Arc<Shared>);

impl accesskit::ActivationHandler for AccessHandler {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        // The next frame sends it
        self.0.active.store(true, Ordering::SeqCst);
        (self.0.wake)();
        None
    }
}

impl accesskit::ActionHandler for AccessHandler {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        let r = self.0.runs.lock().unwrap_or_else(|e| e.into_inner()).request(&request);
        if let Some(r) = r {
            push_request(&mut self.0.requests(), r);
            (self.0.wake)();
        }
    }
}

impl accesskit::DeactivationHandler for AccessHandler {
    fn deactivate_accessibility(&mut self) {
        self.0.active.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::AccessAction;
    use crate::context::Id;
    use accesskit::{ActionHandler, ActivationHandler, DeactivationHandler};
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn screen_reader_requests_waiting_for_a_frame_are_capped() {
        let req = |n: usize| AccessRequest { target: Id::new(n), action: AccessAction::Focus };
        // On AccessKit's thread, while no frame runs
        let mut waiting = Vec::new();
        for n in 0..1000 {
            push_request(&mut waiting, req(n));
        }
        assert_eq!(waiting, (1000 - crate::input::MAX_ACCESS_REQUESTS..1000).map(req).collect::<Vec<_>>(), "the newest");
    }

    /// A screen reader starting to listen asks for a frame (which sends the first tree), its actions wait for a frame
    /// each asking for one, and it stopping is heard.
    #[test]
    fn a_screen_readers_coming_and_actions_ask_for_frames() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let bridge = AccessBridge::new({
            let wakes = wakes.clone();
            move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }
        });
        // (On the adapter's thread)
        let mut handler = bridge.handler();
        let on_thread = std::thread::spawn(move || {
            assert!(handler.request_initial_tree().is_none(), "the next frame sends it");
            handler.do_action(accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: accesskit::NodeId(7), data: None });
            // (One Fabric UI doesn't act on asks for nothing)
            handler.do_action(accesskit::ActionRequest { action: accesskit::Action::ScrollUp, target_tree: accesskit::TreeId::ROOT, target_node: accesskit::NodeId(7), data: None });
            handler
        });
        let mut handler = on_thread.join().unwrap();
        assert!(bridge.is_active());
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        assert_eq!(bridge.take_requests(), vec![AccessRequest { target: Id(7), action: AccessAction::Click }]);
        assert!(bridge.take_requests().is_empty(), "taken once");
        handler.deactivate_accessibility();
        assert!(!bridge.is_active());
    }

    /// A text selection asked for is read in the runs of the tree last sent: one for a field drawn in the frame is
    /// the field's characters.
    #[test]
    fn a_text_selection_is_read_in_the_tree_last_sent() {
        let mut h = crate::Harness::new_state(|ui, text: &mut String| {
            ui.text_edit(text, "Name");
        }, "Ada Lovelace".to_string());
        h.step();
        let bridge = AccessBridge::new(|| {});
        let tree = bridge.tree(h.output(), 1.0, crate::geom::Vec2::ZERO);
        let run = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::TextRun).map(|(id, _)| *id).expect("a run");
        let at = |character_index| accesskit::TextPosition { node: run, character_index };
        let sel = accesskit::TextSelection { anchor: at(0), focus: at(3) };
        let field = h.get(crate::Role::TextInput, "Name").id;
        bridge.handler().do_action(accesskit::ActionRequest { action: accesskit::Action::SetTextSelection, target_tree: accesskit::TreeId::ROOT, target_node: run, data: Some(accesskit::ActionData::SetTextSelection(sel)) });
        assert_eq!(bridge.take_requests(), vec![AccessRequest { target: field, action: AccessAction::SetTextSelection(0, 3) }]);
    }
}
