# Lumen Photos: plan

> 2026-12-15: remaining work continues in plans/photos-complete.md (feature parity with P3K + UI revision).

Goal: a native Photos app for Lumen (macOS Tahoe Photos in behaviour and look) that is the daily
way to browse, cull, find, share and lightly edit every photo and video on the machine, with
Photoshopper3000 (P3K, ~/IdeaProjects/photo-edit) as its library engine. One library, one change
log: a star given in Photos shows up in the P3K web UI, the iOS app and the published galleries,
and the other way round.

Crate `photos/` in this workspace (binary `lumen-photos`, app id `dance.duckduck.Photos`), built
on lumen-ui like Files and Settings. Name in the dock: **Photos** (Photoshopper = the engine and the
pro editor). Design rule as everywhere: window, toolbar and grid solid;
the sidebar a lighter floating pane; glass only for menus, popovers and floating controls
(viewer controls, zoom capsule, date scrubber bubble).

## 0. Starting point (2026-12-10)

P3K already has most of a photo library behind HTTP on 127.0.0.1:8765:
- catalog of `photos_root` (~/Pictures), **RAW only** (`.arw`, `.dng` incl. AI-denoise clones);
  columns: capture_dt, camera, w/h, orientation, rating (-1 = reject, 0-5), content_hash,
  derived_from, missing_since
- `GET /photos` (cursor, filters: album, folder, min_rating, unrated, rejected, preset, phone;
  sorts), `/photos/ids`, `/photos/count`, `/folders`, `/photos/{id}` + `/exif` `/histogram`
  `/thumb?size=64..1024` `/preview` `/edited_preview?long_edge=..8192` `/edited_thumb`
  `/export`, `PATCH /photos/{id}`, `POST /photos/batch`
- albums (`photo_albums`), LUT collections, presets, saved edits (`EditRecipe` JSON),
  `/photos/{id}/preview_edit` (server render of an unsaved recipe), `auto`, `auto_tone`
- change log: `GET /changes?since=`, `POST /ops` (LWW, `X-Client-Id` origin)
- import: card listing + thumbs by card hash, `/import/card/{hash}` + verified clear,
  chunked sessions (`/import/sessions`), dedupe by fingerprint
- publish targets (R2 galleries, QR, sync), phone sync set, slideshow projects + render jobs
  (beat-cut via WetOwl), batch render (export ZIP), denoise jobs, render/thumb cache control
- Lumen side already done (lumen/plans/photoshopper.md): `photoshopper` launcher (chromium
  --app), `--watch` SD banner, `--import FILE…`, drag onto dock icon. P2 (user systemd unit),
  P4 (share out) and P5 (native feel) still open: this plan supersedes P4/P5 there.

lumen-ui has what a grid app needs: virtualised `uniform_list`, smooth scrolling, sidebar +
`sidebar_scroll`, list selection springs, menus as xdg_popup on slab glass, input fields,
segmented, sliders, switches, tips, `paced()` windows at display rate. Files has thumbnails,
Quick Look, DnD in, clipboard, trash via gio. Missing: pinch gestures, drag out, video.

What P3K does not have: non-RAW media (JPG/HEIC/PNG/screenshots/phone photos), video, trash,
hidden, favourites as a flag (rating only), keywords, GPS/places, faces, semantic search, push
events (clients poll `/changes`).

## 1. Architecture

```
lumen-photos (GPUI)                         P3K server (FastAPI, p3k.service)
 ├─ p3k client (reqwest, loopback,  ── HTTP ──  catalog, thumbs, previews, edits, albums,
 │   X-Client-Id, token from file)             import, publish, slideshow, changes, ops
 ├─ events (SSE /api/events)        ◄── push ──  change log tail (new)
 ├─ local mirror (SQLite, ~/.cache/lumen-photos/library.db)
 │   id, capture_dt, kind, w/h, rating, flags, album ids, edited_at …   (from /changes)
 ├─ thumb cache (disk: id+edit-stamp → 512 px WebP/JPEG; RAM: LRU of decoded RenderImages)
 └─ lumen integration: lumen-share, notifications, Activities provider, wallpaper
```

