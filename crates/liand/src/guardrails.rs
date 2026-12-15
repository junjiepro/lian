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
const COMPACTION_WINDOW_MS: u32 = 900_000;
const MAX_TOOL_NAMES: usize = 1024;
const FLAG_LOOP_ALERTED: u8 = 1;
const FLAG_RETIRED: u8 = 1 << 1;
const FLAG_COMPACTION_ALERTED: u8 = 1 << 2;
const FLAG_TOOL_BLOAT_ALERTED: u8 = 1 << 3;
const FLAG_PROGRESS_SEEN: u8 = 1 << 4;
const FLAG_PROGRESS_TIME: u8 = 1 << 5;
const FLAG_MUTATION_SEEN: u8 = 1 << 6;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct GuardrailsConfig {
    pub daily_cost_limit_usd: Option<f64>,
    pub context_watermark_ratio: f32,
    #[serde(
        default = "default_compaction_threshold",
        skip_serializing_if = "is_default_compaction_threshold"
    )]
    pub compaction_churn_threshold: u8,
    #[serde(
        default = "default_tool_bloat_ratio",
        skip_serializing_if = "is_default_tool_bloat_ratio"
    )]
    pub tool_catalog_bloat_ratio: f32,
}

fn default_compaction_threshold() -> u8 {
    3
}
fn default_tool_bloat_ratio() -> f32 {
    0.35
}
fn is_default_compaction_threshold(value: &u8) -> bool {
    *value == default_compaction_threshold()
}
fn is_default_tool_bloat_ratio(value: &f32) -> bool {
    *value == default_tool_bloat_ratio()
}

impl Default for GuardrailsConfig {
    fn default() -> Self {
        Self {
            daily_cost_limit_usd: None,
            context_watermark_ratio: 0.85,
            compaction_churn_threshold: default_compaction_threshold(),
            tool_catalog_bloat_ratio: default_tool_bloat_ratio(),
        }
    }
}

#[derive(Serialize)]
pub struct GuardrailsStatus {
    pub daily_cost_usd: f64,
    pub daily_cost_limit_usd: Option<f64>,
    pub context_watermark_ratio: f32,
    #[serde(
        default = "default_compaction_threshold",
        skip_serializing_if = "is_default_compaction_threshold"
    )]
    pub compaction_churn_threshold: u8,
    #[serde(
        default = "default_tool_bloat_ratio",
        skip_serializing_if = "is_default_tool_bloat_ratio"
    )]
    pub tool_catalog_bloat_ratio: f32,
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
    progress_hash: u64,
    // Four recent full timestamps; 24-bit older timestamps support thresholds up to 20.
    // Pruning on every event keeps their wrapping ages unambiguous (15m < 2^24 ms).
    compactions: [u32; 4],
    older_compactions: [[u8; 3]; 16],
    compaction_marker: u32,
    mutation_marker: u32,
    progress_at: u32,
    next: u8,
    len: u8,
    compaction_len: u8,
    // Packed flags leave room for the progress watermark without growing TaskGuard.
    flags: u8,
}

const _: () = assert!(std::mem::size_of::<TaskGuard>() + 16 < 256);

