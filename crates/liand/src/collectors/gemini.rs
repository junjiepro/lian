use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new(
        "gemini",
        passive::roots("GEMINI_HOME", &[".gemini/tmp", ".gemini/sessions"]),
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
