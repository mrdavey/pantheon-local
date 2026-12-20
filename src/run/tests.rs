use super::*;
fn fixture() -> Result<(tempfile::TempDir, Engine)> {
    let dir = tempfile::tempdir()?;
    let e = Engine {
        dir: dir.path().to_owned(),
        store: Store::open(dir.path())?,
    };
    Ok((dir, e))
}

fn save_worker_receipts(engine: &Engine, mut run: Value, tokens: [i64; 2]) -> Result<()> {
    run["tasks"] = json!([{"id":"a","state":"running"},{"id":"b","state":"running"}]);
    run["turns"] = json!([
        {"id":"first","role":"worker","task":"a","state":"running"},
        {"id":"second","role":"worker","task":"b","state":"running"}
    ]);
    for (id, tokens) in ["first", "second"].into_iter().zip(tokens) {
        let dir = engine.jobdir(&run, id);
        fs::create_dir_all(&dir)?;
        let result =
            json!({"tokens":tokens,"text":r#"{"status":"blocked","message":"Needs review"}"#});
        supervisor::write_json(&dir.join("result.json"), &result)?;
    }
    engine.store.save(&mut run, "started", &[])
}

#[test]
fn failed_second_receipt_retries_from_the_last_committed_turn() -> Result<()> {
    let (dir, engine) = fixture()?;
    save_worker_receipts(
        &engine,
        json!({"id":"batch","state":"working","tokens":0}),
        [5, 7],
    )?;
    let db = rusqlite::Connection::open(dir.path().join("swarm.sqlite"))?;
    db.execute_batch(
        "CREATE TRIGGER reject_second BEFORE INSERT ON events
        WHEN NEW.kind='received' AND json_extract(NEW.body, '$.tokens')=12
        BEGIN SELECT RAISE(ABORT,'receipt write failed'); END;",
    )?;
    engine.tick()?;
    let saved = engine.store.get("batch")?;
    assert_eq!(saved["state"], "blocked");
    assert_eq!(saved["turns"][0]["state"], "received");
    assert_eq!(saved["turns"][1]["state"], "running");
    assert_eq!(saved["tasks"][1]["state"], "running");
    assert_eq!(saved["tokens"], 5);
    db.execute_batch("DROP TRIGGER reject_second")?;
    engine.tick()?;
    let retried = engine.store.get("batch")?;
    assert_eq!(retried["turns"][1]["state"], "received");
    assert_eq!(retried["tokens"], 12);
    Ok(())
}

#[test]
fn invalid_usage_cannot_reopen_a_spent_token_budget() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let run = json!({"id":"spent","state":"working","tokens":10,"input":{"token_target":10}});
    save_worker_receipts(&engine, run, [-10, 0])?;
    engine.tick()?;
    let saved = engine.store.get("spent")?;
    assert_eq!(saved["tokens"], 10);
    assert_eq!(saved["state"], "budget");
    assert_eq!(saved["unknown_turns"], 1);
    assert!(saved["turns"][0]["settled_tokens"].is_null());
    assert_eq!(saved["turns"][1]["settled_tokens"], 0);
    Ok(())
}

#[test]
fn malformed_evaluator_receipts_cannot_qualify_a_candidate() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"eval","input":{"recipe":{"checks":[["true"]]}},
        "candidates":[{"id":"patch","state":"evaluating"}]});
    let turn = json!({"id":"check","task":"patch","role":"eval"});
    for result in [
        Value::Null,
        json!({"error":true}),
        json!({"error":null}),
        json!({"error":""}),
        json!({"status":"failed"}),
    ] {
        engine.eval_result(&mut run, &turn, &result)?;
        assert_eq!(run["candidates"][0]["state"], "failed");
        assert!(!comparison::eligible(&Value::Null, &run["candidates"][0]));
    }
    engine.eval_result(&mut run, &turn, &json!({}))?;
    assert!(comparison::eligible(&Value::Null, &run["candidates"][0]));
    Ok(())
}

#[test]
fn rename_persists_without_restarting_work_or_overwriting_the_brief() -> Result<()> {
    let (dir, engine) = fixture()?;
    for state in ["planning", "working", "stopped", "landed"] {
        let mut run = json!({"id":state, "project":"test-project", "state":state, "input":{"prompt":"Original brief"}});
        engine.store.save(&mut run, "created", &[])?;
        let rename = json!({"id":"rename-once","kind":"rename","text":"  Release   [候補]  "});
        let mut saved = engine.command(state, rename.clone())?;
        assert_eq!(saved["state"], state);
        assert_eq!(saved["title"], "Release [候補]");
        assert_eq!(saved["input"]["prompt"], "Original brief");
        record_title(&mut saved, &json!({"title":"Planner title"}));
        assert_eq!(saved["title"], "Release [候補]");
        assert_eq!(
            engine.command(state, rename)?["revision"],
            saved["revision"]
        );
        for name in [String::from("  "), "界".repeat(81)] {
            assert!(
                engine
                    .command(state, json!({"kind":"rename","text":name}))
                    .is_err()
            );
        }
    }
    let history = engine.store.project_history("test-project", 0)?;
    assert_eq!(history.len(), 4);
    assert!(
        history
            .iter()
            .all(|r| r["title"] == "Release [候補]" && r["title_edited"] == true)
    );
    drop(engine);
    assert_eq!(
        Store::open(dir.path())?.get("landed")?["title"],
        "Release [候補]"
    );
    Ok(())
}

#[test]
fn historical_failures_are_indexed_once_without_waking_a_landed_run() -> Result<()> {
    let (dir, engine) = fixture()?;
    let mut r = json!({"id":"legacy","state":"landed","tasks":[{"id":"verify","state":"superseded","previous_failure":"incorrect base","superseded_by":"recheck"}],
        "turns":[{"id":"worker-log","role":"worker","task":"verify","finished":100}]});
    engine.store.save(&mut r, "landed", &[])?;
    drop(engine);
    for _ in 0..2 {
        let db = Store::open(dir.path())?;
        let saved = db.get("legacy")?;
        let items = a(&saved["failure_log"]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["started"], 100);
        assert_eq!(items[0]["decision"], "Superseded by recheck.");
        assert_eq!(saved["revision"], 2);
        assert!(db.scheduled_runs()?.is_empty());
    }
    Ok(())
}
#[test]
fn coordinator_can_identify_and_log_an_issue_in_an_ordinary_handoff() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut r = json!({"state":"working","project":"project","input":{"workers":["writer"]},"tasks":[{"id":"export","state":"committed"}]});
    observe(
        &mut r,
        "worker-completed",
        "export",
        "Export is complete but large input is slow.",
    );
    let event = r["observations"][0]["id"].clone();
    let actions = json!({"actions":[{"id":"diagnose","kind":"assess_failure","ref":event,"text":"The large-input check found repeated parsing."},
        {"id":"schedule","kind":"delegate","tasks":[{"id":"optimize","worker":"writer","goal":"Avoid repeated parsing and verify unchanged results","depends":["export"]}]}]});
    experiment::finish_observation(
        &mut r,
        &json!({"task":event,"id":"review"}),
        &json!({"text":actions.to_string()}),
    )?;
    assert_eq!(r["failure_log"][0]["state"], "reviewed");
    assert_eq!(r["tasks"][1]["id"], "optimize");
    assert!(s(&r["failure_log"][0], "decision").contains("optimize"));
    assert!(a(&r["observations"]).is_empty());
    let page = crate::activity::page(&r, dir.path(), "role=recovery&milestone=export&q=parsing")?;
    assert_eq!(page["total"], 1);
    Ok(())
}

