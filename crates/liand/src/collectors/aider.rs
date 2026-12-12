use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new("aider", passive::roots("AIDER_HOME", &[".aider"]))
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "aider", body);
}
