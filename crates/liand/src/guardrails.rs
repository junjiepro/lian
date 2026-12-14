use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use anyhow::{ensure, Result};
use lian_core::{
    now_ms, DecisionOption, DecisionPrompt, TaskAction, TaskItem, TaskSeverity, TaskStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Db;

const DAY_MS: i64 = 86_400_000;
const LOOP_WINDOW_MS: u32 = 180_000;
const MAX_TOOL_NAMES: usize = 1024;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct GuardrailsConfig {
    pub daily_cost_limit_usd: Option<f64>,
    pub context_watermark_ratio: f32,
}

impl Default for GuardrailsConfig {
    fn default() -> Self {
        Self {
            daily_cost_limit_usd: None,
            context_watermark_ratio: 0.85,
        }
    }
}

#[derive(Serialize)]
pub struct GuardrailsStatus {
    pub daily_cost_usd: f64,
    pub daily_cost_limit_usd: Option<f64>,
    pub context_watermark_ratio: f32,
    pub active_alerts: usize,
}

// Intern tool names once per engine, rather than storing eight String allocations per task.
// A relative millisecond timestamp retains the full 3m resolution in a 16-byte entry.
#[derive(Clone, Copy, Default)]
struct Failure {
    error_hash: u64,
    tool_id: u32,
    offset_ms: u32,
}

#[derive(Default)]
struct TaskGuard {
    failures: [Failure; 8],
    epoch_ms: i64,
    daily_max: f64,
    next: u8,
    len: u8,
    alerted: bool,
    retired: bool,
}

#[derive(Serialize, Deserialize)]
struct CostBaseline {
    task: [u8; 16],
    cost: f64,
    retired: bool,
}

#[derive(Serialize, Deserialize)]
struct CostCheckpoint {
    day: i64,
    daily_cost: f64,
    cost_alerted: bool,
    baselines: Vec<CostBaseline>,
}

struct Inner {
    config: GuardrailsConfig,
    // Fixed 128-bit task fingerprints avoid retaining another heap copy of every long task ID.
    tasks: HashMap<[u8; 16], TaskGuard>,
    tools: HashMap<String, u32>,
    day: i64,
    daily_cost: f64,
    cost_alerted: bool,
    revision: u64,
    persisted_revision: u64,
}

impl Inner {
    fn tool_id(&mut self, name: &str) -> u32 {
        if let Some(id) = self.tools.get(name) {
            return *id;
        }
        if self.tools.len() < MAX_TOOL_NAMES {
            let id = self.tools.len() as u32;
            self.tools.insert(name.into(), id);
            id
        } else {
            // No more allocations. Keep overflow tools distinct instead of merging all failures.
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            name.hash(&mut hasher);
            0x8000_0000 | (hasher.finish() as u32 & 0x7fff_ffff)
        }
    }

    fn roll_day(&mut self, now: i64) {
        let day = now.div_euclid(DAY_MS);
        if self.day != day {
            self.day = day;
            self.daily_cost = 0.0;
            self.cost_alerted = false;
            // Costs are cumulative per task. Keep live sessions' last observations,
            // so an unchanged update at midnight never bills yesterday a second time.
            self.tasks
                .retain(|_, guard| !guard.retired || guard.len != 0);
            self.revision += 1;
        }
    }
}

/// No timers, SQLite writes, processes, or transcript scans on the task hot path.
pub struct GuardrailEngine {
    inner: Mutex<Inner>,
}

impl GuardrailEngine {
    pub fn new(db: &Db) -> Result<Self> {
        let mut config = db
            .get_meta("guardrails_config")?
            .and_then(|raw| serde_json::from_str::<GuardrailsConfig>(&raw).ok())
            .unwrap_or_default();
        if let Ok(raw) = std::env::var("LIAN_DAILY_COST_LIMIT_USD") {
            if let Ok(limit) = raw.parse::<f64>() {
                if limit.is_finite() && limit >= 0.0 {
                    config.daily_cost_limit_usd = Some(limit);
                }
            }
        }
        config.daily_cost_limit_usd = config
            .daily_cost_limit_usd
            .filter(|v| v.is_finite() && *v >= 0.0);
        config.context_watermark_ratio = if config.context_watermark_ratio.is_finite() {
            config.context_watermark_ratio.clamp(0.1, 0.99)
        } else {
            0.85
        };
        let checkpoint = db
            .get_meta("guardrails_cost_checkpoint")?
            .and_then(|raw| serde_json::from_str::<CostCheckpoint>(&raw).ok())
            .filter(|saved| saved.daily_cost.is_finite() && saved.daily_cost >= 0.0);
        let mut inner = Inner {
            config,
            tasks: HashMap::new(),
            tools: HashMap::new(),
            day: now_ms().div_euclid(DAY_MS),
            daily_cost: 0.0,
            cost_alerted: false,
            revision: 0,
            persisted_revision: 0,
        };
        if let Some(saved) = checkpoint {
            inner.day = saved.day;
            inner.daily_cost = saved.daily_cost;
            inner.cost_alerted = saved.cost_alerted;
            for baseline in saved.baselines {
                if baseline.cost.is_finite() && baseline.cost >= 0.0 {
                    inner.tasks.insert(
                        baseline.task,
                        TaskGuard {
                            daily_max: baseline.cost,
                            retired: baseline.retired,
                            ..Default::default()
                        },
                    );
                }
            }
            inner.roll_day(now_ms());
        }
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    pub fn restore_task_cost(&self, task: &TaskItem) {
        let now = now_ms();
        if let Some(cost) = task
            .telemetry
            .as_ref()
            .and_then(|t| t.cost_usd)
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let std::collections::hash_map::Entry::Vacant(entry) =
                inner.tasks.entry(task_key(&task.id))
            {
                entry.insert(TaskGuard {
                    daily_max: cost,
                    ..Default::default()
                });
                // Compatibility for databases predating the checkpoint; old sessions
                // establish a baseline, not spend on the new day.
                if task.updated_at.div_euclid(DAY_MS) == now.div_euclid(DAY_MS) {
                    inner.daily_cost += cost;
                }
                inner.revision += 1;
            }
        }
    }

    pub fn has_dirty_cost(&self) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.revision != inner.persisted_revision
    }

    /// Runs only on the existing SQLite writer/shutdown path, never on ingestion.
    pub fn flush_cost_checkpoint(&self, db: &Db) -> Result<()> {
        let (revision, saved) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.revision == inner.persisted_revision {
                return Ok(());
            }
            (
                inner.revision,
                CostCheckpoint {
                    day: inner.day,
                    daily_cost: inner.daily_cost,
                    cost_alerted: inner.cost_alerted,
                    baselines: inner
                        .tasks
                        .iter()
                        .filter(|(_, guard)| guard.daily_max > 0.0)
                        .map(|(task, guard)| CostBaseline {
                            task: *task,
                            cost: guard.daily_max,
                            retired: guard.retired,
                        })
                        .collect(),
                },
            )
        };
        db.set_meta(
            "guardrails_cost_checkpoint",
            &serde_json::to_string(&saved)?,
        )?;
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .persisted_revision = revision;
        Ok(())
    }

    pub fn status(&self, active_alerts: usize) -> GuardrailsStatus {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.roll_day(now_ms());
        GuardrailsStatus {
            daily_cost_usd: inner.daily_cost,
            daily_cost_limit_usd: inner.config.daily_cost_limit_usd,
            context_watermark_ratio: inner.config.context_watermark_ratio,
            active_alerts,
        }
    }

    /// Called on a blocking worker with the DB locked. Persist before publishing new config.
    pub fn configure(&self, db: &Db, patch: &Value) -> Result<()> {
        ensure!(patch.is_object(), "guardrails config must be an object");
        let mut config = self.inner.lock().unwrap_or_else(|e| e.into_inner()).config;
        if let Some(value) = patch.get("daily_cost_limit_usd") {
            config.daily_cost_limit_usd = if value.is_null() {
                None
            } else {
                let limit = value.as_f64().filter(|v| v.is_finite() && *v >= 0.0);
                ensure!(
                    limit.is_some(),
                    "daily_cost_limit_usd must be a nonnegative number or null"
                );
                limit
            };
        }
        if let Some(value) = patch.get("clear_cost_limit") {
            let clear = value.as_bool();
            ensure!(clear.is_some(), "clear_cost_limit must be a boolean");
            if clear == Some(true) {
                config.daily_cost_limit_usd = None;
            }
        }
        if let Some(value) = patch.get("context_watermark_ratio") {
            let ratio = value.as_f64().filter(|v| (0.1..=0.99).contains(v));
            ensure!(
                ratio.is_some(),
                "context_watermark_ratio must be within 0.1..=0.99"
            );
            config.context_watermark_ratio = ratio.unwrap() as f32;
        }
        // No hot-path engine mutex is held during SQLite I/O.
        db.set_meta("guardrails_config", &serde_json::to_string(&config)?)?;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if config.daily_cost_limit_usd != inner.config.daily_cost_limit_usd {
            inner.cost_alerted = false;
            inner.revision += 1;
        }
        inner.config = config;
        Ok(())
    }

    pub fn record_failure(&self, task: &mut TaskItem, tool_name: &str, error: &str, ts_ms: i64) {
        let normalized = normalize_error(error);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        normalized.hash(&mut hasher);
        let error_hash = hasher.finish();
        let tool_name: String = tool_name.chars().take(96).collect();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let tool_id = inner.tool_id(&tool_name);
        let guard = inner.tasks.entry(task_key(&task.id)).or_default();
        guard.retired = false;
        let elapsed = ts_ms.saturating_sub(guard.epoch_ms);
        let window_expired = guard.len > 0
            && guard.failures[..guard.len as usize].iter().all(|entry| {
                elapsed.saturating_sub(entry.offset_ms as i64) > LOOP_WINDOW_MS as i64
            });
        if guard.len == 0 || window_expired || !(0..=u32::MAX as i64).contains(&elapsed) {
            guard.epoch_ms = ts_ms;
            guard.next = 0;
            guard.len = 0;
            guard.alerted = false;
        }
        let offset_ms = (ts_ms - guard.epoch_ms) as u32;
        guard.failures[guard.next as usize] = Failure {
            error_hash,
            tool_id,
            offset_ms,
        };
        guard.next = (guard.next + 1) % 8;
        guard.len = (guard.len + 1).min(8);
        let count = guard.failures[..guard.len as usize]
            .iter()
            .filter(|entry| {
                entry.tool_id == tool_id
                    && entry.error_hash == error_hash
                    && offset_ms >= entry.offset_ms
                    && offset_ms - entry.offset_ms <= LOOP_WINDOW_MS
            })
            .count();
        if count < 4 {
            return;
        }
        let id = format!("guardrail:doom_loop:{}", task.id);
        // A dismissed alert stays dismissed until a new failure window begins.
        if guard.alerted
            && task.decision.as_ref().is_none_or(|d| d.id != id)
            && !task
                .decision
                .as_ref()
                .is_some_and(|d| !d.id.starts_with("guardrail:"))
        {
            return;
        }
        guard.alerted = true;
        let created_at = task
            .decision
            .as_ref()
            .filter(|d| d.id == id)
            .map(|d| d.created_at)
            .unwrap_or(ts_ms);
        let prompt = DecisionPrompt {
            id,
            question: format!("Agent appears stuck repeating `{tool_name}` ({count} failures in 3m) — Pause or Inspect?"),
            evidence: normalized.chars().take(240).collect(),
            evidence_image: None,
            options: vec![
                DecisionOption { id: "pause".into(), label: "Pause & focus".into(), primary: true, danger: false },
                DecisionOption { id: "dismiss".into(), label: "Dismiss alert".into(), primary: false, danger: false },
            ],
            blocking_count: 1, created_at,
        };
        publish_or_queue(task, prompt, "Loop guard");
    }

    pub fn record_hook_failure(&self, task: &mut TaskItem, body: &Value) {
        let event = string_at(body, &["/hook_event_name", "/event", "/type"]).unwrap_or("");
        let error = [
            "/error",
            "/tool_response/error",
            "/tool_result/error",
            "/payload/error",
        ]
        .iter()
        .filter_map(|p| body.pointer(p))
        .any(|v| !v.is_null() && v != &Value::Bool(false) && v != "");
        let is_error = [
            "/is_error",
            "/tool_response/is_error",
            "/tool_result/is_error",
            "/payload/is_error",
        ]
        .iter()
        .any(|p| body.pointer(p).and_then(Value::as_bool) == Some(true));
        let bad_exit = [
            "/exit_code",
            "/tool_response/exit_code",
            "/tool_result/exit_code",
            "/payload/exit_code",
        ]
        .iter()
        .any(|p| {
            body.pointer(p)
                .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                .is_some_and(|n| n != 0)
        });
        if task.status != TaskStatus::Failed
            && !matches!(event, "PostToolUseFailure" | "turn.failed" | "tool.failed")
            && !error
            && !is_error
            && !bad_exit
        {
            return;
        }
        let tool = string_at(
            body,
            &[
                "/tool_name",
                "/tool",
                "/current_tool",
                "/tool/name",
                "/tool_response/name",
                "/payload/tool_name",
                "/telemetry/current_tool",
            ],
        )
        .or_else(|| task.telemetry.as_ref()?.current_tool.as_deref())
        .unwrap_or("tool")
        .to_owned();
        let message = string_at(
            body,
            &[
                "/error/message",
                "/error",
                "/exception/message",
                "/tool_response/error/message",
                "/tool_response/error",
                "/tool_response/message",
                "/tool_response/stderr",
                "/tool_result/error",
                "/payload/error",
                "/message",
                "/summary",
                "/last-assistant-message",
            ],
        )
        .unwrap_or(&task.summary)
        .to_owned();
        self.record_failure(task, &tool, &message, now_ms());
    }

    /// Returns true only when a clean cost ledger becomes dirty (one writer wakeup).
    pub fn evaluate_task(&self, task: &mut TaskItem) -> bool {
        let now = now_ms();
        let mut promoted_cost = false;
        if task.decision.is_none() {
            if let Some(pending) = task.payload.pointer("/_meta/guardrail_pending").cloned() {
                if let Some(prompt) = pending
                    .get("decision")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<DecisionPrompt>(value).ok())
                {
                    let badge = pending
                        .get("badge")
                        .and_then(Value::as_str)
                        .unwrap_or("Loop guard");
                    promoted_cost = prompt.id.starts_with("guardrail:cost_limit:");
                    publish_or_queue(task, prompt, badge);
                }
            }
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let was_clean = inner.revision == inner.persisted_revision;
        inner.roll_day(now);
        if promoted_cost && !inner.cost_alerted {
            inner.cost_alerted = true;
            inner.revision += 1;
        }
        if let Some(cost) = task
            .telemetry
            .as_ref()
            .and_then(|t| t.cost_usd)
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            let guard = inner.tasks.entry(task_key(&task.id)).or_default();
            let delta = (cost - guard.daily_max).max(0.0);
            let revived = guard.retired;
            guard.retired = false;
            guard.daily_max = guard.daily_max.max(cost);
            inner.daily_cost += delta;
            if delta > 0.0 || revived {
                inner.revision += 1;
            }
        }
        if let Some(limit) = inner.config.daily_cost_limit_usd {
            if inner.daily_cost > limit && !inner.cost_alerted {
                let prompt = DecisionPrompt {
                    id: format!("guardrail:cost_limit:{}:{}", inner.day, task.id),
                    question: format!("Daily agent cost ${:.2} exceeds ${limit:.2} — Pause or Inspect?", inner.daily_cost),
                    evidence: "Daily total uses the maximum reported cost per task, without counting repeated updates twice.".into(),
                    evidence_image: None,
                    options: vec![
                        DecisionOption { id: "pause".into(), label: "Pause & focus".into(), primary: true, danger: false },
                        DecisionOption { id: "dismiss".into(), label: "Dismiss alert".into(), primary: false, danger: false },
                    ],
                    blocking_count: 1, created_at: now,
                };
                // A blocking permission prompt owns the decision slot. Keep the cost alert
                // as bounded metadata and promote it on the next mutation after resolution.
                if task
                    .decision
                    .as_ref()
                    .is_none_or(|d| !d.id.starts_with("guardrail:"))
                {
                    let queued = task.decision.is_some();
                    publish_or_queue(task, prompt, "Cost guard");
                    if !queued {
                        inner.cost_alerted = true;
                        inner.revision += 1;
                    }
                }
            }
        }
        let ratio = task.telemetry.as_ref().and_then(|t| {
            let max = t.context_max_tokens.filter(|n| *n > 0)?;
            Some(t.context_used_tokens? as f64 / max as f64)
        });
        let label = ratio
            .filter(|r| *r as f32 >= inner.config.context_watermark_ratio)
            .map(|r| {
                format!(
                    "Context {:.0}% full — Distill Capsule & Continue Fresh",
                    (r * 100.0).min(100.0)
                )
            });
        let mut found = false;
        task.actions.retain_mut(|action| {
            if action.id != "distill_handoff" {
                return true;
            }
            if found || label.is_none() {
                return false;
            }
            found = true;
            let label = label.as_ref().unwrap();
            if &action.label != label {
                action.label.clone_from(label);
            }
            if action.kind != "lcp_handoff" {
                action.kind = "lcp_handoff".into();
            }
            action.danger = false;
            true
        });
        if let Some(label) = label.filter(|_| !found) {
            task.actions.push(TaskAction {
                id: "distill_handoff".into(),
                label,
                kind: "lcp_handoff".into(),
                danger: false,
            });
        }
        if let Some(decision) = task
            .decision
            .as_ref()
            .filter(|d| d.id.starts_with("guardrail:"))
        {
            let badge = if decision.id.starts_with("guardrail:doom_loop:") {
                "Loop guard"
            } else {
                "Cost guard"
            };
            set_alert_status(task, badge);
        }
        was_clean && inner.revision != inner.persisted_revision
    }

    /// Keep today's cost maximum after dismissal/TTL, but free the failure history.
    pub fn remove_task(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = task_key(id);
        if let Some(guard) = inner.tasks.get_mut(&key) {
            guard.len = 0;
            guard.alerted = false;
            guard.retired = true;
            guard.failures = [Failure::default(); 8];
            if guard.daily_max == 0.0 {
                inner.tasks.remove(&key);
            }
            inner.revision += 1;
        }
    }
}