#[test]
fn failed_checks_supply_diagnostics_but_holdback_output_stays_private() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let job = dir.path().join("turns/check");
    std::fs::create_dir_all(&job)?;
    std::fs::write(
        job.join("events.log"),
        "Chromium could not create its profile socket",
    )?;
    let mut r = json!({"id":"run","project":"p","state":"evaluating","turns":[{"id":"check","task":"candidate","role":"eval","state":"received"}],"candidates":[{"id":"candidate","tasks":["worker"],"state":"failed","commit":"deadbeef"}]});
    observe(
        &mut r,
        "eval-failed",
        "candidate",
        "Command exited with code 1",
    );
    assert_eq!(r["failure_log"][0]["source"], "check");
    assert_eq!(r["failure_log"][0]["milestones"], json!(["worker"]));
    assert!(experiment::observer_prompt(&r, &[], dir.path()).contains("Chromium could not create"));
    r["input"]["recipe"]["cases"] = json!([{"holdback":true}]);
    assert!(
        !experiment::observer_prompt(&r, &[], dir.path()).contains("Chromium could not create")
    );
    Ok(())
}
#[test]
fn restarting_an_old_run_can_supersede_a_blocker_with_work_already_committed() -> Result<()> {
    let (dir, engine) = fixture()?;
    // A pre-recovery daemon persisted the failed validation, then a later
    // worker completed an equivalent verification milestone on a fresh base.
    let mut legacy = json!({"id":"legacy","project":"project","state":"working","recipe_approved":true,
        "tasks":[{"id":"fix","state":"committed","commit":"abc"},{"id":"verify","depends":["fix"],"state":"blocked","finding":"milestone must commit a descendant of its assigned base"},
            {"id":"recheck","depends":["fix"],"goal":"Verify the combined fixes","finding":"Both checks passed","commit":"def","state":"committed"}]});
    engine.store.save(&mut legacy, "seed", &[])?;
    drop(engine);
    let engine = Engine {
        dir: dir.path().to_owned(),
        store: Store::open(dir.path())?,
    };
    engine.tick()?;
    let mut run = engine.store.get("legacy")?;
    let failure = &run["observations"][0];
    assert_eq!(failure["ref"], "verify");
    assert_eq!(failure["kind"], "worker-blocked");
    let turn = json!({"id":"review","role":"observe","task":failure["id"]});
    let prompt = experiment::observer_prompt(&run, &[], dir.path());
    assert!(
        prompt.contains("Both checks passed") && prompt.contains("descendant of its assigned base")
    );
    let decision = json!({"actions":[{"id":"reuse","kind":"supersede_milestone","ref":"verify","replacement":"recheck","text":"The committed recheck covers both fixes"}]});
    experiment::finish_observation(&mut run, &turn, &json!({"text":decision.to_string()}))?;
    assert_eq!(run["tasks"][1]["superseded_by"], "recheck");
    assert_eq!(run["tasks"][2]["commit"], "def");
    assert_eq!(a(&run["tasks"]).len(), 3);
    assert!(committed(&run));
    assert!(a(&run["observations"]).is_empty());
    assert!(a(&run["inbox"]).is_empty());
    Ok(())
}
#[test]
fn operator_can_resolve_a_blocked_review_with_a_committed_replacement() -> Result<()> {
    let (_dir, e) = fixture()?;
    let mut r = json!({"id":"run","state":"working","project":"test","tasks":[{"id":"failed","state":"blocked","finding":"bad base"},{"id":"replacement","state":"pending"},{"id":"downstream","state":"pending","depends":["failed"]}]});
    e.save(&mut r, "seed")?;
    let action = json!({"kind":"supersede-milestone","task":"failed","replacement":"replacement","text":"Verified equivalent work","id":"accept"});
    assert!(e.command("run", action.clone()).is_err());
    r["tasks"][1]["state"] = json!("committed");
    r["tasks"][1]["commit"] = json!("accepted-commit");
    r["observer_error"] = json!("previous decision failed");
    e.save(&mut r, "committed")?;
    let saved = e.command("run", action.clone())?;
    assert_eq!(saved["tasks"][0]["superseded_by"], "replacement");
    assert_eq!(saved["tasks"][2]["depends"], json!(["replacement"]));
    assert!(a(&saved["observations"]).is_empty());
    assert_eq!(saved["observer_error"], "");
    let mut wrong = action.clone();
    wrong["replacement"] = json!("downstream");
    for legacy in [false, true] {
        let mut saved = e.store.get("run")?;
        if legacy {
            // Receipt written before the digest included the replacement.
            saved["commands"]["accept"] =
                json!("3eb189fcdebb6e47246bca8daa844bd5a4d42cc214cce11aaa39f7dcbbb4110a");
            e.save(&mut saved, "legacy-receipt")?;
        }
        assert_eq!(saved, e.command("run", action.clone())?);
        assert!(e.command("run", wrong.clone()).is_err());
    }
    Ok(())
}
#[test]
fn chat_retries_keep_the_original_activity_reference() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run =
        json!({"id":"history","state":"working","turns":[{"id":"first"},{"id":"second"}]});
    engine.save(&mut run, "seed")?;
    let command = json!({"kind":"chat","id":"chat1","text":"Explain this","turn":"first"});
    let mut saved = engine.command("history", command.clone())?;
    for legacy in [false, true] {
        if legacy {
            saved["commands"]["chat1"] =
                json!("9ce9b14e4e73fb8abd329330e451289059de210e13369cf178dc153844042080");
            engine.save(&mut saved, "legacy-receipt")?;
        }
        assert_eq!(engine.command("history", command.clone())?, saved);
        for turn in ["second", ""] {
            let mut other = command.clone();
            other["turn"] = json!(turn);
            assert!(engine.command("history", other).is_err());
        }
        assert_eq!(engine.store.get("history")?, saved);
    }
    saved["conversation"][0]
        .as_object_mut()
        .unwrap()
        .remove("request_id");
    let mut milestone = saved["conversation"][0].clone();
    milestone["id"] = json!("milestone-message");
    milestone["context"] = json!({"kind":"milestone","id":"task"});
    push(&mut saved["conversation"], milestone);
    engine.save(&mut saved, "older-chat")?;
    assert_eq!(engine.command("history", command.clone())?, saved);
    let mut ambiguous = saved["conversation"][0].clone();
    ambiguous["id"] = json!("another-message");
    ambiguous["context"]["id"] = json!("second");
    push(&mut saved["conversation"], ambiguous);
    engine.save(&mut saved, "ambiguous-history")?;
    assert!(engine.command("history", command).is_err());
    assert_eq!(engine.store.get("history")?, saved);
    Ok(())
}
#[cfg(target_os = "macos")]
#[test]
fn browser_runner_guidance_reaches_workers_and_coordinators() -> Result<()> {
    let (dir, engine) = fixture()?;
    let run = json!({"id":"browser-guidance"});
    for role in ["worker", "observe", "chat"] {
        let context = engine.turn_context(&run, None, role, dir.path())?;
        let guidance = s(&context, "browser_checks");
        assert!(guidance.contains("delegated browser testers"));
        assert!(guidance.contains("compatible runner"));
    }
    Ok(())
}

#[test]
fn worker_context_only_shares_approved_checks_and_current_peers() {
    let mut r = json!({"answer":"private quotes","recipe_approved":true,"input":{"recipe":{"checks":[["check-contract"]],"rubric":"readable","rule":{"objective":"latency"},"cases":[{"holdback":true,"driver":"/secret","expected":"hidden"}]}},"tasks":[{"id":"self","variant":"first","state":"running"},{"id":"peer","variant":"first","state":"pending"},{"id":"other","variant":"second","state":"running"},{"id":"finished","variant":"first","state":"committed"}]});
    let c = context(&r, Some(&r["tasks"][0]));
    assert_eq!(c["checks"][0][0], "check-contract");
    assert_eq!(c["planning_decisions"][0]["answer"], "private quotes");
    assert_eq!(c["review_criteria"], "readable");
    assert_eq!(c["selection_rule"]["objective"], "latency");
    assert_eq!(a(&c["peer_milestones"]).len(), 1);
    assert_eq!(c["peer_milestones"][0]["id"], "peer");
    assert!(!c.to_string().contains("secret"));
    assert!(!c.to_string().contains("hidden"));
    r["recipe_approved"] = json!(false);
    assert!(context(&r, None)["checks"].is_null());
}
#[test]
fn rejects_dependency_cycles_cross_variant_and_service_owned_fields() {
    let workers = json!(["x"]);
    let mut tasks = vec![
        json!({"id":"a","worker":"x","goal":"A","depends":["b"]}),
        json!({"id":"b","worker":"x","goal":"B"}),
    ];
    assert!(validate_tasks(&tasks, &[], &workers).is_ok());
    tasks[1]["depends"] = json!(["a"]);
    assert!(validate_tasks(&tasks, &[], &workers).is_err());
    tasks[1]["depends"] = json!([]);
    tasks[1]["variant"] = json!("fast");
    assert!(validate_tasks(&tasks, &[], &workers).is_err());
    tasks[0]["variant"] = json!("fast");
    tasks[0]["workspace"] = json!("/tmp");
    assert!(validate_tasks(&tasks, &[], &workers).is_err());
    tasks[0]["workspace"] = Value::Null;
    tasks[1]["paths"] = json!(["../outside"]);
    assert!(validate_tasks(&tasks, &[], &workers).is_err())
}
#[test]
fn stop_resume_preserves_in_flight_phase_and_requeues_cancelled_evaluations() -> Result<()> {
    let (_dir, e) = fixture()?;
    for phase in [
        "question",
        "checks",
        "review",
        "repairing",
        "evaluating",
        "working",
    ] {
        let mut r = json!({"id":phase,"state":phase,"candidate":[],"recipe_approved":true,"tasks":[{"id":"done","state":"committed"}]});
        if phase == "evaluating" {
            r["candidates"] = json!([{"id":"passed","state":"passed"},{"id":"cancelled","state":"cancelled","base":"original","tasks":["done"]}]);
        }
        e.save(&mut r, "seed")?;
        for _ in 0..2 {
            e.command(phase, json!({"kind":"stop"}))?;
        }
        let got = e.command(phase, json!({"kind":"resume"}))?;
        assert_eq!(got["state"], phase);
        if phase == "evaluating" {
            assert_eq!(got["candidates"][0]["state"], "passed");
            assert_eq!(got["candidates"][1]["state"], "superseded");
            assert_eq!(got["candidates"][2]["state"], "queued");
            assert_eq!(got["candidates"][2]["base"], "original");
            assert_ne!(got["candidates"][2]["id"], "cancelled");
        }
    }
    Ok(())
}
#[test]
fn paused_plan_accepts_answer_before_resuming() -> Result<()> {
    let (_dir, e) = fixture()?;
    let mut r = json!({"id":"team","state":"question","question":"Which format?","inbox":[{"id":"q","source":"plan","state":"open"}]});
    e.save(&mut r, "seed")?;
    e.command("team", json!({"kind":"stop"}))?;
    let paused = e.command(
        "team",
        json!({"kind":"answer-inbox","task":"q","text":"CSV"}),
    )?;
    assert_eq!(paused["state"], "stopped");
    assert_eq!(paused["inbox"][0]["state"], "answered");
    let resumed = e.command("team", json!({"kind":"resume"}))?;
    assert_eq!(resumed["state"], "planning");
    assert_eq!(resumed["answer"], "CSV");
    Ok(())
}
#[test]
fn accepted_proposal_keeps_original_checks_and_repair_dependency() -> Result<()> {
    let (_dir, e) = fixture()?;
    let mut r = json!({"id":"chat","state":"review","input":{"workers":["writer"],"recipe":{"checks":[["original"]]}},"tasks":[{"id":"base","state":"committed","worker":"writer"},{"id":"repair","state":"committed","worker":"writer","repair_base":"abc"}],"candidates":[{"id":"old","state":"passed"}],"conversation":[{"id":"u","state":"running"}]});
    let reply = json!({"reply":"Add a follow-up","title":"Quote export","tasks":[{"id":"next","goal":"Write a check","worker":"writer","depends":["base"]}],"checks":[["added"]]});
    e.finish_chat(&mut r, "u", &json!({"text":reply.to_string()}));
    let id = s(&r["conversation"][1], "id").to_owned();
    assert_eq!(r["conversation"][1]["proposal_state"], "pending");
    assert_eq!(r["title"], "Quote export");
    e.save(&mut r, "seed")?;
    let action = json!({"kind":"accept-proposal","task":id});
    let got = e.command("chat", action.clone())?;
    assert_eq!(got["state"], "working");
    assert_eq!(got["tasks"][2]["depends"], json!(["base", "repair"]));
    assert_eq!(got["candidates"][0]["state"], "superseded");
    assert_eq!(
        got["input"]["recipe"]["checks"],
        json!([["original"], ["added"]])
    );
    assert!(e.command("chat", action).is_err());
    Ok(())
}
#[test]
fn chat_failure_releases_pending_message_without_stopping_work() -> Result<()> {
    let (_dir, e) = fixture()?;
    let mut r = json!({"id":"chat","state":"working"});
    e.save(&mut r, "seed")?;
    let action = json!({"kind":"chat","text":"Why?"});
    e.command("chat", action.clone())?;
    let followup = json!({"kind":"chat","id":"followup","text":"One more question"});
    e.command("chat", followup.clone())?;
    let mut r = e.command("chat", followup)?;
    assert_eq!(a(&r["conversation"]).len(), 2);
    let id = s(&r["conversation"][0], "id").to_owned();
    e.finish_chat(&mut r, &id, &json!({"error":"connection failed"}));
    e.save(&mut r, "received")?;
    assert_eq!(r["state"], "working");
    assert_eq!(r["conversation"][0]["state"], "failed");
    assert_eq!(e.store.get("chat")?["conversation"][1]["state"], "queued");
    assert!(e.command("chat", action).is_ok());
    Ok(())
}
#[test]
fn active_codex_chat_reconciles_multiple_inputs_and_preserves_fifo_on_rejection() -> Result<()> {
    use crate::chat_steer::{OFFER, read, record};
    let (_temp, engine) = fixture()?;
    let turn = json!({"id":"chat-turn","generation":1,"role":"chat","state":"running","agent":"codex","task":"parent"});
    let mut r = json!({"id":"chat","state":"working","generation":1,"profiles":{"codex":{"kind":"codex"}},
        "conversation":[{"id":"parent","role":"user","state":"running"}],"turns":[turn]});
    engine.save(&mut r, "seed")?;
    let dir = engine.jobdir(&r, "chat-turn");
    fs::create_dir_all(&dir)?;
    for text in ["First", "Second", "Third", "Fourth"] {
        r = engine.command("chat", json!({"kind":"chat","text":text}))?;
    }
    let ids: Vec<_> = a(&r["conversation"])[1..]
        .iter()
        .map(|m| s(m, "id").to_owned())
        .collect();
    engine.sync_chat_input(&mut r, &turn, &dir, false)?;
    assert_eq!(read(&dir, OFFER)?.unwrap()["id"], ids[0]);
    record(&dir, &ids[0], "accepted", "session", "native")?;
    r = engine.store.get("chat")?;
    engine.sync_chat_input(&mut r, &turn, &dir, false)?;
    assert_eq!(r["conversation"][1]["state"], "steered");
    assert_eq!(read(&dir, OFFER)?.unwrap()["id"], ids[1]);
    record(&dir, &ids[1], "uncertain", "session", "native")?;
    engine.sync_chat_input(&mut r, &turn, &dir, false)?;
    assert_eq!(r["conversation"][2]["state"], "failed");
    assert_eq!(read(&dir, OFFER)?.unwrap()["id"], ids[2]);
    record(&dir, &ids[2], "rejected", "session", "native")?;
    engine.sync_chat_input(&mut r, &turn, &dir, false)?;
    assert_eq!(r["conversation"][3]["state"], "queued");
    assert!(r["conversation"][3]["steer_turn"].is_null());
    assert_eq!(read(&dir, OFFER)?.unwrap()["id"], ids[2]);
    assert_eq!(r["conversation"][4]["state"], "queued");
    Ok(())
}
#[test]
fn developer_answer_resumes_waiting_worker_and_updates_active_workers() {
    let mut r = json!({"inbox":[{"id":"q","state":"open","text":"Which format?","tasks":["api","docs"],"blocking":true}],"tasks":[{"id":"api","state":"question"},{"id":"docs","state":"running"},{"id":"other","state":"running"}]});
    assert!(held(&r, "api"));
    record_answer(&mut r, 0, "CSV");
    assert_eq!(r["tasks"][0]["state"], "pending");
    assert_eq!(r["tasks"][0]["reply"], "CSV");
    assert_eq!(
        r["tasks"][1]["notes"][0],
        "Developer answered Which format? — CSV"
    );
    assert!(r["tasks"][2]["notes"].is_null());
    assert!(!held(&r, "api"))
}
#[test]
fn scheduler_fences_unknown_phase_across_repeated_ticks() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"future","state":"future-phase","landing":"pending","conversation":[{"id":"q","state":"queued"}],"turns":[]});
    engine.save(&mut run, "seed")?;
    engine.tick()?;
    let fenced = engine.store.get("future")?;
    assert_eq!(fenced["state"], "future-phase");
    assert_eq!(fenced["landing"], "pending");
    assert!(s(&fenced, "detail").contains("unsupported run phase"));
    engine.tick()?;
    assert_eq!(engine.store.get("future")?, fenced);
    Ok(())
}
#[test]
fn scheduler_releases_independent_workers_and_respects_dependencies() {
    let mut run = json!({"task_start":1,"tasks":[
        {"id":"old","state":"committed"},{"id":"a","state":"pending","depends":["old"]},
        {"id":"b","state":"pending"},{"id":"c","state":"pending"},{"id":"d","state":"pending"},
        {"id":"parent","state":"pending"},{"id":"child","state":"pending","parent":"parent","depends":["a"]},
        {"id":"held","state":"pending"}
    ],"inbox":[{"state":"open","blocking":true,"tasks":["held"]}]});
    assert_eq!(scheduler::ready_workers(&run), [1, 2, 3, 4]);
    run["tasks"][1]["state"] = json!("committed");
    assert_eq!(scheduler::ready_workers(&run), [2, 3, 4, 6]);
    run["tasks"][6]["state"] = json!("committed");
    assert_eq!(scheduler::ready_workers(&run), [2, 3, 4, 5]);
}
#[test]
fn invalid_release_authority_never_initializes_project() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let profile = json!({"worker":{"kind":"custom","executable":std::env::current_exe()?}});
    let input = json!({
        "path":project.path(), "prompt":"Implement a change", "coordinator":"worker",
        "workers":["worker"], "delivery":"deploy", "destination":"missing"
    });
    assert!(engine.start(input, profile).is_err());
    assert!(!project.path().join(".git").exists());
    assert!(engine.store.list()?.is_empty());
    Ok(())
}

