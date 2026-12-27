//! A release runs only the executable authorized when the run started.
use crate::run::{a, find, s, valid_id};
use crate::{eval, project};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize, Clone)]
struct Destination {
    executable: PathBuf,
    #[serde(default)]
    environment: Vec<String>,
    #[serde(default)]
    rollback: bool,
    #[serde(default)]
    digest: String,
}
#[derive(Deserialize, Serialize)]
struct Receipt {
    digest: String,
    healthy: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Build,
    Readback,
    Deploy,
    Rollback,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Readback => "readback",
            Self::Deploy => "deploy",
            Self::Rollback => "rollback",
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ReleaseJob {
    repo: String,
    #[serde(default)]
    common: String,
    target: String,
    config: Destination,
    phase: Phase,
    operation: String,
    destination: String,
    commit: String,
    #[serde(default)]
    source: String,
    artifact: PathBuf,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    previous: String,
}
fn config(dir: &Path) -> Result<BTreeMap<String, Destination>> {
    let file = match File::open(dir.join("destinations.json")) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        f => f?,
    };
    Ok(serde_json::from_reader(file)?)
}
pub fn destinations(state: &Path) -> Result<Vec<String>> {
    Ok(config(state)?.into_keys().filter(|k| valid_id(k)).collect())
}
pub fn scrub_worker(cmd: &mut Command, state: &Path) -> Result<()> {
    project::clear_git_context(cmd);
    for d in config(state)?.values() {
        for name in &d.environment {
            ensure!(
                !name.is_empty() && !name.contains(['=', '\0']),
                "invalid release environment name"
            );
            cmd.env_remove(name);
        }
    }
    Ok(())
}
fn artifact_digest(p: &Path) -> Result<String> {
    ensure!(
        p.symlink_metadata()?.is_file(),
        "expected a regular artifact"
    );
    Ok(format!("sha256:{}", eval::hash_file(p)?))
}
pub fn authorize(run: &mut Value, state: &Path) -> Result<()> {
    match s(&run["input"], "delivery") {
        "" | "review" | "auto" => return Ok(()),
        "deploy" => (),
        _ => bail!("choose review, auto-land, or auto-deploy"),
    }
    let name = s(&run["input"], "destination");
    ensure!(valid_id(name), "choose a configured destination");
    let mut d = config(state)?.remove(name).context("unknown destination")?;
    ensure!(
        d.executable.is_absolute(),
        "release adapter path must be absolute"
    );
    d.executable = d.executable.canonicalize()?;
    ensure!(
        d.executable.metadata()?.permissions().mode() & 0o111 != 0,
        "release adapter must be executable"
    );
    d.digest = artifact_digest(&d.executable)?;
    run["deploy_config"] = serde_json::to_value(d)?;
    Ok(())
}
impl ReleaseJob {
    fn invoke(
        &self,
        phase: &str,
        deadline: Instant,
        log: &File,
        on_start: impl FnOnce(),
    ) -> Result<Vec<u8>> {
        // Build and status can run for a long time before the next invocation.
        ensure!(
            artifact_digest(&self.config.executable)? == self.config.digest,
            "authorized release adapter changed"
        );
        let mut cmd = Command::new(&self.config.executable);
        cmd.arg(phase)
            .env_clear()
            .stderr(log.try_clone()?)
            .stdout(Stdio::null());
        for key in ["PATH", "LANG"] {
            if let Some(v) = env::var_os(key) {
                cmd.env(key, v);
            }
        }
        if !matches!(phase, "build" | "verify") {
            for key in &self.config.environment {
                ensure!(
                    !key.contains(['=', '\0']) && !key.is_empty(),
                    "invalid release environment name"
                );
                if let Some(v) = env::var_os(key) {
                    cmd.env(key, v);
                }
            }
        }
        if !self.source.is_empty() {
            cmd.current_dir(&self.source);
        }
        let input = json!({"operation":self.operation,"destination":self.destination,"commit":self.commit,"source":self.source,"artifact":self.artifact,"digest":self.digest,"previous":self.previous});
        eval::execute_with_start(
            &mut cmd,
            Some(&serde_json::to_vec(&input)?),
            phase == "status",
            deadline,
            on_start,
        )
    }
    fn status(&self, deadline: Instant, log: &File) -> Result<Receipt> {
        Ok(serde_json::from_slice(&self.invoke(
            "status",
            deadline,
            log,
            || {},
        )?)?)
    }
    // A returned receipt records why no side effect was needed or allowed.
    // Only errors after starting the adapter require an ambiguous write readback.
    fn preflight(&self, deadline: Instant, log: &File) -> Result<Option<Receipt>> {
        let live = self.status(deadline, log)?;
        if self.phase == Phase::Rollback {
            ensure!(
                live.digest == self.digest,
                "live artifact moved before release"
            );
            return Ok(live.healthy.then_some(live));
        }
        if live.digest != self.previous || (!live.digest.is_empty() && !live.healthy) {
            return Ok(Some(live));
        }
        project::check_repository(&self.repo, &self.common)?;
        ensure!(
            project::target_head(&self.repo, &self.target)? == self.commit,
            "target moved before deployment"
        );
        ensure!(
            artifact_digest(&self.artifact)? == self.digest,
            "release artifact changed"
        );
        Ok(None)
    }
    fn apply(&self, deadline: Instant, log: &File) -> Result<Value> {
        let mut started = false;
        let result = self.preflight(deadline, log).and_then(|live| {
            if let Some(receipt) = live {
                return Ok(serde_json::to_string(&receipt)?);
            }
            self.invoke(self.phase.name(), deadline, log, || started = true)?;
            Ok(String::new())
        });
        match result {
            Ok(text) => Ok(json!({"text":text})),
            Err(error) if !started => Ok(json!({"not_started":true,"error":error.to_string()})),
            Err(error) => Err(error),
        }
    }
}
pub fn supervise(job: &Value, log: &mut File) -> Result<Value> {
    let mut j: ReleaseJob = serde_json::from_value(job.clone())?;
    let deadline = Instant::now() + Duration::from_secs(20 * 60);
    let text = match j.phase {
        Phase::Build => {
            project::check_snapshot(&j.source, &j.commit)?;
            j.invoke("build", deadline, log, || {})?;
            project::check_snapshot(&j.source, &j.commit)?;
            j.digest = artifact_digest(&j.artifact)?;
            fs::set_permissions(&j.artifact, fs::Permissions::from_mode(0o400))?;
            j.invoke("verify", deadline, log, || {})?;
            ensure!(
                artifact_digest(&j.artifact)? == j.digest,
                "artifact changed during verification"
            );
            j.digest
        }
        Phase::Readback => serde_json::to_string(&j.status(deadline, log)?)?,
        Phase::Deploy | Phase::Rollback => return j.apply(deadline, log),
    };
    Ok(json!({"text":text}))
}
// Only the intent that owns a destination can finish its promotion or rollback.
// A staged release also prevents a second baseline read until held or dispatched.
pub(crate) struct Reservation {
    id: String,
    destination: String,
    staged: bool,
}