Decisions:
- **P3K is the only library.** No second index in Rust. Photos is a client; the local mirror is
  a cache rebuilt from `/photos` + `/changes` (drop it any time). Same model as the iOS app and
  the PWA outbox, so offline-ish writes go through `/ops` with LWW.
- **Server lifecycle**: Photos starts `p3k.service` (user unit, MemoryHigh/MemoryMax, Nice=5)
  if `/api/health` fails, shows a "Starting library…" state, never a terminal. Read-only from
  the mirror while the server is down (browse works, writes queue in the outbox).
- **Loopback only, token from disk** (`~/.config/photo-edit/token` or wherever `resolved_token`
  reads): no pairing on the same machine.
- **Two libraries, clearly apart** (user 2026-12-10: "both but clear distinction"):
  - *Camera library* = P3K-managed: imports land in P3K batch folders, full RAW pipeline,
    culling, galleries, phone sync. What P3K has today.
  - *Pictures* = indexed in place, never moved or renamed by P3K: ~/Pictures/Screenshots plus
    folders the user adds (Settings › Folders; defaults: Screenshots, ~/Pictures minus the
    camera library). Same grid/viewer/albums/search, no culling-first UI.
  - Each row has `source` (camera|pictures). Sidebar has a "Camera" and a "Pictures"
    section; Library shows both with a segmented scope **All · Camera · Pictures**
    (remembered); tiles from Pictures never get the RAW/cull badges, the Info pane says
    where a file lives. Albums may mix both.
  - "Move to Camera library" on a Pictures item = import (copy into a batch, dedupe).
- **Machine learning lives in P3K** (faces, semantic search, near-duplicates, memories): the
  server computes and stores, every client (Photos, PWA, iOS) reads the same results.
  Photos only draws and edits names/merges.