#[test]
fn follow_up_changes_only_affect_the_current_round_and_suite() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({
        "id":"follow-up","state":"review","round":2,"policy":2,"task_start":1,
        "input":{"workers":["writer"]},
        "tasks":[{"id":"prior-repair","worker":"writer","state":"committed","repair_base":"old"}],
        "candidates":[
            {"id":"previous-round","state":"passed","round":1,"policy":2},
            {"id":"previous-suite","state":"passed","round":2,"policy":1},
            {"id":"current","state":"passed","round":2,"policy":2},
            {"id":"no-evidence","state":"inconclusive","round":2,"policy":2}
        ],
        "conversation":[{"id":"proposal","proposal_state":"pending","tasks":[
            {"id":"docs","worker":"writer","goal":"Document this round"}
        ]}]
    });
    engine.save(&mut run, "seed")?;
    for candidate in ["previous-round", "previous-suite"] {
        assert!(
            engine
                .command(
                    "follow-up",
                    json!({"kind":"change","candidate":candidate,"text":"Update it"})
                )
                .is_err()
        );
    }
    let revised = engine.command(
        "follow-up",
        json!({"kind":"change","candidate":"current","text":"Update it"}),
    )?;
    assert_eq!(revised["repair_id"], "current");
    assert_eq!(a(&revised["candidates"])[..2], a(&run["candidates"])[..2]);
    run["state"] = json!("review");
    engine.save(&mut run, "seed proposal")?;
    let extended = engine.command(
        "follow-up",
        json!({"kind":"accept-proposal","task":"proposal"}),
    )?;
    assert!(a(&extended["tasks"][1]["depends"]).is_empty());
    assert_eq!(a(&extended["candidates"])[..2], a(&run["candidates"])[..2]);
    assert_eq!(extended["candidates"][2]["state"], "superseded");
    assert_eq!(extended["candidates"][3]["state"], "superseded");
    Ok(())
}

#[test]
fn later_round_can_repair_and_resume_at_its_token_target() -> Result<()> {
    let (dir, engine) = fixture()?;
    let mut run = json!({"id":"repair","state":"evaluating","round":2,"policy":1,"task_start":1,
        "recipe_approved":true,"input":{"token_target":5},"tokens":5,
        "tasks":[{"id":"old","repair_base":"earlier-failure","state":"committed"},{"id":"current","state":"committed"}],
        "candidates":[{"id":"failed","state":"failed","commit":"this-failure","round":2,"policy":1}]
    });
    engine.save(&mut run, "seed")?;
    engine.tick()?;
    assert_eq!(engine.store.get("repair")?["state"], "repairing");
    engine.tick()?;
    assert_eq!(engine.store.get("repair")?["state"], "budget");
    engine.command("repair", json!({"kind":"stop"}))?;
    drop(engine);
    let engine = Engine {
        dir: dir.path().into(),
        store: Store::open(dir.path())?,
    };
    let resumed = engine.command("repair", json!({"kind":"resume","tokens":10}))?;
    assert_eq!(resumed["state"], "repairing");
    assert_eq!(resumed["repair_id"], "failed");
    Ok(())
}

#[test]
fn suite_revision_approved_while_paused_is_evaluated_after_resume() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"paused","state":"review","policy":1,"round":1,
        "recipe_approved":true,"input":{"recipe":{"checks":[["original"]]}},
        "repo":{"Head":"base"},"tasks":[{"id":"api","state":"committed"}],
        "candidates":[{"id":"old","state":"passed","round":1,"policy":1}]
    });
    engine.save(&mut run, "seed")?;
    engine.command("paused", json!({"kind":"stop"}))?;
    let updated = engine.command(
        "paused",
        json!({"kind":"update-suite","recipe":{"checks":[["updated"]]}}),
    )?;
    assert_eq!(updated["state"], "stopped");
    let resumed = engine.command("paused", json!({"kind":"resume"}))?;
    assert_eq!(resumed["state"], "evaluating");
    assert_eq!(resumed["candidates"][1]["policy"], 2);
    assert_eq!(resumed["candidates"][1]["state"], "queued");
    Ok(())
}

#[test]
fn incomplete_handoffs_resume_the_session_and_stop_after_two_retries() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"tasks":[{"id":"store","state":"running"}]});
    let turn = json!({"task":"store"});
    let progress = json!({"session":"storage-session","text":"Waiting for a review."});
    for expected in 1..=2 {
        engine.accept_worker(&mut run, &turn, &progress)?;
        let task = &run["tasks"][0];
        assert_eq!(task["session"], "storage-session");
        assert_eq!(task["state"], "pending");
        assert_eq!(task["handoff_retries"], expected);
    }
    let mut completed = run.clone();
    engine.accept_worker(&mut completed, &turn, &json!({
        "session":"storage-session","text":r#"{"status":"blocked","message":"Read-only filesystem"}"#
    }))?;
    assert_eq!(completed["tasks"][0]["state"], "blocked");
    assert_eq!(completed["tasks"][0]["finding"], "Read-only filesystem");
    assert!(completed["tasks"][0].get("handoff_retries").is_none());

    engine.accept_worker(&mut run, &turn, &progress)?;
    assert_eq!(run["tasks"][0]["state"], "blocked");
    assert!(s(&run["tasks"][0], "finding").contains("readable milestone receipt"));
    Ok(())
}

#[test]
fn inbox_dismissal_preserves_decisions_and_retries_surface_new_blockers() -> Result<()> {
    let (_dir, e) = fixture()?;
    let mut run = json!({"id":"issues","state":"working","inbox":[{"id":"q","state":"open","blocking":true}],"tasks":[{"id":"fix","state":"blocked"}]});
    e.save(&mut run, "seed")?;
    for (item, id) in [("question", "q"), ("milestone", "fix")] {
        let dismiss = json!({"kind":"dismiss-issue","text":item,"task":id});
        e.command("issues", dismiss.clone())?;
        e.command(
            "issues",
            json!({"kind":"restore-issue","text":item,"task":id}),
        )?;
        e.command("issues", dismiss)?;
    }
    let run = e.store.get("issues")?;
    assert_eq!(run["inbox"][0]["state"], "open");
    assert_eq!(run["inbox"][0]["blocking"], true);
    assert_eq!(run["inbox"][0]["inbox_dismissed"], true);
    assert_eq!(run["tasks"][0]["state"], "blocked");
    let resumed = e.command("issues", json!({"kind":"resume","task":"fix"}))?;
    assert_eq!(resumed["tasks"][0]["inbox_dismissed"], false);
    assert_eq!(resumed["tasks"][0]["state"], "pending");
    Ok(())
}

