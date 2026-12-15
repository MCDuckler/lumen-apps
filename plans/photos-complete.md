# Lumen Photos: feature-complete Photoshopper client + UI revision

Written 2026-12-15. Follows plans/photos.md (S0, A1–A5 part 1 built). Goal: everything P3K can do is
reachable from Photos, natively, so the PWA is never needed on this machine. Photos becomes the
main Photoshopper client; the PWA and iOS stay for the phone.

**Rule for every phase: port capabilities, not the PWA's UI.** The PWA is the feature list and
the API reference, never the layout. It grew screen by screen on a phone-first web stack, so
don't carry these PWA habits over:
- one long scroll of ~45 sliders in the editor; a field-picker dialog for every copy/paste;
- separate pages (Library / Review / Import / Galleries / Slideshows / Settings) with their own
  toolbars, instead of one window where a mode is a state of the selection;
- icon-only toolbars, `title=` tooltips as the only labels;
- presets with hand-picked shape/colour icons instead of thumbnails of the look;
- settings that show server internals (render cache "Stale/Queued/Budget/Policy") as the user's job;
- review/cull effects (particles, flash) and swipe-only controls that need a touchscreen.
The model for Photos is macOS Tahoe Photos plus a Lightroom-grade editor panel. Each
section below says how the native version differs.

---

## 0. Audit (2026-12-15)

### 0.1 What Photos already covers
Grid (square/justified, levels Years/Months/All, zoom slider), Camera/Pictures scope, viewer
(zoom/pan/step, info pane, histogram), favourite/rating/reject/hide/trash/restore + undo, albums
(create/rename/delete/drag/add), duplicates (exact), Recently Imported, cull mode + filmstrip,
rotate, copy/paste adjustments (everything except crop/rotation/export), export sheet, copy to
clipboard, wallpaper, drop import, galleries (publish/link/sync/offline, QR), search tokens,
captions + keywords, Show in Files, Edit in Photoshopper (opens the PWA).

### 0.2 Parity gaps (P3K can, Photos can't): the scope of this plan
| Area | P3K API | Gap in Photos |
|---|---|---|
| **Editor** | `/photos/{id}/edit` PUT/DELETE, `preview_edit`, `auto`, `auto_tone`, `histogram`, `/luts`, `lut_preview`, `/collections` (LUT favourites), overlays `leaks`/`borders` | Nothing native; full recipe = light, colour, HSL 8×3, tone curve, B&W + mixer, sharpen, dehaze, grain ×3, vignette ×4, matte, split tone ×5, halation ×2, bloom ×3, light leak, film border, date stamp, rotation, crop, LUT + amount |
| Presets | `/presets` CRUD, `/presets/{id}/photos`, `apply-linked`, `preset_id` on save | Apply, save, linked presets ("update every photo using it") |
| Denoise | `/denoise`, `/photos/{id}/denoise` (+ preview), jobs + cancel, delete | Nothing |
| Renders | `prepare`, `render`, `rendered_jpeg`, `/batch_render` jobs + ZIP | Export covers part; no "full-quality JPEG" per photo |
| XMP | `/photos/{id}/xmp`, `/photos/batch_xmp` | Only copies sidecars that are already on disk |
| SD import | `/sdcards`, card photos + thumbs, `/import/card/{hash}`, verified `clear`, `/import/check` | Nothing (only drop import) |
| Upload import | `/import/sessions` pause/resume/retry/close | Drop import has no queue UI, no retry |
| Phone | `/sync/set` (full / web size), `/sync/prepare`, `phone` filter, `/pair/info` + QR | Nothing |
| Galleries admin | target `PATCH` (options), `plan`, `refresh_link`, `reconcile`, `check`, `status` | Options, link refresh, orphan cleanup, pre-publish plan |
| Slideshows | projects CRUD/ops/duplicate, `plan`/`derive`/`mix`, render jobs, video download, `/music/*` (WetOwl sign-in, search, browse, local, prepare, beatmap) | Nothing |
| Library admin | `/scan`, `/catalog/status`, `/catalog/cleanup`, `/library/roots`, render/thumb cache pause/resume/rescan/clear | Nothing (no Pictures-folders UI) |
| Browse | `sort` (capture/name/…), filters `min_rating`, `unrated`, `preset`, `folder`, `phone`; `/folders` | No sort, no filter bar, no Folders view |
| Cull | PWA quick-album key | No quick album; no burst stacks |