- **Rendering stays on the server for v1** (P3K's numpy/GPU pipeline). Native editing = recipe
  UI in Rust + server renders at low res while dragging, full res on release. A native wgpu
  port of the pipeline is a later, separate decision (E5).

## 2. Phases

Each phase ends in a runnable, headless-verified app (Lumen `--shot` harness, fake P3K fixture
server for tests); clicks, gestures and real-display fps wait for a hardware run (CHECKLIST.md).

### S0 Server groundwork (photo-edit) — built 2026-12-10, uncommitted, not deployed
Code: app/media.py, app/trash.py, app/events.py, app/routes/library.py, catalog/raw/db changes;
tests/test_library.py (22 tests, scratch library + XDG trash), full suite 188 green. Real ~/Pictures
into a copy of the DB: first scan 14.7 s (+7 236 items), rescan 0.6 s, day sections 20 ms.
- [x] `source` (camera|pictures) + `pictures_roots` table; `GET/POST/DELETE /library/roots`
      (photos_root is always a root). The scanner never moves, renames or writes beside
      Pictures files. Camera = RAW, RAW+JPEG twins, anything under an import batch folder.
- [x] Kinds raw · image · screenshot · video (`kind`, `mime`, `duration`); screenshots = PNG/JPG
      in a Screenshots folder or named "Screenshot…"; dates EXIF → file name → mtime; video
      size/rotation/duration/creation time/GPS via ffprobe. Thumbs straight from the file
      (JPEG draft decode, video frame), previews on demand only (disk is 99 % full); edits and
      recipes work on images (8-bit), refused for videos; denoise RAW only; prerender RAW +
      edited images only. Hidden folders and files < 4 KB skipped.
- [ ] HEIC/AVIF: code ready, needs `pip install pillow-heif` in the server venv (none on disk yet).
- [ ] Camera video: scrub strip + optional 1080p VA-API proxy (A2/A6 when the player exists).
- [x] RAW+JPEG pairs: `pair_id` on the JPEG, listed as one item (`pairs=true` shows both);
      trash/restore move both.
- [x] `favorite`, `hidden` (+ `_updated_at`, LWW), `POST /photos/flags`, `flag` op in `/ops`.
- [x] Recently Deleted: `POST /photos/trash|restore|delete_now`; own freedesktop trash
      (.trashinfo, so Files/Nautilus "Put Back" works and a scan notices it); XMP sidecars go
      along; published photos → 409 unless `force`, and are never purged; rows forgotten after
      30 days, files stay in the system trash.
- [x] `GET /api/events` (SSE): hello · change (id = seq, Last-Event-ID resume) · scan · thumb ·
      resync; 15 s pings. Change log gains photo_add/back/update/missing/remove, flag, trash,
      restore (old clients ignore unknown kinds).
- [x] `GET /photos/sections?by=day|month|year` (count, start offset, key_ids) with all filters.
- [x] `GET /thumbs?ids=…&size=256|512|1024` → `application/x-p3k-thumbs` records
      (u8 id_len, id, u32be len, WebP); len 0 = queued at the thumb worker's front.
- [x] Extended EXIF columns (lens, focal, f-number, exposure, ISO, GPS) at index time +
      `backfill_meta` for existing RAWs.
- [x] Also: `GET /photos/{id}/original` (Range), `GET /library/summary` (sidebar counts),
      `GET /library/duplicates` (exact, by fingerprint). Filter params on /photos, /count, /ids,
      /sections: kinds, source, favorite, hidden, deleted, pairs, date_from/to, camera, lens,
      name, gps, edited. No params = legacy RAW-only view (PWA and iOS unchanged).
- [x] Server lifecycle: `photoshopper --server` (existing memory-capped systemd-run transient
      unit) — Photos calls it; a separate p3k.service unit is not needed.

### A1 design notes (2026-12-10; BUILT the same day, see status below)
- App id `dev.lumen.Photos` (lumen-apps convention, not dance.duckduck.*), crate `photos/`,
  binary `lumen-photos`; data/dev.lumen.Photos.desktop + icon; add to install.sh pairs.
- Modules: api.rs (ureq, X-Client-Id, `photoshopper --server` when /api/health fails; SSE on
  a thread → channel), library.rs (mirror = every item incl. hidden/rejected/pairs flags,
  fetched kinds=all&include_rejected&hidden=include in 500-pages, cached as JSON in
  ~/.cache/lumen-photos with head seq; scopes filtered client-side), layout.rs (pure, unit
  tested: square + justified rows per day section, float tile size, y-prefix + binary search,
  item→rect for zoom anchoring), thumbs.rs, view.rs, main.rs.
- Server needs one more endpoint: `GET /photos/items?ids=` (rows for photo_add/update changes).
- Grid: NOT uniform_list (variable rows); a div with overflow_y_scroll + track_scroll on a
  ScrollHandle, a spacer of full height, only visible tiles as absolute children; lumen_ui
  scroll::smooth overlay on the handle. Ctrl+scroll zoom = own capture canvas painted BEFORE
  the smooth overlay (GPUI capture runs in paint order; smooth stops propagation).
- Thumbs: bulk `/thumbs?size=512` → decode WebP (image 0.25, webp feature) → downscale to tile
  need → BGRA `Arc<RenderImage>` (image::Frame) in a byte-budget LRU (~192 MB); evict with
  `cx.drop_image(img, Some(window))`; len-0 records → single `/thumb`/`edited_thumb` (2 at a
  time) or wait for the SSE `thumb` event.
- Levels: Years · Months · All Photos (Days = All Photos zoomed in, with day headers).
- Headless test: lumen/target/release/lumen-comp --backend headless --shell --spawn
  lumen-photos --shot SECS:out.png (scripted input `--shot SECS:key:…|click:X,Y`), against a
  scratch P3K on another port (P3K_URL), mdns patched off, fake HOME.

### A1 Library grid (the core)

**Status 2026-12-10: built** (`photos/`, 11 unit tests). Verified headless on lumen-comp against a
scratch P3K (488 synthetic photos, 3 videos, 16 screenshots): sections by day/month, square and
justified layouts, keyboard selection + shift ranges, `.` favourite synced to the server and back via
SSE, video duration badges, Delete → Recently Deleted → ctrl-R restore (server trash round-trip),
zoom-out past the smallest tile into Months, Years/Months cards with 1024 px key photos, settings
persisted. Not verified: ctrl+scroll / pinch zoom and the tile glide (headless can't scroll), a run on
the real 13k library, Open (xdg-open stand-in until A2). Keys: ctrl-l hide, ctrl-j layout,
ctrl-1/2/3 levels, 0–5 rating, x reject.
- [ ] Crate `photos/`, window via `lumen_ui::app::paced()`, remembered size, dock entry +
      icon, single instance (second launch raises, passes args).
- [ ] p3k client + mirror: first sync from `/photos` (cursor pages, background), then SSE;
      generation ids drop stale results (as Files' listing).
- [ ] **All Photos** grid in **two layouts, both first-class**: square tiles (Apple Photos)
      and justified rows (P3K web/gallery, from aspect ratios); toggle in toolbar/View,
      remembered per scope. Virtualised rows, day headers (date + place/camera line), newest
      at the bottom like Photos (scroll starts at the end).
- [ ] **Continuous, smooth zoom** (user 2026-12-10): tile size is a float, not steps.
      Ctrl+scroll / pinch / Ctrl+= scale the grid live around the pointer (anchor photo stays
      under the finger); layout recomputed per frame (cheap: rows only for the visible span +
      prefix sums of row heights per section), thumbs switch resolution with hysteresis
      (256/512/1024) and crossfade, never pop. Release settles on a spring to the nearest
      comfortable size.
- [ ] Layout switch square ↔ justified animates: each visible tile glides from its old rect
      to its new one (lumen-motion spring, crop interpolates from square to full aspect).
- [ ] Zoom past the smallest tile continues into Days › Months › Years (key-photo cards from
      `/photos/sections`), tiles morphing into their section card; zooming into one tile
      past the largest opens the viewer from it. One gesture across all levels, as Photos.
      Segmented Years/Months/Days/All stays for clicks.
- [ ] Date scrubber on the right edge: drag shows a glass bubble with month/year.
- [ ] Thumbs: disk cache (id + edited_at), decode off the UI thread, RAM LRU sized by
      visible rows × 3 screens; placeholder = dominant colour from the mirror; never block a
      frame. Edited photos show `edited_thumb`.
- [ ] Badges: video duration, RAW, RAW+JPEG, edited, favourite heart, stars on hover,
      rejected dimmed (hidden unless "Show Rejected").
- [ ] Selection (Files model): click, Ctrl, Shift range, rubber band, Ctrl+A, arrows grid-aware,
      Esc; status "N photos, X selected".
- [ ] Targets: 50 000 items, scroll at display rate (240 Hz hw, `LUMEN_HEADLESS_VBLANK=1`
      headless), cold open to first thumbs < 400 ms from mirror, RSS < 500 MB.

### A2 Viewer

**Status 2026-12-11: built** (`photos/src/viewer.rs`), headless-verified on the scratch library:
zoom-from-tile open and back into the tile, thumbnail → 2048 px `edited_preview` (neighbours
preloaded, 7 kept), wheel/Ctrl+scroll zoom at pointer, touchpad scroll pans when zoomed, drag pan,
double-click / `Z` fit ↔ 100 %, ←/→ + arrows + drag/2-finger swipe step with a slide, toolbar
(back, ♥, info, Edit in Photoshopper = E1 via `photoshopper /#/edit/<id>`, delete/recover), info
pane (`I`/Ctrl+I: date, stars, camera/lens/exposure, size, kind, path + Show in Files, OSM map
link, client-side RGB histogram of the edited look), video poster + play in the default player.
Trash/reject/hide in the viewer moves on to the next photo. Not done: filmstrip, compare,
tiles past the preview's resolution, inline video (A6), albums/galleries in the info pane (A3).
Not verified: real pinch/scroll gestures, Show in Files, Edit deep link on the live display.
- [ ] Double-click / Space / Enter opens the photo in the window (Photos zoom-from-tile
      spring, lumen-motion); Esc / pinch-in returns to the tile.
- [ ] Progressive: tile thumb → 1600 px `edited_preview` → tiles from `edited_preview` at
      higher long edge when zoomed past 1:1 of the preview (or full render on demand).
- [ ] Zoom/pan: scroll, Ctrl+scroll, double-click toggles fit/100 %, `Z`, drag pans with
      inertia; arrows / swipe = next/prev with slide; filmstrip strip (toggle) at the bottom.
- [ ] Floating glass controls (auto-hide): back, ♥, ★, info, edit, share, rotate, delete.
- [ ] Info inspector (sidebar pane right, Cmd+I): title, date, camera/lens/exposure,
      dimensions/size/file path (reveal in Files), histogram, rating, albums, galleries it is
      published in, phone-sync state, keywords/caption (A5), map pin when GPS.
- [ ] Video: play inline (see A6 decision), scrubber, mute, poster; Live-photo-style short
      clips loop on hover later.
- [ ] Compare (select 2–4, `C`): side by side, linked zoom/pan.

### A3 Organise

**Status 2026-12-11: part 1 built** (`photos/src/organize.rs`), headless-verified on the scratch
library: Albums in the sidebar (P3K albums, counts, published marker), open, Ctrl+N / + new album
from the selection (sheet), rename and delete from the album's context menu (delete of a published
album says its gallery goes offline), drag photos onto a sidebar album, Add to Album… picker,
Delete in an album = remove from album (Shift+Delete deletes), Duplicates collection (exact,
grouped "N copies"), tile context menu, undo/redo (Ctrl+Z / Ctrl+Shift+Z, Ctrl+Y) for ratings,
favourite, hide, delete, recover and album membership, toasts with Undo, dragging photos out of
the window hands other apps the original files (RAWs left out). Root key context switches to
`PhotosSheet` while a sheet is open so letter shortcuts never fire while typing.
**Part 2 built 2026-12-11** (no server changes needed): cull mode (Ctrl+K: viewer + filmstrip,
0–5/X/. rate and move on, U = only unrated, hint line with unrated count), filmstrip in the viewer
(F) with stars/reject/favourite marks, rotate `[` `]` (recipe `rotation`, undoable), Copy / Paste
Adjustments (Ctrl+Shift+C / V; `/edits/batch` merge without crop, rotation, export; undo restores
each photo's own recipe or clears it), Recently Imported (one section per card/upload batch from
`/import` + its sessions). Headless-verified on scratch.
Still to do: smart albums (server table), album folders + reorder, Hidden behind auth, burst
stacks, duplicate merge, Recent Days.
- [ ] Sidebar (Tahoe Photos): Library · Collections (Recent Days, Favourites, Recently
      Imported (by import batch), Screenshots, Videos, RAW, Edited, Rejected, Duplicates,
      Hidden (auth: password/PAM like lumen-lock), Recently Deleted) · Albums · Smart Albums ·
      Galleries · Slideshows · Devices (SD cards, iPhone) · Folders.
- [ ] Albums: create (Ctrl+N from selection), rename inline, delete (purge gallery warning
      as P3K does), reorder, drag photos onto an album, folders of albums (needs `parent_id`
      on `photo_albums`).
- [ ] Smart albums: saved filter (rating ≥, kind, camera, lens, date range, album, edited,
      favourite, keyword) stored server-side (new `smart_albums` table) so web/iOS see them.
- [ ] Ratings and culling everywhere: 0-5 keys, X reject, `.` favourite, `[` `]` rotate,
      Delete → Recently Deleted (with undo toast), H hide. Undo/redo stack for all of it
      (Ctrl+Z), sent as ops.
- [ ] **Cull mode** (P3K review, native): fullscreen one-up, number keys rate + auto-advance,
      X reject, filmstrip shows marks, "only unrated" filter, burst groups (same second ±1)
      collapse into a stack with a pick.
- [ ] Duplicates: exact (content_hash) now; near-duplicates (perceptual hash) in A5; merge =
      keep best, trash the rest.
- [ ] Copy/paste adjustments between photos (Ctrl+Shift+C/V), via `/edits/batch`.

### A4 In and out (Lumen integration)

**Status 2026-12-11: part 1 built** (`photos/src/share.rs`; P3K `/batch_render` got `long_edge` +
`quality`), headless-verified on scratch: Share button (grid toolbar + viewer) and menu; Export
sheet (Ctrl+Shift+E: JPEG through the edit at Full/4096/2048/1080, High/Medium, or Originals with
their .xmp; videos copied) → new folder in ~/Downloads (never ~/Pictures, a library root),
progress toast, [Show in Files]; Copy (Ctrl+C: one photo = image/jpeg of its edit at 4096 px,
several = uri-list) via wl-copy; Set as Wallpaper (edit at 3840 px → ~/.local/share/lumen/
wallpapers, `wallpaper =` in settings.conf); Open in Default App; files/folders dropped on the
window import (ARW → P3K upload session, fingerprint-deduped, dated folder; other pictures →
Pictures/Imports/<date> + /scan); Galleries sidebar section + album menu: Publish as Gallery…,
Copy Link, Open, Sync Now, Take Offline… (confirm), subtitle "Gallery · N online". Shown only
when the server has R2 set up.
Not here yet (need Lumen pieces that don't exist): lumen-share / AirDrop, SD-card sheet, dock-icon
drops, screenshot banner, Spotlight provider, wallpaper shuffle, Sync to iPhone, QR popover.
- [ ] Import sheet: SD card appears in Devices + the existing `--watch` banner opens Photos
      instead of the PWA. Grid of card thumbs (`/sdcards/{hash}/photos`), "Already imported"
      greyed by fingerprint, select / Import All New, destination batch name, progress from
      SSE, then "Delete imported from card" (P3K verified clear, asks).
- [ ] Drop files/folders onto the window or the dock icon → import (chunked sessions; non-RAW
      imports land in ~/Pictures/Imports/<batch>), Files' clipboard paste works too.
- [ ] AirDrop (lumen-drop) received photos: banner [Add to Photos] → import into "From
      iPhone" album; optional auto-add for files from paired iPhone.
- [ ] Share button / menu → `lumen-share` with rendered JPEGs (`/export`, size presets:
      original, 4096, 2048, as published), AirDrop/LocalSend, Copy (image/png + uri-list),
      Save to folder, Set as Wallpaper (lumen settings `wallpaper=`), Open With.
- [ ] Export dialog (Ctrl+Shift+E): format JPEG/PNG/original RAW + XMP, long edge, quality,
      naming, → `/batch_render` job with progress; reveal in Files when done.
- [ ] Publish: "Add to Gallery…" (album → P3K publish target), Galleries section shows each
      target: status, link, QR popover, sync now, refresh link, take down.
- [ ] Phone: "Sync to iPhone" toggle (P3K sync set), "On the iPhone" collection.
- [ ] Screenshots: Lumen screenshot banner gets [Show in Photos]; Super+Shift+3 files appear
      live (watcher → `/scan` for the folder, or server inotify).
- [ ] Activities / Spotlight provider: "photos from august", "a7 iii 5 stars", album names →
      results with thumbs; Enter opens Photos at that query. (Needs a provider protocol in
      lumen-launcher; define it here, reuse for Files.)
- [ ] Wallpaper: "Use as Wallpaper" + a "Wallpaper shuffle from album" option in Lumen
      Settings › Wallpaper reading the album via P3K.

### A5 Find and remember

**Status 2026-12-11: part 1 built** (`photos/src/search.rs`, `find.rs`; P3K a30aff4 captions +
keywords: columns, `POST /photos/meta`, `GET /keywords`, "meta" change, XMP dc:description /
dc:subject). Search field (Ctrl+F or toolbar button) narrows the current view as you type: words
(file name, caption, keywords, camera, lens), years, months ("aug", "august 2025"), today /
yesterday / this-last week / month / year, ★4 / 4* / ****, fav, edited, video, raw, screenshot,
camera names (a7 iii → ILCE-7M3); subtitle "N results · tokens", Esc closes. Info pane: caption
and keywords (chips with ×, suggestions from the library). Keywords sheet (Ctrl+Shift+K, menu)
for a selection. Both undoable. Enter/Esc in our fields are handled by the root (its
PhotosSheet context outranks the field's own keys). Also fixed: P3K sends exposure as text
("1/160"); the client read only numbers and would have failed to load the real library.
Still to do: semantic search, Places map, People, Memories, For You; token chips UI; album
names as tokens; Ctrl+A in lumen-ui TextInput.
- [ ] Search field (Ctrl+F, toolbar): tokens for date ("2026", "august", "last week"),
      camera, lens, filename, album, kind, rating (`★4`), favourite, edited; token chips like
      Photos; results as a grid with counts per token.
- [ ] Keywords + captions: P3K columns + `/changes`; written to XMP sidecars so they travel.
- [ ] Semantic search (wanted, 2026-12-10; opt-in, local only; part of P3K): CLIP-style
      image embeddings by a low-priority P3K worker (ONNX on CPU like RawForge denoise, or
      the NVIDIA GPU when awake), memory-guarded, paused while the user is active on battery;
      `GET /search?q=` mixes text tokens + embedding similarity; PWA/iOS get it too.
- [ ] Places: map of GPS photos (iPhone/HEIC; a7 III has none unless phone-tagged): OSM raster
      tiles cached, respecting the tile usage policy (or a self-hosted style later);
      clusters with counts; "Places" sidebar item hidden when no GPS data.
- [ ] People (wanted, 2026-12-10; opt-in, local only; part of P3K): face detection +
      embeddings + clustering in a P3K worker (same guards), tables `faces`, `people`; API to
      name, merge, split, hide a person, confirm/reject suggestions; changes through the change
      log. Photos: People grid (round key faces), person page, face boxes in the viewer
      (Info › People), "Is this X?" review. Biggest RAM/CPU item: own phase gate, run the
      first pass overnight on mains power.
- [ ] Memories: "On this day", trips (date + place clusters), best of month (rating), each
      playable as a P3K beat-cut slideshow with WetOwl music (slideshow `plan`/`derive` API),
      [Save as Slideshow] → Slideshows section.
- [ ] Featured/For You on the Library start: a few cards, refreshed daily; no notifications
      by default.

### A6 Native polish (toolkit work, shared with Files)
- [ ] Pinch + swipe gestures in GPUI on Wayland (`zwp_pointer_gestures_v1`; Lumen already
      forwards them): patch our pinned zed rev in a fork, expose to lumen-ui. Pinch zooms the
      grid levels and the viewer; 2-finger swipe = next/prev.
- [ ] Drag out to other apps (GPUI can't start one: patch, same fork) — photos dragged into
      Firefox/Discord/Files get rendered JPEGs.
- [ ] Video playback (phone clips + a7 III 4K): decision GStreamer (vaapi decode on the Intel iGPU, appsink RGBA →
      GPUI image at video rate) vs libmpv software render API. Pick after a 1080p/4K test
      on the box; fallback = open in the default player.
- [ ] Menu bar menus: Photos' File/Edit/Image/View/Window commands once Lumen gets an app-menu
      protocol (today the menu bar only has generic window actions).
- [ ] Slideshow (`Ctrl+Shift+S` quick play): fullscreen, Ken Burns, crossfade, WetOwl music
      or none; render to video via P3K.
- [ ] Accessibility: full keyboard, focus rings, labels for screen readers when GPUI has AT-SPI.
- [ ] Light/dark/accent from Lumen, `rekordbox` palette ignored here.

### E Editing (native, staged)
- [ ] E1 Deep link: "Edit in Photoshopper" opens the PWA editor at `#/edit/<id>` in the
      Photoshopper chromium window (exists today); Photos refreshes from the change log on
      save. Ships with A2.
- [ ] E2 Adjust panel (Photos-style, sidebar pane right): Auto (P3K `auto_tone`), Light
      (exposure, highlights, shadows, contrast, black point), Colour (saturation, vibrance,
      temperature, tint), B&W, presets and LUTs (`/luts`, `/presets`) as a thumbnail strip,
      Revert to Original. Each slider writes the recipe; preview via `preview_edit` at ~800 px
      debounced 60 ms while dragging, 1600 px on release; autosave like the PWA's `commit()`.
- [ ] E3 Crop/straighten/rotate/flip with aspect presets, drawn natively over the preview
      (pure geometry, no server round trip while dragging).
- [ ] E4 Denoise (P3K AI denoise clones) and lens correction toggles, with job progress.
- [ ] E5 (decision later) native GPU pipeline: port the recipe pipeline to wgpu shaders for
      real-time sliders; the server stays the reference renderer for exports and galleries.
      Only if E2 latency on the box is not good enough.

## 3. Order

S0 (media kinds, flags, events, sections) → A1 → A2 + E1 → A3 → A4 → E2/E3 → A5 → A6 (pinch
right after A1: continuous zoom is built for it; Ctrl+scroll covers it until then) → E4 → E5 if needed.

First usable milestone ("daily driver for browsing"): S0 minus trash + A1 + A2 + E1 + ratings
from A3. Then Photos replaces Photoshopper in the dock; the PWA window stays reachable from
"Edit in Photoshopper" and for slideshow editing / publish admin until those are native.

## 4. Testing

- Fake P3K fixture server (Python, small, deterministic ids/thumbs) for headless runs and
  Rust integration tests; real P3K only against a scratch library (`PHOTOEDIT_PHOTOS_ROOT` in a
  temp dir, own DB): never write ratings/albums/trash/publish ops into the real library during
  tests.
- Headless screenshots via Lumen `--shot`; scroll fps with `LUMEN_HEADLESS_VBLANK=1`;
  `LUMEN_PROFILE=1` on the hardware run.
- Memory guard on long runs (15 GB box): cap thumb RAM, reap test servers, never run CLIP/faces
  workers during interactive tests.
- Hardware checklist entries for gestures, video, drag out, import from a real card.

## 5. Risks

- Server-render latency for E2 sliders on the iGPU box (P3K render_gpu): measure early; E5 is
  the escape hatch.
- Non-RAW indexing changes P3K's catalog assumptions (thumb worker, render cache budget,
  publish): keep `kind=raw` the default for the PWA and iOS until they opt in.
- ~/Pictures size: first scan of a big screenshot/phone folder must be background and
  resumable; thumbs for videos are expensive (ffmpeg, cap concurrency).
- GPUI fork for gestures/drag-out: keep patches small, rebase with the pinned rev.
- Trash + galleries: deleting a published photo must never remove its only copy.
- Map tiles: public OSM tiles have a usage policy (no bulk prefetch, proper User-Agent
  without personal data); cache conservatively.

## 6. Decisions (user, 2026-12-10)

1. Dock name **Photos**; Photoshopper stays the engine and pro editor.
2. Index **both** the camera library and Pictures folders, **clearly apart** (source column,
   separate sidebar sections, All · Camera · Pictures scope).
3. **Both** grid layouts (square + justified) with **smooth continuous zoom** in and out.
4. Faces and semantic search **yes**, built **in Photoshopper** (server workers + API) so every
   client shares them; Photos is the main UI for them.
5. Videos: **both** phone clips and a7 III camera video (posters, scrub strips, optional proxies).