fn committed_project(dir: &Path) -> Result<&str> {
    let root = dir.to_str().unwrap();
    project::git(root, &["init", "-b", "main"])?;
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        project::git(root, &["config", key, value])?;
    }
    project::git(root, &["commit", "--allow-empty", "-m", "Base"])?;
    Ok(root)
}

#[test]
fn clean_commit_recovery_requires_a_receipt_after_a_failed_handoff() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let workspace = committed_project(project.path())?;
    let base = project::head(workspace)?;
    let mut run = json!({"id":"retry","state":"working","round":1,
        "tasks":[{"id":"api","state":"running","workspace":workspace,"base":base}]});
    project::clone_repo(workspace, &engine.integration(&run), &base, "integration")?;
    fs::write(project.path().join("api.txt"), "work in progress")?;
    project::git(workspace, &["add", "api.txt"])?;
    project::git(workspace, &["commit", "-m", "Checkpoint"])?;
    let head = project::head(workspace)?;
    let turn = json!({"task":"api","role":"worker"});
    let interrupted = json!({"error":"Worker connection lost"});
    let mut first_attempt = run.clone();
    engine.accept_worker(&mut first_attempt, &turn, &interrupted)?;
    assert_eq!(first_attempt["tasks"][0]["commit"], head);

    let mut incomplete = run.clone();
    engine.accept_worker(
        &mut incomplete,
        &turn,
        &json!({"session":"api","text":"Still checking."}),
    )?;
    assert_eq!(incomplete["tasks"][0]["state"], "pending");
    engine.accept_worker(&mut incomplete, &turn, &interrupted)?;
    assert_eq!(incomplete["tasks"][0]["state"], "blocked");

    let blocked = json!({"status":"blocked","message":"The API tests failed."});
    engine.accept_worker(&mut run, &turn, &json!({"text":blocked.to_string()}))?;
    engine.save(&mut run, "blocked")?;
    let mut resumed = engine.command("retry", json!({"kind":"resume","task":"api"}))?;
    let mut repaired = resumed.clone();
    engine.worker(&mut resumed, 0)?;
    assert_eq!(resumed["tasks"][0]["state"], "running");
    let retry = resumed["turns"][0].clone();
    let mut confirmed = resumed.clone();
    let receipt = json!({"status":"committed","commit":head,"message":"API checks passed."});
    engine.accept_worker(&mut confirmed, &retry, &json!({"text":receipt.to_string()}))?;
    assert_eq!(confirmed["tasks"][0]["commit"], head);
    engine.accept_worker(&mut resumed, &retry, &interrupted)?;
    assert_eq!(resumed["tasks"][0]["state"], "blocked");
    assert!(resumed["tasks"][0]["commit"].is_null());

    fs::write(project.path().join("api.txt"), "reviewed")?;
    project::git(workspace, &["commit", "-am", "Apply manual repair"])?;
    engine.worker(&mut repaired, 0)?;
    assert_eq!(repaired["tasks"][0]["commit"], project::head(workspace)?);
    assert!(a(&repaired["turns"]).is_empty());
    Ok(())
}

#[test]
fn landed_workspace_cleanup_checks_ownership_and_recovers_on_restart() -> Result<()> {
    let (state, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let repo = committed_project(&root)?;
    let selected = root.join("app");
    fs::create_dir(&selected)?;
    let folder = selected.join("Pantheon work old");
    let sibling = selected.join("Pantheon work active");
    fs::create_dir(&sibling)?;
    fs::write(sibling.join(".gitignore"), "*\n")?;
    let mut run = json!({"id":"old","state":"landed","detail":"landed-sha",
        "repo":{"Root":root,"Subdir":"app"},"working_folder":selected,
        "worker_folder":folder,"tasks":[{"id":"job","workspace":folder.join("job")}]});

    // Even an older run with the simple ignore rule must not claim a sibling
    // run, the project itself, or a replacement symlink.
    for wrong in [&sibling, &selected] {
        let mut wrong_path = run.clone();
        wrong_path["worker_folder"] = json!(wrong);
        engine.cleanup_landed_workspace(&mut wrong_path)?;
        assert!(wrong_path["worker_cleanup_error"].is_string());
    }
    std::os::unix::fs::symlink(&sibling, &folder)?;
    engine.cleanup_landed_workspace(&mut run)?;
    assert!(run["worker_cleanup_error"].is_string());
    fs::remove_file(&folder)?;
    fs::create_dir(&folder)?;
    fs::write(folder.join(".gitignore"), "personal folder")?;
    run["worker_cleanup_error"] = Value::Null;
    engine.cleanup_landed_workspace(&mut run)?;
    assert!(run["worker_cleanup_error"].is_string());
    assert!(engine.store.scheduled_runs()?.is_empty());
    fs::write(folder.join(".gitignore"), "*\n")?;
    fs::write(folder.join("tracked.txt"), "mine")?;
    project::git(repo, &["add", "-f", "app/Pantheon work old/tracked.txt"])?;
    run["worker_cleanup_error"] = Value::Null;
    engine.cleanup_landed_workspace(&mut run)?;
    assert!(s(&run, "worker_cleanup_error").contains("project tracks files"));
    project::git(
        repo,
        &[
            "reset",
            "--quiet",
            "HEAD",
            "--",
            "app/Pantheon work old/tracked.txt",
        ],
    )?;
    drop(engine);

    // Reopen as an upgrade would. Only the recorded run folder should be
    // reclaimed, once, after workers have finished.
    fs::create_dir(folder.join("job"))?;
    let engine = Engine {
        dir: state.path().into(),
        store: Store::open(state.path())?,
    };
    let mut saved = engine.store.get("old")?;
    saved["turns"] = json!([{"role":"worker","state":"running"}]);
    engine.cleanup_landed_workspace(&mut saved)?;
    assert!(folder.is_dir());
    engine.tick()?;
    let cleaned = engine.store.get("old")?;
    assert!(
        cleaned["worker_folder"].is_null(),
        "{}",
        cleaned["worker_cleanup_error"]
    );
    assert!(cleaned["tasks"][0]["workspace"].is_null());
    assert_eq!(cleaned["detail"], "landed-sha");
    assert!(!folder.exists() && sibling.is_dir());
    assert!(engine.store.scheduled_runs()?.is_empty());
    Ok(())
}

#[test]
fn missing_landing_target_records_one_error_and_recovers_when_restored() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let root = committed_project(project.path())?;
    let base = project::head(root)?;
    project::git(root, &["commit", "--allow-empty", "-m", "Candidate"])?;
    let commit = project::head(root)?;
    for (id, landing) in [("before", ""), ("after", "first"), ("held", "first")] {
        let target = format!("refs/heads/{id}");
        let mut run = json!({"id":id,"state":"review","landing":landing,"round":1,"policy":1,
            "repo":{"Root":root,"Target":target},"input":{"delivery":"auto"},
            "selection":{"state":"selected","candidate":"first","round":1,"policy":1},
            "candidates":[{"id":"first","state":"passed","base":base,"commit":commit,"round":1,"policy":1}]});
        let selected = project.path().canonicalize()?;
        run["working_folder"] = json!(selected);
        let _ = workspace::create(&mut run, &selected)?.keep();
        if id == "before" {
            project::clone_repo(
                root,
                &engine.integration(&run),
                &commit,
                "swarm-integration",
            )?;
        }
        engine.save(&mut run, "selected")?;
    }
    engine.tick()?;
    let after_first_tick = engine.store.snapshot()?;
    for id in ["before", "after"] {
        assert!(!s(&engine.store.get(id)?, "detail").is_empty());
    }
    engine.tick()?;
    assert_eq!(
        after_first_tick["cursor"],
        engine.store.snapshot()?["cursor"]
    );
    assert_eq!(engine.store.get("after")?["landing"], "first");
    for (branch, head) in [("before", &base), ("after", &commit), ("held", &base)] {
        project::git(root, &["branch", branch, head])?;
    }
    engine.tick()?;
    for id in ["before", "after"] {
        assert_eq!(engine.store.get(id)?["state"], "landed");
        assert_eq!(project::git(root, &["rev-parse", id])?, commit);
        assert!(!project.path().join(format!("Pantheon work {id}")).exists());
    }
    let held = engine.store.get("held")?;
    assert_eq!(held["held"], true);
    assert_eq!(held["state"], "review");
    assert!(Path::new(s(&held, "worker_folder")).is_dir());
    assert_eq!(project::git(root, &["rev-parse", "held"])?, base);
    Ok(())
}

#[test]
fn rejected_start_removes_its_pinned_inputs_without_touching_other_runs() -> Result<()> {
    let (state, engine) = fixture()?;
    let runs = state.path().join("runs");
    fs::create_dir_all(runs.join("existing"))?;
    let project = tempfile::tempdir()?;
    let root = committed_project(project.path())?;
    let profile = json!({"worker":{"kind":"custom","executable":std::env::current_exe()?}});
    let input = json!({"path":root,"prompt":"Test","coordinator":"worker","workers":["worker"],
        "recipe":{"cases":[{"id":"one","program":"example evaluator","interpreter":"no-such-pantheon-interpreter"}]}});
    let error = engine.start(input, profile).unwrap_err();
    assert!(
        error.to_string().contains("interpreter unavailable"),
        "{error}"
    );
    assert!(engine.store.list()?.is_empty());
    assert_eq!(fs::read_dir(&runs)?.count(), 1);
    assert!(runs.join("existing").is_dir());
    Ok(())
}

#[test]
fn required_consultation_rejects_premature_handoffs() -> Result<()> {
    let (_dir, engine) = fixture()?;
    for status in ["ready", "committed"] {
        let mut r =
            json!({"tasks":[{"id":"storage","consult":"Confirm the format","state":"running"}]});
        let result = json!({"text":json!({"status":status,"message":"Already implemented","files":["store.rs"]}).to_string()});
        engine.accept_worker(&mut r, &json!({"task":"storage"}), &result)?;
        assert_eq!(r["tasks"][0]["state"], "blocked");
        assert!(s(&r["tasks"][0], "finding").contains("must ask its coordinator"));
        assert!(r["tasks"][0]["commit"].is_null());
    }
    Ok(())
}