impl Reservation {
    pub(crate) fn from_entry(entry: &Value) -> Option<Self> {
        let staged = match s(entry, "state") {
            "staged" if entry["held"] != true => true,
            "reading-baseline" | "deploying" | "verify" | "verifying" | "needs-rollback"
            | "rolling-back" | "verify-rollback" | "checking-rollback" | "uncertain"
            | "reconcile" | "reconciling" => false,
            _ => return None,
        };
        Some(Self {
            id: s(entry, "id").to_owned(),
            destination: s(entry, "destination").to_owned(),
            staged,
        })
    }

    pub(crate) fn blocks(&self, entry: &Value) -> bool {
        self.id != s(entry, "id")
            && self.destination == s(entry, "destination")
            && (!self.staged || entry["state"] == "built")
    }
}

pub fn next_job(
    run: &mut Value,
    destination_busy: impl FnOnce(&Value) -> Result<bool>,
    root: &Path,
) -> Result<Option<(String, Value)>> {
    if run["state"] == "stopped" || run["deploy_config"].is_null() {
        return Ok(None);
    }
    // A resumed older release can be waiting on a newer one in this same
    // run. Finish the current destination owner before starting another read.
    let job = a(&run["releases"])
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry["held"] != true)
        .filter_map(|(i, entry)| {
            let (priority, phase, next) = match s(entry, "state") {
                "verify" => (0, Phase::Readback, "verifying"),
                "needs-rollback" => (0, Phase::Rollback, "rolling-back"),
                "verify-rollback" => (0, Phase::Readback, "checking-rollback"),
                "reconcile" => (0, Phase::Readback, "reconciling"),
                "staged" => (1, Phase::Deploy, "deploying"),
                "queued" => (2, Phase::Build, "building"),
                "built" => (2, Phase::Readback, "reading-baseline"),
                _ => return None,
            };
            Some((priority, i, phase, next))
        })
        .min_by_key(|job| job.0);
    if let Some((_, i, phase, next)) = job {
        let id = s(&run["releases"][i], "id").to_owned();
        return prepare_job(run, i, phase, next, destination_busy, root)
            .with_context(|| Dispatch(id));
    }
    // Check held targets only after outstanding live work. A missing project
    // must never prevent verification or rollback on a destination.
    let repo = &run["repo"];
    let held = |entry: &Value| {
        entry["held"] == true && matches!(s(entry, "state"), "queued" | "built" | "staged")
    };
    if !s(repo, "Root").is_empty()
        && !s(repo, "Target").is_empty()
        && a(&run["releases"]).iter().any(held)
    {
        let head = super::saved_target_head(repo)?;
        for entry in run["releases"].as_array_mut().into_iter().flatten() {
            if held(entry) && entry["commit"] != head {
                entry["held"] = json!(false);
                entry["state"] = json!("superseded");
                entry["detail"] = json!("The target moved before promotion.");
            }
        }
    }
    Ok(None)
}

