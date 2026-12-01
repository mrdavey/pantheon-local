//! Compact per-run state for the terminal. Reads never load turn logs or run snapshots.
use super::Store;
use crate::run::a;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct RunSummary {
    pub id: String,
    pub state: String,
    pub tokens: Option<u64>,
    pub working: usize,
    started: String,
}

impl RunSummary {
    pub(super) fn from_run(run: &Value) -> Self {
        Self {
            id: run["id"].as_str().unwrap_or_default().into(),
            state: run["state"].as_str().unwrap_or("unknown").into(),
            started: run["started"].as_str().unwrap_or_default().into(),
            tokens: run["tokens"].as_u64(),
            working: a(&run["turns"])
                .iter()
                .filter(|turn| turn["state"] == "running" && crate::metrics::is_agent_turn(turn))
                .count(),
        }
    }

    fn priority(&self) -> (bool, bool, &str, &str) {
        (
            self.working > 0,
            !matches!(self.state.as_str(), "stopped" | "landed"),
            &self.started,
            &self.id,
        )
    }
}

impl Store {
    pub fn launcher_run(&self) -> Result<Option<RunSummary>> {
        Ok(self
            .lock()?
            .summaries
            .values()
            .max_by(|a, b| a.priority().cmp(&b.priority()))
            .cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn launcher_follows_committed_activity_across_runs_and_restarts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        assert_eq!(store.launcher_run()?, None);
        let mut first = json!({"id":"first","started":"2026-01-01","state":"working","tokens":12500,
            "turns":[{"role":"worker","agent":"writer","state":"running"},
                     {"role":"worker","agent":"writer","state":"running"},
                     {"role":"chat","state":"running"},{"role":"eval","state":"running"},
                     {"role":"release","state":"running"},{"role":"plan","state":"received"}]});
        let mut second = json!({"id":"second","started":"2026-01-02","state":"question"});
        store.save(&mut first, "started", &[])?;
        store.save(&mut second, "started", &[])?;
        let summary = store.launcher_run()?.unwrap();
        assert_eq!(
            (summary.id.as_str(), summary.working, summary.tokens),
            ("first", 3, Some(12500))
        );
        drop(store);
        let store = Store::open(dir.path())?;
        assert_eq!(store.launcher_run()?, Some(summary));
        first["turns"] = json!([]);
        store.save(&mut first, "finished", &[])?;
        assert_eq!(store.launcher_run()?.unwrap().id, "second");
        second["state"] = json!("landed");
        store.save(&mut second, "landed", &[])?;
        assert_eq!(store.launcher_run()?.unwrap().id, "first");
        first["state"] = json!("stopped");
        store.save(&mut first, "stopped", &[])?;
        assert_eq!(store.launcher_run()?.unwrap().tokens, None);
        store.delete("second", second["revision"].as_i64().unwrap())?;
        assert_eq!(store.launcher_run()?.unwrap().id, "first");
        store.delete("first", first["revision"].as_i64().unwrap())?;
        assert_eq!(store.launcher_run()?, None);
        Ok(())
    }
}
