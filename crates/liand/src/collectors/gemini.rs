use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new(
        "gemini",
        // JSONL records are merged by the shared bounded reader, excluding trailing `$set` updates.
        passive::roots(
            "GEMINI_HOME",
            &[".gemini/tmp", ".gemini/sessions", ".gemini/history"],
        ),
    )
}

pub fn ingest_hook(state: &AppState, mut body: Value) {
    let event = body
        .get("hook_event_name")
        .or_else(|| body.get("event"))
        .or_else(|| body.get("type"))
        .and_then(Value::as_str);
    let translated = match event {
        Some("BeforeAgent") => Some("UserPromptSubmit"),
        Some("AfterAgent") => Some("Stop"),
        Some("BeforeTool") => Some("PreToolUse"),
        Some("AfterTool") => Some("PostToolUse"),
        _ => None,
    };
    if let Some(event) = translated {
        body["hook_event_name"] = Value::String(event.into());
    }
    passive::ingest_hook(state, "gemini", body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_set_tail_keeps_identity_cwd_and_latest_message() {
        let path = std::env::temp_dir().join(format!("lian-gemini-{}.jsonl", uuid::Uuid::new_v4()));
        let mut text = String::from("{\"sessionId\":\"canonical\",\"cwd\":\"/repo/gemini\",\"type\":\"user\",\"message\":\"First prompt\"}\n");
        for _ in 0..4000 {
            text.push_str("{\"$set\":{\"lastUpdated\":1234567890}}\n");
        }
        text.push_str("{\"type\":\"assistant\",\"message\":\"Latest answer\"}\n{\"$set\":{\"lastUpdated\":1234567891}}\n");
        std::fs::write(&path, &text).unwrap();
        let body = passive::read_session(&path, text.len() as u64).unwrap();
        assert_eq!(body["sessionId"], "canonical");
        assert_eq!(body["cwd"], "/repo/gemini");
        assert_eq!(body["summary"], "Latest answer");
        assert!(body.get("$set").is_none());
        std::fs::remove_file(path).unwrap();
    }
}
