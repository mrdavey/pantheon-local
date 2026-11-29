//! App Server sessions stream text and accept input for the exact active turn.
use super::*;
use nix::poll::{PollFd, PollFlags, poll};
use std::os::fd::AsFd;

pub(super) fn send(input: &mut ChildStdin, request: Value) -> Result<()> {
    serde_json::to_writer(&mut *input, &request)?;
    input.write_all(b"\n")?;
    input.flush()?;
    Ok(())
}

fn thread_settings(request: &Value, live: bool) -> Value {
    let worker = request["role"] == "worker";
    let sandbox = if worker {
        "workspace-write"
    } else {
        "read-only"
    };
    let mut settings = json!({"cwd":request["dir"],"sandbox":sandbox,"approvalPolicy":"never"});
    let model = field(&request["profile"], "model");
    if !model.is_empty() {
        settings["model"] = model.into();
    }
    let previous = field(request, "session");
    if !previous.is_empty() {
        settings["threadId"] = previous.into();
    }
    if live {
        codex_mail::configure(&mut settings, previous.is_empty(), worker);
    }
    settings
}

enum Read {
    Pending,
    Message,
    End,
}

fn read_live(output: &mut BufReader<ChildStdout>, bytes: &mut Vec<u8>) -> Result<Read> {
    if output.buffer().is_empty() {
        // Poll before each fill, so a partial line cannot block a mailbox wake.
        let mut stdin = [PollFd::new(output.get_ref().as_fd(), PollFlags::POLLIN)];
        match poll(&mut stdin, 200u16) {
            Ok(0) | Err(nix::errno::Errno::EINTR) => return Ok(Read::Pending),
            Ok(_) => (),
            Err(e) => return Err(e.into()),
        }
    }
    let buffer = output.fill_buf()?;
    if buffer.is_empty() {
        return Ok(if bytes.is_empty() {
            Read::End
        } else {
            Read::Message
        });
    }
    let delimiter = buffer.iter().position(|&b| b == b'\n');
    let consumed = delimiter.map_or(buffer.len(), |position| position + 1);
    ensure!(
        bytes.len() + consumed <= MAX_LINE,
        "agent event exceeds 8 MiB"
    );
    bytes.extend_from_slice(&buffer[..consumed]);
    output.consume(consumed);
    Ok(if delimiter.is_some() {
        Read::Message
    } else {
        Read::Pending
    })
}

struct Steering<'a> {
    dir: &'a Path,
    offered: String,
    awaiting: bool,
    next_check: std::time::Instant,
}

impl Steering<'_> {
    fn offer(&mut self, input: &mut ChildStdin, session: &str, turn: &str) -> Result<()> {
        use crate::chat_steer;
        if self.awaiting || turn.is_empty() || std::time::Instant::now() < self.next_check {
            return Ok(());
        }
        self.next_check = std::time::Instant::now() + Duration::from_millis(200);
        let Some(message) = chat_steer::read(self.dir, chat_steer::OFFER)? else {
            return Ok(());
        };
        let id = field(&message, "id");
        if id.is_empty() || id == self.offered || self.dir.join("stop").exists() {
            return Ok(());
        }
        self.offered = id.to_owned();
        if chat_steer::read(self.dir, chat_steer::RECEIPT)?.is_some_and(|r| r["id"] == id) {
            return Ok(());
        }
        chat_steer::record(self.dir, id, "started", session, turn)?;
        self.awaiting = true;
        send(
            input,
            json!({"id":format!("chat-{id}"), "method":"turn/steer",
            "params":{"threadId":session,"expectedTurnId":turn,"clientUserMessageId":id,
            "input":[{"type":"text","text":message["text"]}]}}),
        )
    }

    fn response(&mut self, event: &Value, session: &str, turn: &str) -> Result<bool> {
        if !self.awaiting
            || event["method"].is_string()
            || event["id"] != format!("chat-{}", self.offered)
        {
            return Ok(false);
        }
        let state = if event["result"]["turnId"] == turn {
            "accepted"
        } else if matches!(event["error"]["code"].as_i64(), Some(-32602..=-32600)) {
            "rejected"
        } else {
            "uncertain"
        };
        crate::chat_steer::record(self.dir, &self.offered, state, session, turn)?;
        self.awaiting = false;
        Ok(true)
    }
}

