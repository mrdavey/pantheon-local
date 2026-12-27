use super::*;
use std::collections::HashMap;

struct Client<'a, F> {
    reader: BufReader<ChildStdout>,
    writer: ChildStdin,
    emit: &'a F,
    session: String,
    text: String,
    previous_text: String,
    message_id: String,
    id: u64,
    cost_before_prompt: Option<f64>,
    current_model: Option<String>,
    loaded_children: HashMap<String, Value>,
}
impl<F: Fn(Value)> Client<'_, F> {
    fn send(&mut self, v: Value) -> Result<()> {
        serde_json::to_writer(&mut self.writer, &v)?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()?;
        Ok(())
    }
    fn set_choice(&mut self, setting: &Value, choice: &str) -> Result<Value> {
        let reply = self.call(
            "session/set_config_option",
            json!({"sessionId":self.session, "configId":setting["id"], "type":"select", "value":choice}),
        )?;
        if let Some(actual) = reply["configOptions"]
            .as_array()
            .and_then(|options| options.iter().find(|item| item["id"] == setting["id"]))
            .and_then(|option| option["currentValue"].as_str())
        {
            ensure!(
                actual == choice,
                "ACP reported {actual} after selecting {choice} for {}",
                field(setting, "id")
            );
        }
        Ok(reply)
    }
    // A replayed announcement can be the only evidence of a live child's parent.
    // Restore its ancestry on first use, without reviving historical activity.
    fn remember_child(&mut self, params: &Value) {
        use crate::agent_log::{key, label};
        let update = &params["update"];
        if let Some(parent) = key(&params["sessionId"])
            && let Some(child) = key(&update["sessionId"])
            && child != self.session
            && child != parent
        {
            self.loaded_children.entry(child.into()).or_insert_with(|| {
                json!({"sessionId":parent,"update":{"sessionUpdate":"subagent_update",
                    "sessionId":child,"title":label(&update["title"]),"description":label(&update["description"])}})
            });
        }
    }
    fn restore_ancestry(&mut self, session: &str) {
        let mut ancestors = Vec::new();
        let mut id = session.to_owned();
        while let Some(params) = self.loaded_children.remove(&id) {
            id = field(&params, "sessionId").to_owned();
            ancestors.push(params);
        }
        for params in ancestors.into_iter().rev() {
            (self.emit)(json!({"type":"subagent_update","session":self.session,"raw":params}));
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let prompting = method == "session/prompt";
        let loading = method == "session/load";
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        let mut buf = Vec::new();
        while line(&mut self.reader, &mut buf)? {
            let Ok(event) = serde_json::from_slice::<Value>(&buf) else {
                (self.emit)(
                    json!({"type":"stdout","text":String::from_utf8_lossy(&buf).trim_end_matches('\n')}),
                );
                continue;
            };
            if let Some(method) = event["method"].as_str() {
                let session = field(&event["params"], "sessionId");
                let replay = loading && method == "session/update" && event["id"].is_null();
                if !replay && !self.loaded_children.is_empty() {
                    if session != self.session {
                        self.restore_ancestry(session);
                    }
                    let update = &event["params"]["update"];
                    if update["sessionUpdate"] == "subagent_update" {
                        self.restore_ancestry(field(update, "sessionId"));
                    }
                }
                if !event["id"].is_null() {
                    let mut response = json!({"jsonrpc":"2.0","id":event["id"]});
                    if method == "session/request_permission" {
                        // Hermes keeps a cancelled approval open for another viewer.
                        let denial = event["params"]["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|o| o["kind"] == "reject_once")
                            .and_then(|o| o["optionId"].as_str());
                        response["result"] = match denial {
                            Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
                            None => json!({"outcome":{"outcome":"cancelled"}}),
                        }
                    } else {
                        response["error"] =
                            json!({"code":-32601,"message":"Host capability unavailable"})
                    }
                    (self.emit)(
                        json!({"type":method,"session":self.session,"raw":event["params"]}),
                    );
                    self.send(response)?;
                } else {
                    let update = &event["params"]["update"];
                    let kind = update["sessionUpdate"].as_str().unwrap_or(method);
                    let text = field(&update["content"], "text");
                    if kind == "usage_update"
                        && event["params"]["sessionId"] == self.session
                        && update["cost"]["currency"] == "USD"
                        && let Some(amount) = update["cost"]["amount"].as_f64()
                    {
                        if !prompting {
                            self.cost_before_prompt = Some(amount);
                        } else if let Some(start) = self.cost_before_prompt
                            && amount >= start
                        {
                            (self.emit)(
                                json!({"type":"usage","model":self.current_model,"cost_usd":amount-start}),
                            );
                        }
                    }
                    // session/load replays history before its response. Keep the
                    // cost baseline above, but never stream old messages again.
                    if replay {
                        if kind == "subagent_update" {
                            self.remember_child(&event["params"]);
                        }
                        continue;
                    }
                    let parent_update = event["params"]["sessionId"]
                        .as_str()
                        .is_none_or(|id| id == self.session);
                    if parent_update && kind == "agent_message_chunk" {
                        if let Some(id) = update["messageId"].as_str()
                            && id != self.message_id
                        {
                            if !self.text.is_empty() {
                                self.previous_text = std::mem::take(&mut self.text);
                            }
                            self.message_id = id.to_owned();
                        }
                        self.text.push_str(text);
                    } else if parent_update
                        && kind == "tool_call"
                        && self.message_id.is_empty()
                        && !self.text.is_empty()
                    {
                        self.previous_text = std::mem::take(&mut self.text);
                    }
                    (self.emit)(
                        json!({"type":kind,"session":self.session,"text":text,"raw":event["params"]}),
                    );
                }
            } else if event["id"].as_u64() == Some(self.id) {
                if event["error"].is_object() {
                    bail!("{}", field(&event["error"], "message"));
                }
                return Ok(event["result"].clone());
            }
        }
        bail!("ACP connection closed during {method}")
    }
}
/// Only choose a named compact model within the current provider and model family.
fn fast_model<'a>(current: &str, mut available: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let split = current.rfind([':', '/'])? + 1;
    let (provider, model) = current.split_at(split);
    let family = ["gpt-", "claude-", "gemini-"]
        .into_iter()
        .find(|family| model.starts_with(family))?;
    let compact = |name: &str| match family {
        "gpt-" => matches!(name, "gpt-6-luna" | "gpt-5.4-mini"),
        "claude-" => name.starts_with("claude-haiku-") || name.starts_with("claude-3-5-haiku"),
        _ => matches!(
            name,
            "gemini-2.5-flash" | "gemini-3-flash" | "gemini-3-flash-preview"
        ),
    };
    if compact(model) {
        return None;
    }
    available.find(|id| id.strip_prefix(provider).is_some_and(compact))
}

