/*
 * Gallery front-end. Reads ./manifest.json relative to /g/<slug>/ and lays the
 * photos out as a justified contact sheet, each one in the editor's film frame.
 * No framework, no build step.
 *
 * Batch delivery lives here too: pick photos, then either take a .zip (built in
 * the browser, store-only — JPEGs do not compress) or hand them to the OS share
 * sheet, which on iOS offers "Save N Images" straight into Photos.
 */

const $ = (id) => document.getElementById(id);

const state = {
  slug: null,
  manifest: null,
  photos: [],
  index: 0,
  selecting: false,
  picked: new Set(),      // photo key (p.k)
  cells: new Map(),       // photo key → its cell node, built once and reused
  lastWidth: 0,
  busy: false,
};

const TARGET_ROW_H = 300;   // px, before justification
const MAT = 16;             // film-frame mat width in the grid, px per side
                            // (must match --mat-pad in .frame, or rows overflow)

// ------------------------------------------------------------------ theme

const THEME_KEY = 'psgallery.mode';
function applyMode(mode) {
  if (mode) document.documentElement.setAttribute('data-mode', mode);
  else document.documentElement.removeAttribute('data-mode');
}
try { applyMode(localStorage.getItem(THEME_KEY)); } catch (_) { /* private mode */ }

function isDark() {
  const cur = document.documentElement.getAttribute('data-mode');
  return cur ? cur === 'dark' : window.matchMedia('(prefers-color-scheme: dark)').matches;
}

/** The button names the mode it switches TO — a glyph would have been one more
 *  thing to decode, and Helvetica has no good half-disc anyway. */
function paintThemeButton() {
  $('theme').textContent = isDark() ? 'Light' : 'Dark';
}

$('theme').addEventListener('click', () => {
  const next = isDark() ? 'light' : 'dark';
  applyMode(next);
  paintThemeButton();
  try { localStorage.setItem(THEME_KEY, next); } catch (_) { /* ignore */ }
});
paintThemeButton();

// ------------------------------------------------------------------ utils

let toastTimer = 0;
function toast(msg, ms = 2600) {
  const t = $('toast');
  t.textContent = msg;
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, ms);
}

function fmtBytes(n) {
  if (!n) return '';
  if (n >= 1e9) return (n / 1e9).toFixed(1) + ' GB';
  return n >= 1e6 ? (n / 1e6).toFixed(1) + ' MB' : Math.round(n / 1e3) + ' KB';
}

function fmtDate(dt) {
  if (!dt) return '';
  // EXIF dates arrive as "2026:03:06 17:22:51", which Date() cannot parse.
  const iso = String(dt).replace(/^(\d{4}):(\d{2}):(\d{2})/, '$1-$2-$3').replace(' ', 'T');
  const d = new Date(iso);
  return isNaN(d) ? dt : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: '2-digit' });
}

function slugFromPath() {
  const m = location.pathname.match(/^\/g\/([a-z0-9][a-z0-9-]{0,63})\/?/);
  return m ? m[1] : null;
}

// ------------------------------------------------------------------- load