#[test]
fn final_handoff_review_can_assign_a_fix_before_evaluation() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let turn = json!({"id":"observer","role":"observe","state":"running","task":"event","generation":1,"round":1,"policy":1});
    let mut r = json!({"id":"review","state":"working","generation":1,"round":1,"policy":1,
        "input":{"workers":["writer"]},"tasks":[{"id":"storage","state":"committed"}],
        "turns":[turn],"observations":[{"id":"event","kind":"worker-completed","ref":"storage"}]});
    engine.save(&mut r, "seed")?;
    let dir = engine.jobdir(&r, "observer");
    fs::create_dir_all(&dir)?;
    supervisor::write_json(&dir.join("job.json"), &json!({}))?;
    engine.tick()?;
    assert_eq!(engine.store.get("review")?["state"], "working");
    let actions = json!({"actions":[{"id":"fix","kind":"delegate","tasks":[{"id":"fix-storage","worker":"writer","goal":"Reject blank records","paths":["store.rs"],"depends":["storage"]}]}]});
    supervisor::write_json(
        &dir.join("result.json"),
        &json!({"text":actions.to_string()}),
    )?;
    engine.tick()?;
    let run = engine.store.get("review")?;
    assert_eq!(run["tasks"][1]["state"], "pending");
    assert!(a(&run["candidates"]).is_empty());
    Ok(())
}

#[test]
fn failed_evaluation_waits_for_the_coordinators_host_request() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let turn = json!({"id":"reviewer","role":"observe","state":"running","task":"failure",
        "generation":1,"round":1,"policy":1});
    let mut run = json!({"id":"review","state":"evaluating","generation":1,"round":1,"policy":1,
        "recipe_approved":true,"input":{"recipe":{"checks":[["true"]]}},
        "candidates":[{"id":"candidate","round":1,"policy":1,"state":"failed","commit":"a".repeat(40)}],
        "turns":[turn],"observations":[{"id":"failure","kind":"eval-failed","ref":"candidate","text":"Host dependency unavailable"}]});
    engine.save(&mut run, "seed")?;
    let dir = engine.jobdir(&run, "reviewer");
    fs::create_dir_all(&dir)?;
    supervisor::write_json(&dir.join("job.json"), &json!({}))?;
    engine.tick()?;
    assert_eq!(engine.store.get("review")?["state"], "evaluating");
    let reply =
        json!({"actions":[{"id":"ask","kind":"request_host_verification","ref":"candidate"}]});
    supervisor::write_json(&dir.join("result.json"), &json!({"text":reply.to_string()}))?;
    engine.tick()?;
    engine.tick()?;
    let saved = engine.store.get("review")?;
    assert_eq!(saved["state"], "blocked");
    assert_eq!(saved["inbox"][0]["source"], "host-verification");
    assert_eq!(
        saved["inbox"][0]["scope"]["commit"],
        run["candidates"][0]["commit"]
    );
    Ok(())
}

#[test]
fn selected_candidate_waits_quietly_on_a_scoped_question() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut r = json!({"id":"run","state":"review","round":1,"policy":1,"input":{"delivery":"auto"},
        "repo":{"Target":"refs/heads/main"},"selection":{"state":"selected","round":1,"policy":1,"candidate":"candidate"},
        "inbox":[{"state":"open","blocking":true,"tasks":["storage"]}],
        "candidates":[{"id":"candidate","state":"passed","tasks":["storage"],"round":1,"policy":1}]});
    engine.save(&mut r, "selected")?;
    engine.tick()?;
    assert_eq!(engine.store.get("run")?, r);
    Ok(())
}

#[test]
fn consultation_turn_preserves_queued_notes_for_implementation() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut r = json!({
        "id":"consult","state":"working","generation":1,"round":1,"policy":1,
        "tasks":[{"id":"api","state":"running","consult":"Confirm auth","notes":["peer: Use bearer header"],"delivered":0}]
    });
    engine.save(&mut r, "seed")?;
    engine.agent_turn(&mut r, "worker", "api", json!({"prompt":"Ask"}))?;
    assert_eq!(r["turns"][0]["messages"], 0);
    let tid = s(&r["turns"][0], "id").to_owned();
    supervisor::write_json(
        &engine.jobdir(&r, &tid).join("result.json"),
        &json!({"text":r#"{"status":"question","message":"Bearer or cookie?"}"#}),
    )?;
    engine.tick()?;
    let saved = engine.store.get("consult")?;
    assert_eq!(saved["tasks"][0]["state"], "question");
    assert_eq!(saved["tasks"][0]["delivered"], 0);
    Ok(())
}

#[test]
fn late_decision_precedes_handoff_without_discarding_the_worker_checkout() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"mail-handoff","round":1,"state":"working",
        "input":{"coordinator":"planner"},
        "tasks":[{"id":"api","state":"running","workspace":"/private-worker-checkout"}]});
    mailbox::coordinator_message(
        &mut run,
        &json!({"id":"coordinator-turn"}),
        &json!({"id":"contract","to":["api"],"text":"Decide on nullable results.","required":true}),
    )?;
    engine.save(&mut run, "required-decision")?;
    let turn = json!({"id":"worker-turn","role":"worker","task":"api"});
    engine.accept_worker(
        &mut run,
        &turn,
        &json!({"text":r#"{"status":"committed","commit":"existing-commit"}"#}),
    )?;
    assert_eq!(run["tasks"][0]["state"], "pending");
    assert_eq!(run["tasks"][0]["workspace"], "/private-worker-checkout");
    assert_eq!(run["tasks"][0]["mail_review_requested"], 1);
    let mut next = turn;
    let mut request = json!({"prompt":"Review the checkout"});
    engine.mail_prepare(&run, &mut next, &mut request, false)?;
    assert_eq!(next["mail_required"], 1);
    assert!(s(&request, "prompt").contains("Decide on nullable results."));
    Ok(())
}

#[test]
fn mailbox_required_decisions_are_reviewed_in_order_across_restart() -> Result<()> {
    let (dir, mut engine) = fixture()?;
    let mut run = json!({"id":"many-decisions","round":1,"state":"working",
        "input":{"coordinator":"planner"}, "tasks":[{"id":"api","state":"running"}]});
    let workspace = tempfile::tempdir()?;
    let root = committed_project(workspace.path())?;
    let base = project::head(root)?;
    project::clone_repo(root, &engine.integration(&run), &base, "integration")?;
    fs::write(workspace.path().join("result.txt"), "reviewed")?;
    project::git(root, &["add", "result.txt"])?;
    project::git(root, &["commit", "-m", "Implement milestone"])?;
    let commit = project::head(root)?;
    run["tasks"][0]["workspace"] = json!(root);
    run["tasks"][0]["base"] = json!(base);
    for n in 1..=29 {
        mailbox::coordinator_message(
            &mut run,
            &json!({"id":"planner"}),
            &json!({"id":format!("decision-{n}"),"to":["api"],"text":format!("Decision {n}."),"required":true}),
        )?;
    }
    engine.save(&mut run, "decisions")?;
    let decisions = strings(&run["tasks"][0]["mail_decisions"]);
    // A turn launched by v0.28.1 could request revision 29 after omitting the middle five decisions.
    let mut old = run.clone();
    let old_page = [&decisions[..12], &decisions[17..]].concat();
    let old_turn =
        json!({"role":"worker","task":"api","mail_required":29,"mail_included":old_page});
    engine.accept_worker(&mut old, &old_turn,
        &json!({"text":json!({"status":"committed","commit":commit,"reviewed_decisions":29}).to_string()}))?;
    assert_eq!(old["tasks"][0]["state"], "pending");
    assert_eq!(old["tasks"][0]["mail_reviewed"], 12);
    for (start, end) in [(0, 12), (12, 24), (24, 29)] {
        let mut turn = json!({"id":format!("turn-{end}"),"role":"worker","task":"api"});
        let mut request = json!({"prompt":"Review the checkout"});
        engine.mail_prepare(&run, &mut turn, &mut request, false)?;
        assert_eq!(turn["mail_required"], end);
        assert_eq!(strings(&turn["mail_included"]), decisions[start..end]);
        let reviewed = if start == 0 {
            json!(
                decisions[start..end]
                    .iter()
                    .enumerate()
                    .map(|(i, id)| json!({"id":id,"revision":i+1}))
                    .collect::<Vec<_>>()
            )
        } else {
            json!(end)
        };
        let result = json!({"text":json!({"status":"committed","commit":commit,"reviewed_decisions":reviewed}).to_string()});
        engine.mail_finish(&mut run, &turn, &result);
        engine.accept_worker(&mut run, &turn, &result)?;
        if end == 29 {
            assert_eq!(
                run["tasks"][0]["state"], "committed",
                "{}",
                run["tasks"][0]["finding"]
            );
            assert_eq!(run["tasks"][0]["commit"], commit);
        } else {
            assert_eq!(run["tasks"][0]["state"], "pending");
        }
        engine.save(&mut run, "reviewed-page")?;
        drop(engine);
        engine = Engine {
            dir: dir.path().into(),
            store: Store::open(dir.path())?,
        };
        run = engine.store.get("many-decisions")?;
    }
    Ok(())
}

#[test]
fn mailbox_wakes_new_messages_past_a_full_prompt_page() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"busy-inbox","round":1,"state":"working","tasks":[{"id":"api","state":"running"}]});
    for n in 0..12 {
        mailbox::coordinator_message(
            &mut run,
            &json!({"id":"planner"}),
            &json!({"id":format!("note-{n}"),"to":["api"],"text":"Existing message"}),
        )?;
    }
    engine.save(&mut run, "seed")?;
    let mut turn = json!({"id":"busy","role":"worker","task":"api","round":1,"state":"running","mail_token":"binding"});
    fs::create_dir_all(engine.jobdir(&run, "busy"))?;
    engine.mail_prepare(&run, &mut turn, &mut json!({}), false)?;
    push(&mut run["turns"], turn);
    mailbox::coordinator_message(
        &mut run,
        &json!({"id":"planner"}),
        &json!({"id":"late","to":["api"],"text":"New decision","required":true}),
    )?;
    engine.save(&mut run, "new-decision")?;
    assert_eq!(
        run["turns"][0]["mail_wake"]["messages"],
        run["tasks"][0]["mail_decisions"]
    );
    Ok(())
}

#[test]
fn mailbox_operator_answer_releases_wait_before_inbox_promotion() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"waiting","state":"working","tasks":[{"id":"api","state":"question",
        "mail_wait":{"from":"milestone:ui","message":"question"},"question":"Which type?"}]});
    engine.save(&mut run, "seed")?;
    let answered = engine.command(
        "waiting",
        json!({"kind":"answer","task":"api","text":"Use integer."}),
    )?;
    assert_eq!(scheduler::ready_workers(&answered), [0]);
    Ok(())
}

