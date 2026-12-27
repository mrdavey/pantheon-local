use super::*;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Planning,
    Question,
    Checks,
    Working,
    Evaluating,
    Repairing,
    Review,
    Budget,
    Blocked,
    Stopped,
    Landed,
}
impl Phase {
    fn read(run: &Value) -> Result<Self> {
        use serde::Deserialize;
        Phase::deserialize(&run["state"])
            .with_context(|| format!("unsupported run phase {}", run["state"]))
    }
}

// Index dependencies once per scheduling pass. Each selected task gets its own
// checkout; tasks that depend on a recovered commit wake on the next pass.
pub(super) fn ready_workers(run: &Value) -> Vec<usize> {
    let tasks = a(&run["tasks"]);
    let committed: HashSet<_> = tasks
        .iter()
        .filter(|task| task["state"] == "committed")
        .map(|task| s(task, "id"))
        .collect();
    let mut held: HashSet<&str> = a(&run["inbox"])
        .iter()
        .filter(|question| question["state"] == "open" && yes(&question["blocking"]))
        .flat_map(|question| a(&question["tasks"]).iter().filter_map(Value::as_str))
        .collect();
    held.extend(
        active(run)
            .iter()
            .filter(|task| !matches!(s(task, "state"), "committed" | "abandoned" | "superseded"))
            .filter_map(|task| task["parent"].as_str()),
    );
    let running_children = active(run)
        .iter()
        .filter(|t| t["state"] == "running" && !s(t, "parent").is_empty())
        .count();
    let mut slots = run["input"]["subagent_limit"]
        .as_u64()
        .unwrap_or(u64::MAX)
        .saturating_sub(running_children as u64);
    tasks
        .iter()
        .enumerate()
        .skip(num(&run["task_start"]) as usize)
        .filter(|(_, task)| {
            task["state"] == "pending"
                && task["mail_wait"].is_null()
                && !held.contains(s(task, "id"))
                && a(&task["depends"])
                    .iter()
                    .all(|dep| dep.as_str().is_some_and(|id| committed.contains(id)))
        })
        .filter(|(_, t)| {
            if s(t, "parent").is_empty() {
                return true;
            }
            if slots == 0 {
                return false;
            }
            slots -= 1;
            true
        })
        .map(|(i, _)| i)
        .collect()
}
pub(super) fn budget(r: &Value) -> bool {
    let limit = num(&r["input"]["token_target"]);
    limit > 0 && num(&r["tokens"]) >= limit
}

// Only park a run after an unchanged pass through recovery, mailbox and
// coordinator work. A save wakes it, but a receipt or deadline might not.
fn waiting_for_input(r: &Value) -> bool {
    let paused = match s(r, "state") {
        "question" | "budget" | "blocked" => true,
        // The unchanged pass has already tried all independent workers.
        "working" => a(&r["inbox"])
            .iter()
            .any(|q| q["state"] == "open" && yes(&q["blocking"])),
        "review" => matches!(s(&r["input"], "delivery"), "" | "review") || yes(&r["held"]),
        _ => false,
    };
    paused
        && s(r, "landing").is_empty()
        && a(&r["releases"]).is_empty()
        && !a(&r["turns"]).iter().any(|turn| turn["state"] == "running")
        && !active(r)
            .iter()
            .any(|task| task["mail_wait"].is_object() && task["mail_wait"]["escalated"] != true)
}

