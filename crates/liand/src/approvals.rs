//! Bounded, cancellation-safe native permission rendezvous.
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{ensure, Result};
use dashmap::{mapref::entry::Entry, DashMap};
use lian_core::now_ms;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::state::CancelToken;

pub const MAX_PENDING_APPROVALS: usize = 64;

#[derive(Debug, Clone)]
pub enum ApprovalVerdict {
    Allow {
        updated_input: Option<Value>,
        option_id: Option<String>,
    },
    Deny {
        message: Option<String>,
    },
    FallbackTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    ClaudeCode,
    Acp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApprovalInfo {
    pub task_id: String,
    /// Unix milliseconds, matching TaskItem timestamps.
    pub expires_at: i64,
    pub kind: ApprovalKind,
}

struct PendingEntry {
    info: PendingApprovalInfo,
    sender: oneshot::Sender<ApprovalVerdict>,
    generation: u64,
}

#[derive(Default)]
struct RegistryInner {
    entries: DashMap<String, PendingEntry>,
    // Serializes admission with shutdown; removals need no global lock.
    gate: Mutex<(u64, bool)>,
}

#[derive(Clone, Default)]
pub struct ApprovalRegistry {
    inner: Arc<RegistryInner>,
}

pub struct ApprovalGuard {
    decision_id: String,
    generation: u64,
    inner: Weak<RegistryInner>,
}

impl Drop for ApprovalGuard {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner.entries.remove_if(&self.decision_id, |_, entry| {
                entry.generation == self.generation
            });
        }
    }
}

impl ApprovalRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Claude Code is the default; ACP uses register_with_kind.
    pub fn register(
        &self,
        decision_id: String,
        task_id: String,
        timeout: Duration,
    ) -> Result<(oneshot::Receiver<ApprovalVerdict>, ApprovalGuard)> {
        self.register_with_kind(decision_id, task_id, timeout, ApprovalKind::ClaudeCode)
    }

    pub fn register_with_kind(
        &self,
        decision_id: String,
        task_id: String,
        timeout: Duration,
        kind: ApprovalKind,
    ) -> Result<(oneshot::Receiver<ApprovalVerdict>, ApprovalGuard)> {
        ensure!(
            !decision_id.is_empty() && !task_id.is_empty(),
            "Empty approval ID"
        );
        let mut gate = self.inner.gate.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!gate.1, "Approval registry is shutting down");
        ensure!(
            self.inner.entries.len() < MAX_PENDING_APPROVALS,
            "Pending approval capacity reached (64)"
        );
        let Entry::Vacant(entry) = self.inner.entries.entry(decision_id.clone()) else {
            anyhow::bail!("Decision ID is already pending");
        };
        gate.0 = gate.0.wrapping_add(1);
        let generation = gate.0;
        let (sender, receiver) = oneshot::channel();
        entry.insert(PendingEntry {
            info: PendingApprovalInfo {
                task_id,
                expires_at: now_ms()
                    .saturating_add(timeout.as_millis().min(i64::MAX as u128) as i64),
                kind,
            },
            sender,
            generation,
        });
        Ok((
            receiver,
            ApprovalGuard {
                decision_id,
                generation,
                inner: Arc::downgrade(&self.inner),
            },
        ))
    }

    pub fn resolve(&self, decision_id: &str, verdict: ApprovalVerdict) -> Option<String> {
        let (_, entry) = self.inner.entries.remove(decision_id)?;
        if now_ms() >= entry.info.expires_at {
            let _ = entry.sender.send(ApprovalVerdict::FallbackTerminal);
            return None;
        }
        entry.sender.send(verdict).ok()?;
        Some(entry.info.task_id)
    }

    pub fn contains(&self, decision_id: &str) -> bool {
        self.inner
            .entries
            .get(decision_id)
            .is_some_and(|entry| now_ms() < entry.info.expires_at && !entry.sender.is_closed())
    }

    pub fn info(&self, decision_id: &str) -> Option<PendingApprovalInfo> {
        self.inner
            .entries
            .get(decision_id)
            .map(|entry| entry.info.clone())
    }

    /// Closes admission permanently and releases every hook waiter on daemon shutdown.
    pub fn cancel_all(&self) {
        let mut gate = self.inner.gate.lock().unwrap_or_else(|e| e.into_inner());
        gate.1 = true;
        let ids: Vec<_> = self
            .inner
            .entries
            .iter()
            .map(|entry| entry.key().clone())
            .collect();
        for id in ids {
            if let Some((_, entry)) = self.inner.entries.remove(&id) {
                let _ = entry.sender.send(ApprovalVerdict::FallbackTerminal);
            }
        }
    }
}

pub async fn await_verdict(
    rx: oneshot::Receiver<ApprovalVerdict>,
    timeout: Duration,
    mut shutdown_cancel: CancelToken,
) -> ApprovalVerdict {
    tokio::select! {
        biased;
        _ = shutdown_cancel.cancelled() => ApprovalVerdict::FallbackTerminal,
        _ = tokio::time::sleep(timeout) => ApprovalVerdict::FallbackTerminal,
        verdict = rx => verdict.unwrap_or(ApprovalVerdict::FallbackTerminal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_guards_resolve_and_shutdown_without_leaks() {
        let registry = ApprovalRegistry::new();
        let timeout = Duration::from_secs(10);
        let mut pending = Vec::new();
        for i in 0..MAX_PENDING_APPROVALS {
            pending.push(
                registry
                    .register(i.to_string(), "task".into(), timeout)
                    .unwrap(),
            );
        }
        assert!(registry
            .register("overflow".into(), "task".into(), timeout)
            .is_err());
        assert_eq!(
            registry
                .resolve("0", ApprovalVerdict::Deny { message: None })
                .as_deref(),
            Some("task")
        );
        let replacement = registry
            .register("0".into(), "new".into(), timeout)
            .unwrap();
        let (old_rx, old_guard) = pending.remove(0);
        drop(old_guard);
        assert!(registry.contains("0"));
        assert!(matches!(
            old_rx.await.unwrap(),
            ApprovalVerdict::Deny { .. }
        ));
        drop(pending.remove(0));
        assert!(!registry.contains("1"));
        registry.cancel_all();
        for (rx, _guard) in pending.into_iter().chain(std::iter::once(replacement)) {
            assert!(matches!(
                rx.await.unwrap(),
                ApprovalVerdict::FallbackTerminal
            ));
        }
        assert!(registry.inner.entries.is_empty());
        assert!(registry
            .register("late".into(), "task".into(), timeout)
            .is_err());
    }

    #[tokio::test]
    async fn verdict_falls_back_on_timeout_disconnect_and_cancel() {
        let (tx, rx) = oneshot::channel();
        assert!(matches!(
            await_verdict(rx, Duration::ZERO, CancelToken::new()).await,
            ApprovalVerdict::FallbackTerminal
        ));
        drop(tx);
        let (tx, rx) = oneshot::channel();
        drop(tx);
        assert!(matches!(
            await_verdict(rx, Duration::from_secs(10), CancelToken::new()).await,
            ApprovalVerdict::FallbackTerminal
        ));
        let (_tx, rx) = oneshot::channel();
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            await_verdict(rx, Duration::from_secs(10), cancel).await,
            ApprovalVerdict::FallbackTerminal
        ));
    }
}
