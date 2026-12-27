mod common;
use anyhow::{Context, Result, ensure};
use common::*;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

fn start(svc: &Service, path: &Path, prompt: &str, options: Value) -> Result<String> {
    let mut input = json!({"path":path,"prompt":prompt,"coordinator":"first","workers":["writer","writer-two"]});
    input
        .as_object_mut()
        .unwrap()
        .extend(options.as_object().unwrap().clone());
    run_path(&svc.post("/runs", &input)?)
}
#[test]
fn prices_itemized_usage_with_the_coordinator_and_preserves_receipts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("project"))?;
    let svc = Service::new(tmp.path())?;
    let url = start(&svc, &project, "Measure tariff lookup", json!({}))?;
    let run = until(TIMEOUT, || {
        let run = svc.get(&url)?;
        Ok((run["pricing_revision"] == 1).then_some(run))
    })?;
    assert_eq!(
        Path::new(run["working_folder"].as_str().unwrap()),
        project.canonicalize()?.as_path()
    );
    assert_eq!(git(&project, &["status", "--porcelain"])?, "");
    let usage = svc.get(&format!("{url}/metrics"))?;
    let plan = rows(&usage["turns"])
        .iter()
        .find(|t| t["role"] == "plan")
        .context("plan")?;
    let price = &rows(&plan["samples"]).last().unwrap()["models"]["Fixture Tariff"];
    assert_eq!(price["tokens"], 5);
    assert_eq!(usage["settled_tokens"], run["tokens"]);
    assert_eq!(
        plan["settled_breakdown"],
        json!({"input":3,"cached":1,"cache_write":0,"output":1})
    );
    assert!((price["usd"].as_f64().context("estimated cost")? - 0.000012).abs() < 1e-12);
    svc.post(&format!("{url}/metrics/prices"), &json!({}))?;
    assert_eq!(
        rows(&svc.get(&url)?["turns"])
            .iter()
            .filter(|t| t["role"] == "pricing")
            .count(),
        1
    );
    Ok(())
}

