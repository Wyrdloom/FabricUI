---
id: "6mebe0qs4p"
type: "problem"
name: "Accessibility is only checked by hand-picked tests"
tags: []
order: "2f"
created: "2026-12-09T23:11:16Z"
updated: "2026-12-09T23:11:16Z"
---

## Summary

Nothing reads the whole accessibility tree as a screen reader would, and `fabric_gtk` windows give screen readers nothing.

## Who

People using a screen reader with apps built on Fabric UI, Task Proxy first.

## Why

Accessibility is checked only by automated tests, never by hand, so anything they miss reaches users.