impl TaskGuard {
    fn flagged(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    fn set_flag(&mut self, flag: u8, value: bool) {
        if value {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    fn note_progress(&mut self, timestamp: u32, now: u32) {
        let age = now.wrapping_sub(timestamp);
        if self.flagged(FLAG_PROGRESS_TIME) && age > now.wrapping_sub(self.progress_at) {
            return;
        }
        self.progress_at = timestamp;
        self.set_flag(FLAG_PROGRESS_TIME, true);
        let previous = self.compaction_len;
        // A late completion cuts only older/equal compactions, never newer observations.
        while self.compaction_len > 0
            && self.compaction_age(self.compaction_len as usize - 1, now) >= age
        {
            self.compaction_len -= 1;
        }
        if self.compaction_len != previous {
            self.set_flag(FLAG_COMPACTION_ALERTED, false);
        }
    }

    fn compaction_at(&self, index: usize) -> u32 {
        if index < 4 {
            return self.compactions[index];
        }
        let bytes = self.older_compactions[index - 4];
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
    }

    fn set_compaction(&mut self, index: usize, value: u32) {
        if index < 4 {
            self.compactions[index] = value;
        } else {
            self.older_compactions[index - 4].copy_from_slice(&value.to_le_bytes()[..3]);
        }
    }

    fn compaction_age(&self, index: usize, now: u32) -> u32 {
        let mask = if index < 4 { u32::MAX } else { 0x00ff_ffff };
        now.wrapping_sub(self.compaction_at(index)) & mask
    }

    fn prune_compactions(&mut self, now: u32) {
        if self.compaction_len > 0 && self.compaction_age(0, now) > COMPACTION_WINDOW_MS {
            self.compaction_len = 0;
        }
        while self.compaction_len > 0
            && self.compaction_age(self.compaction_len as usize - 1, now) > COMPACTION_WINDOW_MS
        {
            self.compaction_len -= 1;
        }
        if self.compaction_len == 0 {
            self.set_flag(FLAG_COMPACTION_ALERTED, false);
        }
    }

    fn push_compaction(&mut self, timestamp: u32, now: u32) {
        self.prune_compactions(now);
        let age = now.wrapping_sub(timestamp);
        if age > COMPACTION_WINDOW_MS {
            return;
        }
        // Backfilled JSONL may arrive after fresher hooks; keep the newest twenty first.
        let insert = (0..self.compaction_len as usize)
            .position(|index| age <= self.compaction_age(index, now))
            .unwrap_or(self.compaction_len as usize);
        if insert >= 20 {
            return;
        }
        for index in (insert + 1..(self.compaction_len as usize + 1).min(20)).rev() {
            self.set_compaction(index, self.compaction_at(index - 1));
        }
        self.set_compaction(insert, timestamp);
        self.compaction_len = (self.compaction_len + 1).min(20);
    }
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
                .retain(|_, guard| !guard.flagged(FLAG_RETIRED) || guard.len != 0);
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
        config.compaction_churn_threshold = config.compaction_churn_threshold.clamp(1, 20);
        config.tool_catalog_bloat_ratio = if config.tool_catalog_bloat_ratio.is_finite() {
            config.tool_catalog_bloat_ratio.clamp(0.10, 0.95)
        } else {
            default_tool_bloat_ratio()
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
                            flags: if baseline.retired { FLAG_RETIRED } else { 0 },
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
                            retired: guard.flagged(FLAG_RETIRED),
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
            compaction_churn_threshold: inner.config.compaction_churn_threshold,
            tool_catalog_bloat_ratio: inner.config.tool_catalog_bloat_ratio,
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
        if let Some(value) = patch.get("compaction_churn_threshold") {
            let threshold = value.as_u64().filter(|n| (1..=20).contains(n));
            ensure!(
                threshold.is_some(),
                "compaction_churn_threshold must be within 1..=20"
            );
            config.compaction_churn_threshold = threshold.unwrap() as u8;
        }
        if let Some(value) = patch.get("tool_catalog_bloat_ratio") {
            let ratio = value.as_f64().filter(|r| (0.10..=0.95).contains(r));
            ensure!(
                ratio.is_some(),
                "tool_catalog_bloat_ratio must be within 0.10..=0.95"
            );
            config.tool_catalog_bloat_ratio = ratio.unwrap() as f32;
        }
        // No hot-path engine mutex is held during SQLite I/O.
        db.set_meta("guardrails_config", &serde_json::to_string(&config)?)?;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if config.daily_cost_limit_usd != inner.config.daily_cost_limit_usd {
            inner.cost_alerted = false;
            inner.revision += 1;
        }
        let reset_compaction =
            config.compaction_churn_threshold != inner.config.compaction_churn_threshold;
        let reset_bloat = config.tool_catalog_bloat_ratio != inner.config.tool_catalog_bloat_ratio;
        if reset_compaction || reset_bloat {
            for guard in inner.tasks.values_mut() {
                if reset_compaction {
                    guard.set_flag(FLAG_COMPACTION_ALERTED, false);
                }
                if reset_bloat {
                    guard.set_flag(FLAG_TOOL_BLOAT_ALERTED, false);
                }
            }
        }
        inner.config = config;
        Ok(())
    }

    /// Hook/JSONL/OTLP adapters call this once per event, before committing the task.
    pub fn observe_hook(&self, task: &mut TaskItem, body: &Value) {
        let mutation = completed_mutation(task, body);
        let marker = compaction_event(body).map(|event| event_marker(task, body, event));
        let payload_marker =
            compaction_event(&task.payload).map(|event| event_marker(task, &task.payload, event));
        let payload_mutation = mutation.and_then(|_| completed_mutation(task, &task.payload));
        self.observe(
            task,
            mutation,
            marker,
            body.get("hook_ts_ms").and_then(Value::as_i64),
        );
        if let Some(marker) = payload_marker {
            remember_marker(task, "guardrail_compaction_seen", marker);
        }
        if let Some(marker) = payload_mutation {
            remember_marker(task, "guardrail_mutation_seen", marker);
        }
    }

    fn observe(
        &self,
        task: &mut TaskItem,
        mutation: Option<u32>,
        marker: Option<u32>,
        timestamp: Option<i64>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let threshold = inner.config.compaction_churn_threshold;
        let guard = inner.tasks.entry(task_key(&task.id)).or_default();
        let now = now_ms();
        let sourced = timestamp.is_some();
        let timestamp = timestamp.unwrap_or(now);
        let valid = (0..=COMPACTION_WINDOW_MS as i64).contains(&now.saturating_sub(timestamp));
        guard.set_flag(FLAG_RETIRED, false);
        guard.prune_compactions(now as u32);
        observe_progress(guard, task, now as u32);
        if let Some(marker) = mutation.filter(|_| valid) {
            if !guard.flagged(FLAG_MUTATION_SEEN) || guard.mutation_marker != marker {
                guard.mutation_marker = marker;
                guard.set_flag(FLAG_MUTATION_SEEN, true);
                guard.note_progress(timestamp as u32, now as u32);
            }
        }
        // Missing source times retain receive-order semantics, including same-ms hooks.
        let after_progress = !sourced
            || !guard.flagged(FLAG_PROGRESS_TIME)
            || (now as u32).wrapping_sub(timestamp as u32)
                < (now as u32).wrapping_sub(guard.progress_at);
        if let Some(marker) = marker.filter(|_| valid && after_progress) {
            if guard.compaction_len == 0 || guard.compaction_marker != marker {
                guard.compaction_marker = marker;
                guard.push_compaction(timestamp as u32, now as u32);
            }
            if guard.compaction_len >= threshold && !guard.flagged(FLAG_COMPACTION_ALERTED) {
                guard.set_flag(FLAG_COMPACTION_ALERTED, true);
                let prompt = DecisionPrompt {
                    id: format!("guardrail:compaction_churn:{}", task.id),
                    question: "Repeated compaction without progress — Distill & hand off?".into(),
                    evidence: format!(
                        "{} compactions in 15m with no new artifacts or completed file edits.",
                        guard.compaction_len
                    ),
                    evidence_image: None,
                    options: stop_options(
                        task,
                        vec![
                            option("distill_handoff", "Distill & hand off", true, false),
                            option("focus", "Jump to terminal", false, false),
                            option("dismiss", "Dismiss alert", false, false),
                        ],
                    ),
                    blocking_count: 1,
                    created_at: now,
                };
                publish_or_queue(task, prompt, "Compaction");
            }
        }
    }

    /// Observe task payload markers and artifact progress; repeated mutations are deduplicated.
    pub fn observe_task(&self, task: &mut TaskItem) {
        let mutation = completed_mutation(task, &task.payload).filter(|marker| {
            task.payload
                .pointer("/_meta/guardrail_mutation_seen")
                .and_then(Value::as_u64)
                != Some(*marker as u64)
        });
        let marker =
            compaction_event(&task.payload).map(|event| event_marker(task, &task.payload, event));
        let fresh = marker.filter(|marker| {
            task.payload
                .pointer("/_meta/guardrail_compaction_seen")
                .and_then(Value::as_u64)
                != Some(*marker as u64)
        });
        let timestamp = task
            .payload
            .pointer("/_meta/guardrail_event_ts_ms")
            .and_then(Value::as_i64)
            .or_else(|| task.payload.get("hook_ts_ms").and_then(Value::as_i64));
        self.observe(task, mutation, fresh, timestamp);
        if let Some(marker) = fresh {
            remember_marker(task, "guardrail_compaction_seen", marker);
        }
        if let Some(marker) = mutation {
            remember_marker(task, "guardrail_mutation_seen", marker);
        }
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
        guard.set_flag(FLAG_RETIRED, false);
        let elapsed = ts_ms.saturating_sub(guard.epoch_ms);
        let window_expired = guard.len > 0
            && guard.failures[..guard.len as usize].iter().all(|entry| {
                elapsed.saturating_sub(entry.offset_ms as i64) > LOOP_WINDOW_MS as i64
            });
        if guard.len == 0 || window_expired || !(0..=u32::MAX as i64).contains(&elapsed) {
            guard.epoch_ms = ts_ms;
            guard.next = 0;
            guard.len = 0;
            guard.set_flag(FLAG_LOOP_ALERTED, false);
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
        if guard.flagged(FLAG_LOOP_ALERTED)
            && task.decision.as_ref().is_none_or(|d| d.id != id)
            && !task
                .decision
                .as_ref()
                .is_some_and(|d| !d.id.starts_with("guardrail:"))
        {
            return;
        }
        guard.set_flag(FLAG_LOOP_ALERTED, true);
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
            options: stop_options(task, vec![
                option("pause", "Pause & focus", true, false),
                option("dismiss", "Dismiss alert", false, false),
            ]),
            blocking_count: 1, created_at,
        };
        publish_or_queue(task, prompt, "Loop guard");
    }

    pub fn record_hook_failure(&self, task: &mut TaskItem, body: &Value) {
        self.observe_hook(task, body);
        if !hook_failed(task, body) {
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
        self.observe_task(task);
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
            let revived = guard.flagged(FLAG_RETIRED);
            guard.set_flag(FLAG_RETIRED, false);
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
                    options: stop_options(task, vec![
                        option("pause", "Pause & focus", true, false),
                        option("dismiss", "Dismiss alert", false, false),
                    ]),
                    blocking_count: 1, created_at: now,
                };
                // A blocking permission prompt owns the decision slot. Keep the cost alert
                // as bounded metadata and promote it on the next mutation after resolution.
                if task.decision.as_ref().is_none_or(|d| {
                    !d.id.starts_with("guardrail:") || d.id.starts_with("guardrail:tool_bloat:")
                }) {
                    let queued = task
                        .decision
                        .as_ref()
                        .is_some_and(|d| !d.id.starts_with("guardrail:"));
                    publish_or_queue(task, prompt, "Cost guard");
                    if !queued {
                        inner.cost_alerted = true;
                        inner.revision += 1;
                    }
                }
            }
        }
        if let Some(telemetry) = task.telemetry.as_ref() {
            let tokens = telemetry.tool_catalog_tokens;
            let ratio = tokens
                .zip(telemetry.context_max_tokens.filter(|n| *n > 0))
                .map(|(tokens, max)| tokens as f64 / max as f64);
            let bloated = ratio.is_some_and(|r| r as f32 >= inner.config.tool_catalog_bloat_ratio)
                || (ratio.is_none() && tokens.is_some_and(|n| n >= 40_000))
                || telemetry.tool_count.is_some_and(|n| n >= 60);
            let guard = inner.tasks.entry(task_key(&task.id)).or_default();
            if bloated && !guard.flagged(FLAG_TOOL_BLOAT_ALERTED) {
                guard.set_flag(FLAG_TOOL_BLOAT_ALERTED, true);
                let window = ratio
                    .map(|r| format!("{:.1}% of context window", r * 100.0))
                    .unwrap_or_else(|| "context window unknown".into());
                let evidence = format!(
                    "Tool catalog: {} tokens ({window}); {} tools.",
                    tokens
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "unknown".into()),
                    telemetry
                        .tool_count
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "unknown".into())
                );
                publish_or_queue(
                    task,
                    DecisionPrompt {
                        id: format!("guardrail:tool_bloat:{}", task.id),
                        question: "Large tool catalog — inspect enabled tools in the terminal?"
                            .into(),
                        evidence,
                        evidence_image: None,
                        options: vec![
                            option("focus", "Jump to terminal", false, false),
                            option("dismiss", "Dismiss alert", false, false),
                        ],
                        blocking_count: 1,
                        created_at: now,
                    },
                    "Tool bloat",
                );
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
            } else if decision.id.starts_with("guardrail:compaction_churn:") {
                "Compaction"
            } else if decision.id.starts_with("guardrail:tool_bloat:") {
                "Tool bloat"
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
            *guard = TaskGuard {
                daily_max: guard.daily_max,
                flags: FLAG_RETIRED,
                ..Default::default()
            };
            if guard.daily_max == 0.0 {
                inner.tasks.remove(&key);
            }
            inner.revision += 1;
        }
    }
}

