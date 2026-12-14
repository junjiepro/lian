use std::cmp::Ordering;
use std::collections::BinaryHeap;

use lian_core::{now_ms, MetricKv, SourceConfig, TaskItem, TaskSeverity, TaskStatus};
use serde_json::json;
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::state::AppState;

const TOP_PROCESS_LIMIT: usize = 8;
const CPU_DEADBAND_PCT: f32 = 1.5;
const MEM_DEADBAND_PCT: f64 = 1.0;
const CPU_SUMMARY_DEADBAND_PCT: f32 = 5.0;
const MEM_SUMMARY_DEADBAND_PCT: f64 = 2.0;

#[derive(Clone, Copy)]
struct MinProc {
    cpu: f32,
    pid: Pid,
}

impl PartialEq for MinProc {
    fn eq(&self, other: &Self) -> bool {
        self.cpu.to_bits() == other.cpu.to_bits() && self.pid == other.pid
    }
}

impl Eq for MinProc {}

impl PartialOrd for MinProc {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MinProc {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reversed ordering so BinaryHeap behaves as a min-heap (evicts lowest CPU in O(log k)).
        other
            .cpu
            .total_cmp(&self.cpu)
            .then_with(|| other.pid.cmp(&self.pid))
    }
}

pub struct SysinfoCollector {
    sys: System,
    last_emitted: Option<(f32, f64, [u32; 3])>,
}

impl SysinfoCollector {
    pub fn new() -> Self {
        // Lightweight init: never call System::new_all() + refresh_all().
        // Seed CPU baseline only so the first active collection yields an accurate delta.
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        Self {
            sys,
            last_emitted: None,
        }
    }

    pub fn collect(&mut self, state: &AppState, source: &SourceConfig, force: bool) {
        self.collect_inner(state, source, force, true);
    }

    pub(super) fn collect_summary(&mut self, state: &AppState, source: &SourceConfig, force: bool) {
        self.collect_inner(state, source, force, false);
    }

    fn collect_inner(
        &mut self,
        state: &AppState,
        source: &SourceConfig,
        force: bool,
        detail: bool,
    ) {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        if detail {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
        }

        let cpu_pct = self.sys.global_cpu_usage();
        let total_mem = self.sys.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0);
        let used_mem = self.sys.used_memory() as f64 / (1024.0 * 1024.0 * 1024.0);
        let mem_pct = if total_mem > 0.0 {
            (used_mem / total_mem) * 100.0
        } else {
            0.0
        };
        let load = System::load_average();
        let cpu_count = self.sys.cpus().len();
        let proc_count = self.sys.processes().len();

        // Fixed-size Top-8 min-heap: zero String allocations for non-winning OS processes.
        let mut heap: BinaryHeap<MinProc> = BinaryHeap::with_capacity(TOP_PROCESS_LIMIT + 1);
        for (pid, proc_) in self
            .sys
            .processes()
            .iter()
            .take(if detail { usize::MAX } else { 0 })
        {
            let entry = MinProc {
                cpu: proc_.cpu_usage(),
                pid: *pid,
            };
            if heap.len() < TOP_PROCESS_LIMIT {
                heap.push(entry);
            } else if let Some(min) = heap.peek() {
                if entry.cpu.total_cmp(&min.cpu) == Ordering::Greater {
                    heap.pop();
                    heap.push(entry);
                }
            }
        }