fn options(setting: &Value) -> impl Iterator<Item = &str> {
    setting["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|item| {
            item["value"].as_str().into_iter().chain(
                item["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|opt| opt["value"].as_str()),
            )
        })
}

fn category<'a>(settings: &'a Value, key: &str) -> Option<&'a Value> {
    settings
        .as_array()?
        .iter()
        .find(|s| s["category"] == key && s["type"] == "select")
}

/// The config picker and the legacy mode list can use different IDs for the same edit policy.
fn enable_worker_edits<F: Fn(Value)>(
    client: &mut Client<F>,
    settings: &Value,
    modes: &Value,
) -> Result<()> {
    for setting in settings
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["category"] == "mode" && s["type"] == "select")
    {
        let choice = options(setting).find(|v| {
            matches!(*v, "accept_edits" | "accept-edits")
                || (*v == "workspace_session" && setting["id"] == "edit_approval_policy")
        });
        if let Some(value) = choice {
            if setting["currentValue"] != value {
                client.set_choice(setting, value)?;
            }
            return Ok(());
        }
    }
    if let Some(value) = modes["availableModes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mode| mode["id"].as_str())
        .find(|id| matches!(*id, "accept_edits" | "accept-edits"))
        && modes["currentModeId"] != value
    {
        client.call(
            "session/set_mode",
            json!({"sessionId":client.session, "modeId":value}),
        )?;
    }
    Ok(())
}

