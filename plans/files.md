# Lumen Files: refinement plan

Goal: replace Nautilus/Dolphin for daily use. Finder (macOS Tahoe) behaviour and look, glass only
where Tahoe has it (menus, popovers, floating controls), fast on big folders.

Before (1822889): one icon grid, sidebar of XDG folders, back/forward, hidden toggle, double-click
open. Sync listing on the UI thread, every entry built every frame, no keyboard, no file ops.

Shared look: lumen-ui (ui/). Toolbar capsules are real Lumen `control` glass (Lumen 7774246,
protocol v6), drawn over the app; solid fallback elsewhere.

## P1 Core (done 71a3d87): model, speed, views, keyboard
- [x] Model split: `Folder` (path, entries with metadata: size, mtime, kind, hidden, symlink),
      `Selection` (set + anchor + cursor), `History`. Pure Rust, unit-tested.
- [x] Listing off the UI thread (background executor); stale results dropped by generation id.
      Metadata read once per listing.
- [x] Sorting: name (natural, case-insensitive), date, size, kind; folders first; asc/desc.
- [x] Virtualized views (uniform_list): icon grid in rows of N (N from width), list view with
      columns Name / Date Modified / Size / Kind, header click sorts. Toolbar segmented
      control switches; choice remembered per app (~/.config/lumen/files.conf).
- [x] Selection: click, Ctrl-click toggle, Shift-click range, Ctrl+A, click on empty clears.
- [x] Keyboard (actions + bindings): arrows (grid-aware), Enter/Ctrl+O open, Backspace and
      Alt+Up parent, Alt+Left/Right back/forward, Ctrl+H hidden, Ctrl+1/2 views, type-to-select,
      Esc clears, Ctrl+W/Ctrl+Q close.
- [x] Selection highlight Finder-style: accent pill on the name, grey rounded tile behind icon;
      greyed when window inactive.

## P2 Navigation chrome
- [x] Content scrolls under the toolbar (Tahoe): toolbar overlays the view with a scroll-edge
      fade, so the glass capsules refract the files passing under them.
- [x] Path bar at the bottom (Finder): breadcrumb, each segment clickable; status "N items, X
      selected, Y free" from statvfs.
- [x] Sidebar: Favourites (XDG dirs + GTK bookmarks file shared with Nautilus), Locations
      (Computer, drives from lsblk: removable and data partitions, unmounted ones mount on click
      via udisksctl, eject button), Trash; re-read every 3 s.
- [x] Search (Ctrl+F / toolbar): open folder + subfolders, all words, breadth-first, capped
      at 2000, debounced + cancelled on typing; path bar shows the selected result's folder;
      Escape/x returns (into the picked result's folder).
- [x] Ctrl+L go-to-folder: path bar becomes a field (~, relative, file:// ; a file opens its
      folder with it selected).
- [x] Remember window size and last folder (files.conf size=, last=).

## P3 File operations
- [x] Text input component (from GPUI's input example, Apache-2.0): used by rename, search, path.
- [x] Rename inline (F2 / Enter on selected in Finder; here F2): name field over the label,
      selects stem, Enter commits, Esc cancels, errors shown.
- [x] New Folder (Ctrl+Shift+N) → "untitled folder", starts renaming.
- [x] Move to Trash (Delete) via `gio trash` (every mount); Trash place with Empty Trash
      (asks twice). Put Back: with the context menu (P4).
- [x] Copy/Cut/Paste (Ctrl+C/X/V) between folders and with other apps: clipboard as
      text/uri-list plus x-special/gnome-copied-files; copies run on a worker with progress
      in the status bar; name clashes get " copy" / " 2".
- [x] Drag and drop inside the app: onto folders and sidebar places (move; Ctrl = copy;
      Trash = trash), empty space = open folder; drops from other apps copy (untested: no
      second client in the harness). Dragging out to other apps: GPUI can't start one yet.
- [x] Duplicate (Ctrl+D), open with default app (xdg-open). Open in Terminal: context menu.

## P4 Finder touches
- [x] Context menu (right-click on item / empty space): lumen-ui menu = native xdg_popup
      (GPUI AnchoredPopup, grabbing) on Lumen slab glass, frosted from the window under it;
      items dispatch the app's actions. Put Back / Copy Path / Open in Terminal. Needed
      Lumen popup grabs (Lumen 2026-12-09).
- [x] Thumbnails: own maker (thumbs.rs) into the freedesktop cache — GNOME's factory fails
      here even for plain JPEGs (9.5k fail entries); images in-process, rest via system
      .thumbnailer programs run directly; visible-first, 2 workers.
- [x] Live updates (done above, 44f94a3).
- [x] Search (done above, b535f13; searches subfolders as you type instead of on Enter).
- [x] Quick Look: Space shows a card over the dimmed window — images full size, text head
      (mono), video/PDF/fonts via x-large thumbnails, else icon + facts; arrows page through;
      Space/Esc/click outside close; control glass withdrawn meanwhile.

## P5 Polish and rollout
- [x] Perf check: 10 300 entries list+sort 15 ms, in-app reload 17–20 ms (LUMEN_FILES_TRACE=1);
      first open 108 ms incl. window/Vulkan start. Rows are virtual (uniform_list).
- [ ] Light mode following the system colour scheme (portal setting), same palette as GTK CSS.
      Deferred 2026-12-09: system is prefer-dark; needs lumen-ui theme as runtime values.
- [ ] Offer making it the default for inode/directory (xdg-mime) — ask the user first.
      Note: already the implicit default (user mime cache from install.sh, no mimeapps.list
      pin) — asked the user 2026-12-09 whether to pin it or restore Nautilus.

Test: headless Lumen with scripted input (`--shot SECS:key:…|type:…|click:X,Y`, Lumen headless),
screenshots (scratch shot.sh, fake HOME), unit tests for model/ops on temp
dirs. Never on the live display. File ops only ever in temp dirs during tests.