pub(super) fn exchange(
    request: &Value,
    job: Option<&Path>,
    mut input: ChildStdin,
    output: ChildStdout,
    emit: &impl Fn(Value),
) -> Result<Value> {
    let mut mail = codex_mail::enabled(request)
        .then(|| codex_mail::Mail::new(request, job.context("mailbox needs a supervised turn")?))
        .transpose()?;
    let mut steering = job
        .filter(|_| request["role"] == "chat")
        .map(|dir| Steering {
            dir,
            offered: String::new(),
            awaiting: false,
            next_check: std::time::Instant::now(),
        });
    let live = mail.is_some();
    let operation = if live { "turn" } else { "chat" };
    send(
        &mut input,
        json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"pantheon_local","version":env!("CARGO_PKG_VERSION")},
            "capabilities":if live {json!({"experimentalApi":true})} else {json!({})}
        }}),
    )?;
    let mut output = BufReader::new(output);
    let mut bytes = Vec::new();
    let mut session = String::new();
    let mut turn = String::new();
    let mut item = String::new();
    let mut answer = String::new();
    let mut tokens = None;
    let mut baseline = None;
    let mut model = Value::Null;
    let mut lifetime_usage = Value::Null;
    loop {
        if let Some(mail) = &mut mail {
            mail.offer(&mut input, &session, &turn)?;
        }
        if let Some(steering) = &mut steering {
            steering.offer(&mut input, &session, &turn)?;
        }
        if live || steering.is_some() {
            match read_live(&mut output, &mut bytes)? {
                Read::Pending => continue,
                Read::End => break,
                Read::Message => (),
            }
        } else if !line(&mut output, &mut bytes)? {
            break;
        }
        let event: Value = serde_json::from_slice(&bytes)?;
        bytes.clear();
        if let Some(mail) = &mut mail
            && mail.response(&event, &session, &turn)?
        {
            continue;
        }
        if let Some(steering) = &mut steering
            && steering.response(&event, &session, &turn)?
        {
            continue;
        }
        let params = &event["params"];
        if let Some(method) = event["method"].as_str() {
            if !event["id"].is_null() {
                let reply = mail
                    .as_mut()
                    .and_then(|mail| mail.tool(&event, &session, &turn))
                    .unwrap_or_else(|| json!({"id":event["id"],"error":{"code":-32601,"message":"Host capability unavailable"}}));
                send(&mut input, reply)?;
                continue;
            }
            if session.is_empty()
                || params["threadId"] != session
                || (!turn.is_empty() && params["turnId"].is_string() && params["turnId"] != turn)
            {
                continue;
            }
            if let Some(mail) = &mut mail
                && matches!(method, "item/started" | "item/completed")
            {
                mail.observe_item(method, &params["item"], &session, &turn);
            }
            match method {
                "turn/started" if live && turn.is_empty() => {
                    turn = field(&params["turn"], "id").into();
                }
                "item/agentMessage/delta" => {
                    let id = field(params, "itemId");
                    if id != item {
                        item = id.into();
                        answer.clear();
                    }
                    let delta = field(params, "delta");
                    ensure!(
                        answer.len().saturating_add(delta.len()) <= MAX_LINE,
                        "Codex chat message exceeds 8 MiB"
                    );
                    answer.push_str(delta);
                    emit(
                        json!({"type":"agent_message_chunk","messageId":id,"session":session,"text":delta}),
                    );
                }
                "item/completed" if params["item"]["type"] == "agentMessage" => {
                    answer = field(&params["item"], "text").into();
                }
                "item/completed" if params["item"]["type"] == "reasoning" => {
                    let summary = params["item"]["summary"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !summary.is_empty() {
                        emit(json!({"type":"reasoning_summary","text":summary,"session":session}));
                    }
                }
                "item/started" | "item/completed"
                    if matches!(
                        params["item"]["type"].as_str(),
                        Some("commandExecution" | "fileChange" | "mcpToolCall" | "webSearch")
                    ) =>
                {
                    emit(json!({"type":method,"session":session,"raw":params}));
                }
                "item/started" | "item/completed"
                    if live && params["item"]["type"] == "collabAgentToolCall" =>
                {
                    let call = &params["item"];
                    emit(json!({"type":method,"session":session,"raw":{"item":{
                        "type":"collab_tool_call",
                        "tool":if call["tool"] == "spawnAgent" { json!("spawn_agent") } else {call["tool"].clone()},
                        "sender_thread_id":call["senderThreadId"],"receiver_thread_ids":call["receiverThreadIds"],
                        "agents_states":call["agentsStates"],"prompt":call["prompt"]
                    }}}));
                }
                "thread/tokenUsage/updated" => {
                    let usage = &params["tokenUsage"];
                    let last = &usage["last"];
                    let total = &usage["total"];
                    // A resumed thread includes earlier turns. Subtract the counters
                    // preceding this turn's first reported model call.
                    let keys = [
                        "totalTokens",
                        "inputTokens",
                        "cachedInputTokens",
                        "outputTokens",
                        "reasoningOutputTokens",
                    ];
                    let before = baseline.get_or_insert_with(|| {
                        keys.map(|key| total[key].as_u64()?.checked_sub(last[key].as_u64()?))
                    });
                    let delta = |i: usize| {
                        let key = keys[i];
                        before[i]
                            .and_then(|b| total[key].as_u64()?.checked_sub(b))
                            .or_else(|| last[key].as_u64())
                    };
                    tokens = delta(0);
                    if live {
                        lifetime_usage = json!({
                            "input_tokens":total["inputTokens"],"cached_input_tokens":total["cachedInputTokens"],
                            "output_tokens":total["outputTokens"],"reasoning_output_tokens":total["reasoningOutputTokens"]
                        });
                    }
                    emit(
                        json!({"type":"usage","model":model,"tokens":tokens,"input_tokens":delta(1),
                        "cached_input_tokens":delta(2),"output_tokens":delta(3),"reasoning_output_tokens":delta(4)}),
                    );
                }
                "turn/completed" if turn.is_empty() || params["turn"]["id"] == turn => {
                    if let Some(mail) = &mut mail {
                        mail.finish("uncertain", &session, &turn)?;
                    }
                    let completed = &params["turn"];
                    if completed["status"] != "completed" {
                        let detail = completed["error"]["message"]
                            .as_str()
                            .unwrap_or("Codex turn was interrupted");
                        return Ok(json!({"error":detail,"session":session}));
                    }
                    let mut result = json!({"text":answer,"session":session});
                    if let Some(tokens) = tokens {
                        result["tokens"] = tokens.into();
                    }
                    if lifetime_usage.is_object() {
                        result["codex_usage"] = lifetime_usage;
                    }
                    return Ok(result);
                }
                _ => (),
            }
            continue;
        }
        let id = event["id"].as_u64();
        if let Some(error) = event["error"].as_object() {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("request failed");
            let previous = field(request, "session");
            // Only a rejected resume is safe to recover: no turn was submitted.
            // A fork retains history and leaves the existing writer alone.
            if !live
                && id == Some(2)
                && !previous.is_empty()
                && message == format!("thread {previous} already has an active writer")
            {
                send(
                    &mut input,
                    json!({"id":4,"method":"thread/fork","params":thread_settings(request, live)}),
                )?;
                continue;
            }
            bail!("Codex {operation}: {message}");
        }
        match id {
            Some(1) => {
                send(&mut input, json!({"method":"initialized"}))?;
                let method = if field(request, "session").is_empty() {
                    "thread/start"
                } else {
                    "thread/resume"
                };
                send(
                    &mut input,
                    json!({"id":2,"method":method,"params":thread_settings(request, live)}),
                )?;
            }
            Some(2 | 4) => {
                model = event["result"]["model"].clone();
                session = event["result"]["thread"]["id"]
                    .as_str()
                    .context("Codex returned no chat session")?
                    .into();
                emit(json!({"type":if live {"thread.started"} else {"session"},"session":session}));
                let mut content = vec![json!({"type":"text","text":request["prompt"]})];
                for file in request["attachments"].as_array().into_iter().flatten() {
                    let name = field(file, "name").to_lowercase();
                    if [".png", ".jpg", ".jpeg", ".webp", ".gif"]
                        .iter()
                        .any(|ext| name.ends_with(ext))
                    {
                        content.push(json!({"type":"localImage","path":file["path"]}));
                    }
                }
                send(
                    &mut input,
                    json!({"id":3,"method":"turn/start","params":{
                        "threadId":session,"input":content
                    }}),
                )?;
            }
            Some(3) => {
                let accepted = event["result"]["turn"]["id"]
                    .as_str()
                    .context("Codex returned no turn ID")?;
                ensure!(
                    turn.is_empty() || accepted == turn,
                    "Codex changed the active turn"
                );
                turn = accepted.into();
            }
            _ => (),
        }
    }
    if let Some(mail) = &mut mail {
        mail.finish("uncertain", &session, &turn)?;
    }
    bail!("Codex closed the {operation} before completing its reply")
}