impl Engine {
    pub fn tick(&self) -> Result<()> {
        for mut r in self.store.scheduled_runs()? {
            if let Err(error) = Phase::read(&r) {
                // Preserve a newer runtime's phase. A downgrade must never launch
                // work or reconcile a side effect it cannot interpret.
                let message = error.to_string();
                if r["detail"] != message {
                    r["detail"] = json!(message);
                    self.save(&mut r, "unrecognized-run-phase")?;
                }
                continue;
            }
            let revision = num(&r["revision"]);
            if let Err(e) = self.step(&mut r) {
                eprintln!("run {}: {e:#}", s(&r, "id"));
                // A step can commit several receipts. Discard only edits made
                // after the last successful save before reporting the failure.
                r = self.store.get(s(&r, "id"))?;
                if release::dispatch_failed(&mut r, &e) {
                    self.save(&mut r, "release-dispatch-failed")?;
                    continue;
                }
                let message = format!("{e:#}");
                match s(&r, "state") {
                    "stopped" => {
                        if r["detail"] != message {
                            r["detail"] = json!(message);
                            self.save(&mut r, "stop-error")?;
                        }
                    }
                    "landed" => {
                        if r["observer_error"] != message {
                            r["observer_error"] = json!(message);
                            self.save(&mut r, "post-land-error")?;
                        }
                    }
                    "blocked" => {
                        if r["detail"] != message {
                            r["detail"] = json!(message);
                            self.save(&mut r, "blocked")?;
                        }
                    }
                    _ => {
                        r["state"] = json!("blocked");
                        r["detail"] = json!(message);
                        self.save(&mut r, "blocked")?;
                    }
                }
            } else if revision == num(&r["revision"]) && waiting_for_input(&r) {
                self.store.park(s(&r, "id"))?;
            }
        }
        Ok(())
    }
    pub(super) fn sync_chat_input(
        &self,
        r: &mut Value,
        turn: &Value,
        dir: &Path,
        finished: bool,
    ) -> Result<()> {
        use crate::chat_steer::{OFFER, RECEIPT, read};
        if !a(&r["conversation"])
            .iter()
            .any(|m| m["state"] == "queued" && m["steer_turn"] == turn["id"])
        {
            return Ok(());
        }
        if let Some(receipt) = read(dir, RECEIPT)?
            && let Some(i) = find(&r["conversation"], s(&receipt, "id"))
            && r["conversation"][i]["state"] == "queued"
            && r["conversation"][i]["steer_turn"] == turn["id"]
        {
            let m = &mut r["conversation"][i];
            match s(&receipt, "state") {
                "accepted" => {
                    m["state"] = json!("steered");
                    m["in_reply_to"] = turn["task"].clone();
                }
                "rejected" => m["steer_turn"] = Value::Null,
                "uncertain" | "started" if finished || receipt["state"] == "uncertain" => {
                    m["state"] = json!("failed");
                    m["error"] = json!(
                        "Live delivery could not be confirmed. Check the reply before sending again."
                    );
                }
                _ => return Ok(()),
            }
            self.save(r, "chat-input-reconciled")?;
        }
        if !finished
            && r["state"] != "stopped"
            && turn["generation"] == r["generation"]
            && let Some(m) = a(&r["conversation"])
                .iter()
                .find(|m| m["state"] == "queued")
            && m["steer_turn"] == turn["id"]
            && !read(dir, OFFER)?.is_some_and(|offer| offer["id"] == m["id"])
        {
            supervisor::write_json(&dir.join(OFFER), &json!({"id":m["id"],"text":m["text"]}))?;
        }
        Ok(())
    }
    fn step(&self, r: &mut Value) -> Result<()> {
        if r["state"] != "stopped" && mailbox::expire_waits(r, jiff::Timestamp::now().as_second()) {
            self.save(r, "mail-wait-overdue")?;
        }
        if recovery::report_failures(r) {
            return self.save(r, "failures-reported");
        }
        let landing = s(r, "landing");
        if !landing.is_empty() {
            let c = r["candidates"][index(&r["candidates"], landing)?].clone();
            match saved_target_head(&r["repo"]) {
                Ok(head) => {
                    r["landing"] = json!("");
                    if c["commit"] == head {
                        return self.finish_landing(r, &c, "landing-recovered");
                    }
                    r["held"] = json!(true);
                    if r["state"] == "blocked" {
                        r["state"] = json!("review");
                    }
                    r["detail"] = json!("Review the target branch before landing.");
                    observe(
                        r,
                        "landing-failed",
                        s(&c, "id"),
                        "The target branch does not contain the selected commit. Review the target before landing.",
                    );
                    return self.save(r, "landing-needs-review");
                }
                Err(error) => self.landing_wait(r, error)?,
            }
        }
        let (mut workers, mut control, mut chat) = (false, false, false);
        for i in 0..a(&r["turns"]).len() {
            if r["turns"][i]["state"] != "running" {
                continue;
            }
            let turn = r["turns"][i].clone();
            let role = s(&turn, "role");
            let task = s(&turn, "task");
            let dir = self.jobdir(r, s(&turn, "id"));
            if r["state"] == "stopped"
                && (role != "pricing" || turn["generation"] != r["generation"])
            {
                supervisor::stop_job(&dir)?
            }
            let current = turn["generation"] == r["generation"];
            let received = supervisor::reception(&dir);
            if role == "chat" {
                self.sync_chat_input(r, &turn, &dir, received.is_some())?;
            }
            let Some(res) = received else {
                if role == "worker" {
                    workers = true
                } else if current && role != "pricing" {
                    if role == "chat" {
                        chat = true
                    } else {
                        control = true
                    }
                }
                continue;
            };
            r["turns"][i]["state"] = json!("received");
            r["turns"][i]["finished"] = json!(jiff::Timestamp::now().as_millisecond());
            if !s(&turn, "mail_token").is_empty() && !s(&res, "session").is_empty() {
                r["turns"][i]["mail_session"] = res["session"].clone();
            }
            self.mail_finish(r, &turn, &res);
            if role == "release" {
                release::finish(r, task, &res)?;
                return self.save(r, "release-finished");
            }
            if matches!(
                r["profiles"][s(&turn, "agent")]["kind"].as_str(),
                Some("antigravity" | "hermes")
            ) && res["session"].is_string()
            {
                let name = s(&turn, "agent");
                let mut notices = Vec::new();
                for field in ["model", "effort"] {
                    let adjustment = &res["settings_adjustment"][field];
                    if let Some(to) = adjustment["to"].as_str()
                        && adjustment["from"] == s(&r["profiles"][name], field)
                        && let Some(note) =
                            pool::correct_settings(&mut r["profiles"][name], name, field, to)
                    {
                        notices.push(note);
                    }
                }
                if !notices.is_empty() {
                    adapter::models::discover(
                        r["profiles"].as_object_mut().context("invalid profiles")?,
                        &self.dir,
                    );
                    pool::record_corrections(
                        r,
                        "Model settings changed in the active session",
                        &notices,
                    );
                }
                r["turns"][i]["acp_session"] = res["session"].clone();
                r["turns"][i]["acp_usage"] = res["acp_usage"].clone();
            }
            if res["codex_usage"].is_object() {
                r["turns"][i]["codex_usage"] = res["codex_usage"].clone();
                r["turns"][i]["usage_session"] = res["session"].clone();
            }
            if role != "eval" {
                if let Some(n) = res["tokens"].as_i64().filter(|&n| n >= 0) {
                    r["turns"][i]["settled_tokens"] = n.into();
                    r["tokens"] = json!(num(&r["tokens"]).saturating_add(n))
                } else {
                    r["unknown_turns"] = json!(num(&r["unknown_turns"]) + 1)
                }
            }
            if role == "pricing" {
                crate::pricing::finish(r, &res);
                if !s(&res, "error").is_empty() {
                    observe(r, "pricing-failed", task, s(&res, "error"));
                }
                self.save(r, "pricing-received")?;
                if !matches!(s(r, "state"), "stopped" | "landed") {
                    // A different model may have reported usage during this lookup.
                    let _ = self.fetch_prices(r, 0, true);
                }
                return Ok(());
            }
            if role == "worker"
                && s(&res, "error").is_empty()
                && let Some(j) = find(&r["tasks"], task)
            {
                let t = &mut r["tasks"][j];
                let count = num(&turn["messages"]);
                if count >= 0 && count as usize <= a(&t["notes"]).len() {
                    t["delivered"] = json!(num(&t["delivered"]).max(count))
                }
            }
            if r["state"] != "stopped" && (matches!(role, "worker" | "eval") || current) {
                match role {
                    "observe" => {
                        let mut next = r.clone();
                        let n = a(&r["tasks"]).len();
                        let result = experiment::finish_observation(&mut next, &turn, &res)
                            .and_then(|cases| {
                                let indices = (0..a(&next["tasks"]).len())
                                    .filter(|&i| {
                                        i >= n
                                            || [
                                                "worker",
                                                "class",
                                                "eligible_workers",
                                                "assignment_reason",
                                                "goal",
                                                "paths",
                                                "consult",
                                            ]
                                            .iter()
                                            .any(|key| r["tasks"][i][key] != next["tasks"][i][key])
                                    })
                                    .collect::<Vec<_>>();
                                let mut assignments = indices
                                    .iter()
                                    .map(|&i| next["tasks"][i].clone())
                                    .collect::<Vec<_>>();
                                self.assign(&next, &mut assignments);
                                for (i, task) in indices.into_iter().zip(assignments) {
                                    next["tasks"][i] = task;
                                }
                                self.save_with_cases(&mut next, "coordinator-observed", &cases)
                            });
                        if let Err(e) = result {
                            return self.failed_review(r, &turn, &e, !s(&res, "error").is_empty());
                        }
                        *r = next;
                        return Ok(());
                    }
                    "worker" => self.accept_worker(r, &turn, &res)?,
                    "eval" => self.eval_result(r, &turn, &res)?,
                    "chat" => self.finish_chat(r, task, &res),
                    _ => {
                        let mut next = r.clone();
                        if let Err(error) = self.accept_control(&mut next, role, &res) {
                            r["state"] = json!("blocked");
                            r["detail"] = json!(format!("{role} failed: {error:#}"));
                        } else {
                            let offset = if role == "plan" {
                                num(&next["task_start"]) as usize
                            } else {
                                a(&r["tasks"]).len()
                            };
                            if next["state"] != "question" {
                                let ids = a(&next["tasks"])
                                    .iter()
                                    .skip(offset)
                                    .map(|t| t["id"].clone())
                                    .collect::<Vec<_>>();
                                for id in ids {
                                    if !a(&next["turns"][i]["milestones"]).contains(&id) {
                                        push(&mut next["turns"][i]["milestones"], id);
                                    }
                                }
                            }
                            *r = next;
                        }
                    }
                }
            } else if role == "worker"
                && let Some(j) = find(&r["tasks"], task)
            {
                r["tasks"][j]["state"] = json!("interrupted");
                if !s(&res, "session").is_empty() {
                    r["tasks"][j]["session"] = res["session"].clone()
                }
            } else if role == "eval"
                && let Some(j) = find(&r["candidates"], task)
            {
                r["candidates"][j]["state"] = json!("cancelled");
                r["candidates"][j]["detail"] = json!("verification stopped")
            } else if role == "chat" && current {
                self.finish_chat(
                    r,
                    task,
                    &json!({"error":"Conversation paused when the run stopped."}),
                )
            }
            self.save(r, "received")?;
            if role != "eval" && !matches!(s(r, "state"), "stopped" | "budget") {
                // Usage is supplemental. A malformed receipt must not block a milestone.
                if let Err(e) = self.fetch_prices(r, i, true) {
                    eprintln!("pricing lookup: {e}");
                }
            }
        }
        self.cleanup_landed_workspace(r)?;
        if r["state"] == "checks"
            || (r["state"] == "working"
                && r["recipe_approved"] == false
                && r["proposed_recipe"]
                    .as_object()
                    .is_some_and(|recipe| !recipe.is_empty()))
        {
            let recipe = r["proposed_recipe"].clone();
            self.activate_initial_recipe(r, recipe)?;
            r["state"] = json!("working");
            return self.save(r, "initial-suite-activated");
        }
        let can_apply_suite = matches!(
            s(r, "state"),
            "working" | "evaluating" | "review" | "blocked"
        ) && s(r, "landing").is_empty()
            && r["combination"].is_null()
            && !(r["state"] == "evaluating"
                && a(&r["candidates"]).iter().any(|c| {
                    c["round"] == r["round"]
                        && c["policy"] == r["policy"]
                        && c["state"] == "conflict"
                }));
        if !control
            && can_apply_suite
            && !r["suite_proposal"].is_null()
            && !commands::suite_in_use(r)
        {
            let mut next = r.clone();
            if let Err(error) = self.update_suite(&mut next, None) {
                r["suite_proposal"] = Value::Null;
                r["state"] = json!("blocked");
                r["detail"] = json!(format!("Could not activate the revised suite: {error:#}"));
                return self.save(r, "suite-revision-failed");
            }
            *r = next;
            return self.save(r, "coordinator-suite-activated");
        }
        if !chat
            && !control
            && !matches!(s(r, "state"), "stopped" | "planning" | "repairing")
            && let Some(i) = a(&r["conversation"])
                .iter()
                .position(|m| m["state"] == "queued")
        {
            let message = &r["conversation"][i];
            if message["steer_turn"].is_string()
                && a(&r["turns"])
                    .iter()
                    .any(|t| t["id"] == message["steer_turn"] && t["state"] == "running")
            {
                return Ok(());
            }
            let origin = &message["handoff"];
            if origin.is_object() && !experiment::current_handoff(r, origin) {
                r["conversation"][i]["state"] = json!("superseded");
                return self.save(r, "coordinator-handoff-superseded");
            }
            if budget(r) {
                r["conversation"][i]["state"] = json!("failed");
                r["conversation"][i]["error"] = json!("The run reached its token target.");
                experiment::return_handoff(r, i, "The coordinator chat reached the token target.");
                return self.save(r, "conversation-paused");
            }
            let revision = num(&r["revision"]);
            let id = s(message, "id").to_owned();
            return match self.chat(r, i) {
                Err(error) if r["state"] == "landed" && num(&r["revision"]) == revision => {
                    // A missing attachment must not hold up deployment or readback.
                    *r = self.store.get(s(r, "id"))?;
                    self.finish_chat(r, &id, &json!({"error":format!("{error:#}")}));
                    self.save(r, "chat-start-failed")
                }
                result => result,
            };
        }
        let obs = a(&r["observations"]);
        let ready = !obs.is_empty()
            && (!workers
                || r["state"] != "working"
                || obs.len() >= 30
                || obs.iter().any(|o| o["kind"] != "worker-completed"));
        if !chat
            && !control
            && ready
            && s(r, "observer_error").is_empty()
            && !budget(r)
            && !matches!(
                s(r, "state"),
                "stopped" | "planning" | "checks" | "repairing"
            )
        {
            let cases = self.store.cases(s(r, "project"), 0, false)?;
            let text = experiment::observer_prompt(r, &cases, &self.root(r));
            let id = s(&obs[obs.len().min(30) - 1], "id").to_owned();
            let req = json!({"profile":r["profiles"][s(&r["input"],"coordinator")],"role":"observer","dir":self.coordinator_dir(r)?,"prompt":text,"session":s(r,"observer_session")});
            let revision = r["revision"].clone();
            return match self.agent_turn(r, "observe", &id, req) {
                Err(e) if r["revision"] == revision => {
                    self.failed_review(r, &json!({"task":id}), &e, true)
                }
                result => result,
            };
        }
        // While target readback is unavailable, receive turns and let the coordinator
        // review the failure, but do not initiate another landing or release.
        if !s(r, "landing").is_empty() {
            return Ok(());
        }
        if !a(&r["releases"]).is_empty() {
            let mut staged = r.clone();
            let root = self.root(&staged);
            if let Some((id, job)) = release::next_job(
                &mut staged,
                |entry| self.store.destination_busy(entry),
                &root,
            )? {
                let updated = staged["releases"].clone();
                return self
                    .dispatch_with(r, "release", &id, job, |r| {
                        r["releases"] = updated;
                    })
                    .with_context(|| release::Dispatch(id));
            }
            if staged["releases"] != r["releases"] {
                r["releases"] = staged["releases"].clone();
                self.save(r, "release-updated")?
            }
        }
        let phase = Phase::read(r)?;
        match phase {
            Phase::Review => self.maybe_land(r),
            Phase::Evaluating => {
                if !control {
                    self.review_waiting_questions(r)?;
                }
                self.candidate_step(r, control || chat)
            }
            Phase::Stopped | Phase::Landed | Phase::Blocked | Phase::Question | Phase::Checks => {
                Ok(())
            }
            Phase::Working if !workers && committed(r) => {
                // The last handoff review may still assign a corrective milestone.
                if control || chat {
                    return Ok(());
                }
                ensure!(
                    r["recipe_approved"] != false,
                    "the run has no active eval suite"
                );
                self.candidates(r)?;
                self.save(r, "candidates-queued")
            }
            Phase::Planning | Phase::Working | Phase::Repairing if budget(r) => {
                r["state"] = json!("budget");
                self.save(r, "token-target")
            }
            Phase::Planning if !control => self.plan(r),
            Phase::Repairing if !control => self.repair(r),
            Phase::Working => {
                if !control {
                    self.review_waiting_questions(r)?;
                }
                for i in ready_workers(r) {
                    if let Err(error) = self.worker(r, i) {
                        if r["tasks"][i]["state"] != "pending" {
                            return Err(error);
                        }
                        r["tasks"][i]["state"] = json!("blocked");
                        r["tasks"][i]["finding"] =
                            json!(format!("Could not start the worker: {error:#}"));
                        self.save(r, "worker-start-failed")?;
                    }
                }
                Ok(())
            }
            Phase::Planning | Phase::Repairing | Phase::Budget => Ok(()),
        }
    }
    pub(super) fn failed_review(
        &self,
        r: &mut Value,
        turn: &Value,
        error: &anyhow::Error,
        execution_failed: bool,
    ) -> Result<()> {
        let reason = format!("{error:#}");
        let existing = s(r, "review_failure_id").to_owned();
        let issue_id = if existing.is_empty() {
            let id = uid();
            let report = json!({"id":id,"role":"recovery","kind":"coordinator-review-failed","task":turn["task"],"state":"awaiting-review","agent":r["input"]["coordinator"],"started":jiff::Timestamp::now().as_millisecond(),"detail":reason,"source":turn["id"],"milestones":turn["milestones"]});
            push(&mut r["failure_log"], report);
            r["review_failure_id"] = json!(id);
            id
        } else {
            existing
        };
        // An unavailable session and a rejected decision need different corrections.
        // Allow one decision correction after the fresh session actually returns a reply.
        let report = index(&r["failure_log"], &issue_id)?;
        if r["review_feedback"].is_null()
            || (!execution_failed
                && r["failure_log"][report]["retried_execution"] == true
                && r["failure_log"][report]["retried_decision"] != true)
        {
            let retry = if execution_failed {
                "retried_execution"
            } else {
                // A correction can include new observations. Only blockers from
                // the rejected decision are eligible for a replacement fallback.
                if let Some(last) = find(&r["observations"], s(turn, "task")) {
                    let blockers = a(&r["observations"])[..=last]
                        .iter()
                        .filter(|ob| ob["kind"] == "worker-blocked")
                        .map(|ob| ob["id"].clone())
                        .collect::<Vec<_>>();
                    r["failure_log"][report]["decision_blockers"] = Value::Array(blockers);
                }
                "retried_decision"
            };
            r["failure_log"][report][retry] = json!(true);
            failure_log::decision(
                r,
                &issue_id,
                "awaiting-review",
                "Retrying coordinator review with the error and a fresh session.",
                turn,
            );
            r["review_feedback"] = json!(reason);
            r["observer_session"] = Value::Null;
        } else {
            failure_log::decision(r, &issue_id, "needs-attention", &reason, turn);
            r["observer_error"] = json!(reason);
            if let Some(last) = find(&r["observations"], s(turn, "task")) {
                let ids = a(&r["observations"])[..=last]
                    .iter()
                    .map(|o| s(o, "id").to_owned())
                    .collect::<Vec<_>>();
                for id in ids {
                    failure_log::decision(
                        r,
                        &id,
                        "needs-attention",
                        &format!("Coordinator review failed: {reason}"),
                        turn,
                    );
                }
            }
        }
        self.save(r, "observer-error")
    }