#[test]
fn team_coordinates_product_decisions_and_peer_handoffs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("team"))?;
    let mut svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Build the team export",
        json!({"workers":["writer","writer-two","second","verifier"]}),
    )?;
    let first = svc.wait_state(&url, "question")?;
    assert_eq!(first["question"], "Which date format?");
    assert!(rows(&first["tasks"]).is_empty());
    svc.post(&url, &json!({"kind":"answer","text":"ISO dates"}))?;
    let second = svc.wait_state(&url, "question")?;
    assert_eq!(second["question"], "What should the export optimize?");
    svc.restart(false)?;
    svc.post(&url,&json!({"kind":"answer-inbox","task":rows(&second["inbox"]).last().context("inbox")?["id"],"text":"readability"}))?;
    let question = until(TIMEOUT, || {
        let r = svc.get(&url)?;
        ensure!(
            r["observer_error"].as_str().unwrap_or_default().is_empty(),
            "{r}"
        );
        let open: Vec<_> = rows(&r["inbox"])
            .iter()
            .filter(|q| q["state"] == "open")
            .collect();
        if !open.is_empty()
            && rows(&r["tasks"])
                .iter()
                .filter(|t| t["id"] != "team-view")
                .all(|t| t["state"] == "committed")
        {
            assert_eq!(open.len(), 1);
            assert_eq!(open[0]["tasks"], json!(["team-view"]));
            Ok(Some(open[0].clone()))
        } else {
            Ok(None)
        }
    })?;
    svc.restart(false)?;
    let saved = svc.get(&url)?;
    let handoff = rows(&saved["conversation"])
        .iter()
        .find(|message| message["role"] == "reviewer" && message["handoff"]["ref"] == "team-view")
        .context("automatic coordinator handoff")?;
    assert_eq!(handoff["state"], "answered");
    assert_eq!(question["source"], handoff["handoff"]["id"]);
    let format = item(&saved["tasks"], "id", &json!("team-format"))?;
    assert_eq!(format["state"], "committed");
    assert!(rows(&format["notes"]).contains(&json!("Worker asked: Which date contract should the exporter use?\n\nCoordinator answered: ISO dates")));
    assert_eq!(
        rows(&saved["inbox"])
            .iter()
            .filter(|q| q["state"] == "open")
            .collect::<Vec<_>>(),
        [&question]
    );
    svc.post(
        &url,
        &json!({"kind":"answer-inbox","task":question["id"],"text":"No quotes"}),
    )?;
    let completed = svc.wait_state(&url, "review")?;
    assert_eq!(completed["recipe_approved"], true);
    assert!(
        rows(&completed["turns"])
            .iter()
            .any(|t| t["role"] == "eval")
    );
    assert!(
        rows(&completed["tasks"])
            .iter()
            .all(|t| t["state"] == "committed")
    );
    assert_eq!(
        rows(&completed["tasks"])
            .iter()
            .map(|t| t["worker"].as_str().unwrap())
            .collect::<HashSet<_>>()
            .len(),
        4
    );
    let ready = completed;
    let folder = Path::new(ready["worker_folder"].as_str().context("working folder")?);
    for task in rows(&ready["tasks"]) {
        let checkout = Path::new(task["workspace"].as_str().context("milestone workspace")?);
        ensure!(checkout.is_dir() && checkout.parent() == Some(folder));
    }
    let candidate = passing(&ready)?;
    let history = svc.get(&format!("{url}/messages"))?;
    let messages = rows(&history["messages"]);
    let asked = messages
        .iter()
        .find(|message| {
            message["kind"] == "question" && message["sender"]["id"] == "milestone:team-format"
        })
        .context("worker mailbox question")?;
    let reply = item(&history["messages"], "reply_to", &asked["id"])?;
    assert_eq!(reply["sender"]["id"], "coordinator");
    assert_eq!(
        reply["recipients"][0]["identity"]["id"],
        "milestone:team-format"
    );
    assert_eq!(reply["recipients"][0]["state"], "included");
    assert!(messages.iter().any(|message| {
        message["sender"]["id"] == "coordinator"
            && message["recipients"][0]["identity"]["id"] == "milestone:team-check"
            && message["recipients"][0]["state"] == "included"
    }));
    assert_eq!(svc.get(&format!("{url}/messages"))?, history);
    let landed = svc.post(&url, &json!({"kind":"land","candidate":candidate["id"]}))?;
    assert!(
        landed["worker_folder"].is_null(),
        "{}",
        landed["worker_cleanup_error"]
    );
    assert!(!folder.exists());
    assert_eq!(git(&project, &["rev-parse", "HEAD"])?, candidate["commit"]);
    Ok(())
}
#[test]
fn restart_recovers_workers_and_repairs_failed_candidate() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    // A launcher inside a Git hook can carry absolute paths to the developer
    // checkout. The fixture worker must stage and commit in its own clone.
    let mut svc = Service::with_env(
        tmp.path(),
        [
            ("GIT_DIR".into(), project.join(".git")),
            ("GIT_WORK_TREE".into(), project.clone()),
            ("GIT_INDEX_FILE".into(), project.join(".git/index")),
        ]
        .into(),
    )?;
    let url = start(&svc, &project, "Build the fixture", json!({}))?;
    until(TIMEOUT, || {
        let run = svc.get(&url)?;
        let turns = svc
            .state
            .join("runs")
            .join(run["id"].as_str().unwrap())
            .join("turns");
        // The daemon persists dispatch intent before spawning the supervisor.
        // Kill it only after the worker whose recovery we are testing has claimed the turn.
        Ok(rows(&run["turns"])
            .iter()
            .any(|t| {
                t["role"] == "worker"
                    && t["state"] == "running"
                    && turns
                        .join(t["id"].as_str().unwrap())
                        .join("claim")
                        .is_file()
            })
            .then_some(()))
    })?;
    svc.restart(true)?;
    let ready = svc.wait_state(&url, "review")?;
    assert_eq!(
        git(&project, &["rev-parse", "HEAD"])?,
        ready["repo"]["Head"]
    );
    assert_eq!(git(&project, &["status", "--porcelain"])?, "");
    assert_eq!(
        rows(&ready["turns"])
            .iter()
            .filter(|t| t["role"] == "worker")
            .count(),
        4
    );
    let repair = rows(&ready["tasks"])
        .iter()
        .find(|t| t["repair_base"].is_string())
        .context("repair milestone")?;
    let original = item(&ready["candidates"], "commit", &repair["repair_base"])?;
    assert!(!original["detail"].as_str().unwrap_or_default().is_empty());
    assert!(Path::new(original["log"].as_str().context("original log")?).exists());
    assert!(
        svc.post(
            &url,
            &json!({"kind":"recheck-candidate",
        "candidate":original["id"],"text":"Retry the earlier implementation"})
        )
        .is_err()
    );
    assert_eq!(original["state"], "superseded");
    let c = passing(&ready)?;
    let landed = svc.post(&url, &json!({"kind":"land","candidate":c["id"]}))?;
    assert_eq!(landed["state"], "landed");
    assert_eq!(git(&project, &["rev-parse", "HEAD"])?, c["commit"]);
    assert_eq!(fs::read_to_string(project.join("api.txt"))?, "correct");
    assert!(git(&project, &["log", "--format=%H"])?.lines().count() >= 5);
    Ok(())
}
#[test]
fn preserves_dirty_index_then_rebuilds_when_branch_moves() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let svc = Service::new(tmp.path())?;
    let readme = project.join("README.md");
    let scratch = project.join("scratch.txt");
    fs::write(&readme, "before\n")?;
    git(&project, &["add", "README.md"])?;
    git(&project, &["commit", "-m", "Base"])?;
    fs::write(&readme, "staged\n")?;
    git(&project, &["add", "README.md"])?;
    fs::write(&scratch, "private\n")?;
    let index = git(&project, &["ls-files", "--stage"])?;
    let status = git(&project, &["status", "--porcelain"])?;
    let url = start(
        &svc,
        &project,
        "Add quote export",
        json!({"workers":["writer"]}),
    )?;
    svc.wait_state(&url, "question")?;
    svc.post(&url, &json!({"kind":"coordinator","text":"second"}))?;
    svc.post(&url, &json!({"kind":"answer","text":"private"}))?;
    let ready = svc.wait_state(&url, "review")?;
    assert_eq!(ready["input"]["coordinator"], "second-coordinator");
    assert_eq!(ready["input"]["coordinator_profile"], "second");
    let candidate = passing(&ready)?;
    let land = json!({"kind":"land","candidate":candidate["id"]});
    assert!(
        svc.post(&url, &land)
            .unwrap_err()
            .to_string()
            .contains("local changes")
    );
    assert_eq!(git(&project, &["ls-files", "--stage"])?, index);
    assert_eq!(git(&project, &["status", "--porcelain"])?, status);
    assert_eq!(fs::read_to_string(&scratch)?, "private\n");
    git(
        &project,
        &["commit", "-m", "Land developer work separately"],
    )?;
    fs::remove_file(scratch)?;
    let stale = svc.post(&url, &land)?;
    assert_eq!(stale["state"], "evaluating");
    assert_eq!(stale["candidates"][0]["state"], "stale");
    let ready = svc.wait_state(&url, "review")?;
    let passed = passing(&ready)?;
    assert_ne!(passed["id"], candidate["id"]);
    svc.post(&url, &json!({"kind":"land","candidate":passed["id"]}))?;
    assert_eq!(git(&project, &["rev-parse", "HEAD"])?, passed["commit"]);
    assert_eq!(fs::read_to_string(readme)?, "staged\n");
    Ok(())
}
#[test]
fn coordinator_delegates_within_parent_scope() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Delegate the report",
        json!({"workers":["writer"],"subagents":true,"subagent_limit":1,"delivery":"auto","recipe":{"checks":[[example("fixture-agent")?,"check","docs/report.txt","reviewed both sections"]]}}),
    )?;
    let landed = svc.wait_state(&url, "landed")?;
    let children: Vec<_> = rows(&landed["tasks"])
        .iter()
        .filter(|t| t["parent"] == "report")
        .collect();
    assert_eq!(children.len(), 2);
    assert_eq!(
        rows(&landed["turns"])
            .iter()
            .filter(|t| t["role"] == "worker" && t["task"] == "report")
            .count(),
        2
    );
    for child in children {
        let id = child["id"].as_str().unwrap();
        assert_eq!(child["paths"], json!(["docs"]));
        assert_eq!(
            fs::read_to_string(project.join("docs").join(format!("{id}.txt")))?,
            id
        );
    }
    Ok(())
}
#[test]
fn finished_run_keeps_agents_and_transcripts_after_restart() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let mut svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Delegate the report. Native agent log fixture",
        json!({"workers":["writer"],"delivery":"auto","recipe":{"checks":[[example("fixture-agent")?,"check","docs/report.txt","reviewed both sections"]]}}),
    )?;
    let landed = svc.wait_state(&url, "landed")?;
    let turn = rows(&landed["turns"])
        .iter()
        .find(|turn| turn["task"] == "report")
        .and_then(|turn| turn["id"].as_str())
        .context("first report turn")?;
    let endpoint = format!("{url}/turns/{turn}/log");
    let agents = svc.get(&format!("{url}/agents"))?;
    assert_eq!(rows(&agents).len(), 3);
    let review = item(&agents, "id", &json!("review"))?;
    assert_eq!(review["parent"], "research");
    assert_eq!(review["state"], "received");
    assert_eq!(review["transcript"], true);
    assert_eq!(
        item(&agents, "id", &json!("summary-only"))?["transcript"],
        false
    );

    let saved = svc.get(&format!("{endpoint}?child=review&view=raw"))?;
    assert_eq!(saved["reasoning_tokens"], 37);
    assert!(saved.to_string().contains("Native review stderr"));
    assert!(!saved.to_string().contains("Native research stdout"));
    let parent = svc.get(&format!("{endpoint}?view=output"))?;
    assert_eq!(parent["reasoning_tokens"], 13);
    assert!(!parent.to_string().contains("Native review stderr"));
    assert!(
        svc.get(&format!("{endpoint}?child=..%2f..%2f&view=raw"))
            .is_err()
    );

    svc.restart(false)?;
    assert_eq!(svc.get(&format!("{url}/agents"))?, agents);
    assert_eq!(
        svc.get(&format!("{endpoint}?child=review&view=raw"))?,
        saved
    );
    Ok(())
}

