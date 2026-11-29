use super::*;
use crate::store::mail::{
    Change, Delivery, DeliveryState, Identity, Kind, Message, Outgoing, Recipient,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use subtle::ConstantTimeEq;

const COORDINATOR: &str = "coordinator";
const PAGE: usize = 12;
const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

fn live_mail(
    run: &Value,
    request: &Value,
    setting: Option<&OsStr>,
    supported: impl FnOnce() -> bool,
) -> bool {
    if request["profile"]["kind"] != "codex" {
        return false;
    }
    let session = s(request, "session");
    if !session.is_empty()
        && !a(&run["turns"])
            .iter()
            .any(|turn| turn["mail_session"] == session && !s(turn, "mail_token").is_empty())
    {
        return false;
    }
    match setting.and_then(OsStr::to_str) {
        Some("0") => false,
        Some("1") => true,
        _ => supported(),
    }
}

#[derive(Default)]
pub(crate) struct MailboxCheck(Option<(std::time::Instant, std::time::SystemTime)>);

impl MailboxCheck {
    pub(crate) fn due(&mut self, now: std::time::Instant, wall: std::time::SystemTime) -> bool {
        if self.0.is_some_and(|(last, last_wall)| {
            now.duration_since(last) < CHECK_INTERVAL
                && wall
                    .duration_since(last_wall)
                    .is_ok_and(|elapsed| elapsed < CHECK_INTERVAL)
        }) {
            return false;
        }
        self.0 = Some((now, wall));
        true
    }
}

pub(super) fn address(role: &str, task: &str) -> Option<String> {
    match role {
        "worker" => Some(format!("milestone:{task}")),
        "observe" | "chat" | "plan" | "repair" => Some(COORDINATOR.into()),
        _ => None,
    }
}

fn identity(r: &Value, address: &str) -> Result<Identity> {
    if address == COORDINATOR {
        return Ok(Identity {
            id: address.into(),
            name: format!("Coordinator ({})", s(&r["input"], "coordinator")),
            milestone: None,
            parent: None,
        });
    }
    let id = address
        .strip_prefix("milestone:")
        .context("unknown mailbox")?;
    let task = &r["tasks"][index(&r["tasks"], id)?];
    let title: String = s(task, "goal").chars().take(85).collect();
    Ok(Identity {
        id: address.into(),
        name: if title.is_empty() { id.into() } else { title },
        milestone: Some(id.into()),
        parent: task["parent"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    })
}

fn terminal(task: &Value) -> bool {
    matches!(s(task, "state"), "committed" | "abandoned" | "superseded")
}

fn task_for<'a>(r: &'a Value, who: &Identity) -> Option<&'a Value> {
    find(&r["tasks"], who.milestone.as_deref()?).map(|i| &r["tasks"][i])
}

fn may_address(r: &Value, sender: &Identity, to: &Identity) -> bool {
    if sender.id == to.id {
        return false;
    }
    let Some(target) = task_for(r, to) else {
        return to.id == COORDINATOR;
    };
    let current = active(r).iter().any(|task| task["id"] == target["id"]);
    current
        && !terminal(target)
        && task_for(r, sender).is_none_or(|source| {
            s(source, "variant") == s(target, "variant")
                && s(source, "alternative") == s(target, "alternative")
        })
}

fn stage(r: &mut Value, change: Change) {
    push(&mut r["_mail_changes"], json!(change));
}

pub(super) fn changes(r: &Value) -> Result<Vec<Change>> {
    r.get("_mail_changes")
        .cloned()
        .map(serde_json::from_value::<Vec<Change>>)
        .transpose()
        .map(|v| v.unwrap_or_default())
        .map_err(Into::into)
}

fn direct(identity: Identity) -> Recipient {
    Recipient {
        identity,
        relay: None,
    }
}

fn stage_send(r: &mut Value, outgoing: Outgoing) -> String {
    let id = outgoing.id();
    stage(r, Change::Send(outgoing));
    id
}