### 0.3 Beyond P3K today (server work, already promised in plans/photos.md §6)
Smart albums, album folders, near-duplicates, faces/People, semantic search, Places, Memories.
New in this plan: **Adjust Date & Time** (the a7 III clock runs a year ahead: "December 2027"
in the library is wrong) and **per-photo title**.

### 0.4 UI review: weak points found (headless screenshots on the real library, 2026-12-15)
Grid & chrome
1. **Star badges on every tile** (most of the library is ★5) are visual noise and hide the
   picture. → Show nothing by default; favourite heart + video/RAW+JPEG/edited glyphs bottom-left,
   small. Stars only on hover, in cull mode, or with View › Show Ratings.
2. **The toolbar changes shape between views.** Years/Months/All goes away in albums and search,
   the zoom slider and layout toggle go away in Months/Years, and the search field pushes
   everything sideways. → Fixed slots: [sidebar] · title · flexible space · level (Library only, the
   slot stays) · View menu button · Share · Search (expands over the flexible space, never
   moves the others).
3. **The toolbar is too dense**: two segmented controls, two layout icons, share and a slider all at the same weight.
   Scope (All/Camera/Pictures) is a filter, not a view → move it into a **View ▾** menu with
   layout, sort, filters, "Show Rejected/Hidden"; the active filter shows as a removable chip
   under the title. Zoom slider → pinch/Ctrl+scroll/Ctrl±, with a small slider in View only.
4. **Subtitle "December 2027"** under "Library" repeats the section header and shows the wrong
   clock. → Subtitle = count + active filters ("2,915 photos · Camera · ★4+"); the scroll
   date belongs in the date scrubber bubble.
5. **The status bar** ("2,915 photos") repeats the subtitle and takes a row. → Drop it. Selection
   count goes in the subtitle ("3 selected") and background jobs in a toolbar activity button.
6. **Month/Year cards: white title on bright photos is unreadable** (September 2026). →
   Bottom gradient scrim + text at the bottom-left (as Photos); key photo picked from highest
   rated/favourite, not the first.
7. **No visible selection state in justified layout except a thin outline + tiny check** → 3 px
   accent ring inset + checkmark badge 18 px; drag-select rubber band.
8. **Section header has no context**: "Monday, 6 December 2027 · 80 photos". → Day header +
   second line: place (when GPS) or the import batch / album name ("EllenTattoo"), and a
   [Select] link on hover; sticky header while its section scrolls.
9. **Empty states are bare** ("No Results", "No Recently Deleted Items"). → Icon + one line +
   what to do (search: suggestions of tokens/keywords/albums; Deleted: "Photos stay here 30 days").
10. **Loading has no feedback**: clicking Duplicates showed nothing for > 2.5 s (still the old
    view). → Switch at once, show a skeleton grid + spinner in the title; check whether this is also
    a bug.

Sidebar
11. **Wrong or confusing icons**: Edited = ★ (reads as rating), Duplicates = magnifier (reads as
    search), Hidden = ⋮ (reads as a menu), every album = the same folder. → Edited = slider glyph,
    Duplicates = two stacked squares, Hidden = eye-slash, albums = a 20 px rounded key-photo
    thumbnail (Photos does this), album folders = folder.
12. **Counts don't add up**: Rejected 3,346 > Library 2,915 (different scopes), Favourites/
    Videos/Screenshots without counts. → All counts follow the active scope; zero-count system
    collections are hidden (Screenshots/Videos in Camera scope); a count everywhere or nowhere.
13. **"Other" is a junk-drawer heading.** → Library · Collections (Favourites, Recently
    Imported, Videos, Screenshots, RAW, Edited, Duplicates) · Utilities (Rejected, Hidden,
    Recently Deleted) · Albums (with folders) · Smart Albums · Galleries · Slideshows · Devices
    (SD card, iPhone). Long albums lists: collapsible sections, and the sidebar remembers what's folded.
14. **The gallery marker (share glyph) is ambiguous**, and the album subtitle "Gallery · 389 online" next
    to 399 photos doesn't explain the 10 missing. → Globe glyph; subtitle "Published · 389 of 399 online ·
    10 rejected not published" with a [Gallery ▾] button in the album header.

Viewer
15. **The viewer keeps the sidebar and window chrome**, so the photo gets ~55 % of the window. → Viewer
    hides the sidebar (slides out), background goes near-black, toolbar becomes floating
    glass that auto-hides after 2 s idle; F = full screen.
