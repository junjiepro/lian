use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

pub(crate) fn data_dirs() -> Vec<PathBuf> {
    if let Some(dir) = std::env::var_os("CURSOR_DATA_DIR").filter(|p| !p.is_empty()) {
        return vec![dir.into()];
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(|p| vec![PathBuf::from(p).join("Cursor/User")])
            .unwrap_or_default()
    }
    #[cfg(target_os = "macos")]
    {
        passive::home_dir()
            .map(|p| vec![p.join("Library/Application Support/Cursor/User")])
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| passive::home_dir().map(|p| p.join(".config")));
        config
            .map(|p| vec![p.join("Cursor/User")])
            .unwrap_or_default()
    }
}

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new("cursor", data_dirs())
}

pub(super) fn read_sessions(path: &Path) -> rusqlite::Result<Vec<(Value, Option<i64>)>> {
    let conn = passive::open_readonly_sqlite(path)?;
    let mut schema = conn.prepare("PRAGMA table_info(ItemTable)")?;
    let columns: HashSet<String> = schema
        .query_map([], |row| row.get(1))?
        .collect::<rusqlite::Result<_>>()?;
    let column = [
        "lastUpdatedAt",
        "updatedAt",
        "updated_at",
        "time_updated",
        "timestamp",
    ]
    .into_iter()
    .find(|name| columns.contains(*name));
    let activity = if let Some(column) = column {
        format!("CAST(\"{column}\" AS INTEGER)")
    } else {
        // Composer activity is normally stored inside the JSON value, not as a column.
        "CASE WHEN json_valid(CAST(value AS TEXT)) THEN CAST(COALESCE(json_extract(CAST(value AS TEXT), '$.lastUpdatedAt'), json_extract(CAST(value AS TEXT), '$.updatedAt'), json_extract(CAST(value AS TEXT), '$.updated_at'), json_extract(CAST(value AS TEXT), '$.timestamp')) AS INTEGER) END".into()
    };
    let sql = format!("SELECT substr(key, 1, 1024), substr(CAST(value AS BLOB), 1, 65536),
        substr(CAST(value AS BLOB), -65536), length(CAST(value AS BLOB)), {activity}
        FROM ItemTable WHERE key LIKE 'composerData:%' ORDER BY {activity} DESC, rowid DESC LIMIT 12");
    let mut stmt = conn.prepare(&sql)?;
    let sessions = stmt
        .query_map([], |row| {
            let key: String = row.get(0)?;
            let prefix: Vec<u8> = row.get(1)?;
            let tail: Vec<u8> = row.get(2)?;
            let len: usize = row.get(3)?;
            let activity: Option<i64> = row.get(4)?;
            let mut bytes = prefix.clone();
            if len > prefix.len() && len <= 128 * 1024 {
                bytes.extend_from_slice(&tail[tail.len().saturating_sub(len - prefix.len())..]);
            }
            let parsed = if len <= 128 * 1024 {
                serde_json::from_slice::<Value>(&bytes).ok()
            } else {
                None
            };
            let mut body = parsed.unwrap_or_else(|| bounded_metadata(&prefix, &tail));
            if !body.is_object() {
                body = json!({});
            }
            body["session_id"] = json!(key.trim_start_matches("composerData:"));
            if let Some(summary) =
                body.get("conversation")
                    .and_then(Value::as_array)
                    .and_then(|messages| {
                        messages
                            .iter()
                            .rev()
                            .find_map(|message| message.get("text").and_then(Value::as_str))
                    })
            {
                let summary: String = summary.chars().take(240).collect();
                body["summary"] = json!(summary);
            }
            Ok((body, activity))
        })?
        .collect();
    sessions
}

fn bounded_metadata(prefix: &[u8], tail: &[u8]) -> Value {
    let prefix = String::from_utf8_lossy(prefix);
    let tail = String::from_utf8_lossy(tail);
    let mut body = json!({});
    for key in [
        "name",
        "title",
        "cwd",
        "projectPath",
        "lastUpdatedAt",
        "updatedAt",
        "status",
    ] {
        if let Some(value) = bounded_scalar(&prefix, key).or_else(|| bounded_scalar(&tail, key)) {
            body[key] = value;
        }
    }
    for key in ["summary", "text", "content"] {
        if let Some(value) = bounded_scalar(&tail, key)
            .or_else(|| bounded_scalar(&prefix, key))
            .filter(Value::is_string)
        {
            body["summary"] = value;
            break;
        }
    }
    body
}

/// Parse only scalar fields from a bounded prefix/tail, even when the outer JSON is truncated.
fn bounded_scalar(text: &str, key: &str) -> Option<Value> {
    let marker = format!("\"{key}\"");
    for (offset, _) in text.rmatch_indices(&marker) {
        let value = text[offset + marker.len()..]
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        if let Some(quoted) = value.strip_prefix('"') {
            let mut escaped = false;
            for (index, c) in quoted.char_indices() {
                if c == '"' && !escaped {
                    let value: String = serde_json::from_str(&value[..index + 2]).ok()?;
                    return Some(json!(value.chars().take(240).collect::<String>()));
                }
                if index >= 4096 {
                    break;
                }
                escaped = c == '\\' && !escaped;
            }
            return Some(json!(quoted.chars().take(240).collect::<String>()));
        }
        let scalar = value.split([',', '}', '\n', '\r']).next()?.trim();
        if let Ok(value) = serde_json::from_str::<Value>(scalar) {
            if value.is_number() || value.is_boolean() {
                return Some(value);
            }
        }
    }
    None
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "cursor", body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_activity_order_keeps_large_blob_preview() {
        let path = std::env::temp_dir().join(format!("lian-cursor-{}.vscdb", uuid::Uuid::new_v4()));
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB)")
                .unwrap();
            let large = json!({"name": "Large session", "lastUpdatedAt": 9000, "padding": "x".repeat(200_000), "conversation": [{"text": "Latest bounded preview"}]}).to_string();
            conn.execute(
                "INSERT INTO ItemTable VALUES (?1, ?2)",
                ("composerData:canonical", large.as_bytes()),
            )
            .unwrap();
            for id in 0..14 {
                let body = json!({"name": "Older", "lastUpdatedAt": id}).to_string();
                conn.execute(
                    "INSERT INTO ItemTable VALUES (?1, ?2)",
                    (format!("composerData:{id}"), body),
                )
                .unwrap();
            }
        }
        let sessions = read_sessions(&path).unwrap();
        assert_eq!(sessions.len(), 12);
        assert_eq!(sessions[0].0["session_id"], "canonical");
        assert_eq!(sessions[0].0["name"], "Large session");
        assert_eq!(sessions[0].0["summary"], "Latest bounded preview");
        assert_eq!(sessions[0].1, Some(9000));
        std::fs::remove_file(path).unwrap();
    }
}
