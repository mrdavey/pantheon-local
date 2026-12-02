//! Execute a single operator-approved command suite in a disposable host checkout.
use crate::{eval, project};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(crate) fn validate(run: &Value, candidate: &str, commit: &str, recipe: &Value) -> Result<()> {
    let row = run["candidates"]
        .as_array()
        .and_then(|v| v.iter().find(|c| c["id"] == candidate))
        .context("unknown candidate")?;
    ensure!(
        run["recipe_approved"] == true
            && run["input"]["recipe"] == *recipe
            && row["round"] == run["round"]
            && row["policy"] == run["policy"]
            && row["commit"] == commit
            && matches!(commit.len(), 40 | 64)
            && commit.bytes().all(|c| c.is_ascii_hexdigit()),
        "candidate or approved suite changed"
    );
    ensure!(
        recipe["checks"].as_array().is_some_and(|v| !v.is_empty())
            && recipe["cases"].as_array().is_none_or(Vec::is_empty)
            && recipe["rubric"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .is_empty(),
        "host verification supports command checks only"
    );
    eval::validate(recipe)
}

pub(crate) fn execute(
    root: &Path,
    run: &Value,
    candidate: &str,
    commit: &str,
    recipe: &Value,
    bindings: Option<&Path>,
) -> Result<String> {
    validate(run, candidate, commit, recipe)?;
    ensure!(
        matches!(
            run["state"].as_str(),
            Some("evaluating" | "blocked" | "review")
        ),
        "run is not awaiting evaluation"
    );
    let scope = scope(run, candidate, commit)?;
    let envs = bindings
        .map(|p| -> Result<_> { Ok(serde_json::from_slice(&fs::read(p)?)?) })
        .transpose()?;
    let id = crate::uid();
    let evidence = root.join("turns").join(&id);
    fs::create_dir(&evidence)?;
    run_checks(&evidence, &scope, envs)?;
    Ok(id)
}

pub(crate) fn scope(run: &Value, candidate: &str, commit: &str) -> Result<Value> {
    let recipe = &run["input"]["recipe"];
    validate(run, candidate, commit, recipe)?;
    Ok(
        json!({"run":run["id"], "candidate":candidate, "commit":commit, "round":run["round"],
        "policy":run["policy"], "recipe":recipe, "subdir":run["repo"]["Subdir"]}),
    )
}

pub(crate) fn run_checks(
    evidence: &Path,
    scope: &Value,
    envs: Option<Vec<BTreeMap<String, String>>>,
) -> Result<()> {
    let root = evidence
        .parent()
        .and_then(Path::parent)
        .context("invalid turn directory")?;
    let id = evidence
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid turn id")?;
    let commit = scope["commit"].as_str().context("missing commit")?;
    let recipe = &scope["recipe"];
    let checks: Vec<Vec<String>> = serde_json::from_value(recipe["checks"].clone())?;
    let envs = envs.unwrap_or_else(|| vec![BTreeMap::new(); checks.len()]);
    ensure!(
        envs.len() == checks.len(),
        "supply one environment map per check"
    );
    let mut log = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(evidence.join("events.log"))?;
    writeln!(
        log,
        "Operator-approved host verification of {commit} on {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )?;
    let private = eval::scratch_dir()?;
    let source = private.path().join("source");
    project::clone_repo(
        root.join("integration")
            .to_str()
            .context("invalid integration path")?,
        source.to_str().context("invalid checkout path")?,
        commit,
        "swarm-verify",
    )?;
    let cwd = project::checkout_subdir(&source, scope["subdir"].as_str().unwrap_or("."))?;
    let home = private.path().join("data");
    fs::create_dir(&home)?;
    let deadline = Instant::now() + Duration::from_secs(20 * 60);
    let started = chrono::Utc::now().timestamp_millis();
    let mut completed = vec![];
    for (i, (args, bindings)) in checks.iter().zip(envs).enumerate() {
        let (exe, rest) = args.split_first().context("missing executable")?;
        writeln!(log, "[check {}] {args:?}", i + 1)?;
        eprintln!("Checking {} of {} ({exe})", i + 1, checks.len());
        let environment_keys: Vec<_> = bindings.keys().cloned().collect();
        let check_start = chrono::Utc::now().timestamp_millis();
        let mut cmd = Command::new(exe);
        cmd.args(rest).current_dir(&cwd).env_clear();
        for key in ["PATH", "LANG", "LC_ALL", "TERM"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.envs(bindings)
            .env("HOME", &home)
            .env("SWARM_DATA_DIR", &home)
            .env("TMPDIR", private.path())
            .env("MAC_CHROMIUM_TMPDIR", private.path())
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?);
        eval::execute(&mut cmd, None, false, deadline)
            .with_context(|| format!("check {} failed; see {}", i + 1, evidence.display()))?;
        project::check_snapshot(source.to_str().context("invalid checkout path")?, commit)?;
        completed.push(json!({"argv":args,"exit":0,"started":check_start,"completed":chrono::Utc::now().timestamp_millis(),"environment_keys":environment_keys}));
    }
    log.sync_all()?;
    let receipt = json!({"id":id,"run":scope["run"],"candidate":scope["candidate"],"commit":commit,"recipe":recipe,"round":scope["round"],"policy":scope["policy"],
        "checks":completed,"started":started,"completed":chrono::Utc::now().timestamp_millis(),"log_sha256":eval::hash_file(&evidence.join("events.log"))?});
    let mut temp = tempfile::NamedTempFile::new_in(evidence)?;
    serde_json::to_writer(&mut temp, &receipt)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(evidence.join("host-receipt.json"))?;
    Ok(())
}