16. **Icon-only toolbar with unclear glyphs** (list = filmstrip? bulb = info? sliders = edit).
    → Ordered and grouped: ‹ back | ♥ · ★ rating popover | ⓘ Info · Edit (text button, prominent) |
    Share · ⋯ (rotate, hide, show in Files, open with, adjust date) · 🗑. Tooltips with shortcuts.
17. **Info pane squeezes the photo and is cut off** (histogram clipped, no scroll affordance).
    → Inspector = floating glass panel (Tahoe Get Info) over the photo, scrollable,
    sections: title/caption · rating/flags · date (editable) · camera/lens/exposure in
    one dense block · histogram (always fully visible) · keywords · albums + galleries
    (chips, click to open) · phone-sync state · file (path collapsed to folder name, Show in Files).
18. **Caption/keyword fields** are grey slabs with no focus ring. → Inline-editable text that
    looks like text until hovered (Photos), keyword chips with an "+ Add" chip.
19. **Next/prev chevrons only on the right**, so you can't go back with the mouse. → Both sides, appear on
    hover near the edge.

Cull mode
20. **Sidebar and normal toolbar stay**; hint text "965 unrated · 0-5 rate · X reject ·
    . favourite" is tiny grey text. → Cull is its own full-window state: photo, big rating/
    flag readout (animated on change), filmstrip with marks, a bottom key legend that
    fades after first use, progress "312 / 965 unrated" as a thin bar. Quick-album key (A)
    + burst stacks (§C3).

Sheets & menus
21. **Export sheet: segmented controls have no visible selected state** (JPEG/Full Size/High
    read as plain text) and there's no destination, naming, or metadata option. → Real segmented
    controls; Destination (Downloads ▾ / Choose…), File names (original / title / sequence),
    Metadata (keep all / strip location / strip all), Format adds PNG and "Original + XMP"; size
    estimate line.
22. **The context menu has no Share, Export, Rate, or Set as Wallpaper**; "Paste Adjustments" disabled
    label overlaps the shortcut column when long. → Groups: Open/Get Info/Edit · Rate ▸ ·
    Favourite/Reject/Hide · Add to Album ▸ (recent albums inline + New…) · Share ▸ · Copy/
    Paste Adjustments · Rotate · Adjust Date & Time… · Show in Files · Delete.
23. **No menu bar menus** (app-menu protocol missing in Lumen) → until it exists, a "⋯" app
    menu in the toolbar with File/Edit/Image/View; every command reachable without the mouse.

General
24. **Headers jump in size and weight**: Library title 15 px bold, day header 20 px bold, card titles 22 px.
    → A type scale in lumen-ui tokens (title 13/semibold, section 17/semibold, large-title
    26/bold for album pages), applied everywhere.
25. **The accent blue is used for every sidebar glyph**, so nothing stands out. → Sidebar glyphs
    secondary colour; accent only for selection and the active item.
26. **No keyboard help** → `?` / Help › Keyboard Shortcuts sheet, generated from the keymap
    table (single source, also used by menus and tooltips).

---

## 1. Architecture changes

- **Command registry** (`commands.rs`): every action = id, title, shortcut, icon, enabled(ctx),
  run(ctx). Menus, context menus, toolbar buttons, the shortcut sheet and the command palette
  (Ctrl+Shift+P / "⋯ › Find Action") all read it. Fixes 23/26 and stops the drift between
  key handlers in main.rs/viewer.rs/organize.rs.
- **Split main.rs** (1 264 lines) into `app.rs` (state, routing), `toolbar.rs`, `sidebar.rs`;
  view state as an enum `Route { Library{level}, Collection(k), Album(id), Folder(path),
  Smart(id), Gallery(id), Slideshow(id), Device(card), Import, Settings }` + overlay
  `Mode { Grid, Viewer, Cull, Edit, Compare }`; back/forward history (Alt+←/→, mouse buttons).
- **Jobs centre** (`jobs.rs`): one model for P3K's long jobs (batch_render, denoise, publish,
  slideshow render, import sessions, sd import, music prepare) polled or pushed via SSE;
  toolbar activity button with a ring + popover list (progress, cancel, Show in Files).
  Replaces one-off toasts.
- **Local edit renderer** (§E0): Rust port of the PWA's WebGL `shader.js` pipeline (412 lines;
  iOS already has a Metal port) for real-time sliders on the display preview. Server stays
  the reference for exports, thumbs and galleries.