pub(crate) fn value_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(crate) fn task_pid(task: &TaskItem) -> Option<u32> {
    if let Some(pid) = task.payload.get("pid") {
        u32::try_from(value_u64(pid)?).ok()
    } else {
        task.telemetry.as_ref()?.terminal_hint.as_ref()?.pid
    }
}

pub(crate) fn local_pid_domain(task: &TaskItem, hostname: Option<&str>) -> bool {
    task.payload.get("pidDomain").is_none_or(|domain| {
        domain.as_str().is_some_and(|domain| {
            matches!(domain, "" | "local")
                || domain == std::env::consts::OS
                || domain == task.node_id
                || hostname == Some(domain)
        })
    })
}

/// Metadata eligibility only: the action MUST freshly verify procStart with the OS before signaling.
pub fn has_verified_local_pid(task: &TaskItem) -> bool {
    task_pid(task).is_some_and(|pid| pid > 1 && pid <= i32::MAX as u32 && pid != std::process::id())
        && task.payload.get("procStart").and_then(value_u64).is_some()
        && local_pid_domain(task, None)
}

fn option(id: &str, label: &str, primary: bool, danger: bool) -> DecisionOption {
    DecisionOption {
        id: id.into(),
        label: label.into(),
        primary,
        danger,
    }
}

