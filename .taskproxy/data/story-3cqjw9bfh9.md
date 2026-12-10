---
id: "3cqjw9bfh9"
type: "story"
name: "A click is lost when something new is drawn before the button between press and release"
tags:
  - "problem:a-click-is-lost-when-something-new-is-drawn-before-the-button-between-press-and-release"
order: "7d"
created: "2026-12-10T04:31:46Z"
updated: "2026-12-10T04:31:46Z"
problem: "clkrenum01"
solutions: ["clkrenum02"]
---

## Problem

### Summary

Widget ids are numbered in drawing order, so a picture, label or line that arrives between a button's press and its release gives the button another id, and the release doesn't count as a click. A video's first picture arriving as Play was clicked lost the click, and native tests failed now and then.

### Who

Anyone clicking in apps built on Fabric UI while content loads, and every test clicking a screen that loads in the background.

## Implemented

### Keep a press with the widget drawn where it was pressed

#### Summary

- The press remembers the widget's rectangle. A clickable widget drawn at exactly that rectangle, under the pointer, before the old id is drawn there, takes over the press, so its release is a click.
- A widget of another size in that place, or the old id now used by a widget elsewhere, never takes it.
- Test: `ui::tests::a_click_stays_with_its_widget_when_something_drawn_before_it_changes_its_id` (fails without the change).

## To check

Publish with this change, then the Task Proxy native tests that click while content loads (the video's Play, the Git Controller's Instructions for AI) no longer fail now and then.
