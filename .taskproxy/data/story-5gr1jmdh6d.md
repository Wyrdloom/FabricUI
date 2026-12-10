---
id: "5gr1jmdh6d"
type: "story"
name: "Accessibility is only checked by hand-picked tests"
tags:
  - "problem:accessibility-is-only-checked-by-hand-picked-tests"
order: "2f"
created: "2026-12-10T18:28:16Z"
updated: "2026-12-10T18:28:16Z"
problem: "6mebe0qs4p"
solutions: ["9eqsb3vedt"]
tasks: ["nv9i2bpjoi", "5hj73maot5", "nxbzsz9utb", "w8skgk5dgc"]
---

## Problem

### Summary

Nothing reads the whole accessibility tree as a screen reader would, and `fabric_gtk` windows give screen readers nothing.

### Who

People using a screen reader with apps built on Fabric UI, Task Proxy first.

### Why

Accessibility is checked only by automated tests, never by hand, so anything they miss reaches users.

## Implemented

### Read the demo through AT-SPI in a test, and bridge fabric_gtk

#### Summary

For Task Proxy's move to a native window (its Hybrid Native UI Plan). The accessibility tree reaches AccessKit (`--features accesskit-winit`), and on Linux the demo's widgets were read over AT-SPI by name (2026-12-02). Accessibility is checked only by automated tests, never by hand: anything they miss is fixed when a user reports it.

- An automated test that reads the demo's tree as a screen reader would (over AT-SPI on Linux, in a private bus): every widget with its role, label, value and state, focus followed as Tab moves, and buttons, check boxes, sliders, fields, lists, trees and menus worked through accessibility actions.
- `fabric_gtk` has no screen reader bridge yet: give its window the tree too, with the same test.

## Built

- `fabric_ui::access_bridge::AccessBridge` (the `accesskit` feature): what a window's screen reader bridge keeps, shared by `AccessKitWinit` and `fabric_gtk`.
- `fabric_gtk`'s `accesskit` feature: `FabricArea::enable_screen_readers()` sends each frame's tree to AT-SPI through AccessKit's Unix adapter, following the window's focus and place, and the screen reader's requests come back into the area.
- `e2e/tests/atspi.rs` (the end-to-end crate, run by Publish; `cargo test` and CI don't build it): the demo in a winit window and in a GTK one, read over AT-SPI on buses of the test's own (it needs `dbus-daemon` and at-spi2-core, a display and a GPU), with every widget's role, label, value and state, focus followed as Tab and Shift+Tab move it, and buttons, check boxes, sliders, fields, tabs, lists, trees and menus worked through a screen reader's actions. The unit tests check the bridge's logic and the tree's with no bus.
- Three bugs it found, fixed with regression tests: labels read as nothing, tabs not shown, list rows and menu items that a screen reader couldn't press, and a screen reader's click whose result wasn't drawn until something else drew.
- AccessKit's AT-SPI adapter gives no expanded or collapsed state yet (Fabric UI sends it): the test reads a branch's being open by its leaves.

## To check

- Run the end-to-end tests: `atspi` passes in both windows (two windows open for a few seconds), and no `dbus-daemon` or AT-SPI registry is left running.
- Task Proxy's GTK window could call `enable_screen_readers` on its areas.

#### Tasks

- **Share a screen reader bridge between winit and GTK windows** (Done): `fabric_ui::access_bridge::AccessBridge` (the `accesskit` feature): AccessKit's handlers, the requests waiting for a frame, whether a screen reader listens, and the text runs of the tree last sent. `AccessKitWinit` uses it.
- **Bridge fabric_gtk's areas to AT-SPI** (Done): `fabric_gtk`'s `accesskit` feature: `FabricArea::enable_screen_readers()` sends each frame's tree through AccessKit's Unix adapter, where the area is in its window, and its requests come back as `access_request`s (woken on GTK's thread). It follows the window's focus and place (`convert::window_bounds`, unit tested).
- **Read and work the demo over AT-SPI in an end-to-end test** (Done): `e2e/tests/atspi.rs` (run by Publish, not by `cargo test`): buses of its own (two `dbus-daemon`s; the test is `org.a11y.Bus`; the registry starts on its accessibility bus), the demo (`examples/demo.rs`'s new `demo_ui`) in the e2e crate's `atspi-app`, in a winit window and in a GTK one, given keys on its stdin. It reads every widget's role, label, value and state, follows focus as Tab and Shift+Tab move it, and clicks a button, a check box, a tab, a list's row, a tree's row and menus, and sets a slider, as a screen reader does. AccessKit's AT-SPI adapter gives no expanded state yet: a branch's being open is read by its leaves.
- **Fix what reading the demo found** (Done): Three bugs the test found, each with a regression test: labels were read as nothing (AccessKit names a label by its value: `a_labels_text_goes_to_accesskit_as_its_value`); tabs not shown, list rows and menu items couldn't be pressed by a screen reader, only Tab stops being offered a click (`AccessNode::clickable`: `what_responds_to_a_click_offers_it_to_accesskit_tab_stop_or_not`); and what a screen reader's click changed showed only once something else drew (a frame with a request now draws again: `a_screen_readers_request_is_drawn_again_for_what_came_of_it`).