fn stop_options(task: &TaskItem, mut options: Vec<DecisionOption>) -> Vec<DecisionOption> {
    if has_verified_local_pid(task) {
        options.insert(
            1,
            option("stop_process", "Stop process (SIGINT)", false, true),
        );
    }
    options
}

pub(crate) fn is_compaction_event(event: &str) -> bool {
    matches!(
        event,
        "PreCompact" | "PostCompact" | "context.compacted" | "compaction" | "compact_boundary"
    )
}

fn compaction_event(body: &Value) -> Option<&str> {
    [
        "/hook_event_name",
        "/hook_event",
        "/event",
        "/type",
        "/payload/type",
    ]
    .iter()
    .filter_map(|path| body.pointer(path).and_then(Value::as_str))
    .find(|event| is_compaction_event(event))
}

fn event_marker(task: &TaskItem, body: &Value, event: &str) -> u32 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    event.hash(&mut hash);
    if let Some(id) = string_at(body, &["/event_id", "/tool_use_id", "/id"]) {
        id.hash(&mut hash);
    } else {
        body.get("hook_ts_ms")
            .or_else(|| task.payload.get("hook_ts_ms"))
            .and_then(Value::as_i64)
            .unwrap_or(task.updated_at)
            .hash(&mut hash);
    }
    hash.finish() as u32
}