#[test]
fn mailbox_live_reply_resumes_a_turn_based_worker() -> Result<()> {
    let (dir, engine) = fixture()?;
    let mut run = json!({"id":"mixed","state":"working","round":1,"generation":1,"tasks":[{"id":"api","state":"running"}],
        "turns":[{"id":"planner","role":"observe","state":"running","generation":1,"round":1,
            "mail_token":hex::encode(<sha2::Sha256 as sha2::Digest>::digest(b"test"))}]});
    fs::create_dir_all(engine.jobdir(&run, "planner"))?;
    engine.accept_worker(
        &mut run,
        &json!({"id":"worker","task":"api","role":"worker"}),
        &json!({"text":r#"{"status":"question","message":"Which type?"}"#}),
    )?;
    run["inbox"] = json!([{"id":"q","source":"worker","state":"open","blocking":true,"tasks":["api"],"text":"Which type?"}]);
    engine.save(&mut run, "question")?;
    let mut observer = run.clone();
    push(
        &mut observer["inbox"],
        json!({"id":"other","state":"open","blocking":true,"tasks":["api"],"text":"Approve release?"}),
    );
    observer["observations"] = json!([{"id":"obs","kind":"worker-question","ref":"api"}]);
    experiment::finish_observation(
        &mut observer,
        &json!({"id":"planner","task":"obs","round":1,"generation":1}),
        &json!({"text":r#"{"actions":[{"id":"answer","kind":"reply_to_worker","ref":"api","text":"Use integer."}]}"#}),
    )?;
    assert_eq!(observer["inbox"][0]["state"], "closed");
    assert_eq!(observer["inbox"][1]["state"], "open");
    let question = &run["tasks"][0]["mail_question"];
    engine.agent_mail(
        "mixed",
        "planner",
        "test",
        &serde_json::to_vec(&json!({"op":"reply","request_id":"answer",
        "args":{"message":question,"text":"Use integer."}}))?,
    )?;
    let answered = engine.store.get("mixed")?;
    assert_eq!(answered["tasks"][0]["reply"], "Use integer.");
    assert_eq!(scheduler::ready_workers(&answered), [0]);
    // A previous daemon could have saved the reply without releasing either hold.
    run["revision"] = answered["revision"].clone();
    run["mail_revision"] = answered["mail_revision"].clone();
    engine.save(&mut run, "legacy-question-state")?;
    let stored = Store::open(dir.path())?;
    let recovered = stored.get("mixed")?;
    assert_eq!(scheduler::ready_workers(&recovered), [0]);
    assert_eq!(recovered["tasks"][0]["reply"], "Use integer.");
    drop(stored);
    assert_eq!(Store::open(dir.path())?.get("mixed")?, recovered);
    Ok(())
}

#[test]
fn turn_only_workers_can_address_peers_and_reply_in_the_same_receipt() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"peer-mail","round":1,"state":"working",
        "input":{"coordinator":"planner"},
        "tasks":[{"id":"api","state":"running"},{"id":"ui","state":"running"}]});
    engine.save(&mut run, "seed")?;
    let api = json!({"id":"api-turn","task":"api"});
    let ui = json!({"id":"ui-turn","task":"ui"});
    engine.worker_messages(
        &mut run,
        &api,
        &[
            json!({"id":"contract_v1","to":["milestone:ui","milestone:api"],
        "kind":"question","text":"What does the UI expect?"}),
        ],
    )?;
    engine.save(&mut run, "question-sent")?;
    let q = engine
        .store
        .mail_pending("peer-mail", "milestone:ui", 1, 10)?
        .remove(0);
    engine.worker_messages(
        &mut run,
        &ui,
        &[json!({"id":"reply","reply_to":q.id,"text":"One record per row."})],
    )?;
    engine.save(&mut run, "reply-sent")?;
    let reply = engine
        .store
        .mail_pending("peer-mail", "milestone:api", 1, 10)?
        .remove(0);
    assert_eq!(reply.sender.id, "milestone:ui");
    assert_eq!(reply.reply_to.as_deref(), Some(q.id.as_str()));
    Ok(())
}

#[test]
fn tick_preserves_landed_state_rolls_back_failed_dispatch_and_pauses_conflicted_budget()
-> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut landed = json!({
        "id":"landed","state":"landed","detail":"abc123","deploy_config":{"executable":"/bin/true"},
        "repo":{"Root":"/nonexistent-pantheon-repo","Target":"refs/heads/main"},
        "releases":[{"id":"rel","state":"queued","commit":"abc123","destination":"prod"}]
    });
    engine.save(&mut landed, "seed")?;
    engine.tick()?;
    let after = engine.store.get("landed")?;
    assert_eq!(after["state"], "landed");
    assert_eq!(after["detail"], "abc123");
    assert_eq!(after["releases"][0]["state"], "failed");
    let rev = after["revision"].clone();
    engine.tick()?;
    assert_eq!(engine.store.get("landed")?["revision"], rev);

    let mut broken = json!({
        "id":"dispatch-fail","state":"working","recipe_approved":true,
        "input":{"prompt":"Test","attachments":[{"name":"missing.txt","size":4,"path":"attachments/0/missing.txt"}]},
        "conversation":[{"id":"m1","role":"user","text":"Hello","state":"queued"}]
    });
    engine.save(&mut broken, "seed")?;
    engine.tick()?;
    let broken_after = engine.store.get("dispatch-fail")?;
    assert_eq!(broken_after["state"], "blocked");
    assert_eq!(broken_after["conversation"][0]["state"], "queued");
    assert!(a(&broken_after["turns"]).is_empty());

    let mut round2 = json!({
        "id":"r2","state":"blocked","round":2,"task_start":1,
        "input":{"coordinator":"old"},"profiles":{"old":{},"new":{"kind":"codex"}},
        "tasks":[{"id":"t1","state":"committed"}]
    });
    engine.save(&mut round2, "seed")?;
    let switched = engine.command("r2", json!({"kind":"coordinator","text":"new"}))?;
    assert_eq!(switched["state"], "planning");

    let mut conflicted = json!({
        "id":"conflict-budget","state":"evaluating","round":1,"policy":1,"tokens":5,
        "input":{"token_target":5},"observations":[{"id":"o1","kind":"integration-conflict","ref":"c1"}],
        "candidates":[{"id":"c1","state":"conflict","round":1,"policy":1}]
    });
    engine.save(&mut conflicted, "seed")?;
    engine.tick()?;
    assert_eq!(engine.store.get("conflict-budget")?["state"], "budget");
    let resumed = engine.command("conflict-budget", json!({"kind":"resume","tokens":10}))?;
    assert_eq!(resumed["state"], "evaluating");
    Ok(())
}

#[test]
fn conflict_repairs_survive_suite_updates_allow_auto_repair_and_retry_cleanly() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut r = json!({
        "id":"conflict-flow","state":"review","round":1,"policy":1,"recipe_approved":true,
        "repo":{"Head":"base-sha"},
        "input":{"recipe":{"checks":[["original"]]}},
        "tasks":[
            {"id":"m1","state":"committed"},
            {"id":"m2","state":"committed"},
            {"id":"m3","state":"committed"},
            {"id":"cr","state":"committed","conflict":"c1","repair_base":"m1-sha"}
        ],
        "candidates":[
            {"id":"c1","state":"superseded","round":1,"policy":1,"base":"base-sha","tasks":["m1","m2","m3"],"pending":["m2","m3"]},
            {"id":"c2","state":"passed","round":1,"policy":1,"base":"base-sha","tasks":["cr","m3"],"commit":"c2-sha"}
        ]
    });
    engine.save(&mut r, "seed")?;
    let updated = engine.command(
        "conflict-flow",
        json!({"kind":"update-suite","recipe":{"checks":[["updated"]]}}),
    )?;
    assert_eq!(updated["state"], "evaluating");
    assert_eq!(updated["candidates"][2]["tasks"], json!(["cr", "m3"]));

    // Failed conflict-repaired candidate remains eligible for automatic repair.
    let mut failed = updated;
    failed["candidates"][2]["state"] = json!("failed");
    failed["candidates"][2]["commit"] = json!("c3-sha");
    engine.save(&mut failed, "eval-failed")?;
    engine.tick()?;
    assert_eq!(engine.store.get("conflict-flow")?["state"], "repairing");

    // Retrying a blocked conflict-repair task restores the conflicted candidate.
    let mut blocked_cr = json!({
        "id":"retry-cr","state":"review","round":1,"policy":1,"recipe_approved":true,
        "tasks":[
            {"id":"m1","state":"committed"},
            {"id":"m2","state":"committed"},
            {"id":"cr","state":"blocked","conflict":"c1","repair_base":"m1-sha"}
        ],
        "candidates":[
            {"id":"c1","state":"failed","round":1,"policy":1,"base":"base-sha","tasks":["m1","m2"],"pending":["m2"],"conflict_paths":["overlap.txt"]}
        ]
    });
    engine.save(&mut blocked_cr, "seed")?;
    let retried = engine.command("retry-cr", json!({"kind":"resume","task":"cr"}))?;
    assert_eq!(retried["state"], "evaluating");
    assert_eq!(retried["tasks"][2]["state"], "pending");
    assert_eq!(retried["candidates"][0]["state"], "conflict");
    Ok(())
}

#[test]
fn qualified_branch_names_keep_the_full_target_on_start_and_landing() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let root = committed_project(project.path())?;
    let base = project::head(root)?;
    let target = "refs/heads/refs/heads/main";
    project::git(root, &["update-ref", target, &base])?;
    let mut run = engine.start(
        json!({"path":root, "prompt":"Change the export", "coordinator":"worker",
               "workers":["worker"], "target":target, "base_from_target":true}),
        json!({"worker":{"kind":"custom","executable":std::env::current_exe()?}}),
    )?;
    assert_eq!(run["repo"]["Target"], target);
    let integration = engine.integration(&run);
    project::git(
        &integration,
        &["commit", "--allow-empty", "-m", "Candidate"],
    )?;
    let candidate = project::head(&integration)?;
    run["repo"]["Target"] = json!("");
    run["state"] = json!("review");
    run["candidates"] =
        json!([{"id":"c","state":"passed","base":base,"commit":candidate,"round":1,"policy":1}]);
    engine.save(&mut run, "seed")?;
    let landed = engine.command(
        s(&run, "id"),
        json!({"kind":"land","candidate":"c","text":target}),
    )?;
    assert_eq!(landed["state"], "landed");
    assert_eq!(project::target_head(root, target)?, candidate);
    assert_eq!(project::head(root)?, base);
    Ok(())
}

#[test]
fn detached_head_landing_checks_ancestry_and_allows_retry_after_dirty_checkout() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let root = committed_project(project.path())?;
    let base = project::head(root)?;
    project::git(root, &["checkout", "--orphan", "unrelated"])?;
    project::git(root, &["commit", "--allow-empty", "-m", "Unrelated"])?;
    project::git(root, &["switch", "--detach", &base])?;
    fs::write(project.path().join("dirty.txt"), "candidate")?;
    project::git(root, &["add", "dirty.txt"])?;
    project::git(root, &["commit", "-m", "Candidate"])?;
    let candidate = project::head(root)?;
    project::git(root, &["switch", "main"])?;
    fs::write(project.path().join("dirty.txt"), "local")?;

    let mut run = json!({
        "id":"land-retry","state":"review","round":1,"policy":1,
        "repo":{"Root":root,"Head":base,"Target":""},
        "input":{"delivery":"review"},
        "candidates":[{"id":"c1","state":"passed","base":base,"commit":candidate,"round":1,"policy":1}]
    });
    project::clone_repo(
        root,
        &engine.integration(&run),
        &candidate,
        "swarm-integration",
    )?;
    engine.save(&mut run, "seed")?;

    assert!(
        engine
            .command(
                "land-retry",
                json!({"kind":"land","id":"try-unrelated","candidate":"c1","text":"unrelated"})
            )
            .is_err()
    );
    assert_eq!(s(&engine.store.get("land-retry")?["repo"], "Target"), "");

    let land_main = json!({"kind":"land","id":"land-main","candidate":"c1","text":"main"});
    assert!(engine.command("land-retry", land_main.clone()).is_err());
    fs::remove_file(project.path().join("dirty.txt"))?;
    let landed = engine.command("land-retry", land_main)?;
    assert_eq!(landed["state"], "landed");
    assert_eq!(project::target_head(root, "refs/heads/main")?, candidate);
    Ok(())
}

