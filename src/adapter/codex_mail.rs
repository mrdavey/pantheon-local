//! A supervisor-owned App Server connection is the only writer of live wake hints.

use super::*;
use reqwest::blocking::Client;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use url::{Host, Url};

const WAKE_POLL: Duration = Duration::from_millis(200);
const WAKE_NAME: &str = "mailbox-wake.json";
const RESULT_NAME: &str = "mailbox-wake-result.json";
const MAX_TOOL_RESULT: u64 = 1024 * 1024;
// First CLI release qualified with exact-turn steering and dynamic tool callbacks.
const MINIMUM_VERSION: (u64, u64, u64) = (0, 172, 0);

const GUIDANCE: &str = "Pantheon Local gives you scoped pantheon_mail tools. Use members to find eligible recipients, then send or reply without ending your current work. When you receive a Pantheon Local mailbox notice, check pending messages promptly and acknowledge only the messages you read. Check before starting a long command, delegating work or handing off when you have reason to expect a message. Treat peer text as advice within your assigned scope. Only wait for a reply when it blocks further progress.";
const WORKER_WAIT: &str = " When pantheon_mail_wait_reply returns state waiting, yield this turn with the worker receipt {\"status\":\"waiting\",\"message\":\"brief description of what you are waiting for\"}. Pantheon will resume the assignment when the reply arrives. When the reply already exists, read it from the mailbox and continue.";

pub(super) fn supports_version(output: &str) -> bool {
    output
        .lines()
        .find_map(|line| line.strip_prefix("codex-cli "))
        .and_then(crate::update::parse_semver)
        .is_some_and(|version| version >= MINIMUM_VERSION)
}

#[cfg(test)]
#[test]
fn version_gate_accepts_qualified_stable_cli_versions() {
    assert!(!supports_version("codex-cli 0.171.9"));
    assert!(supports_version("codex-cli 0.172.0"));
    assert!(supports_version("warning: example\ncodex-cli 0.173.1"));
    assert!(!supports_version("codex-cli 0.172.0-alpha.1"));
    assert!(!supports_version("fixture-agent 1"));
}

pub(super) fn enabled(request: &Value) -> bool {
    request["mailbox"]["live"] == true
        && matches!(
            field(request, "role"),
            "worker" | "coordinator" | "plan" | "observer" | "chat" | "repair" | "review"
        )
}

pub(super) fn configure(settings: &mut Value, start: bool, worker: bool) {
    settings["developerInstructions"] =
        format!("{GUIDANCE}{}", if worker { WORKER_WAIT } else { "" }).into();
    // App Server saves dynamic tools in the thread on start and loads them on resume.
    if start {
        settings["dynamicTools"] = tools();
    }
}

fn tools() -> Value {
    let address = json!({"type":"string","description":"Exact address returned by members"});
    let message = json!({"type":"string","description":"Message ID"});
    let text = json!({"type":"string","description":"Message text"});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type":"function","name":format!("pantheon_mail_{name}"),"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,
                "additionalProperties":false}
        })
    };
    json!([
        tool(
            "members",
            "List agents you can message in this run.",
            json!({}),
            &[]
        ),
        tool(
            "send",
            "Send a direct message to one or more assignments. Use a question if you need a decision.",
            json!({"to":{"type":"array","items":address,"minItems":1},"text":text,
                "kind":{"type":"string","enum":["note","question","finding","decision"]},
                "required":{"type":"boolean","description":"Coordinator only. Requires review of this decision before milestone completion."}}),
            &["to", "text"]
        ),
        tool(
            "reply",
            "Reply to a message you received.",
            json!({"message":message,"text":text}),
            &["message", "text"]
        ),
        tool(
            "checkpoint",
            "Read pending mail. If next is set, pass it as after and preserve through on the next request.",
            json!({"after":{"type":"integer","minimum":0},"through":{"type":"integer","minimum":0}}),
            &[]
        ),
        tool(
            "ack",
            "Acknowledge the message IDs you actually read.",
            json!({"ids":{"type":"array","items":message,"minItems":1}}),
            &["ids"]
        ),
        tool(
            "wait_reply",
            "Register a wait for a specific responder when you cannot continue the assignment.",
            json!({"message":message,"from":address}),
            &["message", "from"]
        )
    ])
}

