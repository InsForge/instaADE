use super::{Captured, Power, Runtime, cache::PendingPark, upstream};
use crate::api::Machine;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Lifecycle {
    idle_seconds: u64,
    pub(super) park_on_settle: bool,
}

impl Lifecycle {
    pub(super) fn load(dir: &Path) -> Result<Self> {
        #[derive(Deserialize)]
        struct Settings {
            lifecycle: Lifecycle,
        }
        let bytes = match std::fs::read(dir.join("settings.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let settings: Settings = serde_json::from_slice(&bytes)?;
        ensure!(
            matches!(settings.lifecycle.idle_seconds, 0 | 60..=86400),
            "lifecycle.idleSeconds must be 0 or 60–86400"
        );
        Ok(settings.lifecycle)
    }
}

fn idle_shell(shell: &Value) -> bool {
    ["threads", "archivedThreads"].iter().all(|key| {
        shell[*key].as_array().is_some_and(|rows| {
            rows.iter().all(|row| {
                row["id"].as_str().is_some_and(|id| !id.is_empty())
                    && matches!(
                        row["status"].as_str(),
                        Some(
                            "idle"
                                | "completed"
                                | "interrupted"
                                | "failed"
                                | "cancelled"
                                | "rolled_back"
                        )
                    )
                    && row.get("activeRunId").is_some_and(Value::is_null)
                    && row["activityRunStatus"].is_null()
                    && row.get("pendingRuntimeRequest").is_some_and(Value::is_null)
                    && row.get("blockedOnThreadWait").is_none_or(|v| v == false)
                    && row
                        .get("pendingBackgroundTasks")
                        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
            })
        })
    })
}

impl Runtime {
    pub fn settled(&self, sent_at: Instant) {
        let last = self.last_use.lock().unwrap();
        if self.lifecycle.park_on_settle && *last == sent_at {
            self.park_requested.store(true, Ordering::SeqCst);
        }
    }

    pub(super) async fn maybe_park(&self, last: &mut Option<Instant>) {
        let mark = self.activity();
        let delay = self.lifecycle.idle_seconds;
        if delay == 0
            || !(self.power() == Power::Running || self.released())
            || !(self.park_requested.load(Ordering::SeqCst)
                || self.idle(Duration::from_secs(delay)))
            || last.is_some_and(|t| {
                t >= *self.last_use.lock().unwrap()
                    && (self.released() || t.elapsed() < self.tuning.busy_recheck)
            })
        {
            return;
        }
        let Ok(_drained) = self.admission.try_write() else {
            return;
        };
        let Ok(_wake) = self.waking.try_lock() else {
            return;
        };
        *last = Some(Instant::now());
        if let Err(e) = self.park(mark).await {
            log_debug!("{}: skipping park: {e:#}", self.id);
        }
    }

    async fn running_revision(&self) -> Result<i64> {
        let machine = self
            .control
            .machine(&self.id)
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        ensure!(
            machine.id == self.id
                && machine.state == "running"
                && machine
                    .desired_state
                    .as_deref()
                    .is_none_or(|s| s == "running")
                && machine.operation_id.is_none(),
            "machine is not ready"
        );
        let revision = machine.revision.context("missing revision")?;
        self.note(&machine);
        Ok(revision)
    }

    async fn check_terminals(&self) -> Result<()> {
        let headers = self.rpc_headers().await?;
        let (snapshot, _) = upstream::subscribe_until(
            &self.upstream_url(),
            &headers,
            "subscribeTerminalMetadata",
            serde_json::json!({}),
            super::CAPTURE_BUDGET,
            |event| Some(event.clone()),
        )
        .await?;
        let snapshot = snapshot.context("no terminal snapshot")?;
        ensure!(
            snapshot["type"] == "snapshot"
                && snapshot["terminals"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().all(|t| matches!(
                        t["status"].as_str(),
                        Some("running" | "exited")
                    ) && t["hasRunningSubprocess"]
                        == false)),
            "unknown or busy terminal"
        );
        Ok(())
    }

    pub(super) async fn recover_park(&self, machine: &Machine) {
        let pending = self.cache.lock().unwrap().pending_park.clone();
        if let Some(intent) = pending
            && intent.id == machine.id
            && intent.revision.checked_add(1) == machine.revision
            && let Some(op) = intent.operation
            && let Ok(Ok(result)) =
                tokio::time::timeout(super::CAPTURE_BUDGET, self.control.wait_suspend(&op)).await
            && result.id == machine.id
            && result.state == "suspended"
            && result.revision == machine.revision
        {
            self.confirm_park(&result);
        }
    }

    fn confirm_park(&self, machine: &Machine) {
        {
            let mut cache = self.cache.lock().unwrap();
            cache.parked = machine.revision.map(|rev| (self.id.clone(), rev));
            cache.pending_park = None;
        }
        self.save_cache();
        self.park_requested.store(false, Ordering::SeqCst);
        self.released.store(false, Ordering::SeqCst);
        self.note(machine);
        self.set_power(Power::Stopped);
    }

    async fn park(&self, mark: (Instant, Instant)) -> Result<()> {
        let revision = self.running_revision().await?;
        ensure!(self.capture().await? == Captured::Done, "busy");
        self.check_terminals().await?;
        let shell = self.shell_snapshot().await?;
        ensure!(idle_shell(&shell), "unknown or busy workspace");
        {
            let cache = self.cache.lock().unwrap();
            let capture = cache.capture.as_ref().context("missing capture")?;
            ensure!(
                cache.deferred_commands.is_empty()
                    && shell["snapshotSequence"].as_u64() == Some(capture.sequence),
                "workspace changed"
            );
        }
        ensure!(
            self.running_revision().await? == revision
                && self.activity() == mark
                && self.power() != Power::Missing,
            "new activity"
        );
        let mut intent = PendingPark {
            id: self.id.clone(),
            revision,
            key: crate::sandbox::new_key(),
            operation: None,
        };
        {
            let mut cache = self.cache.lock().unwrap();
            cache.pending_park = Some(intent.clone());
            self.persist_cache(&cache)?;
        }
        ensure!(self.activity() == mark, "new activity");
        if !self.released() {
            self.set_power(Power::Stopping);
        }
        let op = self
            .control
            .suspend(&self.id, &intent.key)
            .await
            .map_err(anyhow::Error::msg)?;
        ensure!(
            !op.id.is_empty() && op.machine_id == self.id,
            "unexpected suspend operation"
        );
        intent.operation = Some(op.clone());
        self.cache.lock().unwrap().pending_park = Some(intent);
        self.save_cache();
        let parked = match self.control.wait_suspend(&op).await {
            Ok(m) => m,
            Err(e) => {
                self.refresh_power().await?;
                return Err(anyhow::anyhow!(e));
            }
        };
        let parked_revision = parked.revision.context("missing park revision")?;
        ensure!(
            parked.id == self.id
                && parked.state == "suspended"
                && revision.checked_add(1) == Some(parked_revision),
            "unconfirmed suspension"
        );
        self.confirm_park(&parked);
        Ok(())
    }
}

#[tokio::test]
async fn idle_parking_requires_a_valid_timeout_and_quiet_threads() {
    use crate::t3proxy::proxy_tests::{configured_proxy, eventually};
    for seconds in [0, 59, 86401, 60] {
        let proxy = configured_proxy(
            "running",
            false,
            Duration::from_secs(90),
            3600,
            Some(serde_json::json!({"idleSeconds":seconds})),
        )
        .await;
        let rt = &proxy.rt;
        assert_eq!(rt.settled_power().await, Power::Running);
        let earlier = Instant::now() - Duration::from_secs(61);
        *rt.last_use.lock().unwrap() = earlier;
        rt.maybe_park(&mut None).await;
        assert_eq!(rt.power(), Power::Running);
        *rt.last_state_move.lock().unwrap() = earlier;
        rt.maybe_park(&mut None).await;
        if seconds == 60 {
            eventually("idle timeout parked the sandbox", || {
                rt.power() == Power::Stopped
            })
            .await;
        } else {
            assert_eq!(rt.power(), Power::Running);
        }
    }
}