    fn review_waiting_questions(&self, r: &mut Value) -> Result<()> {
        if s(r, "project").is_empty() {
            return Ok(());
        }
        let mut additions = vec![];
        for t in active(r) {
            let id = s(t, "id");
            if t["state"] == "question"
                && (t["mail_wait"].is_null() || t["mail_wait"]["escalated"] == true)
                && !s(t, "question").trim().is_empty()
                && !children_pending(r, id)
                && !a(&r["observations"])
                    .iter()
                    .any(|o| o["kind"] == "worker-question" && o["ref"] == id)
                && !a(&r["conversation"]).iter().any(|m| {
                    m["handoff"]["ref"] == id && matches!(s(m, "state"), "queued" | "running")
                })
                && s(r, "observer_error").is_empty()
                && !a(&r["inbox"])
                    .iter()
                    .any(|q| q["state"] == "open" && a(&q["tasks"]).contains(&t["id"]))
            {
                additions.push((id.to_owned(), s(t, "question").to_owned()));
            }
        }
        if !additions.is_empty() {
            for (id, question) in additions {
                observe(r, "worker-question", &id, &question);
            }
            self.save(r, "worker-question-review")?;
        }
        Ok(())
    }
    fn accept_control(&self, r: &mut Value, role: &str, res: &Value) -> Result<()> {
        ensure!(s(res, "error").is_empty(), "{}", s(res, "error"));
        let out = adapter::decode_typed_outcome(role, s(res, "text"))?;
        r["session"] = json!(s(res, "session"));
        match role {
            "plan" => {
                record_title(r, &out);
                let q = s(&out, "question").trim();
                if !q.is_empty() {
                    r["state"] = json!("question");
                    r["question"] = json!(q);
                    push(
                        &mut r["inbox"],
                        json!({"id":uid(),"text":q,"source":"plan","state":"open","revision":1,"blocking":true}),
                    );
                    return Ok(());
                }
                let mut tasks = a(&out["tasks"]).to_vec();
                let n = num(&r["task_start"]) as usize;
                let mut prev = a(&r["tasks"])
                    .get(..n)
                    .context("invalid round task offset")?
                    .to_vec();
                validate_tasks(r, &tasks, &prev)?;
                if yes(&r["input"]["compare"]) {
                    for t in &mut tasks {
                        t["round"] = r["round"].clone()
                    }
                }
                let minimum = r["input"]["min_workers"].as_u64().unwrap_or(1);
                let mut reserved = Vec::new();
                if minimum > 1 {
                    let mut owners = std::collections::HashSet::new();
                    for (index, task) in tasks.iter().enumerate() {
                        let owner = s(task, "worker");
                        if owners.insert(owner) {
                            reserved.push((index, owner.to_owned()));
                            if reserved.len() == minimum as usize {
                                break;
                            }
                        }
                    }
                    ensure!(
                        reserved.len() >= minimum as usize,
                        "assign at least one milestone to each of the {minimum} required workers"
                    );
                }
                self.assign(r, &mut tasks);
                // Retain benchmark evidence when routing already chose the planned owner.
                for (index, owner) in reserved {
                    if tasks[index]["worker"] != owner {
                        tasks[index]["worker"] = json!(owner);
                        tasks[index]["route"] = json!({"mode": r["input"]["routing"], "reason":"Assigned to this agent to use the selected worker pool."});
                    }
                }
                prev.extend(tasks);
                r["tasks"] = json!(prev);
                r["state"] = json!("working");
                if !yes(&r["recipe_approved"]) {
                    self.activate_initial_recipe(r, out["recipe"].clone())?;
                }
            }
            "repair" => {
                let old = &r["tasks"][index(&r["tasks"], s(&out, "task"))?];
                let c = &r["candidates"][index(&r["candidates"], s(r, "repair_id"))?];
                ensure!(
                    !s(c, "commit").is_empty() && !s(&out, "instruction").trim().is_empty(),
                    "invalid repair assignment"
                );
                let mut tasks = [
                    json!({"id":format!("repair-{}",uid()),"worker":old["worker"],"goal":out["instruction"],"class":"debugging","repair_base":c["commit"]}),
                ];
                self.assign(r, &mut tasks);
                candidate::retire(r, None);
                for t in tasks {
                    push(&mut r["tasks"], t)
                }
                r["state"] = json!("working");
                r["repair_id"] = json!("");
                r["revision_goal"] = json!("");
            }
            _ => bail!("unknown turn role {role}"),
        }
        Ok(())
    }
    fn landing_wait(&self, r: &mut Value, error: anyhow::Error) -> Result<()> {
        let message = error.to_string();
        if r["detail"] != message {
            r["detail"] = json!(message);
            observe(r, "landing-failed", "", &message);
            self.save(r, "landing-wait")?;
        }
        Ok(())
    }
    fn maybe_land(&self, r: &mut Value) -> Result<()> {
        let pending_observations = !a(&r["observations"]).is_empty()
            && (!budget(r)
                || a(&r["observations"]).iter().any(|o| {
                    !matches!(
                        s(o, "kind"),
                        "worker-completed" | "comparison-ready" | "eval-passed" | "eval-complete"
                    )
                }));
        if matches!(s(&r["input"], "delivery"), "" | "review")
            || yes(&r["held"])
            || waiting(r)
            || !r["combination"].is_null()
            || !r["suite_proposal"].is_null()
            || !s(r, "observer_error").is_empty()
            || pending_observations
            || a(&r["conversation"]).iter().any(|m| {
                matches!(s(m, "state"), "running" | "queued") || m["proposal_state"] == "pending"
            })
        {
            return Ok(());
        }
        let sel = &r["selection"];
        match s(sel, "state") {
            "recommended" => {
                r["selection"]["candidate"] = sel["recommended"].clone();
                r["selection"]["state"] = json!("selected");
                self.save(r, "selected")
            }
            "selected"
                if sel["round"] == r["round"]
                    && sel["policy"] == r["policy"]
                    && !s(&r["repo"], "Target").is_empty() =>
            {
                let id = s(sel, "candidate").to_owned();
                let candidate = &r["candidates"][index(&r["candidates"], &id)?];
                if a(&candidate["tasks"])
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|task| held(r, task))
                {
                    return Ok(());
                }
                if let Err(e) = self.land(r, &id, None) {
                    return self.landing_wait(r, e);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn repair(&self, r: &mut Value) -> Result<()> {
        let c = &r["candidates"][index(&r["candidates"], s(r, "repair_id"))?];
        let log = supervisor::log_tail(Path::new(s(c, "log")), 12_000).unwrap_or_default();
        let prompt = format!(
            "Revise the integrated candidate {}. Select a worker by milestone ID and return only JSON {{\"task\":\"milestone-id\",\"instruction\":\"specific implementation goal\"}}. Make a normal commit on this candidate.\nBrief: {}\nDeveloper request: {}\nMilestones: {}\nEval error: {}\nEval log:\n{}",
            s(c, "commit"),
            s(&r["input"], "prompt"),
            s(r, "revision_goal"),
            r["tasks"],
            s(c, "detail"),
            log
        );
        let req = json!({"profile":r["profiles"][s(&r["input"],"coordinator")],"role":"coordinator","dir":self.coordinator_dir(r)?,"prompt":prompt,"session":s(r,"session")});
        self.agent_turn(r, "repair", "", req)
    }
}
