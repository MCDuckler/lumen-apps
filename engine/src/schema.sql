-- The library's tables. Older databases (Photoshopper's Python server) open unchanged:
-- db.rs adds the columns that came later.

CREATE TABLE IF NOT EXISTS photos (
    id            TEXT PRIMARY KEY,
    path          TEXT UNIQUE NOT NULL,
    filename      TEXT,
    mtime         REAL NOT NULL,
    size          INTEGER NOT NULL,
    width         INTEGER,
    height        INTEGER,
    camera        TEXT,
    capture_dt    TEXT,
    thumb_ready   INTEGER NOT NULL DEFAULT 0,
    preview_ready INTEGER NOT NULL DEFAULT 0,
    indexed_at    REAL NOT NULL,
    rating        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_photos_capture_dt ON photos(capture_dt);
CREATE INDEX IF NOT EXISTS idx_photos_path       ON photos(path);

-- One row per import batch (a browser upload session or a card import). Each
-- batch lands in a folder of its own under photos_root.
CREATE TABLE IF NOT EXISTS imports (
    id          TEXT PRIMARY KEY,
    source      TEXT NOT NULL,            -- 'upload' | 'card'
    label       TEXT NOT NULL DEFAULT '',
    folder      TEXT NOT NULL,            -- relative to photos_root
    state       TEXT NOT NULL,            -- 'open' | 'done' | 'closed' | 'abandoned' | 'error'
    card_label  TEXT,
    album_id    INTEGER,
    error       TEXT,
    created_at  REAL NOT NULL,
    updated_at  REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_imports_created ON imports(created_at);

CREATE TABLE IF NOT EXISTS import_files (
    import_id   TEXT NOT NULL,
    fid         TEXT NOT NULL,
    name        TEXT NOT NULL,
    size        INTEGER NOT NULL,
    fp          TEXT NOT NULL,
    capture_dt  TEXT,
    src         TEXT,                     -- card rel_path (card imports)
    status      TEXT NOT NULL,            -- 'pending' | 'done' | 'duplicate' | 'failed' | 'skipped'
    received    INTEGER NOT NULL DEFAULT 0,
    photo_id    TEXT,
    error       TEXT,
    updated_at  REAL NOT NULL,
    PRIMARY KEY (import_id, fid),
    FOREIGN KEY (import_id) REFERENCES imports(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS saved_edits (
    photo_id    TEXT PRIMARY KEY,
    recipe_json TEXT NOT NULL,
    updated_at  REAL NOT NULL,
    preset_id   INTEGER,
    FOREIGN KEY(photo_id) REFERENCES photos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_saved_edits_updated_at ON saved_edits(updated_at);
-- idx_saved_edits_preset is created in init_db() AFTER the preset_id column is
-- ensured (it doesn't exist yet on DBs migrating up from the old schema).

CREATE TABLE IF NOT EXISTS lut_collections (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE,
    kind       TEXT NOT NULL DEFAULT 'user',
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS lut_collection_members (
    collection_id INTEGER NOT NULL,
    lut_name      TEXT NOT NULL,
    added_at      REAL NOT NULL,
    PRIMARY KEY (collection_id, lut_name),
    FOREIGN KEY (collection_id) REFERENCES lut_collections(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_collection_members_collection ON lut_collection_members(collection_id);
CREATE INDEX IF NOT EXISTS idx_collection_members_lut        ON lut_collection_members(lut_name);

CREATE TABLE IF NOT EXISTS photo_albums (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE,
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS photo_album_members (
    album_id INTEGER NOT NULL,
    photo_id TEXT NOT NULL,
    added_at REAL NOT NULL,
    PRIMARY KEY (album_id, photo_id),
    FOREIGN KEY (album_id) REFERENCES photo_albums(id) ON DELETE CASCADE,
    FOREIGN KEY (photo_id) REFERENCES photos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_album_members_album ON photo_album_members(album_id);
CREATE INDEX IF NOT EXISTS idx_album_members_photo ON photo_album_members(photo_id);

CREATE TABLE IF NOT EXISTS publish_targets (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    slug          TEXT NOT NULL UNIQUE,
    title         TEXT NOT NULL,
    album_id      INTEGER NOT NULL,
    full_res      INTEGER NOT NULL DEFAULT 1,
    web_long_edge INTEGER NOT NULL DEFAULT 2048,
    auto_sync     INTEGER NOT NULL DEFAULT 1,
    created_at    REAL NOT NULL,
    updated_at    REAL NOT NULL,
    last_sync_at  REAL,
    FOREIGN KEY(album_id) REFERENCES photo_albums(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_publish_targets_album ON publish_targets(album_id);

-- One row per photo CURRENTLY live on the remote gallery. `stem` is the
-- content-addressed key stem actually uploaded (<photo_id>-<recipe_hash[:8]>).
-- When the recipe changes the stem changes, which is how the sync planner knows
-- to re-upload and to delete the objects it supersedes.
CREATE TABLE IF NOT EXISTS published_items (
    target_id   INTEGER NOT NULL,
    photo_id    TEXT NOT NULL,
    stem        TEXT NOT NULL,
    recipe_hash TEXT NOT NULL,
    has_full    INTEGER NOT NULL DEFAULT 0,
    width       INTEGER,
    height      INTEGER,
    web_bytes   INTEGER,
    full_bytes  INTEGER,
    uploaded_at REAL NOT NULL,
    PRIMARY KEY (target_id, photo_id),
    FOREIGN KEY(target_id) REFERENCES publish_targets(id) ON DELETE CASCADE
);

-- Boards (Lumen Photos, 2026-12-21): a free canvas to lay photos out on.
-- album_id set = the album's own board (one per album, follows its members);
-- NULL = a free board. Items carry client-made ids so a client can create
-- them offline; `updated_at` is the op time of the last write that won (LWW)
-- and `deleted_at` a tombstone, so a late move can't bring an item back.
CREATE TABLE IF NOT EXISTS boards (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    album_id   INTEGER UNIQUE,
    bg         TEXT NOT NULL DEFAULT 'dots',
    camera     TEXT,
    version    INTEGER NOT NULL DEFAULT 1,
    created_at REAL NOT NULL,
    updated_at REAL NOT NULL,
    FOREIGN KEY(album_id) REFERENCES photo_albums(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS board_items (
    id         TEXT PRIMARY KEY,
    board_id   INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    photo_id   TEXT,
    x          REAL NOT NULL DEFAULT 0,
    y          REAL NOT NULL DEFAULT 0,
    w          REAL NOT NULL DEFAULT 0,
    h          REAL NOT NULL DEFAULT 0,
    rot        REAL NOT NULL DEFAULT 0,
    z          REAL NOT NULL DEFAULT 0,
    parent     TEXT,
    data       TEXT NOT NULL DEFAULT '{}',
    updated_at REAL NOT NULL,
    deleted_at REAL,
    FOREIGN KEY(board_id) REFERENCES boards(id) ON DELETE CASCADE,
    FOREIGN KEY(photo_id) REFERENCES photos(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_board_items_board ON board_items(board_id);
CREATE INDEX IF NOT EXISTS idx_board_items_photo ON board_items(photo_id);

CREATE TABLE IF NOT EXISTS changes (
    seq      INTEGER PRIMARY KEY AUTOINCREMENT,
    ts       REAL NOT NULL,
    kind     TEXT NOT NULL,
    photo_id TEXT,
    album_id INTEGER,
    payload  TEXT NOT NULL DEFAULT '{}',
    origin   TEXT
);
CREATE INDEX IF NOT EXISTS idx_changes_ts ON changes(ts);

-- Photos explicitly chosen to be carried into the phone's Photos library
-- (Photoshopper3000 for iPhone syncs exactly this set, nothing implicit).
CREATE TABLE IF NOT EXISTS sync_items (
    photo_id TEXT PRIMARY KEY,
    variant  TEXT NOT NULL DEFAULT 'full',
    added_at REAL NOT NULL,
    FOREIGN KEY(photo_id) REFERENCES photos(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS presets (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL UNIQUE,
    recipe_json TEXT NOT NULL,
    shape       TEXT,
    color       TEXT,
    created_at  REAL NOT NULL,
    updated_at  REAL NOT NULL
);

-- Slideshow projects (editor). `doc` is the JSON document of slideshow_doc.Doc;
-- `version` bumps on every save (optimistic concurrency between devices).
CREATE TABLE IF NOT EXISTS slideshows (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL,
    created_at     REAL NOT NULL,
    updated_at     REAL NOT NULL,
    version        INTEGER NOT NULL DEFAULT 1,
    doc            TEXT NOT NULL,
    cover_photo_id TEXT,
    last_render    TEXT
);
