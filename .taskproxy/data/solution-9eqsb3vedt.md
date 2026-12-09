---
id: "9eqsb3vedt"
type: "solution"
name: "Read the demo through AT-SPI in a test, and bridge fabric_gtk"
tags:
  - "status:planned"
  - "problem:accessibility-is-only-checked-by-hand-picked-tests"
order: "4y"
created: "2026-12-09T23:11:16Z"
updated: "2026-12-09T23:11:16Z"
---

## Summary

For Task Proxy's move to a native window (its Hybrid Native UI Plan). The accessibility tree reaches AccessKit (`--features accesskit-winit`), and on Linux the demo's widgets were read over AT-SPI by name (2026-12-02). Accessibility is checked only by automated tests, never by hand: anything they miss is fixed when a user reports it.

- An automated test that reads the demo's tree as a screen reader would (over AT-SPI on Linux, in a private bus): every widget with its role, label, value and state, focus followed as Tab moves, and buttons, check boxes, sliders, fields, lists, trees and menus worked through accessibility actions.
- `fabric_gtk` has no screen reader bridge yet: give its window the tree too, with the same test.
