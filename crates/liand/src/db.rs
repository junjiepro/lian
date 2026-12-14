use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use lian_core::{BoardConfig, PeerConfig, SourceConfig, SpaceMemoryNote, TaskItem, TrustedPeer};
use rusqlite::{params, Connection, OptionalExtension};

use crate::secrets::{harden_dir_permissions, harden_file_permissions};

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub struct Db {
    conn: Connection,
    wal_path: PathBuf,
    shm_path: PathBuf,
    wal_hardened: AtomicBool,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            harden_dir_permissions(parent);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS boards (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sources (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tasks (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS tasks_by_updated_at ON tasks (updated_at DESC, id);
            CREATE TABLE IF NOT EXISTS peers (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS trusted_peers (
                node_id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS space_approvals (
                space_id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS space_memory (
                id TEXT PRIMARY KEY,
                space_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                json TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS space_memory_by_space
                ON space_memory (space_id, created_at DESC);
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL,
                actor TEXT NOT NULL,
                action TEXT NOT NULL,
                target TEXT NOT NULL,
                allowed INTEGER NOT NULL,
                detail TEXT NOT NULL
            );
            ",
        )?;

        // Restrict SQLite database and WAL/SHM sidecars to owner-only (0o600 on Unix).
        let wal_path = sidecar_path(path, "-wal");
        let shm_path = sidecar_path(path, "-shm");
        harden_file_permissions(path);
        harden_file_permissions(&wal_path);
        harden_file_permissions(&shm_path);

        Ok(Self {
            conn,
            wal_path,
            shm_path,
            wal_hardened: AtomicBool::new(false),
        })
    }

    pub fn get_or_create_meta(
        &self,
        key: &str,
        default_val: impl FnOnce() -> String,
    ) -> Result<String> {
        let existing: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(val) = existing {
            return Ok(val);
        }
        let val = default_val();
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![key, val],
        )?;
        Ok(val)
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let existing: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(existing)
    }

    pub fn set_meta(&self, key: &str, val: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![key, val],
        )?;
        Ok(())
    }

    pub fn delete_meta(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM meta WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn load_boards(&self) -> Result<Vec<BoardConfig>> {
        let mut stmt = self.conn.prepare("SELECT json FROM boards ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(board) = serde_json::from_str::<BoardConfig>(&raw) {
                    out.push(board);
                }
            }
        }
        Ok(out)
    }

    pub fn save_board(&self, board: &BoardConfig, now: i64) -> Result<()> {
        let json = serde_json::to_string(board)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO boards (id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![board.id, json, now],
        )?;
        Ok(())
    }

    pub fn delete_board(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM boards WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn load_sources(&self) -> Result<Vec<SourceConfig>> {
        let mut stmt = self.conn.prepare("SELECT json FROM sources ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(src) = serde_json::from_str::<SourceConfig>(&raw) {
                    out.push(src);
                }
            }
        }
        Ok(out)
    }

    pub fn save_source(&self, source: &SourceConfig, now: i64) -> Result<()> {
        let json = serde_json::to_string(source)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO sources (id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![source.id, json, now],
        )?;
        Ok(())
    }

    pub fn delete_source(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM sources WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn load_tasks(&self) -> Result<Vec<TaskItem>> {
        let mut stmt = self
            .conn
            .prepare("SELECT json FROM tasks ORDER BY updated_at DESC, id LIMIT 1000")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(task) = serde_json::from_str::<TaskItem>(&raw) {
                    out.push(task);
                }
            }
        }
        Ok(out)
    }

    /// Prune historical outcomes in SQLite itself, including rows not loaded at startup.
    /// Pinned tasks and unresolved decisions are never historical outcomes.
    pub fn prune_tasks(&self, now: i64) -> Result<Vec<String>> {
        let eligible =
            "json_valid(json) AND json_extract(json, '$.status') IN ('succeeded','failed','idle')
            AND json_extract(json, '$.decision') IS NULL
            AND COALESCE(json_extract(json, '$.payload.pinned'), 0) != 1
            AND COALESCE(json_extract(json, '$.payload._meta.pinned'), 0) != 1
            AND NOT EXISTS (SELECT 1 FROM json_each(tasks.json, '$.tags') WHERE value = 'pinned')";
        let sql = format!(
            "DELETE FROM tasks WHERE {eligible} AND (updated_at < ?1 OR id IN (
            SELECT id FROM tasks WHERE {eligible} ORDER BY updated_at DESC, id LIMIT -1 OFFSET 500
        )) RETURNING id"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![now.saturating_sub(7 * 24 * 60 * 60 * 1000)],
            |row| row.get(0),
        )?;
        Ok(rows.collect::<std::result::Result<Vec<String>, _>>()?)
    }

    /// Persist dirty task upserts and deletes in a single SQLite transaction.
    pub fn save_tasks_batch(&mut self, upserts: &[TaskItem], deletes: &[String]) -> Result<()> {
        if upserts.is_empty() && deletes.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut upsert_stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO tasks (id, json, updated_at) VALUES (?1, ?2, ?3)",
            )?;
            for task in upserts {
                let json = serde_json::to_string(task)?;
                upsert_stmt.execute(params![task.id, json, task.updated_at])?;
            }
            let mut delete_stmt = tx.prepare_cached("DELETE FROM tasks WHERE id = ?1")?;
            for id in deletes {
                delete_stmt.execute(params![id])?;
            }
        }
        tx.commit()?;
        self.prune_tasks(lian_core::now_ms())?;
        if !self.wal_hardened.swap(true, Ordering::Relaxed) {
            harden_file_permissions(&self.wal_path);
            harden_file_permissions(&self.shm_path);
        }
        Ok(())
    }

    pub fn load_space_approvals(&self) -> Result<Vec<(String, Vec<Vec<String>>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_id, json FROM space_approvals ORDER BY space_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, raw) = row?;
            if let Ok(commands) = serde_json::from_str(&raw) {
                out.push((id, commands));
            }
        }
        Ok(out)
    }

    pub fn save_space_approval(
        &self,
        space_id: &str,
        exec: &[Vec<String>],
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO space_approvals (space_id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![space_id, serde_json::to_string(exec)?, now],
        )?;
        Ok(())
    }

    pub fn delete_space_approval(&self, space_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM space_approvals WHERE space_id = ?1",
            params![space_id],
        )?;
        Ok(())
    }

    pub fn load_space_memory(&self, space_id: Option<&str>) -> Result<Vec<SpaceMemoryNote>> {
        let mut stmt = self.conn.prepare(
            "SELECT json FROM space_memory WHERE (?1 IS NULL OR space_id = ?1) ORDER BY created_at DESC, id LIMIT 500",
        )?;
        let rows = stmt.query_map(params![space_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(note) = serde_json::from_str(&row?) {
                out.push(note);
            }
        }
        Ok(out)
    }

    pub fn save_space_memory_note(&self, note: &SpaceMemoryNote) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO space_memory (id, space_id, kind, json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![note.id, note.space_id, note.kind, serde_json::to_string(note)?, note.created_at],
        )?;
        self.prune_space_memory()?;
        Ok(())
    }

    pub fn prune_space_memory(&self) -> Result<()> {
        self.conn.execute(
            "DELETE FROM space_memory WHERE id NOT IN (
            SELECT id FROM space_memory ORDER BY created_at DESC, id LIMIT 500)",
            [],
        )?;
        Ok(())
    }

    pub fn append_audit_log(
        &self,
        ts: i64,
        actor: &str,
        action: &str,
        target: &str,
        allowed: bool,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit_log (ts, actor, action, target, allowed, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ts, actor, action, target, if allowed { 1 } else { 0 }, detail],
        )?;
        // Cap ring at 2,000 rows.
        self.conn.execute(
            "DELETE FROM audit_log WHERE id NOT IN (SELECT id FROM audit_log ORDER BY id DESC LIMIT 2000)",
            [],
        )?;
        Ok(())
    }

    pub fn load_peers(&self) -> Result<Vec<PeerConfig>> {
        let mut stmt = self.conn.prepare("SELECT json FROM peers ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(peer) = serde_json::from_str::<PeerConfig>(&raw) {
                    out.push(peer);
                }
            }
        }
        Ok(out)
    }

    pub fn save_peer(&self, peer: &PeerConfig, now: i64) -> Result<()> {
        let json = serde_json::to_string(peer)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO peers (id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![peer.id, json, now],
        )?;
        Ok(())
    }

    pub fn delete_peer(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM peers WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn load_trusted_peers(&self) -> Result<Vec<TrustedPeer>> {
        let mut stmt = self
            .conn
            .prepare("SELECT json FROM trusted_peers ORDER BY node_id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(raw) = row {
                if let Ok(tp) = serde_json::from_str::<TrustedPeer>(&raw) {
                    out.push(tp);
                }
            }
        }
        Ok(out)
    }

    pub fn save_trusted_peer(&self, tp: &TrustedPeer, now: i64) -> Result<()> {
        let json = serde_json::to_string(tp)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO trusted_peers (node_id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![tp.node_id, json, now],
        )?;
        Ok(())
    }

    pub fn delete_trusted_peer(&self, node_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM trusted_peers WHERE node_id = ?1",
            params![node_id],
        )?;
        Ok(())
    }
}
