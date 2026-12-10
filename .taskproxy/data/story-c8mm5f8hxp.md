---
id: "c8mm5f8hxp"
type: "story"
name: "Table columns can only be moved and resized with the mouse"
tags:
  - "problem:table-columns-can-only-be-moved-and-resized-with-the-mouse"
order: "7c"
created: "2026-12-10T18:25:47Z"
updated: "2026-12-10T18:25:47Z"
problem: "3vnt8amx9z"
solutions: ["n9e1768h1t"]
tasks: ["mltzf0vjt0", "bgftjcqb9j", "oix8ibtdkl"]
---

## Problem

### Summary

Columns can't be dragged into another order, resized from the keyboard, and a tree's type-ahead matches only one letter.

### Who

Anyone using tables and trees in apps built on Fabric UI, keyboard users most.

## Implemented

### Reorder columns, resize them by keyboard, and longer type-ahead

#### Summary

- Columns dragged into another order by their headers.
- A column resized from the keyboard (a screen reader can already).
- A tree's type-ahead matching more than one letter typed quickly.

## To check

1. In an app with a table, drag a header sideways past the next one: the column moves there, and the rows' cells move with it. A click without moving far still sorts.
2. Tab to a header and press Ctrl+Shift+Right and Left: the column moves a place each time, focus staying on it.
3. Saved with `saved_column_orders` and restored with `restore_column_orders`, the columns come back where they were left (an app keeping them across runs saves them as it saves `saved_sizes`).
4. Tab to a column's edge and press Left and Right: it narrows and widens.
5. In a tree (Task Proxy's Files), type the start of a name quickly: the keyboard goes to the item named by all the letters; one letter again and again goes through the items starting with it.
6. Tests: `widgets::table::tests::columns_are_shown_in_the_order_kept_and_fixed_ones_keep_their_place`, `a_header_dragged_past_another_moves_its_column_without_sorting`, `a_focused_header_moves_its_column_with_ctrl_shift_and_the_arrows`, `widgets::tree::tests::type_ahead_joins_letters_typed_close_together_and_cycles_one_letter_again`, `letters_typed_quickly_in_a_tree_go_to_the_item_named_by_them`.

#### Tasks

- **Columns dragged into another order by their headers** (Done): (2026-12-10, Claude.) A header dragged past another's middle moves its column there (an accent line shows where), and a focused header moves with Ctrl+Shift+Left and Right. A drag isn't a click, so it doesn't sort. `Column::fixed` keeps a column in its place. The order is kept by the table (`ColumnOrder`), saved and restored with `Context::saved_column_orders` and `restore_column_orders`; `TableResponse::reordered` says it changed, and `TableCell::column` stays the app's index of the column, so cells are drawn as before. Cells keep their widgets' ids by column, not place.
- **Columns resized from the keyboard** (Done): (2026-12-10, Claude.) Already in: each column's edge is a Tab stop after its header, and Left and Right resize it (Shift for single points), as `headers_and_edges_out_of_view_are_reached_by_tab_and_a_screen_reader` checks. Now documented on the Fabric UI page with the rest.
- **A tree's type-ahead of several letters** (Done): (2026-12-10, Claude.) Letters typed within `TYPE_AHEAD_SECONDS` (1 s) of each other make one name, matched from the item the keyboard is on ("ca" stays on "cat"); the same letter again goes on to the next item starting with it; a pause or another key starts afresh (`tree.rs`'s `type_ahead`).