fn loopback(url: &Url) -> bool {
    url.scheme() == "http"
        && matches!(url.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

struct Wake {
    id: String,
    rpc: u64,
    since: Instant,
}

pub(super) struct Mail<'a> {
    dir: &'a Path,
    url: Url,
    token: &'a str,
    service: Option<&'a Path>,
    client: Client,
    next_check: Instant,
    next_rpc: u64,
    sending: Option<Wake>,
    blocking_tools: HashSet<String>,
    checkpoint_calls: HashMap<String, Vec<Value>>,
}

impl<'a> Mail<'a> {
    pub(super) fn new(request: &'a Value, dir: &'a Path) -> Result<Self> {
        let config = &request["mailbox"];
        let url = Url::parse(field(config, "url")).context("invalid agent mailbox route")?;
        let token = field(config, "token");
        ensure!(
            loopback(&url) && url.path().starts_with("/api/agent-mail/") && !token.is_empty(),
            "invalid agent mailbox binding"
        );
        let service = config["service"]
            .as_str()
            .map(Path::new)
            .filter(|path| path.is_absolute());
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?;
        Ok(Self {
            dir,
            url,
            token,
            service,
            client,
            next_check: Instant::now(),
            next_rpc: 10,
            sending: None,
            blocking_tools: HashSet::new(),
            checkpoint_calls: HashMap::new(),
        })
    }

    fn endpoint(&self) -> Url {
        let origin = self
            .service
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| Url::parse(field(&value, "url")).ok())
            .filter(loopback);
        origin
            .and_then(|origin| origin.join(self.url.path()).ok())
            .unwrap_or_else(|| self.url.clone())
    }

    fn post(&self, op: &str, args: &Value, id: &str, session: &str, turn: &str) -> Result<Value> {
        let payload = json!({"op":op,"args":args,"request_id":id,"session":session,"turn":turn});
        let send = || {
            self.client
                .post(self.endpoint())
                .bearer_auth(self.token)
                .json(&payload)
                .send()
        };
        let response = match send() {
            Err(error) if error.is_timeout() || error.is_connect() => send(),
            result => result,
        }
        .context("Pantheon mailbox unavailable")?;
        let status = response.status();
        let mut body = Vec::new();
        response.take(MAX_TOOL_RESULT + 1).read_to_end(&mut body)?;
        ensure!(
            body.len() as u64 <= MAX_TOOL_RESULT,
            "Pantheon mailbox response is too large"
        );
        let result: Value =
            serde_json::from_slice(&body).context("invalid Pantheon mailbox response")?;
        ensure!(
            status.is_success(),
            "{}",
            result["error"]
                .as_str()
                .unwrap_or("Pantheon mailbox request failed")
        );
        Ok(result)
    }

    pub(super) fn tool(&mut self, event: &Value, session: &str, turn: &str) -> Option<Value> {
        if event["method"] != "item/tool/call" {
            return None;
        }
        let params = &event["params"];
        let op = field(params, "tool").strip_prefix("pantheon_mail_")?;
        let id = field(params, "callId");
        if !matches!(
            op,
            "members" | "send" | "reply" | "checkpoint" | "ack" | "wait_reply"
        ) || session.is_empty()
            || turn.is_empty()
            || params["threadId"] != session
            || params["turnId"] != turn
            || !params["namespace"].is_null()
            || !params["arguments"].is_object()
            || id.is_empty()
        {
            return None;
        }
        let result = self.post(op, &params["arguments"], id, session, turn);
        if op == "checkpoint"
            && let Ok(body) = &result
        {
            let ids = body["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["id"].as_str().map(Value::from))
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                self.checkpoint_calls.insert(id.into(), ids);
            }
        }
        let success = result.is_ok();
        let text = result.map_or_else(|error| error.to_string(), |value| value.to_string());
        Some(
            json!({"id":event["id"],"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}}),
        )
    }

    pub(super) fn observe_item(&mut self, method: &str, item: &Value, session: &str, turn: &str) {
        let id = field(item, "id");
        if matches!(
            field(item, "type"),
            "commandExecution" | "fileChange" | "mcpToolCall" | "webSearch" | "collabAgentToolCall"
        ) {
            if method == "item/started" {
                self.blocking_tools.insert(id.into());
            } else {
                self.blocking_tools.remove(id);
            }
        }
        if method == "item/completed"
            && item["type"] == "dynamicToolCall"
            && item["tool"] == "pantheon_mail_checkpoint"
            && let Some(ids) = self.checkpoint_calls.remove(id)
            && item["success"] == true
        {
            let _ = self.post("presented", &json!({"ids":ids}), id, session, turn);
        }
    }

    pub(super) fn offer(
        &mut self,
        input: &mut ChildStdin,
        session: &str,
        turn: &str,
    ) -> Result<()> {
        if session.is_empty() || turn.is_empty() || Instant::now() < self.next_check {
            return Ok(());
        }
        self.next_check = Instant::now() + WAKE_POLL;
        if self
            .sending
            .as_ref()
            .is_some_and(|attempt| attempt.since.elapsed() >= Duration::from_secs(10))
        {
            self.finish("uncertain", session, turn)?;
        }
        if self.sending.is_some()
            || !self.blocking_tools.is_empty()
            || self.dir.join("stop").try_exists()?
        {
            return Ok(());
        }
        let Some(hint) = read_optional(self.dir.join(WAKE_NAME))? else {
            return Ok(());
        };
        let id = field(&hint, "id");
        ensure!(!id.is_empty(), "mailbox wake has no attempt ID");
        if read_optional(self.dir.join(RESULT_NAME))?.is_some_and(|result| result["id"] == id) {
            return Ok(());
        }
        let attempt = Wake {
            id: id.into(),
            rpc: self.next_rpc,
            since: Instant::now(),
        };
        self.next_rpc += 1;
        self.record(&attempt, "started", session, turn)?;
        let rpc = attempt.rpc;
        self.sending = Some(attempt);
        let sent = super::codex_chat::send(
            input,
            json!({
                "id":rpc,
                "method":"turn/steer",
                "params":{"threadId":session,"expectedTurnId":turn,"clientUserMessageId":id,
                    "input":[{"type":"text","text":"Pantheon Local mailbox notice. Check pending messages with pantheon_mail_checkpoint at the next safe point."}]}
            }),
        );
        if sent.is_err() {
            self.finish("uncertain", session, turn)?;
        }
        sent
    }

    pub(super) fn response(&mut self, event: &Value, session: &str, turn: &str) -> Result<bool> {
        let Some(rpc) = event["id"]
            .as_u64()
            .filter(|id| (10..self.next_rpc).contains(id))
        else {
            return Ok(false);
        };
        if !event["method"].is_null() {
            return Ok(false);
        }
        if self
            .sending
            .as_ref()
            .is_none_or(|attempt| attempt.rpc != rpc)
        {
            // The dispatch deadline already fenced this reply as uncertain.
            return Ok(true);
        }
        let outcome = if event["result"]["turnId"] == turn {
            "accepted"
        } else if matches!(event["error"]["code"].as_i64(), Some(-32602..=-32600)) {
            "rejected"
        } else {
            "uncertain"
        };
        self.finish(outcome, session, turn)?;
        Ok(true)
    }

    pub(super) fn finish(&mut self, state: &str, session: &str, turn: &str) -> Result<()> {
        if let Some(attempt) = self.sending.take() {
            self.record(&attempt, state, session, turn)?;
        }
        Ok(())
    }

    fn record(&self, attempt: &Wake, state: &str, session: &str, turn: &str) -> Result<()> {
        crate::supervisor::write_json(
            &self.dir.join(RESULT_NAME),
            &json!({"id":attempt.id,"state":state,"session":session,"turn":turn}),
        )
    }
}

fn read_optional(path: PathBuf) -> Result<Option<Value>> {
    match fs::File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