- **Server events**: add SSE kinds `job` (progress), `sdcard` (inserted/removed), `edit` (so
  an open editor reloads if another client saves).

---

## 2. Phases

Ordered by daily value. Each ends with headless verification on a scratch P3K (never the real
library, see plans/photos.md §4) + a CHECKLIST.md hardware entry.

### U — UI revision (first: everything after builds on it)
- [ ] U1 Command registry + shortcut sheet + "⋯" app menu (items 23, 26).
- [ ] U2 Toolbar rebuild: fixed slots, View ▾ menu (layout, scope, sort, filters, show
      rejected/hidden, ratings on tiles), filter chips, search that expands in place (2, 3, 4).
- [ ] U3 Sidebar rebuild: new grouping, icons, album thumbnails, scope-consistent counts,
      collapsible sections, hidden empty collections (11–14, 25).
- [ ] U4 Grid polish: badges (1), selection ring + rubber band (7), sticky two-line headers
      (8), card scrims + better key photos (6), empty/loading states (9, 10), drop the status bar (5).
- [ ] U5 Viewer: immersive mode, floating auto-hiding glass toolbar, both chevrons, grouped
      actions, floating inspector (15–19).
- [ ] U6 Type scale + colour tokens in lumen-ui, applied app-wide (24, 25).
- [ ] U7 Sheets: real segmented controls everywhere; export sheet v2 (21); context menu v2 (22).
- [ ] U8 Navigation history (back/forward) + route restore on launch.

### E — Native editor (the biggest gap)
- [x] **E0 Renderer decision spike (½ day)**: (a) server `preview_edit` at 1200 px round-trip
      while dragging on this box; (b) Rust CPU port of shader.js on rayon at 1600 px
      (target < 16 ms for the common stages, halation/bloom/grain on a ½-res pass). Pick (b)
      if (a) > 80 ms. GPU (wgpu) only if (b) misses: GPUI can't take custom shaders, so wgpu
      means render-to-texture + copy into a RenderImage per frame.
      Parity test: the same recipe through server and local renderer on 20 library photos,
      ΔE < 2 average, saved as `photos/tests/render_parity.rs` with fixtures.
- [x] E1 **Edit mode** (done 12-15; filmstrip still open) (Enter `E` in viewer/grid): photo left, inspector right (solid pane, not
      glass: it's a working surface). Top: Auto ▾ (Auto / Light only), Before/After (hold `\`
      or split slider), Reset, Undo/Redo, Done. Bottom: filmstrip to move between photos
      without leaving Edit.
- [x] E2 Inspector (done 12-15 incl. curve + Film Extras; typed values still open), **grouped and collapsible, not one scroll**: Light (exposure, brightness,
      contrast, highlights, shadows, whites, blacks), Colour (temp, tint, vibrance,
      saturation), Colour Mix (8 hue swatches → H/S/L for the chosen one, not 24 sliders),
      Curve (draggable 5-point curve on the histogram), Black & White (amount + 8-band mixer,
      same swatch UI), Detail (sharpening, dehaze), Effects (vignette 4, matte, grain 3, split
      tone with two colour wells + balance, halation, bloom), Overlays (light leak picker
      with thumbnails + amount, film border picker, date stamp toggle + text). Each group
      header has an on/off toggle (bypass) and a reset; collapsed groups show "edited" dots.
      Sliders: double-click resets, Alt+drag = fine, scroll = step, value typed in place.
- [x] E3 Looks (done 12-15; search still open): LUTs (`/luts`, thumbnails rendered with the current photo via the local
      renderer, favourites = `/collections`, search, amount slider) and presets (thumbnail of
      the look on this photo instead of shape/colour icons; save current, rename, delete,
      "Update preset from this photo", linked photos count + "Apply to all linked" =
      `apply-linked`). Hover a look = live preview on the photo.
- [x] E4 Crop & rotate mode (done 12-15; flip + custom ratio open) (`C`): handles, rule-of-thirds overlay, aspect presets (free,
      original, 1:1, 4:5, 3:2, 16:9, custom), 90° rotate/flip, drawn natively, no round trip.
      Straighten needs a recipe field (`straighten` degrees) on server + shaders: server
      change, ships with E4.
- [ ] E5 Histogram with clipping toggles (J shows clipped highlights/shadows on the photo),
      RGB/luma, live from the local renderer.
