//! The installed Codex harness exchanges a question and linked answer in one turn.
use super::*;
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::process::CommandExt,
    process::Stdio,
};
use wait_timeout::ChildExt;

fn receive(connection: &TcpStream) -> Result<Value> {
    connection.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(connection);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    ensure!(line.trim() == "POST /api/agent-mail/fixture/active HTTP/1.1");
    let mut length = 0;
    let mut authorized = false;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let lower = line.trim().to_ascii_lowercase();
        if lower.is_empty() {
            break;
        }
        authorized |= lower == "authorization: bearer mailbox-test-key";
        if let Some(value) = lower.strip_prefix("content-length: ") {
            length = value.parse()?;
        }
    }
    ensure!(authorized && (1..=8192).contains(&length));
    Ok(serde_json::from_reader(reader.take(length))?)
}

fn respond(mut connection: TcpStream, body: &Value) -> io::Result<()> {
    let body = body.to_string();
    write!(
        connection,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
#[ignore = "uses the installed, signed-in Codex account and model quota"]
fn native_mailbox() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let checkout = repo(&tmp.path().join("project"))?;
    let job = tmp.path().join("job");
    fs::create_dir(&job)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut profile = json!({"kind":"codex","effort":"low"});
    if let Ok(model) = env::var("SWARM_NATIVE_MAILBOX_MODEL") {
        profile["model"] = json!(model);
    }
    fs::write(
        job.join("job.json"),
        serde_json::to_vec(&json!({"request":{
            "role":"worker","profile":profile,"dir":checkout,"subagents":false,
            "prompt":"This is a disposable Pantheon Local mailbox qualification. Ask the coordinator for a verification phrase using pantheon_mail_send with kind question. Stay in this same turn. Use pantheon_mail_checkpoint and, if needed, wait a second between checks. The coordinator will answer quickly. Acknowledge the answer by ID, write its exact verification phrase and a newline to proof.txt in this workspace, then return JSON with status ready and files [proof.txt]. If tools are unavailable or you still have no answer after five checks, report blocked. Do not use additional agents.",
            "mailbox":{"url":format!("http://{}/api/agent-mail/fixture/active",listener.local_addr()?),
                "token":"mailbox-test-key","live":true}
        }}))?,
    )?;
    let mut process = Command::new(env!("CARGO_BIN_EXE_swarm"))
        .arg("_supervise")
        .arg(&job)
        .process_group(0)
        .stdout(Stdio::null())
        .spawn()?;
    let group = Pid::from_raw(process.id().try_into()?);
    let secret = "maple ferry verification";
    let mut binding = None;
    let mut question = false;
    let mut presented = false;
    let mut acknowledged = false;
    let wake = job.join("mailbox-wake.json");
    let receipt = job.join("mailbox-wake-result.json");
    let file = job.join("result.json");
    let result = (|| -> Result<Value> {
        until(timeout()?, || {
            if let Ok(bytes) = fs::read(&file) {
                return Ok(Some(serde_json::from_slice(&bytes)?));
            }
            match listener.accept() {
                Ok((connection, _)) => {
                    let active = receive(&connection)?;
                    let pair = (active["session"].clone(), active["turn"].clone());
                    ensure!(pair.0.is_string() && pair.1.is_string());
                    ensure!(binding.get_or_insert(pair.clone()) == &pair);
                    let data = match active["op"].as_str() {
                        Some("members") => {
                            json!({"members":[{"identity":{"id":"coordinator","name":"Coordinator"}}]})
                        }
                        Some("send") => {
                            ensure!(active["args"]["kind"] == "question");
                            ensure!(active["args"]["to"] == json!(["coordinator"]));
                            question = true;
                            if !wake.exists() {
                                let draft = job.join("wake.tmp");
                                fs::write(&draft, br#"{"id":"live-mail-test"}"#)?;
                                fs::rename(draft, &wake)?;
                            }
                            json!({"id":"live-question"})
                        }
                        Some("checkpoint") => {
                            let accepted = fs::read(&receipt)
                                .ok()
                                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                                .is_some_and(|wake| wake["state"] == "accepted");
                            if question && accepted && !acknowledged {
                                json!({"messages":[{
                                    "id":"live-answer","kind":"reply","reply_to":"live-question",
                                    "from":{"id":"coordinator","name":"Coordinator"},"text":secret
                                }],"next":null})
                            } else {
                                json!({"messages":[],"next":null})
                            }
                        }
                        Some("presented") => {
                            ensure!(active["args"]["ids"] == json!(["live-answer"]));
                            presented = true;
                            json!({"ok":true})
                        }
                        Some("ack") => {
                            ensure!(active["args"]["ids"] == json!(["live-answer"]));
                            acknowledged = true;
                            json!({"ok":true})
                        }
                        _ => anyhow::bail!("unexpected tool request {}", active["op"]),
                    };
                    respond(connection, &data)?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                Err(error) => return Err(error.into()),
            }
            Ok(None)
        })
    })();
    if process.try_wait()?.is_none() {
        fs::write(job.join("stop"), "")?;
        let _ = killpg(group, Signal::SIGTERM);
        if process.wait_timeout(Duration::from_secs(5))?.is_none() {
            let _ = killpg(group, Signal::SIGKILL);
            process.wait()?;
        }
    }
    let result = result?;
    ensure!(result["error"].is_null(), "native result: {result}");
    ensure!(
        question && presented && acknowledged,
        "no complete exchange, result: {result}"
    );
    let wake: Value = serde_json::from_slice(&fs::read(receipt)?)?;
    let (session, turn) = binding.context("no bound session")?;
    ensure!(wake["state"] == "accepted" && wake["session"] == session && wake["turn"] == turn);
    ensure!(result["session"] == session);
    ensure!(fs::read_to_string(checkout.join("proof.txt"))? == format!("{secret}\n"));
    eprintln!(
        "Bound question, exact-turn steer, linked answer, presentation and ACK succeeded. Workspace proof verified."
    );
    Ok(())
}

#[test]
#[ignore = "uses the installed, signed-in Codex account and model quota"]
fn native_mailbox_daemon() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = repo(&tmp.path().join("project"))?;
    let mut codex = json!({"kind":"codex","effort":"low"});
    if let Ok(model) = env::var("SWARM_NATIVE_MAILBOX_MODEL") {
        codex["model"] = json!(model);
    }
    let svc = Service::with_profiles(
        tmp.path(),
        [("SWARM_CODEX_LIVE_MAIL".into(), PathBuf::from("1"))].into(),
        &json!({"profiles":{
            "fixture":{"kind":"custom","executable":example("fixture-agent")?},
            "codex":codex
        }}),
    )?;
    let url = run_path(&svc.post("/runs", &json!({
        "path":project,"coordinator":"fixture","workers":["codex"],"subagents":false,"delivery":"review",
        "prompt":"Qualify live agent messaging. In the single worker milestone, ask the coordinator for a verification phrase using pantheon_mail_send with kind question and the coordinator as recipient. Keep the current turn open. Read your mailbox with pantheon_mail_checkpoint, allowing up to five checks with a brief pause if the answer is still in flight. Acknowledge the linked answer by ID, then write its exact text and one newline to proof.txt and hand off the result. If you cannot read or acknowledge the answer, report blocked."
    }))?)?;
    let run = NativeRun { svc: &svc, url };
    let ready = run.wait(|r| r["state"] == "review")?;
    let candidate = passing(&ready)?;
    let history = svc.get(&format!("{}/messages", run.url))?;
    let question = rows(&history["messages"])
        .iter()
        .find(|m| m["sender"]["id"] == "milestone:live-mail" && m["kind"] == "question")
        .context("worker question is missing")?;
    let answer = item(&history["messages"], "reply_to", &question["id"])?;
    let worker = item(&ready["turns"], "id", &question["source_turn"])?;
    ensure!(worker["role"] == "worker" && worker["task"] == "live-mail");
    ensure!(answer["sender"]["id"] == "coordinator");
    ensure!(answer["recipients"][0]["identity"]["id"] == "milestone:live-mail");
    ensure!(
        answer["recipients"][0]["state"] == "acknowledged"
            && answer["recipients"][0]["turn"] == worker["id"],
        "expected acknowledgment from the same worker turn, got {answer}"
    );
    let turn = worker["id"].as_str().context("worker turn ID")?;
    let run_id = ready["id"].as_str().context("run ID")?;
    let wake: Value = serde_json::from_slice(&fs::read(
        svc.state
            .join("runs")
            .join(run_id)
            .join("turns")
            .join(turn)
            .join("mailbox-wake-result.json"),
    )?)?;
    ensure!(
        wake["state"] == "accepted",
        "worker wake was not accepted: {wake}"
    );
    svc.post(
        &run.url,
        &json!({"kind":"land","candidate":candidate["id"]}),
    )?;
    ensure!(fs::read_to_string(project.join("proof.txt"))? == "saffron tram confirmation\n");
    eprintln!(
        "Live Codex acknowledged the coordinator's linked answer in the original worker turn. The daemon passed candidate checks and landed its proof."
    );
    Ok(())
}