#[test]
fn recovered_evaluator_rechecks_the_pinned_candidate_without_new_work() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let gate = tmp.path().join("resource-available");
    let svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Compare approaches",
        json!({
            "coordinator":"second","compare":true,"delivery":"review",
            "recipe":{"checks":[["test","-f",gate]]}
        }),
    )?;
    let failed = svc.wait_state(&url, "review")?;
    let candidate = rows(&failed["candidates"])
        .iter()
        .find(|c| c["state"] == "failed")
        .context("failed check")?;
    let id = candidate["id"].as_str().unwrap();
    let turn_count = |r: &Value, role: &str| {
        rows(&r["turns"])
            .iter()
            .filter(|t| t["role"] == role)
            .count()
    };
    fs::write(&gate, "")?;
    svc.post(
        &url,
        &json!({"kind":"recheck-candidate","candidate":id,"text":"Test resource restored"}),
    )?;
    let ready = svc.wait_state(&url, "review")?;
    let retried = rows(&ready["candidates"])
        .iter()
        .find(|c| c["id"] == id)
        .unwrap();
    assert_eq!(retried["state"], "passed", "{retried}");
    assert_eq!(retried["commit"], candidate["commit"]);
    assert_ne!(retried["log"], candidate["log"]);
    assert_eq!(ready["policy"], failed["policy"]);
    assert_eq!(turn_count(&ready, "eval"), turn_count(&failed, "eval") + 1);
    assert_eq!(turn_count(&ready, "worker"), turn_count(&failed, "worker"));
    assert!(
        svc.post(
            &url,
            &json!({"kind":"recheck-candidate","candidate":id,"text":"repeat"})
        )
        .is_err()
    );
    let second = rows(&ready["candidates"])
        .iter()
        .find(|c| c["state"] == "failed")
        .context("other candidate")?;
    let run_id = ready["id"].as_str().unwrap();
    let checked_recipe = tmp.path().join("approved.json");
    fs::write(
        &checked_recipe,
        serde_json::to_vec(&ready["input"]["recipe"])?,
    )?;
    let verify = |sha: &str| -> Result<std::process::Output> {
        Ok(std::process::Command::new(swarm_binary()?)
            .env("SWARM_STATE_DIR", &svc.state)
            .args([
                "verify-on-host",
                run_id,
                "--candidate",
                second["id"].as_str().unwrap(),
                "--commit",
                sha,
                "--recipe",
            ])
            .arg(&checked_recipe)
            .output()?)
    };
    assert!(
        !verify("0000000000000000000000000000000000000000")?
            .status
            .success()
    );
    assert!(
        svc.post(
            &url,
            &json!({"kind":"record-verification","task":"../../untrusted"})
        )
        .is_err()
    );
    assert!(svc.post(&url,&json!({"kind":"record-verification","task":"aaaaaaaaaaaaaaaaaaaaaaaa","checks":[{"exit":0}]})).is_err());
    let output = verify(second["commit"].as_str().unwrap())?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let recorded = svc.wait_state(&url, "review")?;
    let verified = item(&recorded["candidates"], "id", &second["id"])?;
    assert_eq!(verified["state"], "passed");
    assert_eq!(verified["verification_source"], "local-operator");
    let replay = svc.post(
        &url,
        &json!({"kind":"record-verification","task":verified["verification_turn"]}),
    )?;
    assert_eq!(turn_count(&replay, "eval"), turn_count(&recorded, "eval"));
    Ok(())
}