// Identify the exact release whose next job failed before it was committed.
#[derive(Debug)]
pub(super) struct Dispatch(pub String);

impl std::fmt::Display for Dispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Could not start release {}", self.0)
    }
}

pub(super) fn dispatch_failed(run: &mut Value, error: &anyhow::Error) -> bool {
    let Some(Dispatch(id)) = error.downcast_ref::<Dispatch>() else {
        return false;
    };
    let Some(i) = find(&run["releases"], id) else {
        return false;
    };
    let entry = &mut run["releases"][i];
    entry["state"] = match s(entry, "state") {
        "queued" | "built" | "staged" => json!("failed"),
        // The destination may already have changed. Keep it reserved until
        // the operator reconciles the last effect with a fresh readback.
        "verify" | "needs-rollback" | "verify-rollback" | "reconcile" => json!("uncertain"),
        _ => return false,
    };
    entry["detail"] = json!(format!("{error:#}"));
    true
}

fn prepare_job(
    run: &mut Value,
    i: usize,
    phase: Phase,
    next: &str,
    destination_busy: impl FnOnce(&Value) -> Result<bool>,
    root: &Path,
) -> Result<Option<(String, Value)>> {
    let entry = &run["releases"][i];
    let repo = &run["repo"];
    let repo_root = s(repo, "Root");
    let target = s(repo, "Target");
    let commit = s(entry, "commit");
    if destination_busy(entry)? {
        return Ok(None);
    }
    if matches!(phase, Phase::Deploy | Phase::Build) && super::saved_target_head(repo)? != commit {
        run["releases"][i]["state"] = json!("superseded");
        run["releases"][i]["detail"] = json!("The target moved before promotion.");
        return Ok(None);
    }
    let id = s(entry, "id").to_owned();
    let dir = root.join("releases").join(&id);
    let mut source = String::new();
    if phase == Phase::Build {
        let integration = project::integration(root)?;
        fs::create_dir_all(&dir)?;
        let checkout = dir.join("source");
        if checkout.exists() {
            fs::remove_dir_all(&checkout)?;
        }
        project::clone_repo(
            &integration,
            checkout.to_str().context("invalid release path")?,
            commit,
            "swarm-release",
        )?;
        source = project::checkout_subdir(&checkout, s(repo, "Subdir"))?
            .to_str()
            .context("invalid source path")?
            .to_owned();
    }
    let j = ReleaseJob {
        repo: repo_root.into(),
        common: s(repo, "Common").into(),
        target: target.into(),
        config: serde_json::from_value(run["deploy_config"].clone())?,
        phase,
        operation: format!("{id}/{}", phase.name()),
        destination: s(entry, "destination").into(),
        commit: commit.into(),
        source,
        artifact: dir.join("artifact"),
        digest: s(entry, "digest").into(),
        previous: s(entry, "previous").into(),
    };
    if matches!(phase, Phase::Deploy | Phase::Rollback) {
        run["releases"][i]["last_effect"] = json!(phase);
    }
    run["releases"][i]["state"] = json!(next);
    Ok(Some((id, json!({"release":j}))))
}