fn task_key(id: &str) -> [u8; 16] {
    let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    let mut key = [0; 16];
    key.copy_from_slice(&digest.as_ref()[..16]);
    key
}

fn string_at<'a>(body: &'a Value, paths: &[&str]) -> Option<&'a str> {
    paths.iter().find_map(|p| {
        body.pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    })
}

fn publish_or_queue(task: &mut TaskItem, prompt: DecisionPrompt, badge: &str) {
    if task
        .decision
        .as_ref()
        .is_some_and(|d| !d.id.starts_with("guardrail:"))
    {
        if !task.payload.is_object() {
            task.payload = serde_json::json!({});
        }
        if !task.payload.get("_meta").is_some_and(Value::is_object) {
            task.payload["_meta"] = serde_json::json!({});
        }
        // Exactly one advisory slot: never grow a queue or replace the user decision/badge.
        task.payload["_meta"]["guardrail_pending"] = serde_json::json!({
            "decision": prompt, "badge": badge,
        });
        // `_meta` is deliberately excluded from the task hash; a fixed tag makes the
        // advisory visible to subscribers without taking over the permission badge.
        if !task.tags.iter().any(|tag| tag == "guardrail:pending") {
            task.tags.push("guardrail:pending".into());
        }
        return;
    }
    if let Some(meta) = task.payload.get_mut("_meta").and_then(Value::as_object_mut) {
        meta.remove("guardrail_pending");
    }
    task.tags.retain(|tag| tag != "guardrail:pending");
    task.decision = Some(prompt);
    set_alert_status(task, badge);
}

