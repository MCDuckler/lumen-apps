# Lumen Photos: UI/UX refinement plan

Status 2026-12-16. Lumen Photos already covers browsing (years / months / all, square and
justified grids, stacks, sidebar albums and galleries), culling (ratings, reject, only
unrated), the editor (Adjust / Looks & Film / Crop), keywords and search, publishing, and
since tonight print frames (`b`). This plan is what is missing or rough, ordered by how much
it improves daily use. Each item names where it lives and how to check it.

Principles (unchanged): photos are the UI, chrome recedes; every action has a menu entry and,
when frequent, a key; anything slow shows progress; nothing destructive without undo.

## P1 — Selection in the overview (the biggest gap)

Today: click, Ctrl-click (toggle), Shift-click (range), Shift+arrows, Ctrl+A. Dragging a tile
starts an album drag, so there is no way to sweep a selection.

1. **Rubber-band selection.** Drag on empty grid space (gaps, section headers' right side,
   below the last row) draws a translucent rectangle; tiles it touches are selected live.
   Ctrl+drag adds, Ctrl+Shift+drag subtracts. Auto-scrolls near the top/bottom edge (speed
   grows with distance). Lives in `view.rs` (a canvas layer under the tiles) with hit-testing
   from `layout` rows, so it stays O(visible rows).
2. **Paint selection from a tile's check.** Hovering a tile shows a check circle (top left,
   like the PWA's star). Pressing it and dragging across other tiles selects (or deselects,
   if the first one was selected) everything passed over, Google-Photos style. Fixes the
   "drag = album drag" conflict without a modifier.
3. **Select a day / month.** A check circle on section headers selects the whole section;
   Shift on another header extends. Same in the months view (selects every photo of a card).
4. **Selection bar.** With ≥1 selected, a floating bar at the bottom (glass, per
   `feedback_lumen_glass_restraint`): "N selected · Favourite · Rate ▾ · Look ▾ · Add to
   Album · Export · Delete · ✕". Replaces hunting in menus; Escape clears.
5. **Range anchors that behave.** Shift-click extends from the last *clicked* anchor, not the
   cursor; Shift+Home/End and Shift+PageUp/PageDown extend; Ctrl+Shift+click adds a range
   without dropping the existing selection. Invert selection (Ctrl+I) and "Select Rejected /
   Unrated / Edited in view" under Edit › Select.
6. **Selection survives navigation.** Opening the viewer, filtering or changing the sort keeps
   the selection; the subtitle shows "N selected (M hidden by filter)".

Check: drive with the dev switches (add `P3K_DEV_KEYS`, see P6) on the scratch server with a
few hundred fixture photos; screenshot the band mid-drag and the bar.

## P2 — Knowing what is happening (beyond tonight's indicators)

Tonight added: toolbar activity pill (conversion, thumbnails + ETA), viewer/editor pill,
spinners on Looks tiles, grid tile badges.

1. **Activity popover.** Clicking the pill opens a small list: thumbnails, full renders,
   gallery syncs (per gallery, with "Sync now" / "Pause"), imports, exports, denoise — each
   with count, rate and ETA. Server side: extend `/api/activity` with publish and import.
2. **Gallery "changed" counts.** Sidebar galleries show a dot and "N changed" when photos
   changed since the last sync (auto-sync is off after the film conversion), with the sync
   action inline.
3. **Export progress** as a real progress row (today: a toast at the end).
4. **Errors that stay.** Failed renders/uploads collect in the popover with retry, instead of
   only logging on the server.

## P3 — Filtering and finding

1. **Filter bar** (Ctrl+Shift+F or a toolbar button): rating ≥ n, favourites, edited /
   unedited, film stock (any / none / a stock), LUT, camera, lens, focal range, has location,
   keyword. Chips show active filters; one click clears. Server already has most fields;
   film stock needs a `recipe_film` column or a JSON index.
2. **Sort by** capture time / import time / rating / edit time in the toolbar overflow.
3. **"Similar"**: from a photo, show the same burst + same minute + same place.