// Inspect a new ACP session without submitting a prompt. Select the model first:
// several harnesses replace the effort choices when the model changes.
fn qualify<F: Fn(Value)>(
    client: &mut Client<F>,
    info: &Value,
    profile: &Value,
    resumed: bool,
) -> Result<Value> {
    let mut settings = info["configOptions"].clone();
    let choices = |settings: &Value, group: &str| -> Vec<String> {
        category(settings, group)
            .map(|s| {
                options(s)
                    .chain(s["currentValue"].as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut models = choices(&settings, "model");
    if category(&settings, "model").is_none() {
        models.extend(
            info["models"]["availableModels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["modelId"].as_str())
                .chain(info["models"]["currentModelId"].as_str())
                .map(str::to_owned),
        );
    }
    models.sort();
    models.dedup();
    let requested = field(profile, "model");
    let mut model = requested;
    let mut effort = field(profile, "effort");
    // A resume response may omit the catalog while retaining the session's settings.
    let model_reported = info["models"].is_object() || info["configOptions"].is_array();
    if (!resumed || model_reported)
        && !requested.is_empty()
        && !models.iter().any(|id| id == requested)
    {
        // agy models prints combined model-effort IDs. ACP expects two settings.
        if profile["kind"] == "antigravity"
            && let Some((base, level)) = requested.rsplit_once('-')
            && models.iter().any(|id| id == base)
            && matches!(level, "low" | "medium" | "high")
        {
            model = base;
            if effort.is_empty() {
                effort = level;
            }
        } else {
            model = "";
        }
    }
    if model_reported && !model.is_empty() {
        if let Some(option) = category(&settings, "model") {
            if option["currentValue"] != model {
                let changed = client.set_choice(option, model)?;
                if changed["configOptions"].is_array() {
                    settings = changed["configOptions"].clone();
                }
            }
        } else if info["models"]["currentModelId"] != model {
            client.call(
                "session/set_model",
                json!({"sessionId":client.session,"modelId":model}),
            )?;
        }
    }
    if !effort.is_empty() && (!resumed || settings.is_array()) {
        if let Some(setting) = category(&settings, "thought_level")
            && (setting["currentValue"] == effort || options(setting).any(|v| v == effort))
        {
            if setting["currentValue"] != effort {
                let changed = client.set_choice(setting, effort)?;
                if changed["configOptions"].is_array() {
                    settings = changed["configOptions"].clone();
                }
            }
        } else {
            effort = "";
        }
    }
    Ok(json!({"models":models,"model":model,"effort":effort,"options":settings}))
}

pub(super) fn probe_settings(profile: &Value, state: &Path, cwd: &Path) -> Result<Value> {
    let request = json!({"profile":profile,"dir":cwd,"role":"model-probe"});
    let mut command = Command::new(binary(profile).as_ref());
    command
        .args(args(&request))
        .current_dir(cwd)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::run::release::scrub_worker(&mut command, state)?;
    let mut child = command.spawn()?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    thread::scope(|scope| {
        let (send, recv) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = send.send(exchange(&request, stdin, stdout, &|_| {}));
        });
        let result = recv.recv_timeout(Duration::from_secs(15));
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(child.id() as i32),
            nix::sys::signal::Signal::SIGKILL,
        );
        child.wait()?;
        result.context("ACP model check did not complete within 15 seconds")?
    })
}

fn apply_advisor_settings<F: Fn(Value)>(c: &mut Client<F>, info: &Value) {
    let mut settings = info["configOptions"].clone();
    if let Some(setting) = category(&settings, "model") {
        if let Some(fast) = fast_model(field(setting, "currentValue"), options(setting))
            && let Ok(changed) = c.set_choice(setting, fast)
            && changed["configOptions"].is_array()
        {
            settings = changed["configOptions"].clone();
        }
    } else {
        let models = &info["models"];
        let ids = models["availableModels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["modelId"].as_str());
        if let Some(fast) = fast_model(field(models, "currentModelId"), ids) {
            let _ = c.call(
                "session/set_model",
                json!({"sessionId":c.session,"modelId":fast}),
            );
        }
    }
    if let Some(setting) = category(&settings, "thought_level")
        && setting["currentValue"] != "medium"
        && options(setting).any(|effort| effort == "medium")
    {
        let _ = c.set_choice(setting, "medium");
    }
}

/// Hermes can summarize its work before the receipt, replay it or append a verifier report.
/// Only fold an identical receipt. Leave ambiguous responses to strict decoding.
fn worker_receipt(text: &str) -> Option<Value> {
    let text = text.trim();
    let (summary, body) = text.split_at(text.find('{')?);
    if !summary.is_empty() && !summary.ends_with('\n') {
        return None;
    }
    let mut stream = serde_json::Deserializer::from_str(body).into_iter::<Value>();
    let mut receipt = stream.next()?.ok()?;
    let (original, suffix) = body.split_at(stream.byte_offset());
    let suffix = suffix.trim();
    if (summary.is_empty() && suffix.is_empty()) || !receipt.is_object() {
        return None;
    }
    let mut tail = suffix;
    while let Some(rest) = tail.strip_prefix(original) {
        tail = rest.trim_start();
    }
    if tail.is_empty() {
        return Some(receipt);
    }

    // A committed milestone still goes through HEAD, ancestry and scope checks.
    // Preserve the native warning for the coordinator in the handoff itself.
    let mut lines = tail.lines();
    let heading = lines.next()?;
    if receipt["status"] != "committed"
        || !heading.starts_with("⚠️ File-mutation verifier:")
        || !lines
            .clone()
            .any(|line| line.trim_start().starts_with("• "))
        || !lines.all(|line| line.trim_start().starts_with("• "))
    {
        return None;
    }
    let summary = receipt.get_mut("message")?;
    *summary = json!(format!("{}\n\n{tail}", summary.as_str()?));
    Some(receipt)
}

pub(super) fn exchange(
    r: &Value,
    stdin: ChildStdin,
    stdout: ChildStdout,
    emit: &impl Fn(Value),
) -> Result<Value> {
    let mut c = Client {
        reader: BufReader::new(stdout),
        writer: stdin,
        emit,
        session: field(r, "session").into(),
        text: String::new(),
        previous_text: String::new(),
        message_id: String::new(),
        id: 0,
        cost_before_prompt: field(r, "session").is_empty().then_some(0.0),
        current_model: None,
        loaded_children: HashMap::new(),
    };
    let init=c.call("initialize",json!({"protocolVersion":1,"clientCapabilities":{"subagents":{}},"clientInfo":{"name":"local-swarm","version":env!("CARGO_PKG_VERSION")}}))?;
    let mut params = json!({"cwd":r["dir"],"mcpServers":[]});
    let session_info = if c.session.is_empty() {
        let session = c.call("session/new", params)?;
        c.session = field(&session, "sessionId").into();
        session
    } else {
        params["sessionId"] = json!(c.session);
        c.call(
            if init["agentCapabilities"]["loadSession"] == true {
                "session/load"
            } else {
                "session/resume"
            },
            params,
        )?
    };
    ensure!(!c.session.is_empty(), "ACP returned no session ID");
    emit(json!({"type":"session","session":c.session}));
    if r["role"] == "model-probe" {
        return qualify(&mut c, &session_info, &r["profile"], false);
    }
    let mut adjustment = Value::Null;
    if r["role"] == "advisor" {
        apply_advisor_settings(&mut c, &session_info);
    } else {
        let resolved = qualify(
            &mut c,
            &session_info,
            &r["profile"],
            !field(r, "session").is_empty(),
        )?;
        let settings = &resolved["options"];
        for key in ["model", "effort"] {
            let before = field(&r["profile"], key);
            if field(&resolved, key) != before {
                adjustment[key] = json!({"from":before,"to":resolved[key]});
            }
        }
        c.current_model = resolved["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| category(settings, "model").and_then(|s| s["currentValue"].as_str()))
            .or_else(|| session_info["models"]["currentModelId"].as_str())
            .map(str::to_owned);
        if r["role"] == "worker" {
            enable_worker_edits(&mut c, settings, &session_info["modes"])?;
        }
    }
    c.text.clear();
    c.previous_text.clear();
    let mut content = vec![json!({"type":"text","text":field(r,"prompt")})];
    for file in r["attachments"].as_array().into_iter().flatten() {
        if let Ok(uri) = url::Url::from_file_path(field(file, "path")) {
            content.push(json!({"type":"resource_link","uri":uri.as_str(),"name":file["name"]}));
        }
    }
    let result = c.call(
        "session/prompt",
        json!({"sessionId":c.session,"prompt":content}),
    );
    let antigravity = r["profile"]["kind"] == "antigravity";
    let usage = result.as_ref().ok().map(|reply| &reply["usage"]);
    if let Some(usage) = usage {
        let normalized = if antigravity {
            antigravity_usage(usage)
        } else {
            usage_receipt(
                usage,
                r.get("acp_baseline"),
                !field(r, "session").is_empty(),
            )
        };
        if let Some(mut receipt) = normalized {
            receipt["model"] = json!(c.current_model);
            emit(receipt);
        }
    }
    if c.text.is_empty() && !c.previous_text.is_empty() {
        c.text = std::mem::take(&mut c.previous_text);
    }
    let mut receipt = match &result {
        Ok(result) if result["stopReason"] == "end_turn" && !c.text.is_empty() => {
            if r["role"] == "worker" && super::decode_typed_outcome("worker", &c.text).is_err() {
                if let Some(receipt) = worker_receipt(&c.text) {
                    c.text = serde_json::to_string(&receipt)?;
                } else if !c.previous_text.is_empty() {
                    let combined =
                        format!("{}\n\n{}", c.previous_text.trim_end(), c.text.trim_start());
                    if let Some(receipt) = worker_receipt(&combined) {
                        c.text = serde_json::to_string(&receipt)?;
                    }
                }
            }
            json!({"session":c.session,"text":c.text})
        }
        Ok(result) => {
            json!({"session":c.session,"error":format!("ACP turn stopped: {}",field(result,"stopReason"))})
        }
        Err(e) => json!({"session":c.session,"error":e.to_string()}),
    };
    if adjustment.is_object() {
        receipt["settings_adjustment"] = adjustment;
    }
    if let Some(usage) = usage.filter(|usage| usage.is_object()) {
        receipt["acp_usage"] = usage.clone();
        if antigravity && let Some(name) = c.current_model {
            receipt["acp_model"] = json!(name);
        }
    }
    Ok(receipt)
}

// Antigravity returns prompt totals, including when session/resume is used.
pub(crate) fn antigravity_usage(usage: &Value) -> Option<Value> {
    usage_receipt(usage, None, false)
}

// Hermes returns session totals. A resumed session needs a baseline.
// Keep the total even if the optional billing categories do not reconcile.
fn usage_receipt(usage: &Value, prior: Option<&Value>, resumed: bool) -> Option<Value> {
    let delta = |key: &str| {
        let old = if resumed { prior?[key].as_u64()? } else { 0 };
        usage[key].as_u64()?.checked_sub(old)
    };
    let total = delta("totalTokens")?;
    let mut event = json!({"type":"usage","tokens":total});
    if let Some(reasoning) = ["reasoningTokens", "thinkingTokens", "reasoningOutputTokens"]
        .into_iter()
        .find_map(delta)
    {
        event["reasoning_tokens"] = reasoning.into();
    }
    if let (Some(input), Some(output)) = (delta("inputTokens"), delta("outputTokens"))
        && let Some(all_input) = total.checked_sub(output)
    {
        let cached = delta("cachedReadTokens").unwrap_or(0);
        let write = delta("cachedWriteTokens").unwrap_or(0);
        if let Some(cached_input) = cached.checked_add(write)
            && cached_input <= all_input
            && (input == all_input || input.checked_add(cached_input) == Some(all_input))
        {
            event["input_tokens"] = json!(all_input);
            event["output_tokens"] = json!(output);
            event["cached_input_tokens"] = json!(cached);
            event["cache_write_input_tokens"] = json!(write);
        }
    }
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_history_stays_out_of_live_chat_and_child_logs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let program = crate::test_examples::native_fixture(dir, "mock-acp-history")?;
        let request = json!({"profile":{"kind":"hermes","executable":program},
            "role":"chat","session":"root","dir":dir,"prompt":"Follow up"});
        let events = std::sync::Mutex::new(Vec::new());
        let result = super::super::run(&request, None, |event| events.lock().unwrap().push(event));
        assert_eq!(result["text"], r#"{"reply":"new answer"}"#);
        let mut chat = crate::chat_stream::Writer::create(dir)?;
        let mut agents = crate::agent_log::Recorder::new(dir, &request);
        let mut costs = vec![];
        for mut event in events.into_inner().unwrap() {
            if !agents.event(&mut event)? {
                chat.event(&event)?;
                if event["type"] == "usage" {
                    costs.push(event["cost_usd"].clone());
                }
            }
        }
        assert_eq!(crate::chat_stream::preview(dir)?, "new answer");
        assert_eq!(costs, [json!(0.5)]);
        let children: Value = serde_json::from_slice(&fs::read(dir.join("agents.json"))?)?;
        assert!(children.get("old").is_none());
        assert_eq!(children["review"]["parent"], "team");
        assert_eq!(children["review"]["state"], "unknown");
        let review = crate::agent_log::child_dir(dir, "review")?;
        let output = fs::read_to_string(review.join("events.log"))?;
        assert!(output.contains("current review") && !output.contains("old child output"));
        Ok(())
    }

    #[test]
    fn resumed_usage_counts_only_the_current_turn() {
        let first =
            json!({"totalTokens":90,"inputTokens":60,"outputTokens":30,"cachedReadTokens":20});
        let next =
            json!({"totalTokens":120,"inputTokens":80,"outputTokens":40,"cachedReadTokens":28});
        let receipt = usage_receipt(&next, Some(&first), true).unwrap();
        assert_eq!(
            receipt,
            json!({"type":"usage","tokens":30,"input_tokens":20,"output_tokens":10,"cached_input_tokens":8,"cache_write_input_tokens":0})
        );
        assert!(usage_receipt(&next, None, true).is_none());
    }

    #[test]
    fn advisor_preserves_provider_identity_and_native_fallbacks() {
        let ids = [
            "custom:other/gpt-6-luna",
            "custom:mine/claude-haiku-4-5",
            "custom:mine/gpt-6-luna",
        ];
        assert_eq!(
            fast_model("custom:mine/gpt-6-astra", ids.into_iter()),
            Some(ids[2])
        );
        assert_eq!(fast_model("custom:mine/gpt-6-luna", ids.into_iter()), None);
        assert_eq!(fast_model("custom:mine/unknown", ids.into_iter()), None);
        assert_eq!(fast_model("gpt-6-astra", ids.into_iter()), None);
    }
    #[test]
    fn merges_replayed_worker_receipts_and_keeps_native_warnings() -> Result<()> {
        let original = r#"{"status":"committed","commit":"abc","message":"Storage tested"}"#;
        let warning =
            "⚠️ File-mutation verifier: 1 file edit(s) FAILED this turn.\n  • scratch: denied";
        let replay = format!("{original}\n\n{original}");
        assert_eq!(
            worker_receipt(&replay),
            Some(serde_json::from_str(original)?)
        );
        assert!(worker_receipt(&format!("{replay}\n{original}")).is_some());
        for prefix in [original, replay.as_str()] {
            let receipt = worker_receipt(&format!("{prefix}\n\n{warning}")).unwrap();
            assert_eq!(receipt["commit"], "abc");
            assert_eq!(receipt["message"], format!("Storage tested\n\n{warning}"));
            crate::wire::validate_outcome(&receipt, "worker")?;
        }
        assert_eq!(
            worker_receipt(&format!("Checked the finished CLI.\n\n{original}")),
            Some(serde_json::from_str(original)?)
        );
        for invalid in [
            format!("Example: {original}"),
            format!("There was an earlier {{object}}.\n{original}"),
            format!("{original}\n{}", original.replace("abc", "def")),
            format!("{original}\n{warning}\n{original}"),
            format!("{}\n{warning}", original.replace("committed", "ready")),
            format!("{original}\nunexpected prose"),
        ] {
            assert!(worker_receipt(&invalid).is_none());
        }
        Ok(())
    }
    #[test]
    fn acp_worker_handles_unkeyed_tool_boundaries_and_split_verifier_messages() -> Result<()> {
        for script in [
            // Unkeyed progress before a tool call followed by unkeyed JSON receipt without newline.
            concat!(
                "read _init\n",
                "echo '{\"id\":1,\"result\":{\"agentCapabilities\":{\"loadSession\":true}}}'\n",
                "read _load\n",
                "echo '{\"id\":2,\"result\":{}}'\n",
                "read _prompt\n",
                "echo '{\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"text\":\"Inspecting files.\"}}}}'\n",
                "echo '{\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"tool_call\",\"title\":\"git\"}}}'\n",
                "echo '{\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"text\":\"{\\\"status\\\":\\\"committed\\\",\\\"commit\\\":\\\"abc\\\",\\\"message\\\":\\\"Done\\\"}\"}}}}'\n",
                "echo '{\"id\":3,\"result\":{\"stopReason\":\"end_turn\"}}'\n",
            ),
            // Keyed JSON receipt followed by a separate messageId verifier warning.
            concat!(
                "read _init\n",
                "echo '{\"id\":1,\"result\":{\"agentCapabilities\":{\"loadSession\":true}}}'\n",
                "read _load\n",
                "echo '{\"id\":2,\"result\":{}}'\n",
                "read _prompt\n",
                "echo '{\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"m1\",\"content\":{\"text\":\"{\\\"status\\\":\\\"committed\\\",\\\"commit\\\":\\\"abc\\\",\\\"message\\\":\\\"Done\\\"}\"}}}}'\n",
                "echo '{\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"messageId\":\"m2\",\"content\":{\"text\":\"⚠️ File-mutation verifier: 1 edit failed\\n  • scratch: denied\"}}}}'\n",
                "echo '{\"id\":3,\"result\":{\"stopReason\":\"end_turn\"}}'\n",
            ),
        ] {
            let mut child = Command::new("/bin/sh")
                .args(["-c", script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let stdin = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();
            let req = json!({"role":"worker","session":"s1","dir":".","prompt":"test","profile":{"kind":"hermes","model":"saved-session-model","effort":"high"}});
            let out = exchange(&req, stdin, stdout, &|_| {})?;
            let _ = child.wait();
            let decoded = super::super::decode_typed_outcome("worker", field(&out, "text"))?;
            assert_eq!(decoded["commit"], "abc");
            assert!(out["settings_adjustment"].is_null());
        }
        Ok(())
    }
}
