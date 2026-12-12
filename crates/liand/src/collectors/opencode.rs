use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new(
        "opencode",
        passive::roots(
            "OPENCODE_DATA_DIR",
            &[
                ".local/share/opencode/storage/session",
                ".opencode/sessions",
            ],
        ),
    )
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "opencode", body);
}
