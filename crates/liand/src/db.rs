use std::path::Path;

use anyhow::Result;
use lian_core::{BoardConfig, PeerConfig, SourceConfig, TaskItem, TrustedPeer};
use rusqlite::{params, Connection, OptionalExtension};

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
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
            ",
        )?;

        Ok(Self { conn })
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

    pub fn save_task(&self, task: &TaskItem) -> Result<()> {
        let json = serde_json::to_string(task)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO tasks (id, json, updated_at) VALUES (?1, ?2, ?3)",
            params![task.id, json, task.updated_at],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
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