#[test]
fn pinned_host_approval_survives_restart_and_runs_once() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let gate = tmp.path().join("gate");
    let mut svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Verify using the host runner",
        json!({
            "delivery":"auto","workers":["writer"],"recipe":{"checks":[["test","-f",gate]]}
        }),
    )?;
    svc.wait_state(&url, "question")?;
    svc.post(&url, &json!({"kind":"answer","text":"private"}))?;
    let blocked = svc.wait_state(&url, "blocked")?;
    let q = item(&blocked["inbox"], "source", &json!("host-verification"))?;
    let approval = json!({"kind":"approve-host-verification","id":"one-host-run",
        "task":q["id"], "candidate":q["scope"]["candidate"],"scope":q["scope"]});
    assert!(
        svc.post(
            &url,
            &json!({"kind":"answer-inbox", "task":q["id"], "text":"Approve one host run"})
        )
        .is_err()
    );
    let mut stale = approval.clone();
    stale["scope"]["recipe"]["checks"] = json!([["true"]]);
    assert!(svc.post(&url, &stale).is_err());
    svc.restart(true)?;
    fs::write(&gate, "")?;
    svc.post(&url, &approval)?;
    svc.restart(true)?;
    svc.post(&url, &approval)?;
    assert!(svc.post(&url, &stale).is_err());
    let landed = svc.wait_state(&url, "landed")?;
    let turns: Vec<_> = rows(&landed["turns"])
        .iter()
        .filter(|t| t["verification_source"] == "local-operator")
        .collect();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["approval"], q["id"]);
    let c = item(&landed["candidates"], "id", &q["scope"]["candidate"])?;
    assert_eq!(c["state"], "passed");
    assert_eq!(c["verification_turn"], turns[0]["id"]);
    assert_eq!(
        git(&project, &["rev-parse", "HEAD"])?,
        q["scope"]["commit"].as_str().unwrap()
    );
    Ok(())
}