- [ ] E6 Copy/paste adjustments v2: Ctrl+Shift+C copies all; Ctrl+Alt+C opens a compact
      checklist by group (not the PWA's per-field dialog); paste to many = `/edits/batch`.
      Sync edits across selection (edit one, "Sync to N selected").
- [ ] E7 AI Denoise: viewer/editor ⋯ › Denoise… sheet with a 1:1 loupe before/after
      (`denoise/preview`), strength, then a job in the jobs centre; result appears as the
      `-NR` clone stacked with its original ("Open Denoised", "Delete Denoised").
      Batch denoise from a selection.
- [x] E8 Save model (done 12-15): autosave on idle (500 ms) via PUT; `edit` SSE reloads if another client
      changed the same photo; Revert to Original = DELETE with undo.

### C — Culling & organising, finished
- [ ] C1 Sort (date ↑↓, name, rating, imported, edited) + filter bar (rating ≥, unrated,
      flags, kind, camera, lens, preset, edited, on phone, date range): View ▾ + chips.
- [ ] C2 Folders view (`/folders`, Pictures roots tree) in the sidebar under Devices/Library.
- [ ] C3 Burst stacks (same second ±1, same camera): one tile with count; expand in place; in
      cull, a stack opens as a compare strip, pick keeps one and rejects the rest (undoable).
- [ ] C4 Compare (2–4, `C` in grid when multiple selected): linked zoom/pan, rate each.
- [ ] C5 Cull quick-album (A = add to "last used album", Shift+A choose), "Review this
      album" entry from album header.
- [ ] C6 Album folders + reorder (server: `parent_id`, `position` on `photo_albums`), album
      header with cover, title, date range, [Slideshow] [Share ▾] [Gallery ▾] buttons.
- [ ] C7 Smart albums (server table `smart_albums`: filter JSON; endpoints CRUD + used by
      `/photos?smart=id`): editor sheet with rule rows (Photos' "match all/any").
- [x] C8 **Adjust Date & Time** (done 12-15; 594 a7 III photos 2027-12-05/06 → 2026, camera dates kept; XMP write open) (server: `capture_dt_override` + `time_shift` op, written to
      XMP `photoshop:DateCreated`; recompute sections): sheet for a selection — set exact or
      shift by offset, preview of first/last; "Fix camera clock" = shift a whole import batch.
      The a7 III's year-ahead clock is the motivating case.
- [ ] C9 Duplicate merge (keep best by rating/edit, trash rest, albums merged) + near-dupes
      when the server has perceptual hashes.
- [ ] C10 Hidden behind authentication (PAM via lumen-lock's helper) + "Show Hidden" toggle.

### I — Import & devices
- [ ] I1 SD card in sidebar Devices (`/sdcards`, new `sdcard` SSE): import view = card thumbs
      in the normal grid, "Already imported" collapsed section, select / Import All New,
      album name (suggested from date), progress in jobs centre; afterwards banner "Erase
      imported photos from the card…" (verified `clear`, confirm with count).
      `photoshopper --watch` banner → opens Photos at the card instead of the PWA.
- [ ] I2 Import queue for drops/uploads (sessions: pause, resume, retry failed, cancel) in the
      jobs centre; File › Import… (portal file chooser) and Ctrl+V of files.
- [ ] I3 iPhone/AirDrop via lumen-drop: received photos → banner [Add to Photos].
- [ ] I4 Pair a phone: Devices › iPhone shows `/pair/qr.png` + connection state.

### P — Publishing, phone, sharing
- [ ] P1 Gallery inspector (album header ▸ Gallery ▾ or Galleries section): link, QR, status,
      what will change before Sync (`plan`), options (target PATCH: title, cover, …: whatever
      the target model has), Refresh link, Remove orphaned files (`reconcile`), Take offline.
- [ ] P2 Sync to Phone: context menu + inspector toggle, Full quality / Web size
      (`/sync/set`), "On the Phone" collection with a sidebar count, prepare job progress.
- [ ] P3 Full-quality JPEG per photo (`render`/`rendered_jpeg`) as Share › "Save JPEG…",
      XMP export for a selection (`batch_xmp`) in Export sheet's Original + XMP.
- [ ] P4 Share sheet via lumen-share when it exists (AirDrop/LocalSend/apps), Copy, Wallpaper.

### S — Slideshows
- [ ] S1 Slideshows section: list (poster, duration, song), create from selection/album
      (`derive` + `plan`), duplicate, delete, rename.
- [ ] S2 Player: fullscreen presentation of a project (native, timeline from the project
      JSON, music from `/music/tracks/{id}/audio`), or play the last render's video.
- [ ] S3 Render: render job + download/Show in Files + Share.
- [ ] S4 Music: WetOwl connection (sign in), search/browse/favourites/local, prepare + beatmap.
- [ ] S5 Native timeline editor (shots on a beat ruler, re-plan unlocked, replace photo, per
      shot framing/crop, loop selection). Largest single item; until done, S1's "Edit
      Slideshow…" opens the PWA editor at that project, the one remaining PWA hand-off.

### L — Library & settings
- [ ] L1 Settings window (Ctrl+,), panes: **General** (default scope, ratings on tiles,
      autosave), **Library** (Pictures folders = `/library/roots` add/remove, rescan, last scan
      result, cleanup missing files = `/catalog/cleanup` with a preview count), **Phone &
      Sync**, **Galleries** (R2 status/check), **Background Work** (one line per worker:
      "Thumbnails: up to date" / "Rendering 34 previews", Pause all; cache sizes with
      [Free Space…], no raw budget/policy fields), **Server** (local or remote URL + token,
      for the p3k tunnel), **About**.
- [ ] L2 Server health in the UI: offline banner with [Start] / [Retry], version mismatch
      warning (server lacks an endpoint → feature hidden, not an error toast).

### F — Find & remember (server ML, carried over from plans/photos.md A5)
- [ ] F1 Search v2: token chips, album/keyword/person tokens, suggestions dropdown, results
      grouped (Top, Albums, Keywords, Photos).
- [ ] F2 Semantic search, F3 People, F4 Places, F5 Memories / For You: unchanged from
      plans/photos.md A5, after the parity phases.

### N — Native toolkit work (shared with Files, from plans/photos.md A6)
Pinch/swipe gestures, drag out, inline video (GStreamer vs libmpv decision), app menus via
a Lumen protocol, AT-SPI. Inline video is needed for S2 when a slideshow has a rendered video.

---

## 3. Order and milestones

1. **U1–U8** (UI revision): ~1 week of work; nothing new to learn, every later phase uses it.
2. **E0 spike → E1–E3, E8**: "edit natively" milestone. After this, Edit in Photoshopper
   leaves the viewer (kept in ⋯ for one release).
3. **C1, C8, C3, C4, C5**: culling finished (sort/filter, date fix, bursts, compare).
4. **I1, I2**: imports without the PWA. **Milestone: PWA not needed for daily work.**
5. **E4–E7, P1–P3, L1–L2, C2, C6, C7, C9, C10**: parity on everything else.
6. **S1–S4**, then **S5**. **Milestone: feature complete**, PWA = phone only.
7. F, N in parallel as appetite allows.

Server changes in this plan (photo-edit, branch lumen-photos): SSE `job`/`sdcard`/`edit`,
`straighten` recipe field (server + shader.js + iOS Metal + Rust port), `capture_dt_override`
+ time-shift op, `photo_albums.parent_id/position`, `smart_albums`, photo `title`. Each with
tests in tests/, PWA/iOS untouched unless they opt in.

## 4. Testing

- As plans/photos.md §4: scratch P3K (own root, DB, cache, fake R2, mdns off), Lumen headless
  `--shot` scripts per phase in `photos/tests/shots/*.sh` with expected PNGs reviewed by eye.
- Renderer parity test (E0) runs in `cargo test`; the server-side reference images are generated
  once by a script and committed as fixtures (small, 256 px).
- Command registry test: every command has a title, unique shortcut, and is reachable from a
  menu.
- Never write to the real library in tests: real-library screenshots are read-only runs (no
  clicks on rate/delete/publish).

## 5. Decisions (user, 2026-12-15)
1. **Editor renders locally in Rust.** Refactor what the Python server does into Rust for the
   best performance; long term the Rust build may **retire the Python P3K server**. So E0 is
   no longer a spike: build a `p3k-render` crate (recipe model = serde mirror of EditRecipe,
   pipeline stages ported from server pipeline.py + shader.js, rayon, tiled) used by the editor
   now and by a future Rust server (exports, thumbs, galleries) later. Parity tests against the
   Python renderer gate every stage.
2. **Slideshow timeline editor stays in the web app** (S5 dropped; "Edit Slideshow…" opens the PWA).
3. **No remote-server support** in Photos (L1 has no Server pane).
4. **Shift the 2027 a7 III batch back one year** once C8 (Adjust Date & Time) exists.