#[test]
fn child_capacity_is_shared_without_delaying_primary_workers() {
    let mut r = json!({"input":{"subagent_limit":1},"tasks":[
        {"id":"first","parent":"a","state":"running"},
        {"id":"second","parent":"b","state":"pending"},
        {"id":"third","parent":"a","state":"pending"},
        {"id":"independent","state":"pending"}]});
    assert_eq!(scheduler::ready_workers(&r), vec![3]);
    r["tasks"][0]["state"] = json!("committed");
    assert_eq!(scheduler::ready_workers(&r), vec![1, 3]);
    r["input"]["subagent_limit"] = Value::Null;
    assert_eq!(scheduler::ready_workers(&r), vec![1, 2, 3]);
}

#[test]
fn all_turns_get_effective_models_without_treating_benchmarks_as_runtime_settings() {
    let r = json!({"input":{"workers":["primary","secondary","unknown"]},"profiles":{
        "primary":{"model":"configured-model","effort":"high","detected":{"model":"old","effort":"medium"}},
        "secondary":{"detected":{"label":"Native model","effort":"low"}},
        "unknown":{"benchmark_model":"Benchmark alias","benchmark_effort":"max"}}});
    let team = &context(&r, None)["team"];
    assert_eq!(team[0]["model"], "configured-model");
    assert_eq!(team[0]["thinking_effort"], "high");
    assert_eq!(team[1]["model"], "Native model");
    assert_eq!(team[1]["thinking_effort"], "low");
    assert!(team[2]["model"].is_null() && team[2]["thinking_effort"].is_null());
}

#[test]
fn shared_skills_prefer_the_private_checkout_and_include_global_skills() -> Result<()> {
    let root = tempfile::tempdir()?;
    let checkout = root.path().join("worker");
    let home = root.path().join("home");
    let nested = checkout.join("package");
    fs::create_dir_all(&nested)?;
    fs::create_dir(checkout.join(".git"))?;
    let skill = |base: &Path, name: &str| -> Result<PathBuf> {
        let dir = base.join(".agents/skills").join(name);
        fs::create_dir_all(&dir)?;
        let file = dir.join("SKILL.md");
        fs::write(&file, "Fixture instructions")?;
        Ok(file)
    };
    skill(&home, "shared")?;
    let local = skill(&checkout, "shared")?;
    let global = skill(&home, "global-only")?;
    assert_eq!(
        worker::shared_skills(&nested, root.path(), Some(&home)),
        vec![global, local]
    );
    Ok(())
}

#[test]
fn benchmark_routing_respects_the_planners_capability_pool() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let run = json!({"id":"pool","input":{"routing":"quality","workers":["strong","fast"]},
        "profiles":{"strong":{"benchmark_model":"Pro","benchmark_agent":"CLI"},"fast":{"benchmark_model":"Small","benchmark_agent":"CLI"}}});
    fs::create_dir_all(engine.root(&run))?;
    let row = |model: &str, score: i64| json!({"model":model,"agent":"CLI","score":score,"class":"debugging","suite":"test","date":"2026-01-01"});
    fs::write(
        engine.root(&run).join("benchmarks.json"),
        json!({"rows":[row("Pro",70),row("Small",99)]}).to_string(),
    )?;
    let mut tasks = vec![
        json!({"id":"debug","class":"debugging","goal":"Resolve ambiguity","worker":"strong","eligible_workers":["strong"]}),
    ];
    validate_tasks(&tasks, &[], &run["input"]["workers"])?;
    engine.assign(&run, &mut tasks);
    assert_eq!(tasks[0]["worker"], "strong");
    Ok(())
}

#[test]
fn chat_files_and_proposal_acceptance_replay_once() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"files","state":"checks","input":{"workers":["writer"]},"round":1,"proposed_recipe":{"checks":[["original"]]}});
    fs::create_dir_all(engine.root(&run))?;
    engine.save(&mut run, "seed")?;
    let upload = json!({"id":"upload","kind":"chat","text":"Review scope","attachments":[{"name":"scope.md","data":"b25l"}]});
    let uploaded = engine.command("files", upload.clone())?;
    let file = &uploaded["conversation"][0]["attachments"][0];
    assert_eq!(
        fs::read_to_string(engine.root(&uploaded).join(s(file, "path")))?,
        "one"
    );
    assert!(file.get("data").is_none());
    assert_eq!(
        engine.command("files", upload.clone())?["conversation"],
        uploaded["conversation"]
    );
    let mut changed = upload;
    changed["attachments"][0]["data"] = json!("dHdv");
    assert!(engine.command("files", changed).is_err());
    let mut run = uploaded;
    run["conversation"][0]["state"] = json!("answered");
    engine.save(&mut run, "chat completed")?;
    let mut run = engine.command(
        "files",
        json!({"kind":"propose-milestones","id":"request","text":"Add tests"}),
    )?;
    assert_eq!(run["conversation"][1]["intent"], "add");
    let id = s(&run["conversation"][1], "id").to_owned();
    let proposal = json!({"reply":"Test the parser.","tasks":[{"id":"test","worker":"writer","goal":"Test parsing"}],"checks":[["extra"]]});
    engine.finish_chat(&mut run, &id, &json!({"text":proposal.to_string()}));
    assert_eq!(run["conversation"][2]["reply_to"], id);
    engine.save(&mut run, "proposed")?;
    let accept =
        json!({"kind":"accept-proposal","id":"accept","task":run["conversation"][2]["id"]});
    let accepted = engine.command("files", accept.clone())?;
    assert_eq!(accepted["state"], "checks");
    assert_eq!(
        accepted["proposed_recipe"]["checks"],
        json!([["original"], ["extra"]])
    );
    assert_eq!(accepted["tasks"][0]["round"], 1);
    assert_eq!(engine.command("files", accept)?["tasks"], accepted["tasks"]);
    Ok(())
}

#[test]
fn added_work_runs_before_initial_check_approval() -> Result<()> {
    let (_dir, engine) = fixture()?;
    for (state, task_state) in [("working", "pending"), ("checks", "committed")] {
        let mut run = json!({
            "id":state,"state":state,"round":1,"policy":1,"recipe_approved":false,
            "input":{"workers":["writer"],"recipe":{"checks":[]}},
            "proposed_recipe":{"checks":[["original"]]},
            "tasks":[{"id":"base","worker":"writer","state":task_state}],
            "conversation":[{"id":"proposal","proposal_state":"pending","tasks":[
                {"id":"extra","goal":"Add tests","worker":"writer","depends":["base"]}
            ],"checks":[["extra"]]}]
        });
        engine.save(&mut run, "seed")?;
        let accepted =
            engine.command(state, json!({"kind":"accept-proposal","task":"proposal"}))?;
        assert_eq!(accepted["state"], "working");
        assert_eq!(accepted["tasks"][1]["state"], "pending");
        assert_eq!(accepted["recipe_approved"], false);
        assert_eq!(accepted["input"]["recipe"]["checks"], json!([]));
        assert_eq!(
            accepted["proposed_recipe"]["checks"],
            json!([["original"], ["extra"]])
        );
        assert_eq!(accepted["policy"], 1);
        let approved = engine.command(
            state,
            json!({"kind":"update-suite","recipe":accepted["proposed_recipe"]}),
        )?;
        assert_eq!(approved["state"], "working");
        assert_eq!(approved["recipe_approved"], true);
        assert_eq!(
            approved["input"]["recipe"]["checks"],
            accepted["proposed_recipe"]["checks"]
        );
    }
    Ok(())
}

#[test]
fn saved_initial_checks_activate_after_upgrade() -> Result<()> {
    let (_dir, engine) = fixture()?;
    for phase in ["checks", "working"] {
        let mut run = json!({
            "id":phase,"state":phase,"round":1,"policy":1,"recipe_approved":false,
            "input":{"recipe":{"checks":[]}},"proposed_recipe":{"checks":[["true"]]},
            "tasks":[{"id":"done","state":"committed"}]
        });
        engine.save(&mut run, "seed")?;
        engine.tick()?;
        let active = engine.store.get(phase)?;
        assert_eq!(active["state"], "working");
        assert_eq!(active["recipe_approved"], true);
        assert!(active["proposed_recipe"].is_null());
        assert_eq!(active["input"]["recipe"]["checks"], json!([["true"]]));
        assert_eq!(active["policies"][0]["checks"], json!([["true"]]));
    }
    Ok(())
}

#[test]
fn implementation_index_only_includes_qualifying_builds_and_historical_landings() {
    let run = json!({"selection":{"state":"landed","candidate":"new"},"past_selections":[{"state":"landed","candidate":"landed"},{"state":"selected","candidate":"ok"}],"candidates":[
        {"id":"ok","state":"passed","commit":"abc"},{"id":"landed","state":"superseded","commit":"def"},
        {"id":"new","state":"passed","commit":"ghi"},{"id":"baseline","state":"passed","commit":"123","baseline":true},
        {"id":"over-limit","state":"passed","commit":"456","eligible":false},
        {"id":"incomplete","state":"evaluating","commit":"789"},{"id":"no-commit","state":"passed"}]});
    let public = experiment::public(run.clone());
    assert_eq!(public["implementation_ids"], json!(["ok", "landed", "new"]));
    assert_eq!(
        public["landed_implementation_ids"],
        json!(["new", "landed"])
    );
    let mut legacy = run;
    legacy["selection"] = Value::Null;
    legacy["state"] = json!("landed");
    legacy["detail"] = json!("abc");
    assert_eq!(
        experiment::public(legacy)["landed_implementation_ids"],
        json!(["ok", "landed"])
    );
}

