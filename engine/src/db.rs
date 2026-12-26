//! The SQLite library: schema, the columns older databases lack, and connections.

use rusqlite::{Connection, OpenFlags};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const SCHEMA: &str = include_str!("schema.sql");

/// table, column, definition: added when missing, in this order.
const COLUMNS: &[(&str, &str, &str)] = &[
    ("photos", "rating", "INTEGER NOT NULL DEFAULT 0"),
    ("photos", "filename", "TEXT"),
    ("saved_edits", "preset_id", "INTEGER"),
    ("presets", "shape", "TEXT"),
    ("presets", "color", "TEXT"),
    ("photos", "missing_since", "REAL"),
    ("photos", "exif_checked_at", "REAL"),
    ("photos", "orientation", "INTEGER NOT NULL DEFAULT 1"),
    ("photos", "rating_updated_at", "REAL"),
    ("photos", "content_hash", "TEXT"),
    ("photos", "derived_from", "TEXT"),
    ("photos", "derive_info", "TEXT"),
    ("photos", "kind", "TEXT NOT NULL DEFAULT 'raw'"),
    ("photos", "source", "TEXT NOT NULL DEFAULT 'camera'"),
    ("photos", "mime", "TEXT"),
    ("photos", "duration", "REAL"),
    ("photos", "pair_id", "TEXT"),
    ("photos", "favorite", "INTEGER NOT NULL DEFAULT 0"),
    ("photos", "favorite_updated_at", "REAL"),
    ("photos", "hidden", "INTEGER NOT NULL DEFAULT 0"),
    ("photos", "hidden_updated_at", "REAL"),
    ("photos", "deleted_at", "REAL"),
    ("photos", "trash_path", "TEXT"),
    ("photos", "lens", "TEXT"),
    ("photos", "focal_mm", "REAL"),
    ("photos", "fnumber", "REAL"),
    ("photos", "exposure", "TEXT"),
    ("photos", "iso", "INTEGER"),
    ("photos", "gps_lat", "REAL"),
    ("photos", "gps_lon", "REAL"),
    ("photos", "meta_checked_at", "REAL"),
    ("photos", "caption", "TEXT"),
    ("photos", "keywords", "TEXT"),
    ("photos", "meta_updated_at", "REAL"),
    ("photos", "capture_dt_camera", "TEXT"),
    ("photo_albums", "order_mode", "TEXT NOT NULL DEFAULT 'date'"),
    ("photo_albums", "cover_photo_id", "TEXT"),
    ("photo_albums", "pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("photo_album_members", "position", "REAL"),
    ("publish_targets", "manifest_sig", "TEXT"),
];

const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_photos_filename ON photos(filename COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_saved_edits_preset ON saved_edits(preset_id);
CREATE INDEX IF NOT EXISTS idx_photos_content_hash ON photos(content_hash);
CREATE INDEX IF NOT EXISTS idx_photos_derived_from ON photos(derived_from);
CREATE INDEX IF NOT EXISTS idx_photos_kind ON photos(kind);
CREATE INDEX IF NOT EXISTS idx_photos_source ON photos(source);
CREATE INDEX IF NOT EXISTS idx_photos_deleted ON photos(deleted_at);
CREATE INDEX IF NOT EXISTS idx_photos_pair ON photos(pair_id);
CREATE INDEX IF NOT EXISTS idx_photos_missing ON photos(missing_since);
CREATE INDEX IF NOT EXISTS idx_photos_rating ON photos(rating);
CREATE TABLE IF NOT EXISTS pictures_roots (path TEXT PRIMARY KEY, added_at REAL NOT NULL);
";

pub struct Db {
    path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

/// A pooled connection: back to the pool when dropped, unless a transaction was left open.
pub struct Conn<'a> {
    c: Option<Connection>,
    db: &'a Db,
}

impl std::ops::Deref for Conn<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.c.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Conn<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.c.as_mut().unwrap()
    }
}
impl Drop for Conn<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.c.take().filter(|c| c.is_autocommit()) {
            let mut idle = self.db.idle.lock().unwrap();
            if idle.len() < 8 {
                idle.push(c);
            }
        }
    }
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let db = Db { path: path.to_path_buf(), idle: Mutex::new(Vec::new()) };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        let mut c = self.conn()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA)?;
        for (table, col, ddl) in COLUMNS {
            let have: HashSet<String> = tx.prepare(&format!("PRAGMA table_info({table})"))?.query_map([], |r| r.get(1))?.collect::<Result<_, _>>()?;
            if !have.contains(*col) {
                tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl}"))?;
            }
        }
        let unnamed: Vec<(String, String)> = tx
            .prepare("SELECT id, path FROM photos WHERE filename IS NULL OR filename = ''")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, p) in unnamed {
            tx.execute("UPDATE photos SET filename=? WHERE id=?", (p.rsplit('/').next().unwrap_or(&p), id))?;
        }
        tx.execute_batch(INDEXES)?;
        // A mark of its own, so a window notices that its copy is of another library.
        if tx.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? == 0 {
            tx.execute_batch(&format!("PRAGMA application_id = {}", tx.query_row("SELECT abs(random() % 2147483646) + 1", [], |r| r.get::<_, i64>(0))?))?;
        }
        tx.commit()
    }

    pub fn library_id(&self) -> rusqlite::Result<i64> {
        self.conn()?.query_row("PRAGMA application_id", [], |r| r.get(0))
    }

    pub fn conn(&self) -> rusqlite::Result<Conn<'_>> {
        if let Some(c) = self.idle.lock().unwrap().pop() {
            return Ok(Conn { c: Some(c), db: self });
        }
        let c = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        c.busy_timeout(Duration::from_secs(20))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
        c.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Conn { c: Some(c), db: self })
    }
}

/// "?,?,?" for n values.
pub fn marks(n: usize) -> String {
    let mut s = "?,".repeat(n);
    s.pop();
    s
}

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