        let mut top_entries: Vec<MinProc> = heap.into_vec();
        top_entries.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then_with(|| a.pid.cmp(&b.pid)));

        let mut top3_pids = [0u32; 3];
        for (slot, entry) in top3_pids.iter_mut().zip(top_entries.iter()) {
            *slot = entry.pid.as_u32();
        }

        let task_id = format!("sysinfo:{}", state.node.hostname);

        // Deadband filter: skip upsert & broadcast when delta is within noise thresholds.
        let (cpu_deadband, mem_deadband) = if detail {
            (CPU_DEADBAND_PCT, MEM_DEADBAND_PCT)
        } else {
            (CPU_SUMMARY_DEADBAND_PCT, MEM_SUMMARY_DEADBAND_PCT)
        };
        if !force && state.tasks.contains_key(&task_id) {
            if let Some((prev_cpu, prev_mem, prev_top3)) = self.last_emitted {
                if (cpu_pct - prev_cpu).abs() < cpu_deadband
                    && (mem_pct - prev_mem).abs() < mem_deadband
                    && (!detail || top3_pids == prev_top3)
                {
                    return;
                }
            }
        }

        self.last_emitted = Some((cpu_pct, mem_pct, top3_pids));

        // Allocate process name Strings only for the winning Top-8 processes.
        let top_rows: Vec<serde_json::Value> = top_entries
            .iter()
            .filter_map(|entry| {
                let p = self.sys.process(entry.pid)?;
                let mem_mb = p.memory() as f64 / (1024.0 * 1024.0);
                Some(json!({
                    "pid": entry.pid.as_u32(),
                    "name": p.name().to_string_lossy().into_owned(),
                    "cpu_pct": (entry.cpu * 10.0).round() / 10.0,
                    "mem_mb": (mem_mb * 10.0).round() / 10.0,
                }))
            })
            .collect();

        let severity = if cpu_pct > 90.0 || mem_pct > 92.0 {
            TaskSeverity::Warning
        } else {
            TaskSeverity::Info
        };

        let cpu_tone = if cpu_pct > 85.0 {
            "danger"
        } else if cpu_pct > 65.0 {
            "warn"
        } else {
            "ok"
        };

        let mem_tone = if mem_pct > 88.0 {
            "danger"
        } else if mem_pct > 75.0 {
            "warn"
        } else {
            "ok"
        };

        let mut task = TaskItem {
            id: task_id,
            node_id: state.node.node_id.clone(),
            source_id: source.id.clone(),
            parent_id: None,
            space_id: None,
            artifacts: vec![],
            decision: None,
            telemetry: None,
            context_capsule_id: None,
            kind: "sys.host".into(),
            title: format!("Host · {}", state.node.hostname),
            status: TaskStatus::Running,
            severity,
            progress: Some((cpu_pct / 100.0).clamp(0.0, 1.0)),
            tags: source.tags.clone(),
            badge: format!("CPU {:.0}% · RAM {:.0}%", cpu_pct, mem_pct),
            summary: format!(
                "CPU {:.1}% ({} cores) · RAM {:.1}/{:.1} GB · Load {:.2}",
                cpu_pct, cpu_count, used_mem, total_mem, load.one
            ),
            metrics: vec![
                MetricKv {
                    label: "CPU".into(),
                    value: format!("{:.1}", cpu_pct),
                    unit: Some("%".into()),
                    tone: Some(cpu_tone.into()),
                },
                MetricKv {
                    label: "Memory".into(),
                    value: format!("{:.1}/{:.1}", used_mem, total_mem),
                    unit: Some("GB".into()),
                    tone: Some(mem_tone.into()),
                },
                MetricKv {
                    label: "Load 1m".into(),
                    value: format!("{:.2}", load.one),
                    unit: None,
                    tone: Some("neutral".into()),
                },
                MetricKv {
                    label: "Processes".into(),
                    value: proc_count.to_string(),
                    unit: None,
                    tone: Some("neutral".into()),
                },
            ],
            payload: json!({
                "hostname": state.node.hostname,
                "os": state.node.os,
                "arch": state.node.arch,
                "cpu_pct": (cpu_pct * 10.0).round() / 10.0,
                "cpu_cores": cpu_count,
                "mem_used_gb": (used_mem * 100.0).round() / 100.0,
                "mem_total_gb": (total_mem * 100.0).round() / 100.0,
                "load_avg": [load.one, load.five, load.fifteen],
                "processes": top_rows,
            }),
            raw: None,
            actions: vec![],
            started_at: Some(state.started_at),
            updated_at: now_ms(),
            ttl_ms: None,
        };

        if !detail {
            // Process counts/top rows are sampled only for Detail; don't present an
            // uninitialized or stale count as a live compact/REST metric.
            task.metrics.truncate(3);
        }
        state.upsert_collected_task(task);
    }
}