#[test]
fn refused_and_failed_host_requests_leave_no_passing_evidence() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let svc = Service::new(tmp.path())?;
    let project = repo(&tmp.path().join("repo"))?;
    let url = start(
        &svc,
        &project,
        "Compare approaches",
        json!({
            "compare":true, "delivery":"review","recipe":{"checks":[["false"]]}
        }),
    )?;
    let review = svc.wait_state(&url, "review")?;
    for (i, c) in rows(&review["candidates"]).iter().take(2).enumerate() {
        let request = json!({"kind":"request-host-verification", "candidate":c["id"]});
        let run = svc.post(&url, &request)?;
        let q = rows(&run["inbox"]).last().context("missing request")?;
        let approval = json!({"kind":"approve-host-verification","task":q["id"],"candidate":c["id"],"scope":q["scope"]});
        if i == 0 {
            svc.post(
                &url,
                &json!({"kind":"answer-inbox","task":q["id"],"text":"Decline"}),
            )?;
        } else {
            svc.post(&url, &approval)?;
        }
        assert!(svc.post(&url, &approval).is_err());
        let review = svc.wait_state(&url, "review")?;
        let candidate = item(&review["candidates"], "id", &c["id"])?;
        assert_eq!(candidate["state"], "failed");
        let run = svc.post(&url, &request)?;
        assert_eq!(rows(&run["inbox"]).len(), rows(&review["inbox"]).len());
        assert_eq!(
            rows(&run["turns"])
                .iter()
                .filter(|t| t["verification_source"] == "local-operator")
                .count(),
            i
        );
        if i == 1 {
            assert_eq!(candidate["verification_source"], "local-operator");
            assert!(
                svc.post(
                    &url,
                    &json!({"kind":"record-verification","task":candidate["verification_turn"]})
                )
                .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn token_budget_pauses_before_workers_and_only_passing_alternative_lands() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("repo"))?;
    let svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Compare approaches",
        json!({"coordinator":"second","token_target":5}),
    )?;
    let paused = svc.wait_state(&url, "budget")?;
    assert!(rows(&paused["turns"]).iter().all(|t| t["role"] != "worker"));
    svc.post(&url, &json!({"kind":"resume","tokens":0}))?;
    let ready = svc.wait_state(&url, "review")?;
    assert_eq!(rows(&ready["candidates"]).len(), 2);
    for c in rows(&ready["candidates"]) {
        assert_eq!(rows(&c["tasks"]).len(), 1);
        assert!(c["commit"].as_str().is_some_and(|s| !s.is_empty()));
    }
    let bad = item(&ready["candidates"], "state", &json!("failed"))?;
    assert!(
        svc.post(&url, &json!({"kind":"land","candidate":bad["id"]}))
            .is_err()
    );
    svc.post(
        &url,
        &json!({"kind":"land","candidate":passing(&ready)?["id"]}),
    )?;
    assert_eq!(fs::read_to_string(project.join("result.txt"))?, "correct");
    Ok(())
}

