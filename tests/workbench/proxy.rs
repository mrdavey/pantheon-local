//! Forward real browser requests and inject one response or concurrent update.
use anyhow::{Context, Result};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::oneshot;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Once {
    InitialSelection,
    MoreInitialFiles,
    FolderSelected,
    FolderCancelled,
    SnapshotFailure,
    MetricsFailure,
    LogFailure,
    RawLogFailure,
    MissingGit,
    DestinationsFailure,
    DestinationsSuccess,
    EvidenceFailure,
    CommandFailure(&'static str),
    ProjectCasesFailure,
    MailFailure,
    SnapshotRace,
    RevisedPlan,
    CombinationRace,
    LostMessageResponse,
    RunReadFailure,
}
#[derive(Clone)]
struct Forward {
    origin: String,
    upstream: String,
    token: String,
    http: reqwest::Client,
    control: Arc<Mutex<Control>>,
}
#[derive(Default)]
struct Control {
    pending: Vec<Once>,
    cursor: Option<i64>,
    first_poll: Option<i64>,
    mail: Option<MailFixture>,
    page: Option<PageGate>,
}
struct PageGate {
    endpoint: &'static str,
    received: mpsc::Sender<()>,
    release: oneshot::Receiver<()>,
}
struct MailFixture {
    path: String,
    revision: usize,
    question: Value,
    answer: Value,
}
pub struct Proxy {
    pub url: String,
    control: Arc<Mutex<Control>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Proxy {
    pub fn new(info: &Value) -> Result<Self> {
        let socket = TcpListener::bind("127.0.0.1:0")?;
        socket.set_nonblocking(true)?;
        let url = format!("http://{}", socket.local_addr()?);
        let control = Arc::new(Mutex::new(Control::default()));
        let state = Forward {
            origin: url.clone(),
            upstream: info["url"].as_str().context("service URL")?.into(),
            token: info["token"].as_str().context("service token")?.into(),
            control: control.clone(),
            http: reqwest::Client::builder().no_proxy().build()?,
        };
        let (stop, stopped) = oneshot::channel();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move{
                let listener=tokio::net::TcpListener::from_std(socket).unwrap();let router=Router::new().fallback(forward).with_state(state);
                tokio::select!{_ = axum::serve(listener,router).into_future()=>{}, _ = stopped => {}}
            });
        });
        Ok(Self {
            url,
            control,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
    pub fn inject(&self, once: Once) {
        self.control.lock().unwrap().pending.push(once);
    }
    pub fn hold_page(&self, endpoint: &'static str) -> (mpsc::Receiver<()>, oneshot::Sender<()>) {
        let (received, started) = mpsc::channel();
        let (release, released) = oneshot::channel();
        self.control.lock().unwrap().page = Some(PageGate {
            endpoint,
            received,
            release: released,
        });
        (started, release)
    }
    pub fn mail(&self, run: &str, question: Value, reply: Value) {
        let mut control = self.control.lock().unwrap();
        let revision = control.mail.as_ref().map_or(1, |mail| mail.revision + 1);
        control.mail = Some(MailFixture {
            path: format!("/api{run}/messages"),
            revision,
            question,
            answer: reply,
        });
    }
    pub fn cursor_checked(&self) -> Option<bool> {
        let c = self.control.lock().unwrap();
        Some(c.cursor? > 0 && c.first_poll? == c.cursor?)
    }
}
impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
async fn forward(State(state): State<Forward>, request: Request) -> Response {
    match handle(state, request).await {
        Ok(res) => res,
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}
async fn handle(st: Forward, request: Request) -> Result<Response> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 4 << 20).await?;
    let cmd: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let path = parts.uri.path();
    let page = st.control.lock().unwrap().page.take_if(|gate| {
        path.ends_with(gate.endpoint)
            && (gate.endpoint != "/activity"
                || parts
                    .uri
                    .query()
                    .is_some_and(|query| query.contains("sort=")))
    });
    if let Some(gate) = page {
        let _ = gate.received.send(());
        let _ = gate.release.await;
    }
    let injection = {
        let mut control = st.control.lock().unwrap();
        if path == "/api/events" && control.cursor.is_some() && control.first_poll.is_none() {
            control.first_poll = parts
                .uri
                .query()
                .and_then(|q| q.strip_prefix("after="))
                .and_then(|n| n.parse().ok());
        }
        control
            .pending
            .iter()
            .position(|p| match p {
                Once::MetricsFailure => path.ends_with("/metrics"),
                Once::LogFailure => path.ends_with("/log"),
                // A live Output poll can finish while the Raw log button is
                // being clicked. Fail only the request the test will retry.
                Once::RawLogFailure => {
                    path.ends_with("/log")
                        && parts
                            .uri
                            .query()
                            .is_some_and(|query| query.split('&').any(|pair| pair == "view=raw"))
                }
                Once::SnapshotFailure | Once::SnapshotRace | Once::RevisedPlan => {
                    path == "/api/snapshot"
                }
                Once::InitialSelection | Once::MoreInitialFiles => {
                    path == "/api/pick-initial-files"
                }
                Once::FolderSelected | Once::FolderCancelled => {
                    path == "/api/project-folder" && parts.method == "POST"
                }
                Once::MissingGit => path == "/api/setup/status",
                Once::DestinationsFailure | Once::DestinationsSuccess => {
                    path == "/api/destinations"
                }
                Once::ProjectCasesFailure => path.ends_with("/cases"),
                Once::EvidenceFailure => path.contains("/evidence/"),
                Once::CommandFailure(kind) => parts.method == "POST" && cmd["kind"] == *kind,
                Once::MailFailure => path.ends_with("/messages"),
                Once::CombinationRace => parts.method == "POST" && cmd["kind"] == "combine",
                Once::LostMessageResponse => {
                    parts.method == "POST"
                        && matches!(cmd["kind"].as_str(), Some("chat" | "propose-milestones"))
                }
                Once::RunReadFailure => {
                    parts.method == "GET"
                        && path
                            .strip_prefix("/api/runs/")
                            .is_some_and(|id| !id.contains('/'))
                }
            })
            .map(|i| control.pending.remove(i))
    };
    let reply = |code: StatusCode, value: Value| (code, axum::Json(value)).into_response();
    match injection {
        Some(Once::InitialSelection) => return Ok(reply(StatusCode::OK, json!(["example.txt"]))),
        Some(Once::MoreInitialFiles) => {
            return Ok(reply(
                StatusCode::OK,
                json!(["example.txt", "nested/notes.md"]),
            ));
        }
        Some(Once::FolderSelected) => {
            return Ok(reply(StatusCode::OK, json!("/tmp/Project With Spaces")));
        }
        Some(Once::FolderCancelled) => return Ok(reply(StatusCode::OK, Value::Null)),
        Some(
            Once::MetricsFailure
            | Once::LogFailure
            | Once::RawLogFailure
            | Once::SnapshotFailure
            | Once::EvidenceFailure
            | Once::CommandFailure(_)
            | Once::ProjectCasesFailure
            | Once::MailFailure
            | Once::RunReadFailure
            | Once::DestinationsFailure,
        ) => {
            return Ok(reply(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"Temporarily unavailable"}),
            ));
        }
        Some(Once::DestinationsSuccess) => {
            return Ok(reply(StatusCode::OK, json!(["test-staging"])));
        }
        _ => (),
    }
    {
        let control = st.control.lock().unwrap();
        if let Some(mail) = &control.mail
            && path == mail.path.replace("/messages", "/message-connections")
        {
            return Ok(reply(
                StatusCode::OK,
                json!([{"sender":"coordinator","recipient":"worker:writer","sender_name":"Coordinator (first)","recipient_name":"writer","count":3,"latest":mail.answer["id"]}]),
            ));
        }
        if let Some(mail) = &control.mail
            && let Some(suffix) = path.strip_prefix(&mail.path)
        {
            let result = if parts.method != "GET" {
                reply(
                    StatusCode::METHOD_NOT_ALLOWED,
                    json!({"error":"Mailbox fixture is read-only"}),
                )
            } else {
                mail_read(&reply, suffix, parts.uri.query().unwrap_or_default(), mail)
            };
            return Ok(result);
        }
    }
    let inject_chat = |path: String, text: &'static str| {
        let st = st.clone();
        async move {
            st.http
                .post(st.upstream + &path)
                .bearer_auth(st.token)
                .json(&json!({"kind":"chat","text":text}))
                .send()
                .await?
                .error_for_status()?;
            Ok::<(), reqwest::Error>(())
        }
    };
    if injection == Some(Once::CombinationRace) {
        inject_chat(path.into(), "Summarize the exporter milestone.").await?;
    }
    let mut req = st
        .http
        .request(parts.method, format!("{}{}", st.upstream, parts.uri))
        .body(bytes);
    for name in [header::AUTHORIZATION, header::CONTENT_TYPE] {
        if let Some(value) = parts.headers.get(&name) {
            req = req.header(name, value);
        }
    }
    if let Some(origin) = parts.headers.get(header::ORIGIN) {
        req = if origin.as_bytes() == st.origin.as_bytes() {
            req.header(header::ORIGIN, &st.upstream)
        } else {
            req.header(header::ORIGIN, origin)
        };
    }
    let res = req.send().await?;
    let code = res.status();
    let headers = res.headers().clone();
    let body = res.bytes().await?;
    if code.is_success() && injection == Some(Once::LostMessageResponse) {
        return Ok(reply(
            StatusCode::BAD_GATEWAY,
            json!({"error":"Response lost"}),
        ));
    }
    if path == "/api/events" && code.is_success() {
        let control = st.control.lock().unwrap();
        if let Some(mail) = &control.mail {
            let mut events: Vec<Value> = serde_json::from_slice(&body)?;
            for event in &mut events {
                if let Some(run) = event["run"]["id"].as_str()
                    && mail.path == format!("/api/runs/{run}/messages")
                {
                    event["run"]["mail_revision"] = json!(mail.revision);
                }
            }
            return Ok(reply(code, json!(events)));
        }
    }
    if matches!(
        injection,
        Some(Once::SnapshotRace | Once::MissingGit | Once::RevisedPlan)
    ) {
        let mut data: Value = serde_json::from_slice(&body)?;
        if injection == Some(Once::MissingGit) {
            data["git"] = json!(false);
            data["profiles"]["codex"]["state"] = json!("sign-in-unknown");
        } else if injection == Some(Once::RevisedPlan) {
            // Simulate a saved revision with stale top-level text and the real open question ID.
            let run = &mut data["runs"][0];
            run["question"] = json!("Which layout?");
            run["inbox"][0]["revision"] = json!(2);
            run["inbox"][0]["choices"] = json!([
                "ISO dates",
                "US dates",
                "Use each customer’s preferred date format and time zone for all exported records"
            ]);
            let inbox = run["inbox"]
                .as_array_mut()
                .context("missing plan question")?;
            inbox.insert(
                0,
                json!({"id":"old-plan","source":"plan","state":"superseded",
                    "text":"Which layout?","revision":1,"blocking":true}),
            );
        } else {
            st.control.lock().unwrap().cursor = data["cursor"].as_i64();
            let id = data["runs"][0]["id"]
                .as_str()
                .context("missing snapshot run")?;
            inject_chat(
                format!("/api/runs/{id}"),
                "Explain the result after reopening.",
            )
            .await?;
        }
        return Ok(reply(code, data));
    }
    let mut reply = Response::builder().status(code);
    for name in [
        header::CONTENT_TYPE,
        header::REFERRER_POLICY,
        header::X_CONTENT_TYPE_OPTIONS,
        header::CONTENT_SECURITY_POLICY,
        header::CACHE_CONTROL,
    ] {
        if let Some(v) = headers.get(&name) {
            reply = reply.header(name, v);
        }
    }
    Ok(reply.body(Body::from(body))?)
}