#[test]
fn verification_requires_a_landing_and_a_clean_matching_worker_checkout() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let root = committed_project(project.path())?;
    let base = project::head(root)?;
    let mut r = json!({"id":"verify","tasks":[{"id":"task","workspace":root,"base":base,"state":"running"}],
        "candidates":[{"id":"passed","state":"passed","commit":base}]});
    engine.save(&mut r, "started")?;
    assert!(
        engine
            .verify_implementation("verify", "passed")
            .unwrap_err()
            .to_string()
            .contains("landed")
    );
    let turn = json!({"task":"task"});
    let receipt = json!({"text":json!({"status":"verified","commit":base,"message":"Checked the behavior"}).to_string()});
    engine.accept_worker(&mut r, &turn, &receipt)?;
    assert_eq!(r["tasks"][0]["state"], "blocked");
    assert!(s(&r["tasks"][0], "finding").contains("correctness checks"));
    r["input"]["verification_of"] = json!({"run":"source"});
    fs::write(project.path().join("uncommitted.txt"), "pending")?;
    engine.accept_worker(&mut r, &turn, &receipt)?;
    assert!(s(&r["tasks"][0], "finding").contains("clean checkout"));
    Ok(())
}

#[test]
fn a_busy_review_session_keeps_one_attempt_to_correct_a_rejected_decision() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let mut run = json!({"id":"review","project":"p","state":"working"});
    observe(
        &mut run,
        "worker-completed",
        "earlier",
        "Review the handoff",
    );
    let turn = json!({"task":run["observations"][0]["id"]});
    engine.failed_review(&mut run, &turn, &anyhow::anyhow!("session busy"), true)?;
    assert!(s(&run, "observer_error").is_empty());
    let receipt = json!({"text":json!({"actions":[{"id":"note","kind":"assess_failure","ref":"mail-id","text":"Cross-check"}]}).to_string()});
    let error = experiment::finish_observation(&mut run, &turn, &receipt).unwrap_err();
    assert!(error.to_string().contains(s(&turn, "task")));
    engine.failed_review(&mut run, &turn, &error, false)?;
    assert!(s(&run, "observer_error").is_empty());
    engine.failed_review(&mut run, &turn, &error, false)?;
    assert_eq!(run["failure_log"][0]["state"], "needs-attention");
    assert!(!s(&run, "observer_error").is_empty());
    Ok(())
}

#[test]
fn queued_blocker_recovers_after_an_unrelated_failed_review() -> Result<()> {
    let (_dir, engine) = fixture()?;
    let project = tempfile::tempdir()?;
    let workspace = committed_project(project.path())?;
    let base = project::head(workspace)?;
    let mut run = json!({"id":"preflight","project":"p","state":"working",
        "tasks":[{"id":"parent","state":"pending"},{"id":"check","parent":"parent","state":"blocked",
        "workspace":workspace,"base":base,"finding":"a ready milestone needs reviewed files and a validation summary"}]});
    project::clone_repo(workspace, &engine.integration(&run), &base, "integration")?;
    observe(
        &mut run,
        "worker-completed",
        "earlier",
        "An earlier handoff",
    );
    assert!(recovery::report_failures(&mut run));
    let blocker = run["tasks"][1]["failure_observation"].clone();
    run["observer_error"] = json!("invalid review reference");
    run["observer_session"] = json!("busy");
    assert!(recovery::report_failures(&mut run));
    assert_eq!(run["observations"][0]["id"], blocker);
    assert!(run["observer_session"].is_null() && run["observer_error"].is_null());
    run["observer_error"] = json!("another invalid reply");
    assert!(!recovery::report_failures(&mut run));
    run["conversation"] = json!([{"id":"request","role":"user","state":"running"}]);
    run["round"] = json!(1);
    run["input"]["coordinator"] = json!("coordinator");
    mailbox::coordinator_message(
        &mut run,
        &json!({"id":"chat","role":"chat"}),
        &json!({"id":"decision","to":["check"],"required":true,"text":"Return the observed build result."}),
    )?;
    assert_eq!(
        run["observations"][0]["chat_guidance"],
        "Return the observed build result."
    );
    assert!(run["observer_error"].is_null());
    run["observer_error"] = json!("review unavailable");
    let chat = json!({"reply":"Use the verified dependency check.","review_blocker":blocker});
    engine.finish_chat(&mut run, "request", &json!({"text":chat.to_string()}));
    assert!(run["observer_error"].is_null());
    assert_eq!(run["observations"][0]["chat_guidance"], chat["reply"]);
    let review = json!({"actions":[{"id":"restart","kind":"retry_milestone","ref":"check","verification_only":true,
        "text":"Return the checked commit and command results."}]});
    experiment::finish_observation(
        &mut run,
        &json!({"task":blocker,"round":1}),
        &json!({"text":review.to_string()}),
    )?;
    assert_eq!(scheduler::ready_workers(&run), vec![1]);
    // The scheduler records delivery of the retry instructions when it receives the worker turn.
    assert_eq!(a(&run["tasks"][1]["notes"]).len(), 1);
    run["tasks"][1]["delivered"] = json!(1);
    let receipt = json!({"status":"verified","commit":base,"reviewed_decisions":1,"message":"Locked offline build passed."});
    engine.save(&mut run, "worker-retry")?;
    let mut turn = json!({"task":"check","role":"worker"});
    engine.mail_prepare(
        &run,
        &mut turn,
        &mut json!({"prompt":"Return verification evidence."}),
        false,
    )?;
    assert_eq!(turn["mail_included"], run["tasks"][1]["mail_decisions"]);
    engine.accept_worker(&mut run, &turn, &json!({"text":receipt.to_string()}))?;
    assert_eq!(run["tasks"][1]["commit"], base);
    assert_eq!(scheduler::ready_workers(&run), vec![0]);
    assert_eq!(run["failure_log"][0]["state"], "reviewed");
    Ok(())
}

#[test]
fn rejected_child_replacement_retries_only_the_original_checkout() -> Result<()> {
    let (dir, engine) = fixture()?;
    let mut run = json!({"id":"child-recovery","state":"working","project":"p",
        "input":{"workers":["w"]},"tasks":[{"id":"parent","state":"pending"},
        {"id":"child","worker":"w","parent":"parent","paths":["tests"],"base":"original-base",
        "state":"blocked","finding":"The test exposed a defect outside my scope","failed_receipt":{"result":"failed"}}]});
    observe(&mut run, "worker-completed", "earlier", "Other work");
    recovery::report_failures(&mut run);
    let observation = run["tasks"][1]["failure_observation"].clone();
    let turn = json!({"task":observation,"id":"review-turn"});
    let prompt = experiment::observer_prompt(&run, &[], dir.path());
    assert!(prompt.contains(r#""parent":"parent""#));
    let response = json!({"text":json!({"actions":[
        {"id":"add","kind":"delegate","tasks":[{"id":"new","worker":"w","goal":"verify the repair"}]},
        {"id":"replace","kind":"supersede_milestone","ref":"child","replacement":"new","text":"Verify on a repaired base"}]}).to_string()});
    let error = experiment::finish_observation(&mut run, &turn, &response).unwrap_err();
    assert!(error.to_string().contains("same parent"));
    assert_eq!(a(&run["tasks"]).len(), 2);
    engine.failed_review(&mut run, &turn, &error, false)?;
    assert_eq!(run["tasks"][1]["state"], "blocked");

    // A held task, exhausted budget or prior retry still requires another decision.
    for (field, value) in [
        (
            "inbox",
            json!([{"state":"open","blocking":true,"tasks":["child"]}]),
        ),
        (
            "inbox",
            json!([{"state":"open","blocking":true,"tasks":[]}]),
        ),
        ("input", json!({"workers":["w"],"token_target":1})),
    ] {
        let mut held = run.clone();
        held[field] = value;
        held["tokens"] = json!(1);
        assert!(experiment::finish_observation(&mut held, &turn, &response).is_err());
        assert_eq!(held["tasks"][1]["state"], "blocked");
    }
    for (field, value) in [("automatic_retries", 1), ("replacement_depth", 2)] {
        let mut exhausted = run.clone();
        exhausted["tasks"][1][field] = json!(value);
        assert!(experiment::finish_observation(&mut exhausted, &turn, &response).is_err());
        assert_eq!(exhausted["tasks"][1]["state"], "blocked");
    }
    // A top-level assignment can have a different invalid replacement, e.g.
    // one that drops its prerequisite. Keep that prerequisite on the retry.
    let mut top_level = run.clone();
    top_level["tasks"][1]["parent"] = json!("");
    top_level["tasks"][1]["depends"] = json!(["parent"]);
    experiment::finish_observation(&mut top_level, &turn, &response)?;
    assert_eq!(top_level["tasks"][1]["state"], "pending");
    assert_eq!(top_level["tasks"][1]["depends"], json!(["parent"]));
    assert!(!scheduler::ready_workers(&top_level).contains(&1));
    // A valid correction may still delegate a sibling with the original parent.
    let mut corrected = run.clone();
    let mut sibling: Value = serde_json::from_str(s(&response, "text"))?;
    sibling["actions"][0]["ref"] = json!("parent");
    experiment::finish_observation(&mut corrected, &turn, &json!({"text":sibling.to_string()}))?;
    assert_eq!(corrected["tasks"][1]["state"], "superseded");
    assert_eq!(corrected["tasks"][2]["parent"], "parent");

    // The correction can include new observations. A later blocker has not had
    // its own rejected correction, even though it appears in the same review.
    let mut expanded = run.clone();
    push(
        &mut expanded["tasks"],
        json!({"id":"other","parent":"parent","state":"blocked","finding":"New failure"}),
    );
    assert!(recovery::report_failures(&mut expanded));
    let expanded_turn = json!({"task":expanded["tasks"][2]["failure_observation"]});
    let mut proposal: Value = serde_json::from_str(s(&response, "text"))?;
    proposal["actions"][1]["ref"] = json!("other");
    assert!(
        experiment::finish_observation(
            &mut expanded,
            &expanded_turn,
            &json!({"text":proposal.to_string()})
        )
        .is_err()
    );
    assert_eq!(expanded["tasks"][2]["state"], "blocked");

    observe(&mut run, "worker-completed", "later", "More work");
    let correction =
        json!({"task":a(&run["observations"]).last().unwrap()["id"],"id":"correction"});
    experiment::finish_observation(&mut run, &correction, &response)?;
    assert_eq!(a(&run["tasks"]).len(), 2);
    let child = &run["tasks"][1];
    assert_eq!(child["state"], "pending");
    assert_eq!(child["automatic_retries"], 1);
    assert_eq!(child["parent"], "parent");
    assert_eq!(scheduler::ready_workers(&run), vec![1]);
    assert_eq!(child["base"], "original-base");
    assert_eq!(child["paths"], json!(["tests"]));
    assert_eq!(child["failed_receipt"]["result"], "failed");
    assert_eq!(child["previous_failure"], child["finding"]);
    assert_eq!(
        a(&run["observations"])
            .iter()
            .map(|o| s(o, "ref"))
            .collect::<Vec<_>>(),
        ["earlier", "later"]
    );
    for entry in a(&run["failure_log"]) {
        assert_eq!(entry["state"], "reviewed");
        assert!(s(entry, "decision").contains("same parent"));
    }
    assert!(s(&run, "observer_error").is_empty());
    assert!(run["review_failure_id"].is_null());
    experiment::finish_observation(&mut run, &turn, &response)?;
    assert_eq!(run["tasks"][1]["automatic_retries"], 1);
    Ok(())
}