#[test]
fn coordinator_revises_checks_and_rechecks_before_auto_landing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("revision"))?;
    let svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Strengthen the acceptance checks",
        json!({"workers":["writer"],"delivery":"auto","recipe":{"checks":[["true"]]}}),
    )?;
    svc.wait_state(&url, "question")?;
    svc.post(&url, &json!({"kind":"answer","text":"private"}))?;
    let landed = svc.wait_state(&url, "landed")?;
    assert_eq!(landed["policy"], 2);
    assert_eq!(landed["selection"]["policy"], 2);
    let case = &landed["input"]["recipe"]["cases"][0];
    assert_eq!(case["revision"], 1);
    assert_eq!(case["expected"], "Export contains open quotes.");
    assert!(case["digest"].is_string());
    assert_eq!(landed["input"]["recipe"]["checks"][0], json!(["true"]));
    assert_eq!(
        landed["input"]["recipe"]["checks"][1],
        json!([
            example("fixture-agent")?,
            "check",
            "export.txt",
            "open quotes"
        ])
    );
    assert_eq!(
        rows(&landed["turns"])
            .iter()
            .filter(|t| t["role"] == "eval")
            .count(),
        2
    );
    assert_eq!(
        fs::read_to_string(project.join("export.txt"))?,
        "open quotes"
    );
    Ok(())
}

