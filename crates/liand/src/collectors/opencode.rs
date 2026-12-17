use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new(
        "opencode",
        passive::roots(
            "OPENCODE_DATA_DIR",
            &[".local/share/opencode", ".opencode/sessions"],
        ),
    )
}

/// Only session metadata is selected. Never read messages, parts, credentials or account tables.
/// Optional columns accommodate both older OpenCode releases and the installed session schema.
pub(super) fn read_sessions(path: &Path) -> rusqlite::Result<Vec<(Value, i64)>> {
    let conn = passive::open_readonly_sqlite(path)?;
    let mut schema = conn.prepare("PRAGMA table_info(session)")?;
    let columns: HashSet<String> = schema
        .query_map([], |row| row.get(1))?
        .collect::<rusqlite::Result<_>>()?;
    let names = [
        "id",
        "directory",
        "title",
        "time_created",
        "time_updated",
        "parent_id",
        "model",
        "cost",
        "tokens_input",
        "tokens_output",
        "tokens_cache_read",
        "tokens_cache_write",
    ];
    let selection: Vec<String> = names
        .iter()
        .map(|name| {
            if !columns.contains(*name) {
                "NULL".into()
            } else if matches!(*name, "id" | "directory" | "title" | "parent_id" | "model") {
                format!("substr(\"{name}\", 1, 4096)")
            } else {
                format!("\"{name}\"")
            }
        })
        .collect();
    // Canonical identity/activity are required; unknown schemas fall back to legacy JSON.
    if !["id", "directory", "title", "time_updated"]
        .iter()
        .all(|name| columns.contains(*name))
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let sql = format!(
        "SELECT {} FROM session ORDER BY time_updated DESC, rowid DESC LIMIT 12",
        selection.join(", ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let sessions = stmt.query_map([], |row| {
        let id: String = row.get(0)?;
        let cwd: String = row.get(1)?;
        let title: String = row.get(2)?;
        let created: Option<i64> = row.get(3)?;
        let updated: i64 = row.get(4)?;
        let parent: Option<String> = row.get(5)?;
        let model: Option<String> = row.get(6)?;
        let cost: Option<f64> = row.get(7)?;
        let input: Option<u64> = row.get(8)?;
        let output: Option<u64> = row.get(9)?;
        let cached: Option<u64> = row.get(10)?;
        let written: Option<u64> = row.get(11)?;
        let input_total = input.unwrap_or(0).saturating_add(cached.unwrap_or(0)).saturating_add(written.unwrap_or(0));
        Ok((json!({
            "session_id": id, "cwd": cwd, "summary": title, "parent_id": parent,
            "created_at": created, "model": model, "cost_usd": cost,
            "context_used_tokens": input_total.saturating_add(output.unwrap_or(0)),
            "cache_hit_ratio": if input_total == 0 { 0.0 } else { cached.unwrap_or(0) as f64 / input_total as f64 },
        }), updated))
    })?.collect();
    sessions
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "opencode", body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_reader_discovers_canonical_metadata_readonly() {
        let filename = format!("lian-opencode-#%-{}.db", uuid::Uuid::new_v4());
        #[cfg(unix)]
        let filename = format!(r"\\?\{filename}");
        let path = std::env::temp_dir().join(filename);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER, parent_id TEXT, cost REAL);
                INSERT INTO session VALUES ('older', '/repo/old', 'Old', 1, 2, NULL, 0.1);
                INSERT INTO session VALUES ('canonical', '/repo/new', 'Latest', 3, 4, 'older', 0.2);").unwrap();
        }
        let path = path.canonicalize().unwrap();
        let before = std::fs::read(&path).unwrap();
        let conn = passive::open_readonly_sqlite(&path).unwrap();
        assert!(conn.execute("DELETE FROM session", []).is_err());
        drop(conn);
        let sessions = read_sessions(&path).unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].0["session_id"], "canonical");
        assert_eq!(sessions[0].0["cwd"], "/repo/new");
        assert_eq!(sessions[0].0["parent_id"], "older");
        assert_eq!(sessions[0].1, 4);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!path.with_extension("db-wal").exists());
        assert!(!path.with_extension("db-shm").exists());
        std::fs::remove_file(&path).unwrap();
        assert!(passive::open_readonly_sqlite(&path).is_err());
        assert!(!path.exists());
    }
}