fn remember_marker(task: &mut TaskItem, key: &str, marker: u32) {
    if !task.payload.is_object() {
        task.payload = serde_json::json!({});
    }
    if !task.payload.get("_meta").is_some_and(Value::is_object) {
        task.payload["_meta"] = serde_json::json!({});
    }
    task.payload["_meta"][key] = marker.into();
}

fn hook_failed(task: &TaskItem, body: &Value) -> bool {
    let event = string_at(
        body,
        &["/hook_event_name", "/hook_event", "/event", "/type"],
    )
    .unwrap_or("");
    task.status == TaskStatus::Failed
        || matches!(event, "PostToolUseFailure" | "turn.failed" | "tool.failed")
        || [
            "/error",
            "/tool_response/error",
            "/tool_result/error",
            "/payload/error",
        ]
        .iter()
        .filter_map(|p| body.pointer(p))
        .any(|v| !v.is_null() && v != &Value::Bool(false) && v != "")
        || [
            "/is_error",
            "/tool_response/is_error",
            "/tool_result/is_error",
            "/payload/is_error",
        ]
        .iter()
        .any(|p| body.pointer(p).and_then(Value::as_bool) == Some(true))
        || [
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
        })
}

fn completed_mutation(task: &TaskItem, body: &Value) -> Option<u32> {
    let event = string_at(
        body,
        &[
            "/hook_event_name",
            "/hook_event",
            "/event",
            "/type",
            "/payload/type",
        ],
    )?;
    if !matches!(
        event,
        "PostToolUse" | "tool.completed" | "tool.complete" | "tool_result"
    ) || hook_failed(task, body)
    {
        return None;
    }
    let tool = string_at(
        body,
        &["/tool_name", "/tool", "/tool/name", "/payload/tool_name"],
    )
    .or_else(|| task.telemetry.as_ref()?.current_tool.as_deref())?;
    if !matches!(
        tool,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "apply_patch"
    ) {
        return None;
    }
    Some(event_marker(task, body, tool))
}