fn set_alert_status(task: &mut TaskItem, badge: &str) {
    task.status = TaskStatus::WaitingInput;
    task.severity = TaskSeverity::Critical;
    task.badge = badge.into();
}

/// Strip changing numeric/hex/time runs and canonicalize whitespace without regex dependencies.
fn normalize_error(error: &str) -> String {
    let mut out = String::new();
    for word in error.split_whitespace() {
        let hex = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if hex.starts_with("0x") || (hex.len() >= 8 && hex.chars().all(|c| c.is_ascii_hexdigit())) {
            continue;
        }
        let cleaned: String = word.chars().filter(|c| !c.is_ascii_digit()).collect();
        let cleaned =
            cleaned.trim_matches(|c: char| matches!(c, ':' | '-' | '.' | '/' | '+' | '[' | ']'));
        if cleaned.is_empty()
            || cleaned
                .chars()
                .all(|c| matches!(c, 'T' | 'Z' | ':' | '-' | '.' | '/'))
        {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(cleaned);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_decisions_survive_guardrail_alerts_and_tools_are_bounded() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let engine = &fixture.state.guardrails;
        let mut task: TaskItem = serde_json::from_value(serde_json::json!({
            "id": "permission", "node_id": "local", "source_id": "claude-code", "kind": "agent.session",
            "title": "Permission", "status": "waiting_input", "severity": "attention", "badge": "permission", "summary": "Approve tool?",
            "updated_at": now_ms(), "decision": {"id": "user:permission", "question": "Approve tool?", "evidence": "", "options": [], "blocking_count": 1, "created_at": now_ms()}
        })).unwrap();
        for _ in 0..4 {
            engine.record_failure(&mut task, "dynamic-tool", "Same failure", now_ms());
        }
        assert_eq!(task.decision.as_ref().unwrap().id, "user:permission");
        assert_eq!(task.badge, "permission");
        assert!(task.payload.pointer("/_meta/guardrail_pending").is_some());
        engine.evaluate_task(&mut task);
        assert_eq!(task.decision.as_ref().unwrap().id, "user:permission");
        task.decision = None;
        engine.evaluate_task(&mut task);
        assert!(task
            .decision
            .as_ref()
            .unwrap()
            .id
            .starts_with("guardrail:doom_loop:"));
        assert!(task.payload.pointer("/_meta/guardrail_pending").is_none());
        let mut inner = engine.inner.lock().unwrap();
        for id in 0..1500 {
            inner.tool_id(&format!("mcp-transient-{id}"));
        }
        assert_eq!(inner.tools.len(), MAX_TOOL_NAMES);
        assert_eq!(inner.tool_id("extra-tool"), inner.tool_id("extra-tool"));
    }

    #[test]
    fn midnight_keeps_live_cumulative_baselines() {
        let today = now_ms().div_euclid(DAY_MS);
        let mut tasks = HashMap::new();
        tasks.insert(
            task_key("ongoing"),
            TaskGuard {
                daily_max: 0.08,
                ..Default::default()
            },
        );
        let engine = GuardrailEngine {
            inner: Mutex::new(Inner {
                config: GuardrailsConfig::default(),
                tasks,
                tools: HashMap::new(),
                day: today - 1,
                daily_cost: 0.08,
                cost_alerted: false,
                revision: 0,
                persisted_revision: 0,
            }),
        };
        let mut task: TaskItem = serde_json::from_value(serde_json::json!({
            "id": "ongoing", "node_id": "local", "source_id": "wrap", "kind": "agent.session",
            "title": "Ongoing", "status": "running", "severity": "info", "badge": "", "summary": "",
            "updated_at": now_ms(), "telemetry": { "cost_usd": 0.08 }
        }))
        .unwrap();
        engine.evaluate_task(&mut task);
        assert_eq!(engine.status(0).daily_cost_usd, 0.0);
        task.telemetry.as_mut().unwrap().cost_usd = Some(0.10);
        engine.evaluate_task(&mut task);
        assert!((engine.status(0).daily_cost_usd - 0.02).abs() < 1e-9);
    }

    #[test]
    fn compact_ring_and_error_normalization() {
        assert!(std::mem::size_of::<TaskGuard>() + std::mem::size_of::<[u8; 16]>() < 200);
        assert_eq!(
            normalize_error("2026-12-12T11:22:33Z error 42 at 0xdeadbeef\n retry 19"),
            "error at retry"
        );
        assert_eq!(
            normalize_error("error 99 at 0xabcdef12 retry 20"),
            "error at retry"
        );
    }
}
