use lian_core::{now_ms, MetricKv, SourceConfig, TaskItem, TaskSeverity, TaskStatus};
use serde_json::json;
use sysinfo::{ProcessesToUpdate, System};

use crate::state::AppState;

pub struct SysinfoCollector {
    sys: System,
}

impl SysinfoCollector {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();
        Self { sys }
    }

    pub fn collect(&mut self, state: &AppState, source: &SourceConfig) {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);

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

        let mut procs: Vec<_> = self
            .sys
            .processes()
            .values()
            .map(|p| {
                (
                    p.pid().as_u32(),
                    p.name().to_string_lossy().into_owned(),
                    p.cpu_usage(),
                    p.memory() as f64 / (1024.0 * 1024.0),
                )
            })
            .collect();
        procs.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        procs.truncate(8);

        let top_rows: Vec<serde_json::Value> = procs
            .iter()
            .map(|(pid, name, cpu, mem_mb)| {
                json!({
                    "pid": pid,
                    "name": name,
                    "cpu_pct": (cpu * 10.0).round() / 10.0,
                    "mem_mb": (mem_mb * 10.0).round() / 10.0,
                })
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

        let task = TaskItem {
            id: format!("sysinfo:{}", state.node.hostname),
            node_id: state.node.node_id.clone(),
            source_id: source.id.clone(),
            parent_id: None,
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
                    value: self.sys.processes().len().to_string(),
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

        state.upsert_task(task);
    }
}