## P4 — Viewing and comparing

1. **Compare 2–4 photos** side by side (select, then `c` in the grid, or "Compare"): synced
   zoom/pan, pick a winner (others rejected) — the main culling gap.
2. **Before/after split** in the editor: a draggable divider instead of the hold-`m` toggle.
3. **Loupe**: hold Space in the grid for a quick full-screen preview, release to return.
4. **Print frames, next steps**: frame colour (white / black paper), frame in exports and
   galleries as an option (server renders the same seeded border; port `frames.rs` geometry
   to Python or reuse via `p3k-film`'s CLI), mat width slider, frames on the filmstrip.
5. **Info panel**: histogram, film stock + paper, exposure triangle, lens, location map.

## P5 — Film workflow polish

1. **Per-stock grain defaults** (Ektar fine, Portra 800 / Superia 400 coarse).
2. **Stock comparison strip**: the Looks tiles at a larger size with names, hover = full
   preview (exists), plus "Compare stocks" that renders 4 stocks side by side.
3. **Black-and-white stocks** (HP5/Tri-X-like), then convert the 8 remaining B&W LUT photos.
4. **Batch film changes**: selection bar › Look ▾ › Film stock / paper / print exposure for
   all selected (server batch endpoint exists for recipes).
5. **Noise-reduction comparison with film** (today it shows the photo without film).

## P6 — Robustness and testability

1. **`P3K_DEV_KEYS`**: a script of keystrokes the app dispatches to its own window
   (`Window::dispatch_keystroke`), since the Lumen compositor has no virtual keyboard. Makes
   every item above checkable without touching the user's input.
2. **Fixture library** for the scratch server: ~300 photos generated from the 3 ARWs
   (copies with varied dates, ratings, edits, albums) for selection and performance tests.
3. **Frame-time budget**: log frames over 16 ms with the cause (thumb decode, border
   generation, layout) behind an env flag.
4. **Offline/slow server states**: every remote action shows a retry instead of silently
   failing (audit `api::*` callers for `unwrap_or_default`).

## Order

P1.1–P1.4 → P2.1–P2.2 → P4.1 → P5.1 → P3.1 → the rest. P6.1 first of all, since it makes
the others testable.

## Status (2026-12-16)

Done and checked in the app on the fixture server (`P3K_DEV_SCRIPT`):
P1.1–P1.4 selection (c6ecd4f), P2.1–P2.2 activity popover + gallery "N changed" (4a2ae6f
lumen-apps / 89e013f photo-edit), P4.1 compare (914f36b), P4.2 split (b991770), P4.3 loupe
(42f7d39), P5.1 per-stock grain (render; FILM_VERSION deliberately not bumped, so cached
film renders keep the old grain until re-edited), P3.1 favourites + film-stock filters on
the existing filter menu (752a535; server items carry `film`, ae61cb5).

Then: realistic darkroom border (edge print with the stock, filed edge, dust), P5.4 batch film
changes (d094fec), P2.3/2.4 export progress + failures with Retry (77ba873, server 53ec940),
P4.5 film row in the info panel, P4.4 frames in exports (c2e364e), P5.3 B&W stocks HP5 Plus /
Tri-X + Multigrade FB paper (b085e2b, render/tools/bw_bake.py) and the 8 B&W-LUT photos
converted to HP5 on the live library (backup film-convert-20261216-113434.json).

Then (2026-12-16): P5.5 denoise loupe through the film (7648d8f, photo-edit 3a4d3d5), P5.2
stock comparison (c99a60f), P1.5 page keys + Select Rejected and P1.6 selection survives the
viewer, filters and searches (6eb0e91, f4e4226), P3.2 was already there (sort menu), P3.3 Show
Similar (39a418e), P6.3 frame-time log + darkroom borders off the UI thread (540f107), P6.4
Retry on failed server actions (41e8240).

All items done. Open ends: the first frame after start takes ~70 ms (grid + sidebar); the
outage test of P6.4 saw Retry appear and re-offer itself, but a successful retry after the
server came back was not observed (the box rebooted mid-test).