pub fn finish(run: &mut Value, id: &str, result: &Value) -> Result<()> {
    let i = find(&run["releases"], id).context("release intent missing")?;
    let can_rollback = run["deploy_config"]["rollback"] == true;
    let e = &mut run["releases"][i];
    let err = s(result, "error");
    let text = s(result, "text");
    let receipt = serde_json::from_str::<Receipt>(text)
        .ok()
        .filter(|_| err.is_empty());
    e["detail"] = json!(err);
    let state = match s(e, "state") {
        "building" => {
            e["digest"] = json!(text);
            if err.is_empty() && !text.is_empty() {
                "built"
            } else {
                "failed"
            }
        }
        "reading-baseline" => match receipt {
            None => "failed",
            Some(r) if !r.digest.is_empty() && !r.healthy => {
                e["detail"] = json!("Current live artifact is unhealthy.");
                "failed"
            }
            Some(r) => {
                e["previous"] = json!(r.digest);
                if r.healthy && r.digest == s(e, "digest") {
                    e["observed"] = json!(r.digest);
                    e["at"] = json!(jiff::Timestamp::now());
                    "deployed"
                } else {
                    "staged"
                }
            }
        },
        "deploying" if result["not_started"] == true => {
            e["last_effect"] = Value::Null;
            "failed"
        }
        "deploying" if let Some(live) = receipt => {
            e["last_effect"] = Value::Null;
            e["observed"] = json!(live.digest);
            if live.healthy && live.digest == s(e, "digest") {
                e["at"] = json!(jiff::Timestamp::now());
                "deployed"
            } else {
                e["detail"] = if live.digest == s(e, "previous") {
                    json!("The previous artifact became unhealthy before promotion.")
                } else {
                    json!("The live artifact changed before promotion.")
                };
                "failed"
            }
        }
        "deploying" => "verify",
        "rolling-back" if result["not_started"] == true => {
            // Reconcile the promotion, which is still the last possible write.
            e["last_effect"] = json!("deploy");
            "uncertain"
        }
        "rolling-back"
            if receipt
                .as_ref()
                .is_some_and(|r| r.healthy && r.digest == s(e, "digest")) =>
        {
            e["last_effect"] = json!("deploy");
            e["observed"] = e["digest"].clone();
            e["at"] = json!(jiff::Timestamp::now());
            e["detail"] = json!("The promoted artifact recovered before rollback.");
            "deployed"
        }
        "rolling-back" => "verify-rollback",
        "verifying" | "checking-rollback" | "reconciling" => {
            let reconciling = e["state"] == "reconciling";
            let rollback = e["last_effect"] == "rollback" || e["state"] == "checking-rollback";
            if let Some(r) = receipt {
                e["observed"] = json!(r.digest);
                if r.digest == s(e, "digest") && r.healthy && (!rollback || reconciling) {
                    e["at"] = json!(jiff::Timestamp::now());
                    "deployed"
                } else if r.digest == s(e, "previous") && (r.digest.is_empty() || r.healthy) {
                    e["at"] = json!(jiff::Timestamp::now());
                    e["detail"] = json!("The previous artifact is active.");
                    if rollback { "rolled-back" } else { "failed" }
                } else if r.digest == s(e, "digest") && !r.healthy && !rollback {
                    e["detail"] = json!("The promoted artifact failed its health check.");
                    if can_rollback && !s(e, "previous").is_empty() {
                        "needs-rollback"
                    } else {
                        "failed"
                    }
                } else if reconciling && !r.digest.is_empty() && r.healthy {
                    e["at"] = json!(jiff::Timestamp::now());
                    e["detail"] = json!("Another healthy artifact is active on the destination.");
                    "superseded"
                } else {
                    e["detail"] =
                        json!("Destination reports an unexpected artifact or unhealthy rollback.");
                    "uncertain"
                }
            } else {
                e["detail"] =
                    json!("Live artifact could not be verified. Reconcile before another release.");
                "uncertain"
            }
        }
        other => bail!("unexpected release state {other}"),
    };
    e["state"] = json!(state);
    Ok(())
}
pub fn command(run: &mut Value, action: &Value) -> Result<()> {
    let id = s(action, "task");
    let running = a(&run["turns"])
        .iter()
        .any(|t| t["state"] == "running" && t["role"] == "release" && t["task"] == id);
    let i = find(&run["releases"], id).context("unknown release")?;
    let e = &mut run["releases"][i];
    match s(action, "kind") {
        "hold-release" | "resume-release" => {
            ensure!(
                matches!(
                    s(e, "state"),
                    "queued" | "building" | "built" | "reading-baseline" | "staged"
                ),
                "promotion already started or ended"
            );
            e["held"] = json!(action["kind"] == "hold-release");
        }
        "cancel-release" => {
            ensure!(
                !running && matches!(s(e, "state"), "queued" | "built" | "staged"),
                "promotion already started or ended"
            );
            e["held"] = json!(false);
            e["state"] = json!("cancelled");
            e["detail"] = json!("Release cancelled before promotion.");
        }
        "reconcile-release" => {
            ensure!(
                e["state"] == "uncertain",
                "this release does not need reconciliation"
            );
            e["state"] = json!("reconcile");
        }
        _ => bail!("unknown release command"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_history_is_read_only_for_an_actionable_phase() -> Result<()> {
        let mut run = json!({"deploy_config":{}, "releases":[
            {"id":"held","state":"staged","held":true,"destination":"test"},
            {"id":"done","state":"deployed","destination":"test"}
        ]});
        let root = Path::new(".");
        assert!(
            next_job(
                &mut run,
                |_| panic!("idle release checked other destinations"),
                root
            )?
            .is_none()
        );
        run["releases"][0]["held"] = json!(false);
        let dir = tempfile::tempdir()?;
        let store = crate::store::Store::open(dir.path())?;
        let mut other = json!({"id":"other","releases":[{"id":"pending","state":"uncertain","destination":"test"}]});
        store.save(&mut other, "seed", &[])?;
        assert!(next_job(&mut run, |entry| store.destination_busy(entry), root)?.is_none());
        assert_eq!(run["releases"][0]["state"], "staged");
        Ok(())
    }

    #[test]
    fn adapter_launch_tracks_real_process_start_and_rechecks_authorization() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let log = File::create(dir.path().join("release.log"))?;
        let executable = Path::new("/usr/bin/false").canonicalize()?;
        let mut job: ReleaseJob = serde_json::from_value(json!({
            "Repo":"","Target":"","Phase":"deploy","Operation":"demo/deploy",
            "Destination":"demo","Commit":"abc","Artifact":"artifact",
            "Config":{"executable":executable,"digest":artifact_digest(&executable)?}
        }))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut started = false;
        assert!(
            job.invoke("deploy", deadline, &log, || started = true)
                .is_err()
        );
        assert!(started, "the adapter ran and returned a failure");

        job.config.digest = "different".into();
        started = false;
        assert!(
            job.invoke("deploy", deadline, &log, || started = true)
                .is_err()
        );
        assert!(!started);
        assert_eq!(job.apply(deadline, &log)?["not_started"], true);

        // A file may still match its pinned contents but lose execute permission.
        job.config.executable = dir.path().join("disabled");
        fs::write(&job.config.executable, "disabled")?;
        job.config.digest = artifact_digest(&job.config.executable)?;
        assert!(
            job.invoke("deploy", deadline, &log, || started = true)
                .is_err()
        );
        assert!(!started);
        Ok(())
    }

    #[test]
    fn a_known_launch_failure_is_distinct_from_a_lost_release_receipt() -> Result<()> {
        for (state, effect, skipped, ambiguous) in [
            ("deploying", "deploy", "failed", "verify"),
            ("rolling-back", "rollback", "uncertain", "verify-rollback"),
        ] {
            let mut run = json!({"releases":[{"id":"r","state":state,"last_effect":effect}]});
            let mut lost = run.clone();
            finish(
                &mut run,
                "r",
                &json!({"error":"launch failed","not_started":true}),
            )?;
            assert_eq!(run["releases"][0]["state"], skipped);
            assert_eq!(
                run["releases"][0]["last_effect"],
                if effect == "deploy" {
                    Value::Null
                } else {
                    json!("deploy")
                }
            );
            finish(&mut lost, "r", &json!({"error":"outcome unknown"}))?;
            assert_eq!(lost["releases"][0]["state"], ambiguous);
            assert_eq!(lost["releases"][0]["last_effect"], effect);
        }
        Ok(())
    }

    #[test]
    fn receipt_requires_both_fields() {
        for raw in [
            r#"{"healthy":true}"#,
            r#"{"digest":null,"healthy":true}"#,
            r#"{"digest":"old"}"#,
        ] {
            assert!(serde_json::from_str::<Receipt>(raw).is_err());
        }
        assert!(serde_json::from_str::<Receipt>(r#"{"digest":"","healthy":false}"#).is_ok());
    }
    #[test]
    fn reconciles_already_live() {
        let mut r = json!({"releases":[{"id":"r","state":"reconciling","previous":"same","digest":"same"}]});
        finish(
            &mut r,
            "r",
            &json!({"text":"{\"digest\":\"same\",\"healthy\":true}"}),
        )
        .unwrap();
        assert_eq!(r["releases"][0]["state"], "deployed");
    }

    #[test]
    fn held_staged_release_can_be_cancelled_without_blocking_peers_and_hotfixes_reconcile()
    -> Result<()> {
        let mut held_peer = json!({"id":"owner","releases":[{"id":"old","state":"staged","held":true,"destination":"prod"}]});
        let mut active = json!({
            "deploy_config":{"executable":"/bin/true"},
            "releases":[{"id":"new","state":"built","destination":"prod","commit":"abc","digest":"sha256:new"}]
        });
        let dir = tempfile::tempdir()?;
        let store = crate::store::Store::open(dir.path())?;
        store.save(&mut held_peer, "held", &[])?;
        let job = next_job(
            &mut active,
            |entry| store.destination_busy(entry),
            dir.path(),
        )?;
        assert!(job.is_some());
        assert_eq!(active["releases"][0]["state"], "reading-baseline");

        command(
            &mut held_peer,
            &json!({"kind":"cancel-release","task":"old"}),
        )?;
        assert_eq!(held_peer["releases"][0]["state"], "cancelled");
        assert_eq!(held_peer["releases"][0]["held"], false);

        let mut recovered = json!({"releases":[{"id":"r","state":"reconciling","last_effect":"rollback","previous":"sha256:old","digest":"sha256:new"}]});
        finish(
            &mut recovered,
            "r",
            &json!({"text":r#"{"digest":"sha256:new","healthy":true}"#}),
        )?;
        assert_eq!(recovered["releases"][0]["state"], "deployed");

        let mut hotfixed = json!({"releases":[{"id":"r","state":"reconciling","previous":"sha256:old","digest":"sha256:new"}]});
        finish(
            &mut hotfixed,
            "r",
            &json!({"text":r#"{"digest":"sha256:hotfix","healthy":true}"#}),
        )?;
        assert_eq!(hotfixed["releases"][0]["state"], "superseded");
        Ok(())
    }
}