fn mail_read(
    respond: &impl Fn(StatusCode, Value) -> Response,
    path: &str,
    query: &str,
    mail: &MailFixture,
) -> Response {
    let MailFixture {
        question,
        answer,
        revision,
        ..
    } = mail;
    let query =
        url::form_urlencoded::parse(query.as_bytes()).collect::<std::collections::BTreeMap<_, _>>();
    if path.is_empty() {
        let mut messages = vec![answer, question];
        if let Some(ids) = query.get("ids") {
            messages.retain(|item| ids.split(',').any(|id| item["id"] == id));
            return respond(
                StatusCode::OK,
                json!({"messages":messages,"next":null,"revision":revision}),
            );
        }
        for (field, identity_field) in [("participant", "id"), ("milestone", "milestone")] {
            if let Some(filter) = query.get(field) {
                messages.retain(|item| {
                    let identities = std::iter::once(&item["sender"]).chain(
                        item["recipients"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|recipient| &recipient["identity"]),
                    );
                    identities
                        .filter_map(|identity| identity[identity_field].as_str())
                        .any(|id| id == filter.as_ref())
                });
            }
        }
        let next = if query.contains_key("before") {
            messages = messages.into_iter().skip(1).collect();
            None
        } else if messages.len() > 1 {
            messages.truncate(1);
            Some("older")
        } else {
            None
        };
        return respond(
            StatusCode::OK,
            json!({"messages":messages,"next":next,"revision":revision,
            "participants":[question["sender"], answer["sender"],answer["recipients"][1]["identity"],answer["recipients"][2]["identity"]]}),
        );
    }
    let id = path.trim_start_matches('/').trim_end_matches("/thread");
    let selected = [question, answer].into_iter().find(|item| item["id"] == id);
    match selected {
        Some(_) if path.ends_with("/thread") => respond(
            StatusCode::OK,
            json!({
            "messages":[answer],"root":question,"revision":revision,"next":null,"participants":[]
            }),
        ),
        Some(item) => respond(StatusCode::OK, item.clone()),
        None => respond(
            StatusCode::NOT_FOUND,
            json!({"error":"Message unavailable."}),
        ),
    }
}