fn observe_progress(guard: &mut TaskGuard, task: &TaskItem, now: u32) {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (
        task.artifacts.len(),
        task.artifacts.last().map(|a| a.id.as_str()),
    )
        .hash(&mut hash);
    let hash = hash.finish();
    if guard.flagged(FLAG_PROGRESS_SEEN) && guard.progress_hash != hash {
        guard.note_progress(now, now);
    }
    guard.progress_hash = hash;
    guard.set_flag(FLAG_PROGRESS_SEEN, true);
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
    if task.decision.as_ref().is_some_and(|d| {
        !d.id.starts_with("guardrail:")
            || (prompt.id.starts_with("guardrail:tool_bloat:")
                && !d.id.starts_with("guardrail:tool_bloat:"))
    }) {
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
    task.severity = if task
        .decision
        .as_ref()
        .is_some_and(|d| d.id.starts_with("guardrail:tool_bloat:"))
    {
        TaskSeverity::Warning
    } else {
        TaskSeverity::Critical
    };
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
    fn compaction_progress_bloat_and_config_are_backward_compatible() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let engine = &fixture.state.guardrails;
        let old: GuardrailsConfig =
            serde_json::from_value(serde_json::json!({"context_watermark_ratio": 0.8})).unwrap();
        assert_eq!(old.compaction_churn_threshold, 3);
        assert_eq!(old.tool_catalog_bloat_ratio, 0.35);
        {
            let db = fixture.state.db.lock().unwrap();
            for patch in [
                serde_json::json!({"compaction_churn_threshold": 0}),
                serde_json::json!({"compaction_churn_threshold": 21}),
                serde_json::json!({"tool_catalog_bloat_ratio": 0.99}),
            ] {
                assert!(engine.configure(&db, &patch).is_err());
            }
            engine.configure(&db, &serde_json::json!({"compaction_churn_threshold": 20, "tool_catalog_bloat_ratio": 0.10})).unwrap();
        }
        let mut task: TaskItem = serde_json::from_value(serde_json::json!({
            "id": "churn", "node_id": "local", "source_id": "claude-code", "kind": "agent.session",
            "title": "Churn", "status": "running", "severity": "info", "badge": "", "summary": "", "updated_at": now_ms(),
            "payload": {"pid": 4242, "procStart": 123, "pidDomain": "local"}
        })).unwrap();
        let source_now = now_ms();
        for (id, timestamp) in [
            ("old-1", source_now - 3_600_000),
            ("old-2", source_now - 2_400_000),
            ("old-3", source_now - 1_200_000),
            ("future", source_now + 3_600_000),
        ] {
            engine.observe_hook(&mut task, &serde_json::json!({"type": "compact_boundary", "event_id": id, "hook_ts_ms": timestamp}));
        }
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&task.id)].compaction_len,
            0
        );
        assert!(task.decision.is_none());
        engine
            .configure(
                &fixture.state.db.lock().unwrap(),
                &serde_json::json!({"compaction_churn_threshold": 3}),
            )
            .unwrap();
        let compact = |task: &mut TaskItem, id: &str, timestamp: i64| {
            let body = serde_json::json!({"session_id": task.id, "hook_event_name": "PreCompact", "event_id": id, "hook_ts_ms": timestamp});
            engine.observe_hook(task, &body);
        };
        let complete = |task: &mut TaskItem, tool: &str, id: &str, timestamp: i64| {
            let body = serde_json::json!({"session_id": task.id, "hook_event_name": "PostToolUse", "tool_name": tool, "event_id": id, "hook_ts_ms": timestamp});
            engine.observe_hook(task, &body);
        };
        for (id, timestamp) in [
            ("progress-stale", source_now - 1_200_000),
            ("progress-future", source_now + 3_600_000),
        ] {
            let mut causal = task.clone();
            causal.id = id.into();
            compact(&mut causal, "c1", source_now - 2_000);
            compact(&mut causal, "c2", source_now - 1_000);
            complete(&mut causal, "Edit", "invalid-edit", timestamp);
            compact(&mut causal, "c3", now_ms());
            assert!(causal
                .decision
                .as_ref()
                .unwrap()
                .id
                .starts_with("guardrail:compaction_churn:"));
        }
        let mut before = task.clone();
        before.id = "progress-before".into();
        let write_at = now_ms();
        complete(&mut before, "Write", "write-current", write_at);
        for (id, timestamp) in [
            ("before-1", write_at - 60_000),
            ("before-2", write_at - 30_000),
            ("equal", write_at),
        ] {
            compact(&mut before, id, timestamp);
        }
        assert!(before.decision.is_none());
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&before.id)].compaction_len,
            0
        );
        engine.observe_hook(
            &mut before,
            &serde_json::json!({"type": "compact_boundary", "event_id": "after-write"}),
        );
        complete(&mut before, "Write", "write-current", write_at); // Replaying the completion must not cut a later event.
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&before.id)].compaction_len,
            1
        );

        let mut ordered = task.clone();
        ordered.id = "progress-ordered".into();
        compact(&mut ordered, "before-edit", source_now - 300_000);
        compact(&mut ordered, "newer-1", source_now - 60_000);
        complete(&mut ordered, "Edit", "late-edit", source_now - 180_000);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&ordered.id)].compaction_len,
            1
        );
        complete(&mut ordered, "Write", "newer-write", source_now - 120_000);
        complete(&mut ordered, "Edit", "older-edit", source_now - 240_000);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&ordered.id)].progress_at,
            (source_now - 120_000) as u32
        );
        compact(&mut ordered, "excluded-older", source_now - 180_000);
        compact(&mut ordered, "excluded-equal", source_now - 120_000);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&ordered.id)].compaction_len,
            1
        );
        compact(&mut ordered, "newer-2", source_now - 90_000);
        compact(&mut ordered, "newer-3", now_ms());
        assert!(ordered
            .decision
            .as_ref()
            .unwrap()
            .id
            .starts_with("guardrail:compaction_churn:"));
        engine
            .configure(
                &fixture.state.db.lock().unwrap(),
                &serde_json::json!({"compaction_churn_threshold": 20}),
            )
            .unwrap();

        for id in 0..20 {
            let mut body =
                serde_json::json!({"type": "compact_boundary", "event_id": id.to_string()});
            if id == 0 {
                body["hook_ts_ms"] = serde_json::json!("invalid"); // Preserve legacy receive-time behavior.
            }
            engine.observe_hook(&mut task, &body);
            engine.observe_hook(&mut task, &body); // replay does not count twice
            if id < 19 {
                assert!(task.decision.is_none());
            }
        }
        let prompt = task.decision.as_ref().unwrap();
        assert_eq!(prompt.id, "guardrail:compaction_churn:churn");
        assert_eq!(task.badge, "Compaction");
        assert_eq!(task.severity, TaskSeverity::Critical);
        assert!(prompt
            .options
            .iter()
            .any(|o| o.id == "stop_process" && o.danger));
        task.decision = None;
        engine.observe_hook(
            &mut task,
            &serde_json::json!({"event": "PostToolUse", "tool_name": "Edit", "event_id": "edit-1", "hook_ts_ms": now_ms()}),
        );
        engine.observe_hook(
            &mut task,
            &serde_json::json!({"payload": {"type": "compact_boundary"}, "event_id": "new-1"}),
        );
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&task.id)].compaction_len,
            1
        );
        task.artifacts.push(serde_json::from_value(serde_json::json!({
            "id": "file-1", "task_id": task.id, "kind": "file", "title": "File", "created_at": now_ms()
        })).unwrap());
        engine.observe_task(&mut task);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&task.id)].compaction_len,
            0
        );
        task.payload = serde_json::json!({"hook_event": "PostCompact", "hook_ts_ms": 123});
        engine.observe_task(&mut task);
        engine.evaluate_task(&mut task);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&task.id)].compaction_len,
            0
        );
        task.payload = serde_json::json!({"hook_event": "PostCompact"});
        engine.observe_task(&mut task);
        engine.evaluate_task(&mut task);
        assert_eq!(
            engine.inner.lock().unwrap().tasks[&task_key(&task.id)].compaction_len,
            1
        );
        task.decision = Some(DecisionPrompt {
            id: "user:permission".into(),
            question: "Approve?".into(),
            evidence: String::new(),
            evidence_image: None,
            options: vec![],
            blocking_count: 1,
            created_at: now_ms(),
        });
        task.badge = "Permission".into();
        task.telemetry = Some(lian_core::AgentTelemetry {
            tool_catalog_tokens: Some(10_000),
            context_max_tokens: Some(100_000),
            tool_count: Some(59),
            ..Default::default()
        });
        engine.evaluate_task(&mut task);
        assert_eq!(task.decision.as_ref().unwrap().id, "user:permission");
        assert_eq!(task.badge, "Permission");
        task.decision = None;
        engine.evaluate_task(&mut task);
        assert_eq!(task.badge, "Tool bloat");
        assert_eq!(task.severity, TaskSeverity::Warning);
        assert!(task.decision.as_ref().unwrap().evidence.contains("10.0%"));
        let bloat = task.decision.take();
        engine.evaluate_task(&mut task);
        assert!(task.decision.is_none()); // dismissed bloat stays dismissed
        task.decision = bloat;
        task.payload = serde_json::json!({"pid": 4242, "procStart": 123, "pidDomain": "local"});
        task.telemetry.as_mut().unwrap().cost_usd = Some(0.2);
        engine
            .configure(
                &fixture.state.db.lock().unwrap(),
                &serde_json::json!({"daily_cost_limit_usd": 0.1}),
            )
            .unwrap();
        engine.evaluate_task(&mut task);
        assert!(task
            .decision
            .as_ref()
            .unwrap()
            .id
            .starts_with("guardrail:cost_limit:"));
        assert_eq!(task.severity, TaskSeverity::Critical);
        assert!(task
            .decision
            .as_ref()
            .unwrap()
            .options
            .iter()
            .any(|o| o.id == "stop_process" && o.danger));
        for _ in 0..4 {
            engine.record_failure(&mut task, "Write", "Failed write", now_ms());
        }
        assert!(task
            .decision
            .as_ref()
            .unwrap()
            .id
            .starts_with("guardrail:doom_loop:"));
        assert!(task
            .decision
            .as_ref()
            .unwrap()
            .options
            .iter()
            .any(|o| o.id == "stop_process" && o.danger));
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
        assert!(std::mem::size_of::<TaskGuard>() + 16 < 256);
        for base in [0, 0x00ff_ffff - 100, u32::MAX - 100] {
            let mut guard = TaskGuard::default();
            let now = base.wrapping_add(600_000);
            for index in 0..20 {
                let index = if index % 2 == 0 {
                    19 - index / 2
                } else {
                    index / 2
                };
                guard.push_compaction(base.wrapping_add(index * 30_000), now);
            }
            assert_eq!(guard.compaction_len, 20);
            guard.push_compaction(base.wrapping_sub(30_000), now); // Older backfill cannot evict newer events.
            for index in 0..20 {
                assert_eq!(
                    guard.compaction_age(index, now),
                    (index as u32 + 1) * 30_000
                );
            }
            let now = base.wrapping_add(1_200_001);
            guard.push_compaction(now, now);
            assert_eq!(guard.compaction_len, 10);
            let now = base.wrapping_add(2_100_002);
            guard.push_compaction(now, now);
            assert_eq!(guard.compaction_len, 1);

            let mut guard = TaskGuard::default();
            let t = base.wrapping_add(1_000_000);
            guard.push_compaction(t.wrapping_sub(14 * 60_000), t);
            guard.push_compaction(t.wrapping_sub(13 * 60_000), t);
            assert_eq!(guard.compaction_len, 2);
            let now = t.wrapping_add(2 * 60_000);
            guard.push_compaction(now, now);
            assert_eq!(guard.compaction_len, 2); // T-14m expired; T-13m is exactly 15m old.
            assert_eq!(guard.compaction_age(0, now), 0);
            assert_eq!(guard.compaction_age(1, now), COMPACTION_WINDOW_MS);
            guard.note_progress(t, now);
            assert_eq!(guard.compaction_len, 1);
            guard.note_progress(t.wrapping_sub(60_000), now);
            assert_eq!(guard.progress_at, t); // Older valid progress never regresses across wraparound.
            assert_eq!(guard.compaction_len, 1);
        }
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