async function load() {
  state.slug = slugFromPath();
  if (!state.slug) return showEmpty();
  try {
    const res = await fetch('manifest.json', { cache: 'no-cache' });
    if (!res.ok) throw new Error(String(res.status));
    state.manifest = await res.json();
  } catch (_) {
    return showEmpty();
  }
  state.photos = state.manifest.photos || [];
  document.title = state.manifest.title || 'Gallery';
  $('title').textContent = state.manifest.title || state.slug;
  $('meta').textContent = state.photos.length ? `${state.photos.length} photos` : '';
  $('loading').hidden = true;
  if (!state.photos.length) return showEmpty();

  $('select-btn').hidden = false;
  renderGrid();

  const want = decodeURIComponent(location.hash.replace(/^#/, ''));
  if (want) {
    const i = state.photos.findIndex((p) => p.k === want);
    if (i >= 0) openLightbox(i);
  }
}

function showEmpty() {
  $('loading').hidden = true;
  $('grid').hidden = true;
  $('empty').hidden = false;
}

// ------------------------------------------------------- justified layout

/** Pack photos into rows that fill the width at roughly TARGET_ROW_H tall.
 *  Aspect ratios come from the manifest, so this runs before a single image
 *  has loaded — no reflow as thumbs arrive. */
function packRows(photos, containerW, gap) {
  const rows = [];
  let row = [], arSum = 0;
  const flush = (isLast) => {
    if (!row.length) return;
    const n = row.length;
    const available = containerW - n * 2 * MAT - (n - 1) * gap;
    let h = available / arSum;
    if (isLast) h = Math.min(h, TARGET_ROW_H * 1.35);   // don't blow up a lone last photo
    rows.push(row.map((p) => ({ p, w: (p.w / p.h) * h, h })));
    row = []; arSum = 0;
  };
  for (const p of photos) {
    const ar = (p.w && p.h) ? p.w / p.h : 1.5;
    row.push(p);
    arSum += ar;
    const n = row.length;
    const rowW = arSum * TARGET_ROW_H + n * 2 * MAT + (n - 1) * gap;
    if (rowW >= containerW) flush(false);
  }
  flush(true);
  return rows;
}

function gapPx() {
  const v = getComputedStyle(document.documentElement).getPropertyValue('--gap');
  return parseFloat(v) || 18;
}

/** Build one photo's cell. Called once per photo, ever — re-layout reuses the
 *  node, so an image is never re-created (and so never re-fetched or re-faded). */
function buildCell(p) {
      const cell = document.createElement('div');
      cell.className = 'cell' + (state.picked.has(p.k) ? ' picked' : '');
      cell.dataset.k = p.k;

      const frame = document.createElement('div');
      frame.className = 'frame';
      frame.style.setProperty('--mat-pad', MAT + 'px');

      const img = document.createElement('img');
      img.loading = 'lazy';
      img.decoding = 'async';
      img.src = `t/${p.k}.webp`;
      img.alt = p.name || '';
      img.addEventListener('load', () => img.classList.add('ready'));
      // Already in cache → no fade at all. Fading a cached image is the thing
      // that reads as "flashing" when you scroll back over photos you've seen.
      if (img.complete) img.classList.add('ready');
      frame.appendChild(img);

      const tick = document.createElement('div');
      tick.className = 'cell__star';
      tick.title = 'Select';
      tick.innerHTML = '<svg><use href="#star"/></svg>';

      cell.append(frame, tick);

      // The checkbox is the entry point: clicking it turns selection on and
      // picks this photo in one go. Clicking the photo itself still opens it.
      tick.addEventListener('click', (e) => {
        e.stopPropagation();
        if (!state.selecting) setSelecting(true);
        togglePick(p.k, cell);
      });

      // Long-press = same thing on touch, where there is no hover to reveal it.
      let pressTimer = 0, longPressed = false, startPt = null;
      const cancelPress = () => { clearTimeout(pressTimer); pressTimer = 0; };
      cell.addEventListener('pointerdown', (e) => {
        if (e.pointerType === 'mouse') return;
        startPt = { x: e.clientX, y: e.clientY };
        longPressed = false;
        pressTimer = setTimeout(() => {
          longPressed = true;
          if (!state.selecting) setSelecting(true);
          togglePick(p.k, cell);
          if (navigator.vibrate) navigator.vibrate(8);
        }, 450);
      });
      cell.addEventListener('pointermove', (e) => {
        // A scroll must not arm the gesture; a few px of finger wobble may.
        if (!startPt) return;
        if (Math.hypot(e.clientX - startPt.x, e.clientY - startPt.y) > 10) cancelPress();
      });
      ['pointerup', 'pointercancel', 'pointerleave'].forEach((ev) =>
        cell.addEventListener(ev, cancelPress));

      cell.addEventListener('click', () => {
        if (longPressed) { longPressed = false; return; }   // the press already acted
        if (state.selecting) togglePick(p.k, cell);
        else openLightbox(state.photos.indexOf(p));
      });
  return cell;
}

/** Pack into rows and size the (reused) cells. Cheap: no nodes are destroyed,
 *  so scroll position holds and nothing reloads. */
function layoutGrid() {
  const grid = $('grid');
  grid.hidden = false;
  const gap = gapPx();
  const rows = packRows(state.photos, grid.clientWidth || window.innerWidth, gap);

  const frag = document.createDocumentFragment();
  for (const row of rows) {
    const rowEl = document.createElement('div');
    rowEl.className = 'row';
    for (const { p, w, h } of row) {
      let cell = state.cells.get(p.k);
      if (!cell) { cell = buildCell(p); state.cells.set(p.k, cell); }
      cell.style.width = (w + 2 * MAT) + 'px';
      cell.firstChild.style.height = (h + 2 * MAT) + 'px';
      rowEl.appendChild(cell);
    }
    frag.appendChild(rowEl);
  }
  grid.replaceChildren(frag);
}

function renderGrid() {
  state.lastWidth = $('grid').clientWidth || window.innerWidth;
  layoutGrid();
}

/* Only a WIDTH change can invalidate the layout. On mobile the browser fires
   resize every time the URL bar slides in or out, and re-laying out there used
   to rebuild every cell — which reloaded the images (the flash) and reset the
   scroll position (the jump to the top). */
let resizeTimer = 0;
window.addEventListener('resize', () => {
  if (!state.photos.length) return;
  const w = $('grid').clientWidth || window.innerWidth;
  if (w === state.lastWidth) return;
  state.lastWidth = w;
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(layoutGrid, 140);
});

// ------------------------------------------------------------- selection

function paintCell(cell, on) {
  cell.classList.toggle('picked', on);   // the star fills in via CSS
}

function togglePick(k, cell) {
  if (state.picked.has(k)) state.picked.delete(k);
  else state.picked.add(k);
  if (cell) paintCell(cell, state.picked.has(k));
  pruneShareFiles();
  updateFoot();
}

function updateFoot() {
  const n = state.picked.size;
  const bytes = state.photos
    .filter((p) => state.picked.has(p.k))
    .reduce((a, p) => a + (p.bytes || 0), 0);
  $('sel-count').textContent = n
    ? `${n} selected${bytes ? ' — ' + fmtBytes(bytes) : ''}`
    : 'Select photos';
  $('sel-zip').disabled = n === 0 || state.busy;
  $('sel-photos').disabled = n === 0 || state.busy;
  updateShareButton();
}

function setSelecting(on) {
  state.selecting = on;
  document.body.classList.toggle('selecting', on);
  $('foot').hidden = !on;
  $('select-btn').textContent = on ? 'Cancel' : 'Select';
  if (!on) {
    state.picked.clear();
    resetSharePhase();
    document.querySelectorAll('.cell').forEach((c) => paintCell(c, false));
  }
  updateFoot();
}

$('select-btn').addEventListener('click', () => setSelecting(!state.selecting));
$('sel-exit').addEventListener('click', () => setSelecting(false));
$('sel-all').addEventListener('click', () => {
  state.photos.forEach((p) => state.picked.add(p.k));
  document.querySelectorAll('.cell').forEach((c) => paintCell(c, true));
  updateShareUI();
  updateFoot();
});
$('sel-none').addEventListener('click', () => {
  state.picked.clear();
  resetSharePhase();
  pruneShareFiles();
  document.querySelectorAll('.cell').forEach((c) => paintCell(c, false));
  updateFoot();
});

function pickedPhotos() {
  return state.photos.filter((p) => state.picked.has(p.k));
}

/** Full-res when the gallery offers it, web size otherwise. */
function assetUrl(p) {
  return p.full ? `f/${p.k}.jpg` : `w/${p.k}.jpg`;
}

function setProgress(done, total) {
  const bar = $('progress');
  if (!total) { bar.hidden = true; return; }
  bar.hidden = false;
  $('progress-fill').style.width = Math.round((done / total) * 100) + '%';
}

// ------------------------------------------------------------ zip writer

/* Store-only ZIP. JPEGs are already compressed, so deflate would burn CPU for
   ~1% — and skipping it means no library. Entry bytes are assembled as Blobs so
   the browser can spill them to disk instead of holding a gigabyte in RAM. */

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xEDB88320 ^ (c >>> 1)) : (c >>> 1);
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32(bytes) {
  let c = 0xFFFFFFFF;
  for (let i = 0; i < bytes.length; i++) c = CRC_TABLE[(c ^ bytes[i]) & 0xFF] ^ (c >>> 8);
  return (c ^ 0xFFFFFFFF) >>> 0;
}

function dosStamp(d) {
  const time = (d.getHours() << 11) | (d.getMinutes() << 5) | (d.getSeconds() >> 1);
  const date = ((d.getFullYear() - 1980) << 9) | ((d.getMonth() + 1) << 5) | d.getDate();
  return { time, date };
}

/** Little-endian byte builder: pass [size, value] pairs or Uint8Arrays. */
function bytesOf(...parts) {
  let len = 0;
  for (const p of parts) len += p instanceof Uint8Array ? p.length : p[0];
  const out = new Uint8Array(len);
  const view = new DataView(out.buffer);
  let o = 0;
  for (const p of parts) {
    if (p instanceof Uint8Array) { out.set(p, o); o += p.length; continue; }
    const [size, value] = p;
    if (size === 2) view.setUint16(o, value, true);
    else view.setUint32(o, value, true);
    o += size;
  }
  return out;
}

async function buildZip(entries, onProgress) {
  const enc = new TextEncoder();
  const parts = [];
  const central = [];
  let offset = 0;
  const stamp = dosStamp(new Date());

  for (let i = 0; i < entries.length; i++) {
    const { name, url } = entries[i];
    const res = await fetch(url);
    if (!res.ok) throw new Error(`${name}: HTTP ${res.status}`);
    const buf = new Uint8Array(await res.arrayBuffer());
    const crc = crc32(buf);
    const nameBytes = enc.encode(name);

    const local = bytesOf(
      [4, 0x04034b50], [2, 20], [2, 0x0800], [2, 0],      // sig, version, UTF-8 flag, store
      [2, stamp.time], [2, stamp.date],
      [4, crc], [4, buf.length], [4, buf.length],
      [2, nameBytes.length], [2, 0], nameBytes,
    );
    parts.push(local, new Blob([buf]));

    central.push(bytesOf(
      [4, 0x02014b50], [2, 20], [2, 20], [2, 0x0800], [2, 0],
      [2, stamp.time], [2, stamp.date],
      [4, crc], [4, buf.length], [4, buf.length],
      [2, nameBytes.length], [2, 0], [2, 0],
      [2, 0], [2, 0], [4, 0], [4, offset], nameBytes,
    ));
    offset += local.length + buf.length;
    if (onProgress) onProgress(i + 1, entries.length);
  }

  const cdStart = offset;
  let cdSize = 0;
  for (const c of central) { parts.push(c); cdSize += c.length; }
  parts.push(bytesOf(
    [4, 0x06054b50], [2, 0], [2, 0],
    [2, entries.length], [2, entries.length],
    [4, cdSize], [4, cdStart], [2, 0],
  ));
  return new Blob(parts, { type: 'application/zip' });
}

function saveBlob(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  setTimeout(() => { URL.revokeObjectURL(url); a.remove(); }, 4000);
}

const ZIP_LIMIT = 3.5e9;   // ZIP32 offsets are 32-bit; stay well clear

$('sel-zip').addEventListener('click', async () => {
  const picked = pickedPhotos();
  if (!picked.length || state.busy) return;
  const total = picked.reduce((a, p) => a + (p.bytes || 0), 0);
  if (total > ZIP_LIMIT) {
    return toast(`${fmtBytes(total)} is too big for one zip — select fewer`, 4200);
  }
  state.busy = true;
  updateFoot();
  const btn = $('sel-zip');
  const label = btn.textContent;
  try {
    const entries = picked.map((p) => ({ name: p.name || `${p.k}.jpg`, url: assetUrl(p) }));
    const blob = await buildZip(entries, (done, n) => {
      btn.textContent = `${done}/${n}`;
      setProgress(done, n);
    });
    const base = (state.manifest.title || 'gallery').replace(/[^\w.-]+/g, '-');
    saveBlob(blob, `${base}.zip`);
    toast(`${picked.length} photos — ${fmtBytes(blob.size)}`);
  } catch (err) {
    toast('zip failed: ' + err.message, 4200);
  } finally {
    btn.textContent = label;
    setProgress(0, 0);
    state.busy = false;
    updateFoot();
  }
});

// --------------------------------------------------- share sheet / Photos

/* iOS has no "download several images" path, but the Web Share API takes an
   array of files and the iOS share sheet turns that into "Save N Images"
   straight into Photos. Feature-detected: the button only appears where
   navigator.canShare() actually accepts files. */

const CAN_SHARE_FILES = (() => {
  try {
    return !!(navigator.canShare && navigator.share
      && navigator.canShare({ files: [new File([new Blob(['x'])], 'p.jpg', { type: 'image/jpeg' })] }));
  } catch (_) { return false; }
})();

const SHARE_MAX = 20;   // iOS gets unhappy well before this with full-res frames

if (CAN_SHARE_FILES) {
  $('sel-photos').hidden = false;
  $('sel-zip').classList.remove('act--go');   // one accent per row; share takes it
}

/* Files are fetched into this map FIRST, then shared on a later tap. That order
   is forced by the platform: navigator.share() needs transient user activation,
   and awaiting a multi-megabyte download inside the handler spends it — the
   share then throws NotAllowedError. (It "worked on the second tap" only
   because the files were in the HTTP cache by then and the fetch returned
   before the activation lapsed.) So: tap once to prepare, tap again to share,
   and once prepared a share is a single tap for as long as the selection
   stands. */
const shareFiles = new Map();   // photo key → File
let prepToken = 0;

function shareReady(picked) {
  return picked.length > 0 && picked.every((p) => shareFiles.has(p.k));
}

function resetSharePhase() {
  prepToken++;               // abandon any in-flight preparation
  shareFiles.clear();
}

function updateShareUI() {
  const btn = $('sel-photos');
  if (btn.hidden) return;
  // One button, one job: open the dialog. The two-step dance lives in there.
  btn.textContent = 'Save to Photos';
  btn.classList.add('act--go');
}

// kept as the old name so every existing caller still works
function updateShareButton() { updateShareUI(); }

/** Drop anything no longer picked so the map cannot grow without bound. */
function pruneShareFiles() {
  for (const k of [...shareFiles.keys()]) if (!state.picked.has(k)) shareFiles.delete(k);
  updateShareUI();
}

async function prepareShare(picked, onProgress) {
  const token = ++prepToken;
  const missing = picked.filter((p) => !shareFiles.has(p.k));
  let done = picked.length - missing.length;
  onProgress?.(done, picked.length);
  const workers = new Array(Math.min(3, missing.length)).fill(0).map(async () => {
    while (missing.length) {
      const p = missing.shift();
      const res = await fetch(assetUrl(p));
      if (token !== prepToken) return;            // cancelled, or selection changed
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      shareFiles.set(p.k, new File([await res.blob()], p.name || `${p.k}.jpg`, { type: 'image/jpeg' }));
      done++;
      onProgress?.(done, picked.length);
    }
  });
  await Promise.all(workers);
  return token === prepToken;
}

const dlg = $('share-dlg');

function dlgSet({ title, status, ready, progress }) {
  if (title !== undefined) $('dlg-title').textContent = title;
  if (status !== undefined) $('dlg-status').textContent = status;
  if (ready !== undefined) $('dlg-go').disabled = !ready;
  if (progress !== undefined) $('dlg-fill').style.width = Math.round(progress * 100) + '%';
}

/* Tapping "Save to Photos" opens this and starts downloading immediately. The
   dialog's own button is then the second tap — a fresh user activation, which
   is what navigator.share() demands (see prepareShare). Cancelling abandons the
   in-flight downloads by moving the token on. */
$('sel-photos').addEventListener('click', async () => {
  const picked = pickedPhotos();
  if (!picked.length) return;
  if (picked.length > SHARE_MAX) {
    return toast(`Share up to ${SHARE_MAX} at a time — use .zip for more`, 4200);
  }
  const bytes = picked.reduce((a, p) => a + (p.bytes || 0), 0);
  const label = `${picked.length} photo${picked.length === 1 ? '' : 's'}`;

  dlg.showModal();
  if (shareReady(picked)) {
    dlgSet({ title: `Save ${label}`, status: `Ready — ${fmtBytes(bytes)}`, ready: true, progress: 1 });
    $('dlg-go').focus();
    return;
  }
  dlgSet({ title: `Save ${label}`, status: 'Preparing…', ready: false, progress: 0 });
  try {
    const current = await prepareShare(picked, (done, total) => {
      dlgSet({ status: `Preparing ${done} of ${total}`, progress: done / total });
    });
    if (!current || !dlg.open) return;                 // cancelled
    dlgSet({ status: `Ready — ${fmtBytes(bytes)}`, ready: true, progress: 1 });
    $('dlg-go').focus();
  } catch (err) {
    dlgSet({ status: 'Could not prepare: ' + err.message, ready: false, progress: 0 });
  }
});

$('dlg-go').addEventListener('click', async () => {
  const picked = pickedPhotos();
  const files = picked.map((p) => shareFiles.get(p.k)).filter(Boolean);
  if (!files.length) return;
  // share() first, before any await — the activation from THIS click is what
  // the platform checks.
  try {
    await navigator.share({ files, title: state.manifest.title || 'Photos' });
    dlg.close();
  } catch (err) {
    if (!err || err.name === 'AbortError') return;     // sheet dismissed
    dlgSet({ status: 'Share failed: ' + err.message });
  }
});

$('dlg-cancel').addEventListener('click', () => {
  prepToken++;               // abandon anything still downloading
  dlg.close();
});

// -------------------------------------------------------------- lightbox

function openLightbox(i) {
  state.index = i;
  $('lightbox').hidden = false;
  document.body.style.overflow = 'hidden';
  showCurrent();
}

function closeLightbox() {
  $('lightbox').hidden = true;
  document.body.style.overflow = '';
  history.replaceState(null, '', location.pathname);
}

function showCurrent() {
  const p = state.photos[state.index];
  if (!p) return;
  const img = $('lb-img');
  img.src = `w/${p.k}.jpg`;
  img.alt = p.name || '';
  $('lb-name').textContent = p.name || '';
  const bits = [`${state.index + 1} / ${state.photos.length}`];
  if (p.cam) bits.push(p.cam);
  if (p.dt) bits.push(fmtDate(p.dt));
  // Swiss spacing: separate the facts with space, not punctuation. Spans,
  // because collapsed whitespace in a text node would close the gap again.
  $('lb-meta').replaceChildren(...bits.map((b) => {
    const el = document.createElement('span');
    el.textContent = b;
    return el;
  }));

  const dl = $('lb-dl');
  if (p.full) {
    // The Worker sets Content-Disposition; `name` restores the original stem.
    dl.href = `f/${p.k}.jpg?name=${encodeURIComponent(p.name || 'photo.jpg')}`;
    dl.textContent = `Download ${p.bytes ? fmtBytes(p.bytes) : ''}`.trim();
    dl.hidden = false;
  } else {
    dl.hidden = true;
  }

  // Deep link: the URL always names the open photo, so a client can send
  // "look at this one" instead of "scroll to the eleventh".
  history.replaceState(null, '', '#' + p.k);

  // Warm the neighbours so arrow-key browsing feels instant.
  [state.index + 1, state.index - 1].forEach((j) => {
    const n = state.photos[j];
    if (n) new Image().src = `w/${n.k}.jpg`;
  });
}

function step(delta) {
  const next = state.index + delta;
  if (next < 0 || next >= state.photos.length) return;
  state.index = next;
  showCurrent();
}

$('lb-close').addEventListener('click', closeLightbox);
$('lb-prev').addEventListener('click', () => step(-1));
$('lb-next').addEventListener('click', () => step(1));

document.addEventListener('keydown', (e) => {
  if ($('lightbox').hidden) {
    if (e.key === 's' && state.photos.length) setSelecting(!state.selecting);
    return;
  }
  if (e.key === 'Escape') closeLightbox();
  else if (e.key === 'ArrowRight' || e.key === ' ') { e.preventDefault(); step(1); }
  else if (e.key === 'ArrowLeft') step(-1);
});

let touchX = null;
$('lightbox').addEventListener('touchstart', (e) => { touchX = e.touches[0].clientX; }, { passive: true });
$('lightbox').addEventListener('touchend', (e) => {
  if (touchX === null) return;
  const dx = e.changedTouches[0].clientX - touchX;
  if (Math.abs(dx) > 50) step(dx < 0 ? 1 : -1);
  touchX = null;
}, { passive: true });

updateFoot();
load();