#[test]
fn coordinator_recovers_blocked_workers_without_operator_input() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("recovery"))?;
    let svc = Service::new(tmp.path())?;
    let url = start(
        &svc,
        &project,
        "Recover two failed milestones automatically",
        json!({"delivery":"review"}),
    )?;
    let run = svc.wait_state(&url, "review")?;
    let task = |id: &str| item(&run["tasks"], "id", &json!(id));
    assert_eq!(task("retry-work")?["automatic_retries"], 1);
    assert_eq!(task("bad-base")?["state"], "superseded");
    assert_eq!(
        task("bad-base")?["failed_receipt"]["commit"],
        task("bad-base")?["base"]
    );
    assert!(
        task("bad-base")?["previous_failure"]
            .as_str()
            .unwrap()
            .contains("descendant of its assigned base")
    );
    assert_eq!(task("bad-base")?["superseded_by"], "replacement");
    assert_eq!(task("final-check")?["depends"], json!(["replacement"]));
    for id in ["retry-work", "replacement", "final-check"] {
        assert_eq!(task(id)?["state"], "committed");
    }
    let page = svc.get(&format!("{url}/activity?milestone=retry-work"))?;
    let activity = rows(&page["items"]);
    let failures = svc.get(&format!(
        "{url}/activity?role=recovery&milestone=retry-work&q=rebuild"
    ))?;
    assert_eq!(failures["total"], 1);
    let report = item(&run["failure_log"], "id", &failures["items"][0]["id"])?;
    assert_eq!(report["state"], "reviewed");
    assert_eq!(report["evidence"]["worker"], "writer");
    assert!(report["source"].is_string() && report["review_turn"].is_string());
    assert_eq!(activity.iter().filter(|r| r["role"] == "worker").count(), 2);
    assert!(activity.iter().any(|r| r["role"] == "observe"));
    assert!(activity.iter().any(|r| r["role"] == "eval"));
    Ok(())
}

#[test]
#[ignore = "runs against the extracted release archive"]
fn packaged_guides_resolve_local_and_source_links() -> Result<()> {
    let guide = fs::read_to_string("docs/agent-adapters.md")?;
    let source_link = format!(
        "](https://github.com/mrdavey/pantheon-local/blob/v{}/src/adapter.rs)",
        env!("CARGO_PKG_VERSION")
    );
    assert!(guide.contains(&source_link));
    assert!(guide.contains("](../examples/profiles.json)"));
    assert!(Path::new("examples/profiles.json").is_file());
    let start = fs::read_to_string("START-HERE.md")?;
    assert!(start.contains("](README.md#build-from-source)"));
    assert!(start.contains("](docs/model-routing.md)"));
    assert!(Path::new("docs/model-routing.md").is_file());
    Ok(())
}