pub(super) fn legacy(
    r: &mut Value,
    turn: &Value,
    from: &str,
    to: &str,
    payload: (Kind, &str, Option<String>, &str),
) -> Result<String> {
    let (kind, text, reply_to, operation) = payload;
    let sender = identity(r, from)?;
    let recipient = identity(r, to)?;
    let message = Outgoing {
        key: format!("legacy:{}:{operation}", s(turn, "id")),
        round: num(&r["round"]),
        sender,
        recipients: vec![direct(recipient)],
        kind,
        text: text.chars().take(6000).collect(),
        reply_to,
        source_turn: turn["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
    };
    Ok(stage_send(r, message))
}

fn tool_mail(messages: &[Message], who: &str) -> Value {
    json!(messages.iter().map(|m| json!({
        "id":m.id,"sequence":m.sequence,"from":m.sender,"kind":m.kind,
        "text":m.text,"reply_to":m.reply_to,
        "relay_for":m.recipients.iter().filter(|d| d.relay.as_ref().is_some_and(|p| p.id == who))
            .map(|d| &d.identity).collect::<Vec<_>>()
    })).collect::<Vec<_>>())
}

pub(super) fn close(r: &mut Value, task: &str) {
    stage(
        r,
        Change::Close {
            recipient: format!("milestone:{task}"),
            round: num(&r["round"]),
        },
    );
}

pub(super) fn close_round(r: &mut Value) {
    stage(
        r,
        Change::CloseRound {
            round: num(&r["round"]),
        },
    );
    if let Some(tasks) = r["tasks"].as_array_mut() {
        for task in tasks {
            task["mail_wait"] = Value::Null;
        }
    }
}

pub(super) fn coordinator_message(r: &mut Value, turn: &Value, action: &Value) -> Result<()> {
    let text = s(action, "text").trim();
    let operation = s(action, "id");
    let targets = strings(&action["to"]);
    ensure!(
        valid_id(operation)
            && !text.is_empty()
            && text.len() <= 6000
            && !targets.is_empty()
            && targets.len() <= 20,
        "invalid coordinator message"
    );
    let sender = identity(r, COORDINATOR)?;
    let mut recipients = Vec::new();
    let mut indexes = std::collections::HashSet::new();
    for target in targets {
        let task = target.strip_prefix("milestone:").unwrap_or(&target);
        let i = index(&r["tasks"], task)?;
        let recipient = identity(r, &format!("milestone:{task}"))?;
        ensure!(
            indexes.insert(i) && may_address(r, &sender, &recipient),
            "recipient is outside the active assignments"
        );
        recipients.push(direct(recipient));
    }
    let required = action["required"] == true;
    let id = stage_send(
        r,
        Outgoing {
            key: format!("decision:{}:{operation}", s(turn, "id")),
            round: num(&r["round"]),
            sender,
            recipients,
            kind: Kind::Decision,
            text: text.into(),
            reply_to: None,
            source_turn: Some(s(turn, "id").into()),
        },
    );
    if required {
        for i in indexes {
            require(&mut r["tasks"][i], &id);
        }
    }
    Ok(())
}

pub(super) fn observer_reply(
    r: &mut Value,
    turn: &Value,
    observation: &Value,
    text: &str,
    operation: &str,
) -> Result<()> {
    let id = s(observation, "ref");
    let i = index(&r["tasks"], id)?;
    if terminal(&r["tasks"][i]) {
        return Ok(());
    }
    let original = observation["message"]
        .as_str()
        .context("mailbox observation has no source message")?;
    legacy(
        r,
        turn,
        COORDINATOR,
        &format!("milestone:{id}"),
        (Kind::Reply, text, Some(original.into()), operation),
    )?;
    apply_reply(&mut r["tasks"][i], original, COORDINATOR, text);
    Ok(())
}

fn require(task: &mut Value, id: &str) {
    task["mail_required"] = json!(num(&task["mail_required"]).saturating_add(1));
    push(&mut task["mail_decisions"], json!(id));
}

pub(super) fn expire_waits(r: &mut Value, now: i64) -> bool {
    let mut expired = Vec::new();
    for task in r["tasks"].as_array_mut().into_iter().flatten() {
        let wait = &mut task["mail_wait"];
        if wait.is_object()
            && wait["escalated"] != true
            && now.saturating_sub(num(&wait["at"])) >= 300
        {
            wait["escalated"] = json!(true);
            expired.push((s(task, "id").to_owned(), s(task, "question").to_owned()));
        }
    }
    for (id, question) in &expired {
        observe(
            r,
            "worker-question",
            id,
            &format!("Waiting for a linked reply: {question}"),
        );
    }
    !expired.is_empty()
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl Engine {
    pub(super) fn worker_messages(
        &self,
        r: &mut Value,
        turn: &Value,
        items: &[Value],
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        ensure!(
            items.len() <= 12,
            "send at most 12 messages in a worker receipt"
        );
        let who = address("worker", s(turn, "task")).context("worker has no address")?;
        let sender = identity(r, &who)?;
        let mut ids = std::collections::HashSet::new();
        let mut messages = Vec::new();
        for item in items {
            let key = s(item, "id");
            let body = s(item, "text").trim();
            ensure!(
                valid_id(key) && ids.insert(key) && !body.is_empty() && body.len() <= 6000,
                "invalid worker message"
            );
            let round = num(&r["round"]);
            let (targets, kind, parent) = if let Some(parent) = item["reply_to"].as_str() {
                let original = self.store.mail_message(s(r, "id"), parent)?;
                ensure!(
                    original.round == round
                        && original.recipients.iter().any(|d| actual(d).id == who),
                    "reply requires a message addressed to this mailbox"
                );
                (vec![original.sender.id], Kind::Reply, Some(original.id))
            } else {
                let kind = match item["kind"].as_str().unwrap_or("note") {
                    "note" => Kind::Note,
                    "question" => Kind::Question,
                    "finding" => Kind::Finding,
                    _ => bail!("unsupported worker message kind"),
                };
                (strings(&item["to"]), kind, None)
            };
            ensure!(
                !targets.is_empty() && targets.len() <= 20,
                "select 1 to 20 recipients"
            );
            let mut seen = std::collections::HashSet::new();
            let mut recipients = Vec::new();
            for to in targets {
                let recipient = identity(r, &to)?;
                ensure!(
                    seen.insert(to) && may_address(r, &sender, &recipient),
                    "recipient is outside this assignment's audience"
                );
                recipients.push(direct(recipient));
            }
            messages.push(Outgoing {
                key: format!("worker:{}:{key}", s(turn, "id")),
                round,
                sender: sender.clone(),
                recipients,
                kind,
                text: body.into(),
                reply_to: parent,
                source_turn: Some(s(turn, "id").into()),
            });
        }
        for message in messages {
            let id = message.id();
            for to in &message.recipients {
                if to.identity.id == COORDINATOR
                    && matches!(message.kind, Kind::Question | Kind::Reply)
                {
                    record_agent_mail(r, turn, &id, &message.text);
                }
                if let Some(parent) = &message.reply_to
                    && let Some(i) = to
                        .identity
                        .milestone
                        .as_deref()
                        .and_then(|id| find(&r["tasks"], id))
                {
                    apply_reply(&mut r["tasks"][i], parent, &who, &message.text);
                }
            }
            stage_send(r, message);
        }
        Ok(())
    }

    pub(super) fn mail_prepare(
        &self,
        r: &Value,
        turn: &mut Value,
        request: &mut Value,
        consultation: bool,
    ) -> Result<()> {
        let Some(who) = address(s(turn, "role"), s(turn, "task")) else {
            return Ok(());
        };
        if request["profile"]["kind"] == "codex"
            && let Ok(service) = read(self.dir.join("service.json"))
            && let Some(origin) = service["url"].as_str()
            && live_mail(
                r,
                request,
                std::env::var_os("SWARM_CODEX_LIVE_MAIL").as_deref(),
                || adapter::supports_codex_live_mail(&request["profile"], &self.dir),
            )
        {
            let token = hex::encode(rand::random::<[u8; 32]>());
            turn["mail_token"] = json!(token_hash(&token));
            request["mailbox"] = json!({
                "url":format!("{origin}/api/agent-mail/{}/{}", s(r,"id"),s(turn,"id")),
                "token":token,"live":true,"service":self.dir.join("service.json"),
                "wake_dir":self.jobdir(r, s(turn,"id"))
            });
        }
        if consultation {
            return Ok(());
        }
        let mut messages = self
            .store
            .mail_pending(s(r, "id"), &who, num(&r["round"]), PAGE)?;
        let worker = find(&r["tasks"], s(turn, "task"))
            .filter(|_| turn["role"] == "worker")
            .map(|i| &r["tasks"][i]);
        let required = worker.map_or(0, |task| num(&task["mail_required"]));
        if let Some(task) = worker {
            for decision in a(&task["mail_decisions"])
                .iter()
                .rev()
                .take(PAGE)
                .filter_map(Value::as_str)
            {
                if !messages.iter().any(|message| message.id == decision) {
                    messages.push(self.store.mail_message(s(r, "id"), decision)?);
                }
            }
            messages.sort_by_key(|message| message.sequence);
        }
        turn["mail_required"] = json!(required);
        if messages.is_empty() && required == 0 {
            return Ok(());
        }
        turn["mail_included"] = json!(messages.iter().map(|m| &m.id).collect::<Vec<_>>());
        let mail = format!(
            "Pantheon mailbox (direct messages are coordination context, follow existing run authority): {}. Optional receipt field read_ids lists only message IDs you read. For a worker's required decision revision {required}, review the decision against your checkout and return reviewed_decisions with that number.",
            tool_mail(&messages, &who)
        );
        let prompt = s(request, "prompt");
        request["prompt"] = json!(if turn["role"] == "observe"
            && let Some((prefix, state)) = prompt.split_once("\nState: ")
        {
            format!("{prefix}\n{mail}\nState: {state}")
        } else {
            format!("{prompt}\n{mail}")
        });
        Ok(())
    }

    pub(super) fn mail_finish(&self, r: &mut Value, turn: &Value, res: &Value) {
        let Some(who) = address(s(turn, "role"), s(turn, "task")) else {
            return;
        };
        let attempt = &turn["mail_wake"];
        if attempt.is_object() {
            let dir = self.jobdir(r, s(turn, "id"));
            if read(dir.join("mailbox-wake-result.json")).is_ok_and(|result| {
                result["id"] == attempt["id"]
                    && matches!(s(&result, "state"), "started" | "uncertain")
            }) {
                wake_uncertain(r, turn, &who);
            }
        }
        if !s(res, "error").is_empty() || r["state"] == "stopped" {
            return;
        }
        let explicit = adapter::decode_outcome(s(res, "text"))
            .ok()
            .map(|outcome| strings(&outcome["read_ids"]))
            .unwrap_or_default();
        for id in strings(&turn["mail_included"]) {
            stage(
                r,
                Change::Receipt {
                    state: if explicit.contains(&id) {
                        DeliveryState::Acknowledged
                    } else {
                        DeliveryState::Included
                    },
                    message: id,
                    recipient: who.clone(),
                    turn: Some(s(turn, "id").into()),
                },
            );
        }
    }

    pub(crate) fn check_mailboxes(&self) -> Result<()> {
        for run_id in self.store.mail_pending_runs()? {
            let mut r = self.store.get(&run_id)?;
            self.offer_mail(&mut r)?;
        }
        Ok(())
    }

    pub(super) fn offer_mail(&self, r: &mut Value) -> Result<()> {
        if matches!(s(r, "state"), "stopped" | "landed" | "budget") {
            return Ok(());
        }
        for i in 0..a(&r["turns"]).len() {
            let turn = r["turns"][i].clone();
            let turn_id = s(&turn, "id");
            if turn["state"] != "running"
                || s(&turn, "mail_token").is_empty()
                || turn["round"] != r["round"]
                || (turn["role"] != "worker" && turn["generation"] != r["generation"])
            {
                continue;
            }
            let Some(who) = address(s(&turn, "role"), s(&turn, "task")) else {
                continue;
            };
            let dir = self.jobdir(r, turn_id);
            if dir.join("result.json").exists() {
                continue;
            }
            let attempt = &turn["mail_wake"];
            if attempt.is_object() {
                let result = read(dir.join("mailbox-wake-result.json")).unwrap_or(Value::Null);
                let state = if result["id"] == attempt["id"] {
                    s(&result, "state")
                } else {
                    ""
                };
                match state {
                    "started" => continue,
                    "accepted" | "uncertain" | "rejected" => {
                        if state == "uncertain" {
                            wake_uncertain(r, &turn, &who);
                        }
                        for message in a(&attempt["messages"]) {
                            push(&mut r["turns"][i]["mail_notified"], message.clone());
                        }
                        r["turns"][i]["mail_wake"] = Value::Null;
                        self.save(r, "mail-wake-recorded")?;
                    }
                    _ => {
                        let wake = dir.join("mailbox-wake.json");
                        if !read(&wake).is_ok_and(|old| old["id"] == attempt["id"]) {
                            supervisor::write_json(&wake, &json!({"id":attempt["id"]}))?;
                        }
                        continue;
                    }
                }
            }
            let messages = self
                .store
                .mail_pending(s(r, "id"), &who, num(&r["round"]), PAGE)?;
            let notified = a(&r["turns"][i]["mail_notified"]);
            let included = a(&turn["mail_included"]);
            let ids = messages
                .iter()
                .filter(|m| !notified.iter().chain(included).any(|known| known == &m.id))
                .map(|m| &m.id)
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                let id = uid();
                r["turns"][i]["mail_wake"] = json!({"id":id,"messages":ids});
                self.save(r, "mail-wake-queued")?;
                supervisor::write_json(&dir.join("mailbox-wake.json"), &json!({"id":id}))?;
            }
        }
        Ok(())
    }

    fn relay_recipient(&self, r: &Value, address: &str) -> Result<Recipient> {
        let (turn, child) = address
            .strip_prefix("subagent:")
            .and_then(|value| value.split_once(':'))
            .context("unknown mailbox")?;
        let parent = &r["turns"][index(&r["turns"], turn)?];
        ensure!(
            parent["state"] == "running" && parent["round"] == r["round"],
            "child session is closed"
        );
        crate::agent_log::child_dir(&self.jobdir(r, turn), child)?;
        let parent = identity(
            r,
            &self::address(s(parent, "role"), s(parent, "task"))
                .context("child has no mailbox parent")?,
        )?;
        let children = crate::agent_log::roster(r, &self.root(r))?;
        let child = a(&children)
            .iter()
            .find(|entry| entry["turn"] == turn && entry["id"] == child)
            .context("child identity is unavailable")?;
        ensure!(child["state"] == "running", "child session is closed");
        Ok(Recipient {
            identity: Identity {
                id: address.into(),
                name: s(child, "title").into(),
                milestone: parent.milestone.clone(),
                parent: Some(parent.id.clone()),
            },
            relay: Some(parent),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, SystemTime};

    #[test]
    fn live_mail_defaults_to_supported_codex_threads_and_respects_overrides() {
        let empty_run = json!({"turns":[]});
        let fresh = json!({"profile":{"kind":"codex"}});
        assert!(live_mail(&empty_run, &fresh, None, || true));
        assert!(!live_mail(&empty_run, &fresh, None, || false));
        assert!(!live_mail(
            &empty_run,
            &fresh,
            Some(OsStr::new("0")),
            || { panic!("disabled live mail should not probe the CLI") }
        ));
        assert!(live_mail(&empty_run, &fresh, Some(OsStr::new("1")), || {
            panic!("explicit live mail should not probe the CLI")
        }));

        let resume = json!({"profile":{"kind":"codex"},"session":"saved"});
        assert!(!live_mail(&empty_run, &resume, None, || {
            panic!("legacy threads should keep turn-boundary delivery")
        }));
        let registered = json!({"turns":[{"mail_session":"saved","mail_token":"hash"}]});
        assert!(live_mail(&registered, &resume, None, || true));
        let custom = json!({"profile":{"kind":"custom"}});
        assert!(!live_mail(&empty_run, &custom, None, || {
            panic!("other harnesses should not probe Codex")
        }));
    }

    #[test]
    fn scan_recovers_a_dropped_notification_and_empty_checks_launch_nothing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let engine = Engine {
            dir: tmp.path().into(),
            store: Store::open(tmp.path())?,
        };
        let mut run = json!({"id":"example","round":1,"state":"working",
            "input":{"coordinator":"planner"},"tasks":[{"id":"api","state":"running"}],
            "turns":[{"id":"worker-turn","role":"worker","task":"api","round":1,
                "state":"running","mail_token":token_hash("worker")}]});
        let dir = engine.jobdir(&run, "worker-turn");
        fs::create_dir_all(&dir)?;
        engine.save(&mut run, "fixture")?;
        let mut clock = MailboxCheck::default();
        let start = Instant::now();
        let wall = SystemTime::now();
        assert!(clock.due(start, wall));
        engine.check_mailboxes()?;
        let wake = dir.join("mailbox-wake.json");
        assert!(!wake.exists());
        let turn = json!({"id":"coordinator-turn"});
        let message = legacy(
            &mut run,
            &turn,
            "coordinator",
            "milestone:api",
            (Kind::Decision, "Use stable IDs", None, "decision"),
        )?;
        // Store directly to simulate a crash or lost signal between commit and wake.
        let changes = changes(&run)?;
        engine
            .store
            .save_with_mail(&mut run, "fixture", &[], &changes)?;
        assert!(!clock.due(
            start + Duration::from_secs(299),
            wall + Duration::from_secs(299)
        ));
        assert!(!wake.exists());
        assert!(clock.due(start + Duration::from_secs(299), wall + CHECK_INTERVAL));
        engine.check_mailboxes()?;
        let attempt = read(&wake)?;
        engine.check_mailboxes()?;
        assert_eq!(read(&wake)?, attempt);

        supervisor::write_json(
            &dir.join("mailbox-wake-result.json"),
            &json!({"id":attempt["id"],"state":"uncertain"}),
        )?;
        engine.check_mailboxes()?;
        assert_eq!(
            engine.store.mail_message("example", &message)?.recipients[0].state,
            DeliveryState::Uncertain
        );
        engine.check_mailboxes()?;
        assert_eq!(read(&wake)?, attempt);
        Ok(())
    }

    #[test]
    fn agent_binding_reads_its_own_mail_and_matches_a_linked_reply() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let engine = Engine {
            dir: tmp.path().into(),
            store: Store::open(tmp.path())?,
        };
        let mut run = json!({"id":"example","round":1,"generation":1,"state":"working",
        "input":{"coordinator":"planner"},
        "tasks":[{"id":"api","state":"running","variant":"a"},{"id":"other","state":"running","variant":"b"}],
        "turns":[
          {"id":"writer","role":"worker","task":"api","round":1,"state":"running","mail_token":token_hash("worker")},
          {"id":"observer","role":"observe","round":1,"generation":1,"state":"running","mail_token":token_hash("coordinator")}
        ]});
        for turn in ["writer", "observer"] {
            fs::create_dir_all(engine.jobdir(&run, turn))?;
        }
        engine.save(&mut run, "fixture")?;
        let call = |turn, token, op, args, key| {
            engine.agent_mail(
                "example",
                turn,
                token,
                &serde_json::to_vec(&json!({
                    "op":op,"args":args,"request_id":key
                }))?,
            )
        };
        assert!(call("writer", "coordinator", "members", json!({}), "wrong-token").is_err());
        assert!(
            call(
                "writer",
                "worker",
                "send",
                json!({"to":["milestone:other"],"text":"other variant"}),
                "cross"
            )
            .is_err()
        );
        let question = json!({"to":["coordinator"],"kind":"question","text":"Which format?"});
        let sent = call("writer", "worker", "send", question.clone(), "q")?;
        assert_eq!(call("writer", "worker", "send", question, "q")?, sent);
        assert!(
            call(
                "writer",
                "worker",
                "send",
                json!({"to":["coordinator"],"text":"changed retry"}),
                "q"
            )
            .is_err()
        );
        let reply_receipt = json!({"ids":[sent["id"]]});
        assert!(
            call(
                "observer",
                "coordinator",
                "ack",
                reply_receipt.clone(),
                "unread"
            )
            .is_err()
        );
        let pending = call("observer", "coordinator", "checkpoint", json!({}), "pull")?;
        assert_eq!(pending["messages"][0]["id"], sent["id"]);
        call("observer", "coordinator", "ack", reply_receipt, "read")?;
        assert_eq!(
            engine
                .store
                .mail_message("example", s(&sent, "id"))?
                .recipients[0]
                .state,
            DeliveryState::Acknowledged
        );
        let waiting = call(
            "writer",
            "worker",
            "wait_reply",
            json!({"message":sent["id"],"from":"coordinator"}),
            "wait",
        )?;
        assert_eq!(waiting["state"], "waiting");
        let reply = call(
            "observer",
            "coordinator",
            "reply",
            json!({"message":sent["id"],"text":"Use ISO dates."}),
            "reply",
        )?;
        assert!(engine.store.get("example")?["tasks"][0]["mail_wait"].is_null());
        assert_eq!(
            call(
                "writer",
                "worker",
                "wait_reply",
                json!({"message":sent["id"],"from":"coordinator"}),
                "already"
            )?["id"],
            reply["id"]
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: String,
    args: Value,
    request_id: String,
    #[serde(rename = "session")]
    _session: Option<String>,
    #[serde(rename = "turn")]
    _turn: Option<String>,
}

fn actual(delivery: &Delivery) -> &Identity {
    delivery.relay.as_ref().unwrap_or(&delivery.identity)
}

fn wake_uncertain(r: &mut Value, turn: &Value, recipient: &str) {
    for message in strings(&turn["mail_wake"]["messages"]) {
        stage(
            r,
            Change::Receipt {
                message,
                recipient: recipient.into(),
                state: DeliveryState::Uncertain,
                turn: Some(s(turn, "id").into()),
            },
        );
    }
}

fn wait_matches(wait: &Value, original: &str, from: &str) -> bool {
    wait["message"] == original && wait["from"] == from
}

fn record_agent_mail(r: &mut Value, turn: &Value, id: &str, text: &str) {
    if !s(r, "project").is_empty() {
        observe(r, "agent-mail", s(turn, "task"), text);
        if let Some(event) = r["observations"]
            .as_array_mut()
            .and_then(|events| events.last_mut())
        {
            event["message"] = json!(id);
        }
    }
}

fn apply_reply(task: &mut Value, original: &str, from: &str, text: &str) {
    if wait_matches(&task["mail_wait"], original, from) {
        task["mail_wait"] = Value::Null;
        if task["state"] == "question" {
            task["state"] = json!("pending");
            task["question"] = json!("");
            task["reply"] = json!(text);
        }
    }
}

impl Engine {
    pub(crate) fn agent_mail(
        &self,
        run_id: &str,
        turn_id: &str,
        token: &str,
        body: &[u8],
    ) -> Result<Value> {
        let mut r = self.store.get(run_id)?;
        let turn_index = index(&r["turns"], turn_id)?;
        let turn = r["turns"][turn_index].clone();
        let registration = s(&turn, "mail_token");
        ensure!(
            !registration.is_empty()
                && bool::from(registration.as_bytes().ct_eq(token_hash(token).as_bytes()))
                && turn["state"] == "running"
                && !matches!(s(&r, "state"), "stopped" | "landed")
                && num(&turn["round"]) == num(&r["round"])
                && (turn["role"] == "worker" || turn["generation"] == r["generation"]),
            "mailbox binding is unavailable"
        );
        let who = address(s(&turn, "role"), s(&turn, "task")).context("turn has no mailbox")?;
        let sender = identity(&r, &who)?;
        let request: Request = serde_json::from_slice(body)?;
        ensure!(
            !request.request_id.is_empty() && request.request_id.len() <= 160,
            "invalid mailbox request ID"
        );
        let args = &request.args;
        let round = num(&r["round"]);
        match request.op.as_str() {
            "members" => {
                let mut results = vec![];
                if who != COORDINATOR {
                    results.push(
                        json!({"identity":identity(&r,COORDINATOR)?,"delivery":"coordinator"}),
                    );
                }
                for task in active(&r) {
                    let member = identity(&r, &format!("milestone:{}", s(task, "id")))?;
                    if may_address(&r, &sender, &member) {
                        results.push(
                            json!({"identity":member,"state":task["state"],"delivery":"mailbox"}),
                        );
                    }
                }
                for child in a(&crate::agent_log::roster(&r, &self.root(&r))?) {
                    let child_id = format!("subagent:{}:{}", s(child, "turn"), s(child, "id"));
                    if let Ok(route) = self.relay_recipient(&r, &child_id)
                        && (&who == route.relay.as_ref().map(|r| &r.id).unwrap_or(&who)
                            || may_address(&r, &sender, &route.identity))
                    {
                        results.push(json!({"identity":route.identity,"delivery":"via_parent","via":route.relay}));
                    }
                }
                Ok(json!({"self":sender,"members":results}))
            }
            "send" | "reply" => {
                let text = s(args, "text").trim();
                ensure!(
                    !text.is_empty() && text.len() <= 6000,
                    "write a message of 1 to 6,000 bytes"
                );
                let key = format!("live:{turn_id}:{}", request.request_id);
                let draft = Outgoing {
                    key,
                    round,
                    sender,
                    text: text.into(),
                    recipients: vec![],
                    kind: Kind::Note,
                    reply_to: None,
                    source_turn: Some(turn_id.into()),
                };
                let previous = self.store.mail_message(run_id, &draft.id()).ok();
                let fingerprint = token_hash(&json!([request.op, args]).to_string());
                if let Some(previous) = &previous {
                    ensure!(
                        turn["mail_send_keys"][&request.request_id] == fingerprint,
                        "mailbox retry payload changed"
                    );
                    return Ok(json!({"id":previous.id}));
                }
                let (targets, kind, parent) = if request.op == "reply" {
                    let original = self.store.mail_message(run_id, s(args, "message"))?;
                    ensure!(
                        original.round == round
                            && original.recipients.iter().any(|d| actual(d).id == who),
                        "reply requires a message addressed to this mailbox"
                    );
                    (vec![original.sender.id], Kind::Reply, Some(original.id))
                } else {
                    let kind = match args["kind"].as_str().unwrap_or("note") {
                        "note" => Kind::Note,
                        "question" => Kind::Question,
                        "finding" => Kind::Finding,
                        "decision" if who == COORDINATOR => Kind::Decision,
                        _ => bail!("message kind is unavailable for this role"),
                    };
                    (strings(&args["to"]), kind, None)
                };
                let required = args["required"] == true;
                ensure!(
                    !required || matches!(kind, Kind::Decision),
                    "only coordinator decisions can be required"
                );
                ensure!(
                    !targets.is_empty() && targets.len() <= 20,
                    "select 1 to 20 recipients"
                );
                let mut seen = std::collections::HashSet::new();
                let mut recipients = Vec::new();
                for target in &targets {
                    ensure!(seen.insert(target), "duplicate recipient");
                    let recipient = if target.starts_with("subagent:") {
                        self.relay_recipient(&r, target)?
                    } else {
                        direct(identity(&r, target)?)
                    };
                    ensure!(
                        may_address(&r, &draft.sender, &recipient.identity)
                            || recipient.relay.as_ref().is_some_and(|p| p.id == who),
                        "recipient is outside this assignment's audience"
                    );
                    ensure!(
                        !required || recipient.relay.is_none(),
                        "required decisions need a milestone recipient"
                    );
                    recipients.push(recipient);
                }
                let outgoing = Outgoing {
                    recipients,
                    kind,
                    reply_to: parent.clone(),
                    ..draft
                };
                let id = stage_send(&mut r, outgoing);
                r["turns"][turn_index]["mail_send_keys"][&request.request_id] = json!(fingerprint);
                let notify_coordinator = targets.iter().any(|to| to == COORDINATOR);
                for target in targets {
                    let Some(task_id) = target.strip_prefix("milestone:") else {
                        continue;
                    };
                    let i = index(&r["tasks"], task_id)?;
                    let task = &mut r["tasks"][i];
                    if required {
                        require(task, &id);
                    }
                    if let Some(parent) = &parent {
                        apply_reply(task, parent, &who, text);
                    }
                }
                if s(&turn, "role") == "worker"
                    && notify_coordinator
                    && matches!(kind, Kind::Question | Kind::Reply)
                {
                    record_agent_mail(&mut r, &turn, &id, text);
                }
                self.save(&mut r, "agent-mail")?;
                Ok(json!({"id":id}))
            }
            "checkpoint" => {
                let after = num(&args["after"]).max(0);
                let end = self.store.mail_max_sequence(run_id)?;
                let through = args["through"].as_i64().unwrap_or(end);
                ensure!((after..=end).contains(&through), "invalid mailbox cursor");
                let mut messages =
                    self.store
                        .mail_unread(run_id, &who, round, after, through, PAGE + 1)?;
                let more = messages.len() > PAGE;
                messages.truncate(PAGE);
                let next = messages.last().map(|m| m.sequence).filter(|_| more);
                let mut changed = false;
                for message in &messages {
                    let id = json!(message.id);
                    if !a(&r["turns"][turn_index]["mail_offered"]).contains(&id) {
                        push(&mut r["turns"][turn_index]["mail_offered"], id);
                        changed = true;
                    }
                }
                if changed {
                    self.save(&mut r, "mail-checkpoint")?;
                }
                Ok(json!({"messages":tool_mail(&messages,&who),"through":through,"next":next}))
            }
            "ack" | "presented" => {
                let ids = strings(&args["ids"]);
                ensure!(
                    !ids.is_empty() && ids.len() <= PAGE,
                    "acknowledge 1 to 12 messages"
                );
                for message in ids {
                    let row = self.store.mail_message(run_id, &message)?;
                    ensure!(
                        row.round == round && row.recipients.iter().any(|d| actual(d).id == who),
                        "message is outside this mailbox"
                    );
                    ensure!(
                        a(&turn["mail_offered"])
                            .iter()
                            .chain(a(&turn["mail_included"]))
                            .any(|id| id == &message),
                        "read the message from this turn before acknowledging it"
                    );
                    let state = if request.op == "ack" {
                        DeliveryState::Acknowledged
                    } else {
                        DeliveryState::Presented
                    };
                    stage(
                        &mut r,
                        Change::Receipt {
                            message,
                            recipient: who.clone(),
                            state,
                            turn: Some(turn_id.into()),
                        },
                    );
                }
                self.save(&mut r, "mail-acknowledged")?;
                Ok(json!({"ok":true}))
            }
            "wait_reply" => {
                let task_id = sender
                    .milestone
                    .as_deref()
                    .context("only milestone workers can yield a slot")?;
                let original = self.store.mail_message(run_id, s(args, "message"))?;
                let from = s(args, "from");
                ensure!(
                    original.sender.id == who
                        && original.round == round
                        && original.recipients.iter().any(|d| actual(d).id == from),
                    "invalid reply wait"
                );
                if let Some(reply) = self.store.mail_reply(run_id, &original.id, from)? {
                    return Ok(json!({"state":"answered","id":reply}));
                }
                let mut cursor = from;
                let mut visited = std::collections::HashSet::new();
                while let Some(id) = cursor.strip_prefix("milestone:") {
                    ensure!(
                        id != task_id && visited.insert(id),
                        "blocking mailbox wait would form a cycle"
                    );
                    let target = &r["tasks"][index(&r["tasks"], id)?];
                    ensure!(
                        s(target, "parent") != task_id || !held(&r, id),
                        "blocking mailbox wait would form a cycle"
                    );
                    cursor = s(&target["mail_wait"], "from");
                }
                let i = index(&r["tasks"], task_id)?;
                let wait = &r["tasks"][i]["mail_wait"];
                ensure!(
                    wait.is_null() || wait_matches(wait, &original.id, from),
                    "worker already has a different blocking reply wait"
                );
                if wait.is_null() {
                    r["tasks"][i]["mail_wait"] = json!({"message":original.id,"from":from,"at":chrono::Utc::now().timestamp()});
                    r["tasks"][i]["mail_question"] = json!(original.id);
                    r["tasks"][i]["question"] = json!(original.text);
                    self.save(&mut r, "mail-waiting")?;
                }
                Ok(json!({"state":"waiting"}))
            }
            _ => bail!("unknown mailbox operation"),
        }
    }
}
