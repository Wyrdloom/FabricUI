---
id: "xncqtwhe07"
type: "story"
name: "Menus, drag and drop and icons fall short of Web UI"
tags:
  - "problem:menus-drag-and-drop-and-icons-fall-short-of-web-ui"
order: "ca"
created: "2026-12-10T18:26:09Z"
updated: "2026-12-10T18:26:09Z"
problem: "ztq4sn4krk"
solutions: ["01wxag1332"]
tasks: ["9q93wdjjw7", "j373w4cu5d", "5df6bpvtus", "tx548vkqna"]
---

## Problem

### Summary

Submenus, keyboard dragging, icon shades and the first frame of a dialog still behave differently from Web UI.

### Who

Users of apps moved from Web UI to Fabric UI, such as Task Proxy.

## Implemented

### Finish submenus, keyboard dragging, icon shades and dialog placement

#### Summary

- Submenus open after a short pause on hover, with a safe zone toward the submenu, and open to the left near the window's right edge.
- Dragging from the keyboard and for screen readers (pick up, move, drop).
- Icons in Web UI's shades (each path its own tone), filled with the even-odd rule when a path asks, and sharp corners where an icon says so.
- A dialog centred from its first frame (its height is only known from the second).

## To check

1. Open a context menu with a submenu: pointing at the submenu's item opens it after a short pause, not at once; moving diagonally from it toward the submenu over the items below keeps it open; stopping on one of them closes it after the pause.
2. Near the window's right edge, the submenu opens on its menu's left.
3. Tab to something draggable (a Files tree item, a nav entry in Task Proxy), press Ctrl+Shift+Space, then Tab or the arrows: what's dragged shows over each place it can go; Enter drops it there, Escape puts it back. With a screen reader, the status says what's picked up and where.
4. Look at icons drawn with `shade:duo` or `shade:tri` and `fill`: each path in its own tone, later paths over earlier; one with `sharp` has pointed corners and flat ends.
5. Open a dialog: it appears centred at once, with no jump on its second frame.
6. Tests: `widgets::menu::tests::the_pointer_aims_at_a_submenu_inside_the_triangle_toward_its_near_side`, `items_crossed_on_the_way_to_a_submenu_leave_it_open` (and the changed `submenus_open_and_close_with_the_pointer_and_the_keyboard`, `a_submenu_opened_again_starts_at_its_top`, `a_submenu_of_an_item_scrolled_partly_out_of_view_is_kept_in_the_window`, `a_submenu_with_no_room_on_the_right_opens_on_the_left_of_its_menu`), `widgets::dnd::tests::an_item_is_picked_up_moved_and_dropped_from_the_keyboard`, `the_item_the_keyboard_is_on_in_a_tree_is_picked_up`, `path::tests::a_sharp_stroke_ends_flat_and_meets_in_a_point_at_its_corners`, `widgets::icon::tests::an_svg_paths_style_is_read_before_its_attributes`, `a_sharp_icon_has_pointed_corners_and_flat_ends`, `shade_runs_keep_the_paths_in_their_order`, `widgets::icon_style::tests::each_path_is_drawn_in_its_shades_tone_in_its_order`, `sharp_is_read_and_given_to_every_layer`, `widgets::dialog::tests::a_dialog_is_centred_from_its_first_frame`.

#### Tasks

- **Submenus open after a pause, with a safe zone toward them** (Done): (2026-12-10, Claude.) A submenu opens once the pointer rests on its item for `Theme::submenu_delay` (0.2 s; a click, Enter or Right still open it at once). While one is open, the pointer moving toward it (inside the triangle from where it was to the submenu's near side, `aims_at`) across other items leaves it open and its item highlighted; resting on one of those items for the delay highlights it and closes the submenu. Opening on the left near the window's right edge was already in (`a_submenu_with_no_room_on_the_right_opens_on_the_left_of_its_menu`).
- **Dragging from the keyboard and for screen readers** (Done): (2026-12-10, Claude.) Ctrl+Shift+Space (Command+Shift+Space on macOS) on a focused drag source, or on a focused tree's item, picks it up; Tab, Shift+Tab and the arrows move it among the drop targets taking its payload (in the order drawn), Enter, Space or the pick-up keys drop it there, and Escape, a click or a modal dialog opening put it back. What's dragged is drawn over the place it's over, and a status tells a screen reader what's picked up and which place of how many it's over.
- **Icons in Web UI's shades, even-odd fills and sharp corners** (Done): (2026-12-10, Claude.) `IconStyle::layers` draws an icon's paths in runs of one shade in their order (`Icon::shade_runs`), so each path paints over those before it in its own tone, as `webui-icon` does. An SVG's `style` attribute is read before its presentation attributes, so a path asking for `fill-rule: evenodd` there gets it. `sharp` (Web UI's attribute: `IconStyle::sharp`, `Icon::sharp`, and an SVG's `stroke-linejoin` of miter) strokes with pointed joins (beveled past a miter limit of 4) and flat ends (`path.rs`'s `stroke_sharp`).
- **A dialog centred from its first frame** (Done): (2026-12-10, Claude.) A dialog is placed by its height as last drawn, unknown as it opens: once drawn, what it drew is moved to where its height now centres it before the frame is shown, so it never shows a frame off centre (its widgets are found there from the next frame, drawn at once).
