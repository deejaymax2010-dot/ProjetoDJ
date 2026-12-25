use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params, types::Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayedFilter {
    All,
    Unplayed,
    Played,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn {
    Title,
    Artist,
    Bpm,
    Duration,
    PlayCount,
}

#[derive(Clone, Debug)]
pub struct SearchFilter {
    pub query: String,
    pub played_filter: PlayedFilter,
    pub bpm_center: Option<f64>,
    pub bpm_tolerance: f64,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
}

impl Default for SearchFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            played_filter: PlayedFilter::All,
            bpm_center: None,
            bpm_tolerance: 8.0,
            sort_col: SortColumn::Title,
            sort_asc: true,
        }
    }
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct TrackRecord {
    pub id: i64,
    pub path: String,
    pub filename: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub bpm: Option<f64>,
    pub bpm_source: String,
    pub waveform_peaks: Vec<u8>,
    pub play_count: i64,
    pub last_played_at: Option<i64>,
    pub file_mtime: i64,
    pub played_in_session: bool,
    pub lufs_integrated: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct NewTrack<'a> {
    pub path: &'a str,
    pub filename: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration_secs: f64,
    pub bpm: Option<f64>,
    pub bpm_source: &'a str,
    pub file_mtime: i64,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct PlaylistRecord {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub track_count: usize,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct PlaylistEntry {
    pub item_id: i64,
    pub playlist_id: i64,
    pub position: usize,
    pub track: TrackRecord,
}

pub struct LibraryDb {
    conn: Connection,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl LibraryDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Falha ao abrir banco SQLite em {:?}", path))?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -16000;
            PRAGMA mmap_size = 67108864;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS tracks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                path TEXT UNIQUE NOT NULL,
                filename TEXT NOT NULL,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL,
                duration_secs REAL NOT NULL DEFAULT 0.0,
                bpm REAL,
                bpm_source TEXT NOT NULL DEFAULT 'none',
                waveform_peaks BLOB,
                play_count INTEGER NOT NULL DEFAULT 0,
                last_played_at INTEGER,
                file_mtime INTEGER NOT NULL DEFAULT 0,
                lufs_integrated REAL
            );

            CREATE TABLE IF NOT EXISTS session_played (
                track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
                played_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT UNIQUE NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
                track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
                position INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tracks_path ON tracks(path);
            CREATE INDEX IF NOT EXISTS idx_tracks_bpm ON tracks(bpm);
            CREATE INDEX IF NOT EXISTS idx_tracks_title ON tracks(title);
            CREATE INDEX IF NOT EXISTS idx_playlist_items_pos ON playlist_items(playlist_id, position);

            CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts USING fts5(
                title,
                artist,
                album,
                filename,
                path,
                content='tracks',
                content_rowid='id',
                tokenize='unicode61 remove_diacritics 2'
            );

            CREATE TRIGGER IF NOT EXISTS tracks_fts_ai AFTER INSERT ON tracks BEGIN
                INSERT INTO tracks_fts(rowid, title, artist, album, filename, path)
                VALUES (new.id, new.title, new.artist, new.album, new.filename, new.path);
            END;

            CREATE TRIGGER IF NOT EXISTS tracks_fts_ad AFTER DELETE ON tracks BEGIN
                INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, filename, path)
                VALUES ('delete', old.id, old.title, old.artist, old.album, old.filename, old.path);
            END;

            CREATE TRIGGER IF NOT EXISTS tracks_fts_au
            AFTER UPDATE OF title, artist, album, filename, path ON tracks BEGIN
                INSERT INTO tracks_fts(tracks_fts, rowid, title, artist, album, filename, path)
                VALUES ('delete', old.id, old.title, old.artist, old.album, old.filename, old.path);
                INSERT INTO tracks_fts(rowid, title, artist, album, filename, path)
                VALUES (new.id, new.title, new.artist, new.album, new.filename, new.path);
            END;
            "#,
        )?;

        let _ = self
            .conn
            .execute("ALTER TABLE tracks ADD COLUMN lufs_integrated REAL", []);

        let user_version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap_or(0);
        if user_version < 2 {
            self.conn.execute_batch(
                r#"
                INSERT INTO tracks_fts(tracks_fts) VALUES('rebuild');
                PRAGMA user_version = 2;
                "#,
            )?;
        }
        if user_version < 3 {
            let mut stmt = self
                .conn
                .prepare("SELECT id, path FROM tracks WHERE path LIKE '\\\\?\\%'")?;
            let verbatim_rows: Vec<(i64, String)> = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            drop(stmt);

            let tx = self.conn.unchecked_transaction()?;
            let mut changed = false;
            for (id, path) in verbatim_rows {
                let clean = crate::library::strip_windows_verbatim_prefix(&path);
                if clean != path {
                    let exists: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM tracks WHERE path = ?1",
                            params![&clean],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(existing_id) = exists {
                        tx.execute(
                            "UPDATE playlist_items SET track_id = ?1 WHERE track_id = ?2",
                            params![existing_id, id],
                        )?;
                        tx.execute(
                            "INSERT OR IGNORE INTO session_played (track_id, played_at) \
                             SELECT ?1, played_at FROM session_played WHERE track_id = ?2",
                            params![existing_id, id],
                        )?;
                        tx.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
                    } else {
                        tx.execute(
                            "UPDATE tracks SET path = ?1 WHERE id = ?2",
                            params![&clean, id],
                        )?;
                    }
                    changed = true;
                }
            }
            if changed {
                tx.execute("INSERT INTO tracks_fts(tracks_fts) VALUES('rebuild')", [])?;
            }
            tx.execute_batch("PRAGMA user_version = 3;")?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn upsert_track(&self, track: &NewTrack<'_>) -> Result<i64> {
        self.conn.execute(
            r#"
            INSERT INTO tracks (path, filename, title, artist, album, duration_secs, bpm, bpm_source, file_mtime)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(path) DO UPDATE SET
                filename = excluded.filename,
                title = excluded.title,
                artist = excluded.artist,
                album = excluded.album,
                duration_secs = CASE
                    WHEN excluded.duration_secs > 0.0 THEN excluded.duration_secs
                    ELSE tracks.duration_secs
                END,
                bpm = CASE
                    WHEN tracks.bpm IS NULL AND excluded.bpm IS NOT NULL THEN excluded.bpm
                    ELSE tracks.bpm
                END,
                bpm_source = CASE
                    WHEN tracks.bpm IS NULL AND excluded.bpm IS NOT NULL THEN excluded.bpm_source
                    WHEN excluded.file_mtime != tracks.file_mtime AND tracks.bpm_source IN ('failed', 'unanalyzable') THEN excluded.bpm_source
                    ELSE tracks.bpm_source
                END,
                file_mtime = excluded.file_mtime
            "#,
            params![
                track.path,
                track.filename,
                track.title,
                track.artist,
                track.album,
                track.duration_secs,
                track.bpm,
                track.bpm_source,
                track.file_mtime,
            ],
        )?;

        let id: i64 = self.conn.query_row(
            "SELECT id FROM tracks WHERE path = ?1",
            params![track.path],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn update_track_analysis(
        &self,
        track_id: i64,
        bpm: Option<f64>,
        peaks: &[u8],
        duration_secs: Option<f64>,
    ) -> Result<()> {
        if let Some(bpm_val) = bpm.filter(|b| b.is_finite() && *b > 0.0) {
            self.conn.execute(
                r#"
                UPDATE tracks
                SET bpm = CASE WHEN bpm IS NULL OR bpm_source != 'manual' THEN ?1 ELSE bpm END,
                    bpm_source = CASE WHEN bpm IS NULL OR bpm_source != 'manual' THEN 'analyzed' ELSE bpm_source END,
                    waveform_peaks = ?2,
                    duration_secs = CASE WHEN ?3 IS NOT NULL AND ?3 > 0.0 THEN ?3 ELSE duration_secs END
                WHERE id = ?4
                "#,
                params![bpm_val, peaks, duration_secs, track_id],
            )?;
        } else {
            self.conn.execute(
                r#"
                UPDATE tracks
                SET bpm_source = CASE WHEN bpm IS NULL AND bpm_source = 'none' THEN 'unanalyzable' ELSE bpm_source END,
                    waveform_peaks = ?1,
                    duration_secs = CASE WHEN ?2 IS NOT NULL AND ?2 > 0.0 THEN ?2 ELSE duration_secs END
                WHERE id = ?3
                "#,
                params![peaks, duration_secs, track_id],
            )?;
        }
        Ok(())
    }

    pub fn update_track_bpm(&self, track_id: i64, bpm: Option<f64>, source: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET bpm = ?1, bpm_source = ?2 WHERE id = ?3",
            params![bpm, source, track_id],
        )?;
        Ok(())
    }

    pub fn mark_bpm_analysis_failed(&self, track_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tracks SET bpm_source = 'failed' WHERE id = ?1 AND bpm IS NULL AND bpm_source = 'none'",
            params![track_id],
        )?;
        Ok(())
    }

    pub fn update_track_lufs(&self, track_id: i64, lufs: f32) -> Result<()> {
        if !lufs.is_finite() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE tracks SET lufs_integrated = ?1 WHERE id = ?2",
            params![lufs as f64, track_id],
        )?;
        Ok(())
    }

    pub fn tracks_needing_analysis(&self, limit: usize) -> Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, path
            FROM tracks
            WHERE (bpm IS NULL OR waveform_peaks IS NULL OR length(waveform_peaks) = 0 OR lufs_integrated IS NULL)
              AND bpm_source NOT IN ('failed', 'unanalyzable')
              AND LOWER(path) NOT LIKE '%.mp4'
              AND LOWER(path) NOT LIKE '%.m4v'
              AND LOWER(path) NOT LIKE '%.mkv'
              AND LOWER(path) NOT LIKE '%.avi'
              AND LOWER(path) NOT LIKE '%.mov'
              AND LOWER(path) NOT LIKE '%.wmv'
              AND LOWER(path) NOT LIKE '%.webm'
              AND LOWER(path) NOT LIKE '%.flv'
              AND LOWER(path) NOT LIKE '%.mpg'
              AND LOWER(path) NOT LIKE '%.mpeg'
            ORDER BY id ASC
            LIMIT ?1
            "#,
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_track(&self, track_id: i64) -> Result<Option<TrackRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                   t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                   t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                   t.lufs_integrated
            FROM tracks t
            LEFT JOIN session_played sp ON sp.track_id = t.id
            WHERE t.id = ?1
            "#,
        )?;
        Ok(stmt.query_row(params![track_id], Self::map_track_row).optional()?)
    }

    pub fn get_track_by_path(&self, path: &str) -> Result<Option<TrackRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                   t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                   t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                   t.lufs_integrated
            FROM tracks t
            LEFT JOIN session_played sp ON sp.track_id = t.id
            WHERE t.path = ?1
            "#,
        )?;
        Ok(stmt.query_row(params![path], Self::map_track_row).optional()?)
    }

    /// Looks up many tracks by path using a single prepared statement, avoiding
    /// N SQLite parse/plan cycles when opening folders with hundreds of files.
    pub fn get_tracks_by_paths(&self, paths: &[String]) -> Result<HashMap<String, TrackRecord>> {
        let mut map = HashMap::with_capacity(paths.len());
        if paths.is_empty() {
            return Ok(map);
        }
        let mut stmt = self.conn.prepare(
            r#"
            SELECT t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                   t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                   t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                   t.lufs_integrated
            FROM tracks t
            LEFT JOIN session_played sp ON sp.track_id = t.id
            WHERE t.path = ?1
            "#,
        )?;
        for p in paths {
            if let Some(track) = stmt.query_row(params![p], Self::map_track_row).optional()? {
                map.insert(p.clone(), track);
            }
        }
        Ok(map)
    }

    /// Returns a map of indexed file paths to their last stored modification time so
    /// background folder rescans can skip re-reading tags from unchanged files.
    pub fn get_all_path_mtimes(&self) -> Result<HashMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT path, file_mtime FROM tracks")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        let mut out = HashMap::new();
        for r in rows {
            let (p, mtime) = r?;
            out.insert(p, mtime);
        }
        Ok(out)
    }

    pub fn delete_track_by_path(&self, path: &str) -> Result<bool> {
        let changed = self
            .conn
            .execute("DELETE FROM tracks WHERE path = ?1", params![path])?;
        Ok(changed > 0)
    }

    /// Removes indexed tracks whose files no longer exist on disk (e.g. moved or deleted).
    pub fn prune_missing_tracks(&self) -> Result<usize> {
        let mut stmt = self.conn.prepare("SELECT id, path FROM tracks")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
        let mut missing_ids = Vec::new();
        for r in rows {
            let (id, path) = r?;
            if !Path::new(&path).is_file() {
                missing_ids.push(id);
            }
        }
        drop(stmt);

        if missing_ids.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.unchecked_transaction()?;
        {
            let mut del = tx.prepare("DELETE FROM tracks WHERE id = ?1")?;
            for id in &missing_ids {
                del.execute(params![id])?;
            }
        }
        tx.commit()?;
        Ok(missing_ids.len())
    }

    /// Wipes all cached tracks, FTS5 search index, and session-played markers so the DJ
    /// can cleanly re-index after moving music folders to a new location.
    pub fn clear_library_cache(&self) -> Result<usize> {
        let existing: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(
            r#"
            DELETE FROM session_played;
            DELETE FROM tracks;
            INSERT INTO tracks_fts(tracks_fts) VALUES('rebuild');
            "#,
        )?;
        tx.commit()?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(existing.max(0) as usize)
    }

    /// Converts a free-text user search into a safe FTS5 prefix-match expression
    /// (e.g. `"João - Música"` -> `"João"* "Música"*`). Punctuation/operators are
    /// stripped so malformed user input never causes an FTS5 syntax error.
    fn build_fts5_query(raw: &str) -> Option<String> {
        let mut parts = Vec::new();
        for token in raw.split(|c: char| !c.is_alphanumeric()) {
            if token.is_empty() {
                continue;
            }
            parts.push(format!("\"{token}\"*"));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" "))
        }
    }

    pub fn search_tracks(&self, filter: &SearchFilter) -> Result<Vec<TrackRecord>> {
        let fts_query = Self::build_fts5_query(&filter.query);
        let mut bind_values: Vec<Value> = Vec::new();
        let mut sql = if let Some(fts_q) = fts_query {
            bind_values.push(Value::Text(fts_q));
            String::from(
                r#"
                SELECT t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                       t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                       t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                       t.lufs_integrated
                FROM tracks_fts
                INNER JOIN tracks t ON t.id = tracks_fts.rowid
                LEFT JOIN session_played sp ON sp.track_id = t.id
                WHERE tracks_fts MATCH ?
                "#,
            )
        } else {
            String::from(
                r#"
                SELECT t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                       t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                       t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                       t.lufs_integrated
                FROM tracks t
                LEFT JOIN session_played sp ON sp.track_id = t.id
                WHERE 1 = 1
                "#,
            )
        };

        match filter.played_filter {
            PlayedFilter::All => {}
            PlayedFilter::Unplayed => {
                sql.push_str(" AND sp.track_id IS NULL");
            }
            PlayedFilter::Played => {
                sql.push_str(" AND sp.track_id IS NOT NULL");
            }
        }

        if let Some(center) = filter.bpm_center {
            let tol = filter.bpm_tolerance.abs();
            sql.push_str(" AND t.bpm IS NOT NULL AND t.bpm BETWEEN ? AND ?");
            bind_values.push(Value::Real(center - tol));
            bind_values.push(Value::Real(center + tol));
        }

        let order_col = match filter.sort_col {
            SortColumn::Title => "LOWER(t.title)",
            SortColumn::Artist => "LOWER(t.artist)",
            SortColumn::Bpm => "COALESCE(t.bpm, 9999.0)",
            SortColumn::Duration => "t.duration_secs",
            SortColumn::PlayCount => "t.play_count",
        };
        let order_dir = if filter.sort_asc { "ASC" } else { "DESC" };
        sql.push_str(&format!(" ORDER BY {order_col} {order_dir}, t.id ASC"));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bind_values), Self::map_track_row)?;
        let mut tracks = Vec::new();
        for r in rows {
            tracks.push(r?);
        }
        Ok(tracks)
    }

    fn map_track_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRecord> {
        let peaks: Option<Vec<u8>> = row.get(9)?;
        let lufs: Option<f64> = row.get(14)?;
        Ok(TrackRecord {
            id: row.get(0)?,
            path: row.get(1)?,
            filename: row.get(2)?,
            title: row.get(3)?,
            artist: row.get(4)?,
            album: row.get(5)?,
            duration_secs: row.get(6)?,
            bpm: row.get(7)?,
            bpm_source: row.get(8)?,
            waveform_peaks: peaks.unwrap_or_default(),
            play_count: row.get(10)?,
            last_played_at: row.get(11)?,
            file_mtime: row.get(12)?,
            played_in_session: row.get::<_, i64>(13)? != 0,
            lufs_integrated: lufs.map(|v| v as f32),
        })
    }

    pub fn count_tracks(&self) -> Result<(usize, usize)> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))?;
        let played: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM session_played", [], |r| r.get(0))?;
        Ok((total as usize, played as usize))
    }

    pub fn mark_played(&self, track_id: i64) -> Result<()> {
        let ts = now_unix();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            r#"
            INSERT INTO session_played (track_id, played_at)
            VALUES (?1, ?2)
            ON CONFLICT(track_id) DO UPDATE SET played_at = excluded.played_at
            "#,
            params![track_id, ts],
        )?;
        tx.execute(
            "UPDATE tracks SET play_count = play_count + 1, last_played_at = ?1 WHERE id = ?2",
            params![ts, track_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn set_session_played(&self, track_id: i64, played: bool) -> Result<()> {
        if played {
            let ts = now_unix();
            self.conn.execute(
                r#"
                INSERT INTO session_played (track_id, played_at)
                VALUES (?1, ?2)
                ON CONFLICT(track_id) DO UPDATE SET played_at = excluded.played_at
                "#,
                params![track_id, ts],
            )?;
        } else {
            self.conn.execute(
                "DELETE FROM session_played WHERE track_id = ?1",
                params![track_id],
            )?;
        }
        Ok(())
    }

    pub fn reset_session_played(&self) -> Result<()> {
        self.conn.execute("DELETE FROM session_played", [])?;
        Ok(())
    }

    pub fn create_playlist(&self, name: &str) -> Result<i64> {
        let trimmed = name.trim();
        anyhow::ensure!(!trimmed.is_empty(), "Nome da playlist não pode estar vazio");
        self.conn.execute(
            "INSERT INTO playlists (name, created_at) VALUES (?1, ?2)",
            params![trimmed, now_unix()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_playlist(&self, playlist_id: i64, new_name: &str) -> Result<()> {
        let trimmed = new_name.trim();
        anyhow::ensure!(!trimmed.is_empty(), "Nome da playlist não pode estar vazio");
        self.conn.execute(
            "UPDATE playlists SET name = ?1 WHERE id = ?2",
            params![trimmed, playlist_id],
        )?;
        Ok(())
    }

    pub fn delete_playlist(&self, playlist_id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM playlists WHERE id = ?1", params![playlist_id])?;
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<PlaylistRecord>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT p.id, p.name, p.created_at, COUNT(pi.id) AS track_count
            FROM playlists p
            LEFT JOIN playlist_items pi ON pi.playlist_id = p.id
            GROUP BY p.id
            ORDER BY LOWER(p.name) ASC, p.id ASC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PlaylistRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
                track_count: row.get::<_, i64>(3)? as usize,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<PlaylistEntry>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT pi.id, pi.playlist_id, pi.position,
                   t.id, t.path, t.filename, t.title, t.artist, t.album, t.duration_secs,
                   t.bpm, t.bpm_source, t.waveform_peaks, t.play_count, t.last_played_at,
                   t.file_mtime, (sp.track_id IS NOT NULL) AS played_in_session,
                   t.lufs_integrated
            FROM playlist_items pi
            JOIN tracks t ON t.id = pi.track_id
            LEFT JOIN session_played sp ON sp.track_id = t.id
            WHERE pi.playlist_id = ?1
            ORDER BY pi.position ASC, pi.id ASC
            "#,
        )?;
        let rows = stmt.query_map(params![playlist_id], |row| {
            let peaks: Option<Vec<u8>> = row.get(12)?;
            let lufs: Option<f64> = row.get(17)?;
            Ok(PlaylistEntry {
                item_id: row.get(0)?,
                playlist_id: row.get(1)?,
                position: row.get::<_, i64>(2)? as usize,
                track: TrackRecord {
                    id: row.get(3)?,
                    path: row.get(4)?,
                    filename: row.get(5)?,
                    title: row.get(6)?,
                    artist: row.get(7)?,
                    album: row.get(8)?,
                    duration_secs: row.get(9)?,
                    bpm: row.get(10)?,
                    bpm_source: row.get(11)?,
                    waveform_peaks: peaks.unwrap_or_default(),
                    play_count: row.get(13)?,
                    last_played_at: row.get(14)?,
                    file_mtime: row.get(15)?,
                    played_in_session: row.get::<_, i64>(16)? != 0,
                    lufs_integrated: lufs.map(|v| v as f32),
                },
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn add_to_playlist(&self, playlist_id: i64, track_id: i64) -> Result<i64> {
        let next_pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_items WHERE playlist_id = ?1",
            params![playlist_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO playlist_items (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
            params![playlist_id, track_id, next_pos],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn playlist_contains_track(&self, playlist_id: i64, track_id: i64) -> Result<bool> {
        let exists: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM playlist_items WHERE playlist_id = ?1 AND track_id = ?2)",
            params![playlist_id, track_id],
            |r| r.get(0),
        )?;
        Ok(exists != 0)
    }

    /// Adds a shortcut entry referencing `track_id` in `playlist_id` only if not already present.
    /// Returns `Ok(None)` when the shortcut already exists, never modifying the underlying track.
    pub fn add_to_playlist_unique(&self, playlist_id: i64, track_id: i64) -> Result<Option<i64>> {
        if self.playlist_contains_track(playlist_id, track_id)? {
            return Ok(None);
        }
        Ok(Some(self.add_to_playlist(playlist_id, track_id)?))
    }

    pub fn remove_playlist_item(&self, item_id: i64) -> Result<()> {
        let playlist_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT playlist_id FROM playlist_items WHERE id = ?1",
                params![item_id],
                |r| r.get(0),
            )
            .optional()?;
        self.conn
            .execute("DELETE FROM playlist_items WHERE id = ?1", params![item_id])?;
        if let Some(pid) = playlist_id {
            self.reindex_playlist(pid)?;
        }
        Ok(())
    }

    fn reindex_playlist(&self, playlist_id: i64) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position ASC, id ASC",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(params![playlist_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);

        let tx = self.conn.unchecked_transaction()?;
        for (idx, item_id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_items SET position = ?1 WHERE id = ?2",
                params![idx as i64, item_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn move_playlist_item(
        &self,
        playlist_id: i64,
        from_idx: usize,
        to_idx: usize,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position ASC, id ASC",
        )?;
        let mut ids: Vec<i64> = stmt
            .query_map(params![playlist_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);

        if from_idx >= ids.len() || to_idx >= ids.len() || from_idx == to_idx {
            return Ok(());
        }

        let item = ids.remove(from_idx);
        ids.insert(to_idx, item);

        let tx = self.conn.unchecked_transaction()?;
        for (idx, item_id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_items SET position = ?1 WHERE id = ?2",
                params![idx as i64, item_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn shuffle_playlist(&self, playlist_id: i64) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM playlist_items WHERE playlist_id = ?1 ORDER BY position ASC, id ASC",
        )?;
        let mut ids: Vec<i64> = stmt
            .query_map(params![playlist_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);

        if ids.len() < 2 {
            return Ok(());
        }

        let mut seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            ^ (playlist_id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        if seed == 0 {
            seed = 0x9E37_79B9_7F4A_7C15;
        }
        // Xorshift64* Fisher-Yates shuffle
        for i in (1..ids.len()).rev() {
            seed ^= seed >> 12;
            seed ^= seed << 25;
            seed ^= seed >> 27;
            let rand = seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
            let j = (rand as usize) % (i + 1);
            ids.swap(i, j);
        }

        let tx = self.conn.unchecked_transaction()?;
        for (idx, item_id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_items SET position = ?1 WHERE id = ?2",
                params![idx as i64, item_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_playlist(&self, playlist_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM playlist_items WHERE playlist_id = ?1",
            params![playlist_id],
        )?;
        Ok(())
    }

    pub fn export_m3u8(&self, playlist_id: i64, path: &Path) -> Result<()> {
        let entries = self.get_playlist_tracks(playlist_id)?;
        let mut content = String::from("#EXTM3U\n");
        for entry in &entries {
            let secs = entry.track.duration_secs.round() as i64;
            let display = if entry.track.artist.is_empty() {
                entry.track.title.clone()
            } else {
                format!("{} - {}", entry.track.artist, entry.track.title)
            };
            content.push_str(&format!("#EXTINF:{secs},{display}\n"));
            content.push_str(&crate::library::strip_windows_verbatim_prefix(
                &entry.track.path,
            ));
            content.push('\n');
        }
        fs::write(path, content)?;
        Ok(())
    }

    pub fn import_m3u8(&self, name: &str, m3u_path: &Path) -> Result<i64> {
        let raw = fs::read_to_string(m3u_path)
            .with_context(|| format!("Falha ao ler arquivo M3U8 {:?}", m3u_path))?;
        let base_dir = m3u_path.parent().unwrap_or_else(|| Path::new("."));

        let playlist_id = match self.create_playlist(name) {
            Ok(id) => id,
            Err(_) => {
                let unique = format!("{} ({})", name.trim(), now_unix() % 10000);
                self.create_playlist(&unique)?
            }
        };

        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let p = PathBuf::from(trimmed);
            let resolved = if p.is_absolute() {
                p
            } else {
                base_dir.join(p)
            };
            let canonical = resolved
                .canonicalize()
                .unwrap_or_else(|_| resolved.clone());
            let path_str = crate::library::strip_windows_verbatim_prefix(&canonical.to_string_lossy());

            let track_id = if let Some(existing) = self.get_track_by_path(&path_str)? {
                existing.id
            } else if let Some(existing_raw) = self.get_track_by_path(trimmed)? {
                existing_raw.id
            } else {
                let filename = canonical
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(trimmed);
                let title = canonical
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(filename);
                self.upsert_track(&NewTrack {
                    path: &path_str,
                    filename,
                    title,
                    artist: "",
                    album: "",
                    duration_secs: 0.0,
                    bpm: None,
                    bpm_source: "none",
                    file_mtime: 0,
                })?
            };
            self.add_to_playlist(playlist_id, track_id)?;
        }

        Ok(playlist_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track<'a>(path: &'a str, title: &'a str, artist: &'a str, bpm: Option<f64>) -> NewTrack<'a> {
        NewTrack {
            path,
            filename: path.rsplit('/').next().unwrap_or(path),
            title,
            artist,
            album: "Album Teste",
            duration_secs: 210.0,
            bpm,
            bpm_source: if bpm.is_some() { "tag" } else { "none" },
            file_mtime: 100,
        }
    }

    #[test]
    fn test_search_and_played_tracking() {
        let db = LibraryDb::open_in_memory().unwrap();
        let id1 = db
            .upsert_track(&sample_track("/music/house_love.mp3", "Summer Love", "DJ Alpha", Some(124.0)))
            .unwrap();
        let id2 = db
            .upsert_track(&sample_track("/music/funk_night.mp3", "Noite Quente", "MC Beta", Some(130.0)))
            .unwrap();
        let id3 = db
            .upsert_track(&sample_track("/music/techno_drive.mp3", "Drive Hard", "DJ Alpha", Some(128.0)))
            .unwrap();

        // Multi-token search across title and artist
        let res = db
            .search_tracks(&SearchFilter {
                query: "alpha love".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, id1);
        assert!(!res[0].played_in_session);

        // BPM proximity filter (126 ± 3 => 124 and 128)
        let bpm_res = db
            .search_tracks(&SearchFilter {
                bpm_center: Some(126.0),
                bpm_tolerance: 3.0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(bpm_res.len(), 2);

        // Mark track played & filter
        db.mark_played(id2).unwrap();
        let played = db
            .search_tracks(&SearchFilter {
                played_filter: PlayedFilter::Played,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(played.len(), 1);
        assert_eq!(played[0].id, id2);
        assert_eq!(played[0].play_count, 1);
        assert!(played[0].played_in_session);

        let unplayed = db
            .search_tracks(&SearchFilter {
                played_filter: PlayedFilter::Unplayed,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(unplayed.len(), 2);

        // Manual toggle off & on, then reset session
        db.set_session_played(id3, true).unwrap();
        assert_eq!(db.count_tracks().unwrap(), (3, 2));
        db.reset_session_played().unwrap();
        assert_eq!(db.count_tracks().unwrap(), (3, 0));
        // play_count persists across session resets
        assert_eq!(db.get_track(id2).unwrap().unwrap().play_count, 1);
    }

    #[test]
    fn test_playlists_reorder_shuffle_and_m3u8() {
        let db = LibraryDb::open_in_memory().unwrap();
        let id1 = db
            .upsert_track(&sample_track("/tmp/track_a.mp3", "Track A", "Artist 1", Some(120.0)))
            .unwrap();
        let id2 = db
            .upsert_track(&sample_track("/tmp/track_b.mp3", "Track B", "Artist 2", Some(125.0)))
            .unwrap();
        let id3 = db
            .upsert_track(&sample_track("/tmp/track_c.mp3", "Track C", "Artist 3", Some(128.0)))
            .unwrap();

        let pid = db.create_playlist("Sábado Festa").unwrap();
        db.add_to_playlist(pid, id1).unwrap();
        db.add_to_playlist(pid, id2).unwrap();
        db.add_to_playlist(pid, id3).unwrap();

        let entries = db.get_playlist_tracks(pid).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].track.id, id1);
        assert_eq!(entries[2].track.id, id3);

        // Reorder item 2 -> 0
        db.move_playlist_item(pid, 2, 0).unwrap();
        let reordered = db.get_playlist_tracks(pid).unwrap();
        assert_eq!(reordered[0].track.id, id3);
        assert_eq!(reordered[1].track.id, id1);
        assert_eq!(reordered[2].track.id, id2);

        // Shuffle keeps all items
        db.shuffle_playlist(pid).unwrap();
        let shuffled = db.get_playlist_tracks(pid).unwrap();
        assert_eq!(shuffled.len(), 3);

        // M3U8 export and re-import
        let m3u_path = std::env::temp_dir().join("rustdj_test_playlist.m3u8");
        db.export_m3u8(pid, &m3u_path).unwrap();
        let pid2 = db.import_m3u8("Importada", &m3u_path).unwrap();
        let imported = db.get_playlist_tracks(pid2).unwrap();
        assert_eq!(imported.len(), 3);
        let _ = fs::remove_file(m3u_path);
    }

    #[test]
    fn test_fts5_accent_insensitive_and_triggers() {
        let db = LibraryDb::open_in_memory().unwrap();
        let id1 = db
            .upsert_track(&sample_track(
                "/music/sertanejo/coracao.mp3",
                "Coração Apaixonado",
                "João & José",
                Some(126.0),
            ))
            .unwrap();
        let _id2 = db
            .upsert_track(&sample_track(
                "/music/eletronica/musica_boa.mp3",
                "Música Eletrônica",
                "DJ Águia",
                Some(128.0),
            ))
            .unwrap();

        // Diacritics removed in both directions + prefix matching
        let res = db
            .search_tracks(&SearchFilter {
                query: "joao corac".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, id1);

        let res2 = db
            .search_tracks(&SearchFilter {
                query: "musica aguia".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(res2.len(), 1);

        // Punctuation / FTS5 operators do not error
        let res_punct = db
            .search_tracks(&SearchFilter {
                query: "NOT (\"***\")".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(res_punct.len() <= 2);

        // Update trigger keeps FTS5 synchronized
        db.upsert_track(&sample_track(
            "/music/sertanejo/coracao.mp3",
            "Saudade Nova",
            "João & José",
            Some(126.0),
        ))
        .unwrap();
        let old_res = db
            .search_tracks(&SearchFilter {
                query: "apaixonado".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(old_res.is_empty());
        let new_res = db
            .search_tracks(&SearchFilter {
                query: "saudade joao".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(new_res.len(), 1);
        assert_eq!(new_res[0].id, id1);

        // Delete trigger removes entry from FTS5
        assert!(db.delete_track_by_path("/music/sertanejo/coracao.mp3").unwrap());
        let after_del = db
            .search_tracks(&SearchFilter {
                query: "saudade".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(after_del.is_empty());
    }

    #[test]
    fn test_prune_missing_and_clear_cache() {
        let db = LibraryDb::open_in_memory().unwrap();
        let real_file = std::env::temp_dir().join("rustdj_cache_test_real.mp3");
        fs::write(&real_file, b"dummy").unwrap();
        let real_path = real_file.to_string_lossy().to_string();

        db.upsert_track(&sample_track(&real_path, "Faixa Existente", "DJ Real", Some(125.0)))
            .unwrap();
        db.upsert_track(&sample_track(
            "/caminho/inexistente/antiga.mp3",
            "Faixa Movida",
            "DJ Antigo",
            Some(128.0),
        ))
        .unwrap();

        let pruned = db.prune_missing_tracks().unwrap();
        assert_eq!(pruned, 1);
        assert_eq!(db.count_tracks().unwrap(), (1, 0));

        let cleared = db.clear_library_cache().unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(db.count_tracks().unwrap(), (0, 0));
        let fts_after = db
            .search_tracks(&SearchFilter {
                query: "existente".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(fts_after.is_empty());

        let _ = fs::remove_file(real_file);
    }

    #[test]
    fn test_playlist_shortcut_unique_and_non_destructive() {
        let db = LibraryDb::open_in_memory().unwrap();
        let track_id = db
            .upsert_track(&sample_track(
                "/music/set/faixa_atalho.mp3",
                "Faixa Atalho",
                "DJ Teste",
                Some(126.0),
            ))
            .unwrap();
        let pl1 = db.create_playlist("Sexta").unwrap();
        let pl2 = db.create_playlist("Sábado").unwrap();

        let item1 = db.add_to_playlist_unique(pl1, track_id).unwrap();
        assert!(item1.is_some());
        assert!(db.playlist_contains_track(pl1, track_id).unwrap());

        // Duplicate shortcut in the same playlist is ignored
        let dup = db.add_to_playlist_unique(pl1, track_id).unwrap();
        assert!(dup.is_none());
        assert_eq!(db.get_playlist_tracks(pl1).unwrap().len(), 1);

        // Same track can have shortcuts in multiple playlists
        let item2 = db.add_to_playlist_unique(pl2, track_id).unwrap();
        assert!(item2.is_some());
        assert_eq!(db.get_playlist_tracks(pl2).unwrap().len(), 1);

        // Removing the shortcut keeps the track intact in the library
        db.remove_playlist_item(item1.unwrap()).unwrap();
        assert!(db.get_playlist_tracks(pl1).unwrap().is_empty());
        assert_eq!(db.get_playlist_tracks(pl2).unwrap().len(), 1);
        assert!(db.get_track(track_id).unwrap().is_some());
    }

    #[test]
    fn test_update_track_lufs_roundtrip() {
        let db = LibraryDb::open_in_memory().unwrap();
        let track_id = db
            .upsert_track(&sample_track(
                "/music/lufs_test.mp3",
                "LUFS Test",
                "Artist",
                Some(120.0),
            ))
            .unwrap();
        let pl_id = db.create_playlist("LUFS PL").unwrap();
        db.add_to_playlist(pl_id, track_id).unwrap();

        assert!(db.get_track(track_id).unwrap().unwrap().lufs_integrated.is_none());
        db.update_track_lufs(track_id, -13.4).unwrap();
        db.update_track_lufs(track_id, f32::NAN).unwrap(); // ignored

        let fetched = db.get_track(track_id).unwrap().unwrap();
        assert!(
            (fetched.lufs_integrated.unwrap() - (-13.4)).abs() < 0.05,
            "got {:?}",
            fetched.lufs_integrated
        );

        let pl_entries = db.get_playlist_tracks(pl_id).unwrap();
        assert_eq!(pl_entries.len(), 1);
        assert!(
            (pl_entries[0].track.lufs_integrated.unwrap() - (-13.4)).abs() < 0.05,
            "got {:?}",
            pl_entries[0].track.lufs_integrated
        );
    }

    #[test]
    fn test_tracks_needing_analysis_skips_videos_and_failed_tracks() {
        let db = LibraryDb::open_in_memory().unwrap();
        let pending_audio = db
            .upsert_track(&sample_track("/music/good.mp3", "Good Track", "DJ", None))
            .unwrap();
        let _video = db
            .upsert_track(&sample_track("/videos/clip.mp4", "Video Clip", "VJ", None))
            .unwrap();
        let failed = db
            .upsert_track(&sample_track(
                "/music/corrupt.mp3",
                "Corrupt",
                "DJ",
                None,
            ))
            .unwrap();
        db.mark_bpm_analysis_failed(failed).unwrap();

        let unanalyzable = db
            .upsert_track(&sample_track("/music/jingle.wav", "Jingle", "DJ", None))
            .unwrap();
        db.update_track_analysis(unanalyzable, None, &[1, 2, 3, 4], Some(2.0))
            .unwrap();

        let queue = db.tracks_needing_analysis(50).unwrap();
        assert_eq!(queue, vec![(pending_audio, "/music/good.mp3".to_string())]);
    }

    #[test]
    fn test_export_m3u8_strips_windows_verbatim_prefix() {
        let db = LibraryDb::open_in_memory().unwrap();
        let tid = db
            .upsert_track(&sample_track(
                r"\\?\C:\Musicas\set.mp3",
                "Set Verbatim",
                "DJ",
                Some(128.0),
            ))
            .unwrap();
        let pid = db.create_playlist("Export Win").unwrap();
        db.add_to_playlist(pid, tid).unwrap();

        let m3u_path = std::env::temp_dir().join("rustdj_test_strip_verbatim.m3u8");
        db.export_m3u8(pid, &m3u_path).unwrap();
        let content = fs::read_to_string(&m3u_path).unwrap();
        let _ = fs::remove_file(&m3u_path);

        assert!(content.contains(r"C:\Musicas\set.mp3"), "got:\n{content}");
        assert!(!content.contains(r"\\?\"), "unexpected verbatim prefix:\n{content}");
    }
}
