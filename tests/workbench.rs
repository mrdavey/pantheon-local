//! Desktop and touch-sized Chromium flows, backed by the real Rust service.
mod browser;
mod common;
#[path = "workbench/proxy.rs"]
mod proxy;
use anyhow::{Context, Result, ensure};
use browser::{Browser, Locator, until};
use common::{Service, example, git, repo};
use proxy::{Once, Proxy};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, os::unix::fs::symlink};
use tempfile::TempDir;

struct Harness {
    b: Browser,
    proxy: Proxy,
    svc: Service,
    dir: TempDir,
    mobile: bool,
}
impl Harness {
    fn new(mobile: bool) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let native = dir.path().join("fake-codex");
        symlink(example("fixture-agent")?, &native)?;
        let fixture = json!({"kind":"custom","executable":example("fixture-agent")?});
        let worker = |model: &str| json!({"kind":"custom","executable":fixture["executable"],"benchmark_model":model,"benchmark_agent":"Fixture Agent"});
        let hermes_home = dir.path().join("hermes-home");
        let desktop_profile = hermes_home.join("profiles/desktop-work");
        fs::create_dir_all(&desktop_profile)?;
        fs::write(desktop_profile.join("config.yaml"), "")?;
        fs::write(
            desktop_profile.join("provider_models_cache.json"),
            r#"{"local":{"models":["local/model-one","local/model-two","other/fast"]}}"#,
        )?;
        let profiles = json!({"profiles":{"hermes":{"kind":"hermes","executable":fixture["executable"],"hermes_profile":"default"},"first":fixture,"second":worker("Efficient model"),"writer":worker("Frontier model"),"writer-two":worker("Frontier model"),"codex":{"kind":"codex","executable":native},"claude":{"kind":"claude","executable":dir.path().join("missing-claude")}}});
        let env = BTreeMap::from([
            ("HERMES_HOME".into(), hermes_home),
            ("SWARM_TEST_SIGNED_IN".into(), dir.path().join("signed-in")),
            ("SWARM_TEST_LIVE".into(), dir.path().join("live.json")),
            (
                "SWARM_TEST_MILESTONE_GATE".into(),
                dir.path().join("milestone-gate"),
            ),
            ("SWARM_TEST_CHAT_GATE".into(), dir.path().join("chat-gate")),
        ]);
        let svc = Service::with_profiles(dir.path(), env, &profiles)?;
        let now = jiff::Timestamp::now();
        let row = |model, effort, score, cost| json!({"model":model,"effort":effort,"agent":"Fixture Agent","class":"terminal","suite":"Fixture Bench","source":"https://example.invalid/benchmark","date":jiff::tz::Offset::UTC.to_datetime(now).date(),"score":score,"cost_per_trial":cost});
        fs::write(
            svc.state.join("benchmark-cache.json"),
            serde_json::to_vec(
                &json!({"fetched":now,"rows":[row("Frontier model","",91,1.),row("Efficient model","high",88,0.1)]}),
            )?,
        )?;
        let proxy = Proxy::new(&svc.info)?;
        let b = Browser::launch(None, mobile)?;
        Ok(Self {
            b,
            proxy,
            svc,
            dir,
            mobile,
        })
    }
    fn run(&self, scenario: fn(&Self) -> Result<()>) -> Result<()> {
        let result = scenario(self);
        if result.is_err() {
            let name = std::thread::current()
                .name()
                .unwrap_or("workbench")
                .to_owned();
            let artifacts = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/workbench")
                .join(name);
            if fs::create_dir_all(&artifacts).is_ok() {
                let _ = self.b.screenshot(&artifacts.join("page.png"));
                let _ = self.b.trace(&artifacts.join("browser.json"));
            }
            if let Ok(text) = self.b.eval("return document.body.innerText", vec![]) {
                eprintln!("Page at failure: {text}");
            }
            if let Ok(runs) = self.svc.get("/runs") {
                for r in common::rows(&runs) {
                    for c in common::rows(&r["candidates"]) {
                        if c["state"] == "inconclusive"
                            && let Some(log) = c["log"].as_str()
                        {
                            eprintln!(
                                "Candidate check log: {}",
                                fs::read_to_string(log).unwrap_or_default()
                            );
                        }
                    }
                }
            }
        }
        result
    }
    fn goto(&self) -> Result<()> {
        self.b.goto(&format!(
            "{}/#{}",
            self.proxy.url,
            self.svc.info["token"].as_str().unwrap()
        ))
    }
    fn button(&self, name: &str) -> Locator<'_> {
        self.b.role("button", name)
    }
    fn click(&self, name: &str) -> Result<()> {
        self.button(name).click()
    }
    fn loading_bar(&self) -> Locator<'_> {
        self.b
            .xpath("//*[@class='loading-status window-status' and @data-loading='true']")
    }
    fn preview(&self, link: Locator, filename: &str) -> Result<()> {
        let old = self.b.windows()?;
        link.click()?;
        let window = until("preview tab", || {
            Ok(self.b.windows()?.into_iter().find(|w| !old.contains(w)))
        })?;
        self.b.switch(&window)?;
        self.b.role("link", filename).visible()?;
        let url = url::Url::parse(&self.b.url()?)?;
        ensure!(
            url.origin() != url::Url::parse(&self.proxy.url)?.origin()
                && url.origin()
                    != url::Url::parse(self.svc.info["url"].as_str().unwrap())?.origin(),
            "preview must have its own origin"
        );
        self.b.close_window()?;
        self.b.switch(&old[0])
    }
    fn capture(&self, view: &str) -> Result<()> {
        if let Some(dir) = std::env::var_os("SWARM_TEST_SCREENSHOTS") {
            let size = if self.mobile { "mobile" } else { "desktop" };
            self.b
                .screenshot(&std::path::PathBuf::from(dir).join(format!("{view}-{size}.png")))?;
        }
        Ok(())
    }
    fn no_overflow(&self) -> Result<()> {
        ensure!(
            self.b.eval(
                "return document.documentElement.scrollWidth <= innerWidth",
                vec![]
            )? == true,
            "horizontal overflow"
        );
        Ok(())
    }
    fn run_button(&self, brief: &str) -> Locator<'_> {
        self.b.xpath(&format!(
            "//nav[@aria-label='Runs']//button[contains(.,{})]",
            browser::literal(brief)
        ))
    }
    fn repo(&self, name: &str) -> Result<std::path::PathBuf> {
        repo(&self.dir.path().join(name))
    }
}
fn requires_link(h: &Harness) -> Result<()> {
    h.b.goto(&h.proxy.url)?;
    h.b.role("alert", "")
        .contains("Open the workbench link in Terminal")?;
    ensure!(
        h.b.eval(
            r#"const link = document.querySelector('link[rel="icon"]');
        return fetch(link.href).then(async response => response.ok &&
          response.headers.get('content-type') === 'image/svg+xml' &&
          (await response.text()).includes('<svg'));"#,
            vec![]
        )? == true
    );
    let url = h.svc.info["url"].as_str().context("service URL")?;
    let public = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/public");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    for (path, mime) in [
        ("fonts/newsreader.woff2", "font/woff2"),
        ("fonts/newsreader-italic.woff2", "font/woff2"),
        ("fonts/Newsreader-OFL.txt", "text/plain; charset=utf-8"),
        ("temple.webp", "image/webp"),
    ] {
        let response = client
            .get(format!("{url}/{path}"))
            .send()?
            .error_for_status()?;
        assert_eq!(response.headers()["content-type"], mime, "{path}");
        assert_eq!(
            response.headers()["x-content-type-options"],
            "nosniff",
            "{path}"
        );
        ensure!(
            response.bytes()?.as_ref() == fs::read(public.join(path))?.as_slice(),
            "{path} differs from the source asset"
        );
    }
    h.goto()?;
    h.b.role("heading", "Agent setup").visible()
}
fn color_and_keyboard(h: &Harness) -> Result<()> {
    h.goto()?;
    h.b.role("heading", "Agent setup").visible()?;
    ensure!(
        h.button("Agent setup").attr("aria-current")? == "page",
        "setup navigation not active"
    );
    ensure!(h.b.eval("return document.documentElement.dataset.appearance", vec![])? == "dark");
    if !h.mobile {
        ensure!(h.b.eval("const centers = ['.local-indicator','.appearance select'].map(s => {const r=document.querySelector(s).getBoundingClientRect();return r.y+r.height/2}); return Math.max(...centers)-Math.min(...centers) <= 1",vec![])? == true, "header controls have different centerlines");
    }
    h.button("Set up an agent").visible()?;
    h.capture("setup")?;
    h.b.label("Appearance").select("system")?;
    for scheme in ["dark", "light"] {
        h.b.cdp("Emulation.setEmulatedMedia",json!({"features":[{"name":"prefers-color-scheme","value":scheme},{"name":"prefers-reduced-motion","value":"reduce"}]}))?;
        until("requested color scheme", || {
            Ok((h.b.eval(
                "return getComputedStyle(document.documentElement).colorScheme",
                vec![],
            )? == scheme)
                .then_some(()))
        })?;
        h.no_overflow()?;
        if scheme == "light" {
            h.capture("setup-light")?;
        }
    }
    h.goto()?;
    h.b.role("heading", "Agent setup").visible()?;
    ensure!(
        h.b.eval(
            r#"
        const page = getComputedStyle(document.documentElement);
        const header = getComputedStyle(document.querySelector('.workbench-header'));
        const brand = getComputedStyle(document.querySelector('.brand'));
        return page.colorScheme === 'light' && header.backgroundColor === page.backgroundColor &&
            brand.color === page.color && brand.color !== header.backgroundColor;
    "#,
            vec![]
        )? == true,
        "reloading mixed the header and page color schemes"
    );
    h.b.key("\u{e004}")?;
    h.b.role("link", "Skip to content").focused()
}
fn failures(h: &Harness) -> Result<()> {
    h.proxy.inject(Once::SnapshotFailure);
    h.goto()?;
    h.b.role("alert", "")
        .contains("Couldn’t load Pantheon Local")?;
    h.click("Try again")?;
    h.b.role("navigation", "Workspace").visible()?;
    h.b.role("heading", "Agent setup").visible()?;
    h.proxy.inject(Once::MissingGit);
    h.click("Check again")?;
    h.b.role("alert", "").contains("Install Git")?;
    h.b.text("Couldn’t verify sign-in").visible()?;
    h.button("Use first").enabled(false)?;
    if h.mobile {
        h.button("Check again").tap()?;
    } else {
        h.button("Check again").focus()?;
        h.b.key("\u{e007}")?;
    }
    h.button("Use first").enabled(true)?;
    if !h.mobile {
        h.button("Check again").focused()?;
    }
    h.click("Use first")?;
    h.click("Advanced settings")?;
    h.proxy.inject(Once::DestinationsFailure);
    h.b.role("combobox", "Delivery").select("deploy")?;
    h.b.role("alert", "")
        .contains("Couldn’t load destinations")?;
    h.proxy.inject(Once::DestinationsSuccess);
    h.click("Reload destinations")?;
    h.b.role("combobox", "Destination").select("test-staging")?;
    h.b.text("After checks pass, Pantheon can merge the commit and deploy it here automatically.")
        .visible()?;
    h.no_overflow()
}
fn desktop_profile_roles(h: &Harness) -> Result<()> {
    h.goto()?;
    let profile = h.button("Use Hermes · desktop-work");
    if h.mobile {
        profile.tap()?;
    } else {
        profile.focus()?;
        h.b.key("\u{e007}")?;
    }
    h.click("Team")?;
    h.b.label("Coordinator").value("hermes-desktop-work")?;
    let worker = h.b.text("1. Hermes · desktop-work");
    worker.visible()?;
    h.b.label("Coordinator").select("first")?;
    worker.visible()?;
    h.b.label("Minimum agents").absent()?;
    h.b.text("3. Hermes · desktop-work").visible()?;
    h.click("Add agent")?;
    h.b.label("Agent profile").select("hermes-desktop-work")?;
    let model = h.b.role("combobox", "Model ID");
    model.focus()?;
    h.b.role("option", "fixture-5.10").visible()?;
    ensure!(h.b.eval("return Array.from(document.querySelectorAll('[role=listbox] [role=option]'), e => e.textContent).slice(0,3)",vec![])? == json!(["fixture-5.10","fixture-5.9","fixture-4"]));
    model.fill("/MoDeL-t")?;
    h.b.role("option", "local/model-two").visible()?;
    h.b.role("option", "other/fast").absent()?;
    h.b.key("\u{e015}")?;
    h.b.key("\u{e007}")?;
    model.value("local/model-two")?;
    model.fill("local-model-two")?;
    h.b.key("\u{e00c}")?;
    h.b.role("dialog", "Add agent").visible()?;
    h.b.label("Thinking effort").select("high")?;
    h.click("Add worker")?;
    h.click("Settings for worker 4")?;
    h.b.label("Model ID").value("local-model-two")?;
    h.b.label("Thinking effort").select("low")?;
    h.click("Apply to this agent")?;
    h.click("Settings for worker 1")?;
    h.b.label("Model ID").value("")?;
    h.b.label("Thinking effort").value("")?;
    h.click("Close dialog")?;
    h.click("Settings for worker 4")?;
    h.b.label("Thinking effort").value("low")?;
    h.click("Close dialog")?;
    ensure!(h.b.eval("const list=document.querySelector('.worker-pool ol');return getComputedStyle(list).overflowY === 'auto' && list.scrollHeight > list.clientHeight",vec![])? == true);
    h.click("Remove worker 2")?;
    h.click("Remove worker 2")?;
    h.no_overflow()?;
    h.click("Done")?;
    h.button("Team").contains("3 agents")?;
    let project = h.repo("worker-pool")?;
    h.b.label("Project folder")
        .fill(project.to_str().unwrap())?;
    h.b.label("Run brief").fill("Add quote export")?;
    h.click("Start run")?;
    let run = until("worker pool saved", || {
        Ok(h.svc
            .get("/runs")?
            .as_array()
            .and_then(|r| r.first())
            .cloned())
    })?;
    let workers = common::rows(&run["input"]["workers"]);
    ensure!(workers.len() == 2 && workers[0] != workers[1] && run["input"]["min_workers"] == 2);
    let profile = &run["profiles"][workers[1].as_str().unwrap()];
    ensure!(
        profile["kind"] == "hermes"
            && profile["model"] == "local-model-two"
            && profile["effort"] == "low"
    );
    ensure!(h.svc.get("/setup")?["profiles"]["hermes-desktop-work"]["model"] != "local-model-two");
    Ok(())
}

fn run_form(h: &Harness) -> Result<()> {
    let folder = h.dir.path().join("new #project");
    fs::create_dir(&folder)?;
    fs::write(folder.join("example.txt"), "hello")?;
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("cwd", folder.to_str().context("fixture path")?)
        .finish();
    h.b.goto(&format!(
        "{}/#{}&{encoded}",
        h.proxy.url,
        h.svc.info["token"].as_str().unwrap()
    ))?;
    h.click("Runs")?;
    h.b.label("Project folder")
        .value(folder.to_str().unwrap())?;
    until("folder name visible at the end of a long path", || {
        Ok((h.b.eval("const el=document.querySelector('#project-folder');return el.scrollWidth-el.clientWidth-el.scrollLeft <= 1",vec![])? == true).then_some(()))
    })?;
    h.no_overflow()?;
    ensure!(
        h.b.eval(
            r#"return document.fonts.ready.then(() => {
                const title = document.querySelector("main h1");
                const brief = document.getElementById("run-goal").getBoundingClientRect();
                return title.scrollWidth <= title.clientWidth
                    && title.getBoundingClientRect().bottom <= brief.top
                    && brief.top < innerHeight;
            })"#,
            vec![]
        )? == true,
        "the heading must fit above the visible run brief"
    );
    h.capture("composer")?;
    h.click("Team")?;
    h.click("Add agent")?;
    h.b.label("Agent profile").visible()?;
    h.b.key("\u{e00c}")?;
    h.b.xpath("//select[@aria-label='Coordinator']/option[@value='claude' or @value='codex']")
        .absent()?;
    h.b.text("1. first").visible()?;
    h.b.role("checkbox", "Unlimited subagents").checked(false)?;
    h.b.label("Concurrent subagents").fill("3")?;
    h.b.role("checkbox", "Allow subagents").checked(false)?;
    h.b.label("Concurrent subagents").absent()?;
    h.b.role("checkbox", "Allow subagents").checked(true)?;
    h.b.label("Concurrent subagents").value("3")?;
    h.b.label("Coordinator").select("hermes-desktop-work")?;
    h.click("Agent default · Model settings")?;
    h.b.text("Choose the model and reasoning level in your Hermes profile.")
        .visible()?;
    h.b.key("\u{e00c}")?;
    h.b.role("heading", "Team").visible()?;
    h.button("Agent default · Model settings").focused()?;
    h.click("Done")?;
    h.click("Advanced settings")?;
    h.b.label("Delivery").value("auto")?;
    h.b.label("Worker routing").value("manual")?;
    h.proxy.inject(Once::InitialSelection);
    h.click("Choose files…")?;
    h.button("Remove example.txt").visible()?;
    h.proxy.inject(Once::MoreInitialFiles);
    h.click("Add more files…")?;
    h.button("Remove nested/notes.md").visible()?;
    h.click("Remove example.txt")?;
    h.button("Remove example.txt").absent()?;
    h.click("Done")?;
    h.b.label("Project folder").fill("/tmp/another-project")?;
    h.click("Advanced settings")?;
    h.button("Choose files…").visible()?;
    let tokens = h.b.label("Token target");
    tokens.fill("-1")?;
    h.button("Done").enabled(false)?;
    tokens.fill("1.5")?;
    h.b.key("\u{e00c}")?;
    h.b.label("Run brief").fill("Check the new project")?;
    h.button("Start run").enabled(false)?;
    h.click("Advanced settings")?;
    tokens.value("1.5")?;
    tokens.fill("5000")?;
    h.click("Done")?;
    h.button("Start run").enabled(true)?;
    h.b.eval(
        r#"const dt = new DataTransfer();
        for (let i = 0; i < 17; i++) dt.items.add(new File(["note"], i + ".txt"));
        document.querySelector('.goal-composer').dispatchEvent(new DragEvent('drop', {dataTransfer:dt, bubbles:true, cancelable:true}));"#,
        vec![],
    )?;
    h.button("Start run").enabled(false)?;
    h.b.label("Project folder").focus()?;
    h.b.key("\u{e007}")?;
    h.click("Dismiss file error")?;
    h.button("Start run").enabled(true)?;
    ensure!(common::rows(&h.svc.get("/runs")?).is_empty());
    h.no_overflow()
}

fn export(h: &Harness) -> Result<()> {
    let project = h.repo("quotes")?;
    fs::create_dir(project.join("docs"))?;
    fs::write(project.join("docs/guide.md"), "# Committed guide\n")?;
    git(&project, &["add", "docs"])?;
    git(&project, &["commit", "-m", "Add project guide"])?;
    let p = project.to_str().unwrap();
    let b = &h.b;
    // Each local sign-in probe has two seconds. On a busy machine, retry
    // unverified probes through the UI within the usual browser deadline.
    let recheck_unverified = || -> Result<()> {
        until("agent sign-in check to complete", || {
            h.button("Use first").enabled(true)?;
            if b.xpath("//body")
                .text_content()?
                .contains("Couldn’t verify sign-in")
            {
                h.click("Check again")?;
                return Ok(None);
            }
            Ok(Some(()))
        })
    };
    h.goto()?;
    b.role("heading", "Agent setup").visible()?;
    b.role("heading", "Available agents").visible()?;
    recheck_unverified()?;
    h.click("Set up an agent")?;
    b.text("Sign in required").visible()?;
    let request = b.role("link", "Request support for another agent ↗");
    ensure!(
        request.attr("href")?.as_str()
            == Some(
                "https://github.com/mrdavey/pantheon-local/issues/new?template=agent_integration.yml"
            )
    );
    ensure!(request.attr("target")?.as_str() == Some("_blank"));
    b.role("link", "Install Claude Code").visible()?;
    fs::write(h.dir.path().join("signed-in"), "")?;
    h.click("Check again")?;
    b.text("Sign in required").absent()?;
    b.role("link", "Install Claude Code").visible()?;
    h.click("Done")?;
    recheck_unverified()?;
    b.text("Signed in").visible()?;
    h.click("Settings for second")?;
    b.label("Benchmark effort").fill("high")?;
    h.click("Save model settings")?;
    b.text("Saved for new runs.").visible()?;
    h.click("Close dialog")?;
    h.click("Use first")?;
    b.role("heading", "What should we build?").focused()?;
    h.click("Team")?;
    b.label("Coordinator").value("first")?;
    b.text("1. first").visible()?;
    b.text("3. first").visible()?;
    h.click("Done")?;
    h.button("Needs you").focus()?;
    b.key("\u{e004}")?;
    b.label("Run brief").focused()?;
    h.proxy.inject(Once::FolderSelected);
    h.click("Browse…")?;
    b.label("Project folder")
        .value("/tmp/Project With Spaces")?;
    h.proxy.inject(Once::FolderCancelled);
    h.click("Browse…")?;
    h.button("Browse…").enabled(true)?;
    b.label("Project folder")
        .value("/tmp/Project With Spaces")?;
    b.label("Project folder").fill(p)?;
    b.label("Run brief").fill("Add quote export")?;
    h.click("Agent setup")?;
    h.click("Runs")?;
    b.label("Project folder").value(p)?;
    b.label("Run brief").value("Add quote export")?;
    h.click("Team")?;
    b.label("Coordinator").select("first")?;
    for _ in 0..3 {
        h.click("Remove worker 1")?;
    }
    for (index, worker) in ["writer", "second"].into_iter().enumerate() {
        h.click("Add agent")?;
        let harness = b.role("combobox", "Agent profile");
        harness.select(worker)?;
        harness.value(worker)?;
        h.click("Add worker")?;
        b.text(&format!("{}. {worker}", index + 1)).visible()?;
    }
    h.capture("worker-pool")?;
    h.click("Done")?;
    h.click("Advanced settings")?;
    b.label("Delivery").value("auto")?;
    b.label("Delivery").select("review")?;
    let routing = b.xpath("//label[contains(.,'Worker routing')]//select");
    routing.value("manual")?;
    routing.select("balanced")?;
    h.click("Done")?;
    h.click("Improve brief")?;
    until("advice", || {
        Ok(b.label("Suggested brief")
            .property("value")?
            .as_str()
            .unwrap_or_default()
            .contains("Keep quotes private")
            .then_some(()))
    })?;
    let suggestion = b.label("Suggested brief");
    let advice = suggestion.property("value")?;
    suggestion.fill("")?;
    h.button("Use suggestion").enabled(false)?;
    suggestion.fill(advice.as_str().unwrap())?;
    h.button("Start run").enabled(false)?;
    b.label("Run brief").focus()?;
    b.shortcut("\u{e007}")?;
    h.button("Use suggestion").enabled(true)?;
    h.click("Use suggestion")?;
    b.label("Run brief").focused()?;
    b.eval(r#"const dt=new DataTransfer(); dt.items.add(new File(["brief evidence"],"scope.md",{type:"text/plain"}));
        document.querySelector('.goal-composer').dispatchEvent(new DragEvent('drop',{dataTransfer:dt,bubbles:true,cancelable:true}));"#, vec![])?;
    h.click("Remove scope.md")?;
    b.eval(r#"const dt=new DataTransfer(); dt.items.add(new File(["brief evidence"],"scope.md",{type:"text/plain"}));
        const input=document.querySelector('input[type=file]'); input.files=dt.files; input.dispatchEvent(new Event('change',{bubbles:true}));"#, vec![])?;
    h.button("Remove scope.md").visible()?;
    b.text("Original brief").click()?;
    h.click("Restore original")?;
    b.label("Run brief").focus()?;
    b.shortcut("\u{e007}")?;
    b.role("heading", "Quote export").visible()?;
    ensure!(h.button("Dashboard").attr("aria-pressed")? == "true");
    ensure!(b.url()?.contains("tab=dashboard"));
    b.reload()?;
    b.label("Run dashboard").visible()?;
    b.label("Who can view quotes?").fill("draft")?;
    h.capture("question")?;
    let saved = h.svc.get("/runs")?[0].clone();
    ensure!(saved["input"]["attachments"][0]["name"] == "scope.md");
    let job = h
        .svc
        .state
        .join("runs")
        .join(saved["id"].as_str().unwrap())
        .join("turns")
        .join(saved["turns"][0]["id"].as_str().unwrap())
        .join("job.json");
    ensure!(fs::read_to_string(job)?.contains("brief evidence"));
    ensure!(!project.join("scope.md").exists());
    h.click("Run settings")?;
    b.text("View brief").focus()?;
    b.key("\u{e007}")?;
    b.role("dialog", "Run brief").contains("Add quote export")?;
    b.role("dialog", "Run brief").contains("brief evidence")?;
    b.key("\u{e00c}")?;
    h.button("View brief").focused()?;
    h.click("Close dialog")?;
    b.role("dialog", "Coordinator chat").absent()?;
    h.click("Milestones")?;
    b.label("Who can view quotes?").value("draft")?;
    b.label("Who can view quotes?").fill("private")?;
    h.click("Send answer")?;
    let completed = h.svc.wait_state(&common::run_path(&saved)?, "review")?;
    ensure!(
        completed["recipe_approved"] == true
            && common::rows(&completed["turns"])
                .iter()
                .any(|turn| turn["role"] == "eval"),
        "the daemon must check the implementation without a workbench approval"
    );
    b.role("heading", "Review acceptance checks").absent()?;
    h.click("Map")?;
    h.click("Zoom in")?;
    h.b.label("Map zoom").contains("125%")?;
    h.click("Filter second assignments")?;
    ensure!(h.button("Filter second assignments").attr("aria-pressed")? == "true");
    h.click("Fit")?;
    h.no_overflow()?;
    h.click("Table")?;
    h.button("Implementations").visible()?;
    b.xpath("//section[header[contains(@class,'run-heading')]]//select[@aria-label='Coordinator' or parent::label[contains(.,'Coordinator')]]").absent()?;
    h.button("Open project folder").visible()?;
    let milestone = b.xpath("//button[@data-task='export']");
    milestone
        .xpath(".//strong[.='Write the open quotes export.']")
        .visible()?;
    milestone.click()?;
    b.xpath("//button[normalize-space(.)='Details']").click()?;
    b.xpath("//*[@data-slot='dialog-content']//code[.='open quotes']")
        .visible()?;
    b.text("Why this model?").click()?;
    b.xpath("//*[contains(text(),'Efficient model') and contains(.,'88.0%')]")
        .visible()?;
    h.click("Close dialog")?;
    let launcher = h.button("Coordinator chat");
    if h.mobile {
        launcher.tap()?;
    } else {
        launcher.focus()?;
        b.key("\u{e007}")?;
        b.label("Message").focused()?;
    }
    b.role("dialog", "Coordinator chat").visible()?;
    h.no_overflow()?;
    let question = "Why did the coordinator split the **work**?";
    b.label("Message").fill(question)?;
    b.key("\u{e00c}")?;
    launcher.focused()?;
    h.click("Coordinator chat")?;
    b.label("Message").value(question)?;
    h.click("Send")?;
    b.xpath("//article//strong[.='work']").visible()?;
    b.text("The export milestone owns the generated CSV.")
        .visible()?;
    b.label("Message").fill("Add a timing milestone")?;
    h.click("Send")?;
    b.role("heading", "Proposed milestones").visible()?;
    h.click("Add to run")?;
    b.text("Milestones added").visible()?;
    h.click("Coordinator chat")?;
    h.click("Milestones")?;
    h.button("Implementations").visible()?;
    b.xpath("//button[@data-task='timing']//*[@aria-label='Milestone 3']")
        .visible()?;
    if std::env::var_os("SWARM_TEST_SCREENSHOTS").is_some() {
        h.click("Map")?;
        b.label("Assignment map, scroll to pan").visible()?;
        h.capture("milestone-map")?;
        h.click("Table")?;
    }
    h.click("Implementations")?;
    b.xpath("//section[@aria-label='Successful implementations']//span[.='Superseded']")
        .absent()?;
    h.click("Milestones")?;
    h.proxy.inject(Once::SnapshotRace);
    b.reload()?;
    until("events poll after snapshot cursor", || {
        let v = h.proxy.cursor_checked();
        ensure!(v != Some(false), "stale event cursor");
        Ok(v.map(|_| ()))
    })?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    b.role("dialog", "Coordinator chat").visible()?;
    b.text("Milestones added").visible()?;
    b.text("Explain the result after reopening.").visible()?;
    h.click("Coordinator chat")?;
    h.click("Milestones")?;
    h.click("Implementations")?;
    let candidate = b.xpath("//article[.//button[normalize-space(.)='Land on main']]");
    ensure!(b.eval("return [...document.querySelectorAll('.work-result .actions button')].every(el => parseFloat(getComputedStyle(el).paddingInlineStart) >= 16 && el.getBoundingClientRect().height >= 44)",vec![])? == true,"implementation action padding");
    candidate.xpath(".//button[.='View diff']").click()?;
    b.label("Implementation diff").contains("timing.txt")?;
    b.label("Changed file").select("timing.txt")?;
    b.label("Changes to timing.txt").contains("+")?;
    h.no_overflow()?;
    b.key("\u{e00c}")?;
    candidate.xpath(".//button[.='View checks']").click()?;
    b.label("Acceptance checks").contains("open quotes")?;
    b.xpath("//*[@data-slot='dialog-content']//code[contains(@class,'shell-command')]")
        .visible()?;
    h.click("Close dialog")?;
    candidate
        .xpath(".//button[.='View final milestone']")
        .click()?;
    b.label("Milestone activity").visible()?;
    h.click("Close dialog")?;
    h.click("Implementations")?;
    candidate.xpath(".//button[.='View details']").click()?;
    ensure!(b.eval("const dialog = document.querySelector('.snapshot-dialog');const close = dialog.querySelector('[aria-label=\"Close dialog\"]').getBoundingClientRect();return close.width >= 44 && close.height >= 44 && parseFloat(getComputedStyle(dialog.querySelector('.snapshot-path button')).paddingInlineStart) >= 10", vec![])? == true, "file dialog action padding");
    h.click("export.txt")?;
    b.role("dialog", "Implementation files")
        .contains("open quotes")?;
    h.click("Project")?;
    h.click("docs")?;
    h.click("guide.md")?;
    b.role("heading", "Committed guide").visible()?;
    h.no_overflow()?;
    b.key("\u{e00c}")?;
    h.click("Land on main")?;
    b.xpath("//main//*[text()='Landed']").visible()?;
    let latest = b.xpath("//section[@aria-label='Successful implementations']/article[1]/header");
    latest.xpath(".//span[.='Passed']").visible()?;
    latest.xpath(".//span[.='Landed']").visible()?;
    if std::env::var_os("SWARM_TEST_SCREENSHOTS").is_some() {
        h.loading_bar().absent()?;
        h.capture("landed-implementation")?;
    }
    b.xpath("//strong[.='Implementation landed']").absent()?;
    let run = h.svc.get("/runs")?;
    ensure!(run[0]["detail"] == git(&project, &["rev-parse", "HEAD"])?);
    ensure!(fs::read_to_string(project.join("export.txt"))?.contains("open quotes"));
    let landed_head = git(&project, &["rev-parse", "HEAD"])?;
    git(&project, &["switch", "-c", "unrelated"])?;
    git(
        &project,
        &["commit", "--allow-empty", "-m", "Unrelated local work"],
    )?;
    let source_url = b.url()?;
    h.click("Start new run")?;
    b.reload()?;
    b.label("Run brief").value("")?;
    b.label("Project folder")
        .value(run[0]["working_folder"].as_str().unwrap())?;
    b.label("Target branch").value("main")?;
    h.no_overflow()?;
    b.label("Run brief").fill("Expand the export")?;
    h.click("Team")?;
    h.click("Remove worker 3")?;
    h.click("Done")?;
    h.click("Advanced settings")?;
    b.label("Delivery").select("review")?;
    h.click("Done")?;
    b.eval(
        r#"const dt = new DataTransfer();
        dt.items.add(new File(["More columns"], "columns.md"));
        const input = document.querySelector('input[aria-label="Brief attachments"]');
        input.files = dt.files; input.dispatchEvent(new Event('change', {bubbles:true}));"#,
        vec![],
    )?;
    h.click("Agent setup")?;
    h.click("New run")?;
    b.label("Run brief").value("")?;
    h.button("Remove columns.md").absent()?;
    b.label("Project folder").fill(p)?;
    b.label("Run brief").fill("A separate project")?;
    b.eval("history.go(-2)", vec![])?;
    b.label("Run brief").value("Expand the export")?;
    h.button("Remove columns.md").visible()?;
    // Jump to New run from a follow-up must switch drafts and drop its target.
    b.shortcut("k")?;
    b.label("Find a run or view").fill("New run")?;
    b.key("\u{e007}")?;
    b.label("Run brief").value("A separate project")?;
    b.label("Target branch").absent()?;
    b.eval("history.back()", vec![])?;
    b.label("Run brief").value("Expand the export")?;
    h.button("Remove columns.md").visible()?;
    // Finish a slow submission after moving to the other draft.
    delay_browser_request(b, "POST", "/runs", true)?;
    h.click("Start run")?;
    wait_for_delayed_request(b)?;
    b.eval("history.forward()", vec![])?;
    b.label("Run brief").value("A separate project")?;
    release_browser_request(b)?;
    h.button("Start run").enabled(true)?;
    b.label("Run brief").value("A separate project")?;
    b.eval("history.back()", vec![])?;
    b.label("Target branch").value("main")?;
    b.label("Run brief").value("")?;
    h.button("Remove columns.md").absent()?;
    let next = until("feature follow-up", || {
        Ok(h.svc
            .get("/runs")?
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["input"]["prompt"] == "Expand the export")
            .cloned())
    })?;
    ensure!(next["repo"]["Head"] == landed_head && next["repo"]["Target"] == "refs/heads/main");
    ensure!(next["input"]["followup_of"]["run"] == run[0]["id"]);
    ensure!(next["input"]["delivery"] == "review");
    ensure!(common::rows(&next["input"]["workers"]).len() == 2);
    ensure!(next["input"]["attachments"][0]["name"] == "columns.md");
    ensure!(common::rows(&h.svc.get("/runs")?).len() == 2);
    b.xpath("(//nav[@aria-label='Runs']//button)[1]").click()?;
    b.xpath("//div[@class='run-family']//a[.='Quote export']")
        .visible()?;
    // Exercise a real fix on desktop and a no-edit verification on mobile.
    if !h.mobile {
        git(&project, &["switch", "main"])?;
        fs::write(project.join("export.txt"), "broken export")?;
        git(&project, &["commit", "-am", "Regress the export"])?;
        git(&project, &["switch", "unrelated"])?;
    }
    let verification_base = git(&project, &["rev-parse", "main"])?;
    b.goto(&source_url)?;
    h.click("Find and fix bugs")?;
    let verify = until("correctness run", || {
        Ok(h.svc
            .get("/runs")?
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["input"]["verification_of"].is_object())
            .cloned())
    })?;
    ensure!(
        verify["repo"]["Head"] == verification_base
            && verify["input"]["workers"] == run[0]["input"]["workers"]
            && verify["profiles"] == run[0]["profiles"]
    );
    b.xpath("//div[@class='run-family'][contains(.,'Bug check of')]//a[.='Quote export']")
        .click()?;
    h.click("Related runs (2)")?;
    b.xpath(&format!(
        "//div[@class='run-family']//a[contains(@href,'{}')]",
        next["id"].as_str().unwrap()
    ))
    .visible()?;
    let path = common::run_path(&verify)?;
    let checked = h.svc.wait_state(&path, "review")?;
    ensure!(checked["candidates"][0]["state"] == "passed");
    ensure!((checked["candidates"][0]["commit"] == verification_base) == h.mobile);
    h.svc.post(
        &path,
        &json!({"kind":"land","candidate":checked["candidates"][0]["id"]}),
    )?;
    ensure!(git(&project, &["show", "main:export.txt"])? == "open quotes");
    ensure!(git(&project, &["branch", "--show-current"])? == "unrelated");
    Ok(())
}
fn valid_commit(b: &Browser) -> Result<()> {
    let text = b.label("Landed commit").text_content()?;
    ensure!(
        text.len() == 40 && text.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid landed commit"
    );
    Ok(())
}
fn compare(h: &Harness) -> Result<()> {
    let mut recipe = common::experiment_recipe()?;
    recipe["cases"][0]["samples"] = json!(2);
    recipe["rule"]["min_samples"] = json!(2);
    h.svc.post("/runs",&json!({"path":h.repo("experiment")?,"prompt":"Measure approaches","coordinator":"first","worker_pool":[{"profile":"writer"},{"profile":"writer-two"}],"compare":true,"delivery":"auto","recipe":recipe}))?;
    h.goto()?;
    h.run_button("Measure approaches").click()?;
    h.click("Experiment")?;
    let b = &h.b;
    let outcome = b.role("group", "Experiment decision");
    outcome.contains("Landed")?;
    outcome.contains("balanced")?;
    h.capture("experiment")?;
    h.click("View decision details")?;
    b.role("heading", "Why this decision?").visible()?;
    valid_commit(b)?;
    b.role("heading", "Included milestones").visible()?;
    h.button("Explain this").visible()?;
    h.click("Close dialog")?;
    b.role("link", "balanced · View implementation").click()?;
    b.role("dialog", "Implementation files").visible()?;
    h.no_overflow()?;
    h.click("Close dialog")?;
    h.click("Experiment")?;
    h.click("Help with experiment actions")?;
    b.xpath("//*[@data-slot='dialog-content']//dt[.='Give feedback']")
        .visible()?;
    b.key("\u{e00c}")?;
    h.button("Help with experiment actions").focused()?;
    b.text("relevance (hits) by latency (ms)").visible()?;
    b.label("Landed commit").absent()?;
    h.click("Milestones")?;
    b.label("Landed commit").absent()?;
    b.xpath("//strong[.='Implementation landed']").absent()?;
    h.click("Experiment")?;
    h.click("Evaluation tools")?;
    b.text("Eval suite").click()?;
    b.text("latency must be at most 5 ms").visible()?;
    h.click("Close dialog")?;
    b.text("Project eval cases").click()?;
    b.text("This project has no saved evaluation cases.")
        .visible()?;
    b.key("\u{e00c}")?;
    h.button("Project eval cases").focused()?;
    let balanced = h.button("balanced, 7 relevance (hits)");
    balanced.focus()?;
    balanced.focused()?;
    let desc = balanced.attr("aria-describedby")?;
    b.xpath(&format!(
        "//*[@id={}]",
        browser::literal(desc.as_str().context("plot description")?)
    ))
    .contains("3.05 latency (ms)")?;
    ensure!(
        balanced.rect()?["y"].as_f64().unwrap()
            < h.button("Baseline, 3 relevance (hits)").rect()?["y"]
                .as_f64()
                .unwrap()
    );
    h.proxy.inject(Once::EvidenceFailure);
    h.click("Compare case results")?;
    b.role("rowheader", "search").visible()?;
    b.text("Couldn’t load case results for 1 implementation.")
        .visible()?;
    h.click("Reload case results")?;
    h.button("Reload case results").absent()?;
    b.role("combobox", "Show").select("Regressions")?;
    b.text("No regressions in the loaded results.").visible()?;
    h.click("Give feedback")?;
    let feedback = b.label("Feedback for the coordinator");
    feedback.focus()?;
    b.cdp("Input.insertText", json!({"text":"é".repeat(3001)}))?;
    h.button("Send feedback").enabled(false)?;
    feedback.fill("Exact title lookup should survive.")?;
    h.proxy.inject(Once::CommandFailure("feedback"));
    h.click("Send feedback")?;
    b.role("dialog", "Give feedback")
        .contains("Temporarily unavailable")?;
    feedback.value("Exact title lookup should survive.")?;
    h.click("Send feedback")?;
    h.click("Review items")?;
    h.button("Show all projects").visible()?;
    b.role("heading", "Should this behavior be required?")
        .visible()?;
    h.click("Dismiss")?;
    b.text("No open questions or blockers.").visible()?;
    h.click("Show history")?;
    h.click("Restore to inbox")?;
    h.click("Yes")?;
    h.click("Send answer")?;
    b.text("No open questions or blockers.").visible()?;
    h.run_button("Measure approaches").click()?;
    h.click("Experiment")?;
    h.click("Evaluation tools")?;
    b.text("Project eval cases").click()?;
    b.text("Exact title lookup should survive.").visible()?;
    h.click("Close dialog")?;
    // Another run can add project cases while this experiment stays open.
    // Fill the remainder of the daemon's 100-record page in the temporary store.
    let mut db = rusqlite::Connection::open(h.svc.state.join("swarm.sqlite"))?;
    let tx = db.transaction()?;
    let project: String =
        tx.query_row("SELECT project FROM cases LIMIT 1", [], |row| row.get(0))?;
    for n in 2..=100 {
        let id = format!("case-{n}");
        let entry = json!({"id":id, "revision":1, "scenario":format!("Saved scenario {n}"), "state":"proposed"});
        tx.execute(
            "INSERT INTO cases (project,id,revision,body) VALUES (?1,?2,1,?3)",
            rusqlite::params![project, id, serde_json::to_vec(&entry)?],
        )?;
    }
    tx.commit()?;
    b.text("Project eval cases").click()?;
    b.text("Saved scenario 100").visible()?;
    h.proxy.inject(Once::ProjectCasesFailure);
    h.click("Load older revisions")?;
    b.role("alert", "").contains("Temporarily unavailable")?;
    b.text("Saved scenario 100").visible()?;
    h.click("Reload cases")?;
    h.button("Reload cases").absent()?;
    h.button("Load older revisions").absent()?;
    b.text("Exact title lookup should survive.").visible()?;
    h.click("Close dialog")?;
    b.text("Project run history").click()?;
    b.role("dialog", "Project run history")
        .contains("Measure approaches")?;
    h.click("Close dialog")?;
    h.click("Improve this version")?;
    b.role("checkbox", "fast").checked(true)?;
    b.label("What should the coordinator keep or change?")
        .fill("Keep the faster formatter.")?;
    h.proxy.inject(Once::CombinationRace);
    h.click("Build combination")?;
    let round = b.role("combobox", "Round");
    round.value("2")?;
    h.button("Resume auto-land").visible()?;
    round.select("1")?;
    outcome.contains("Landed")?;
    outcome.contains("balanced")?;
    round.select("2")?;
    h.click("Keep current version")?;
    h.button("Keep current version").absent()?;
    outcome.contains("Keeping the baseline")?;
    outcome.contains("Baseline")?;
    h.button("Land selected on main").absent()?;
    let choice = b
        .xpath("//label[contains(.,'Selected implementation')]//option[last()]")
        .attr("value")?;
    b.label("Selected implementation")
        .select(choice.as_str().context("candidate ID")?)?;
    outcome.contains("Keeping the baseline")?;
    h.click("Select implementation")?;
    outcome.contains("Selected")?;
    h.button("Land selected on main").visible()
}
fn blind(h: &Harness) -> Result<()> {
    let b = &h.b;
    let adapter = h.dir.path().join("fixture-release");
    fs::copy(example("fixture-release")?, &adapter)?;
    fs::write(
        h.dir.path().join("live.json"),
        br#"{"digest":"sha256:previous","healthy":true}"#,
    )?;
    fs::write(
        h.svc.state.join("destinations.json"),
        serde_json::to_vec(
            &json!({"staging":{"executable":adapter,"environment":["SWARM_TEST_LIVE"]}}),
        )?,
    )?;
    let project = h.repo("blind")?;
    git(
        &project,
        &["commit", "--allow-empty", "-m", "Original version"],
    )?;
    let run = h.svc.post("/runs",&json!({"path":project,"prompt":"Measure approaches with blind review","coordinator":"first","workers":["writer","writer-two"],"compare":true,"delivery":"deploy","destination":"staging","recipe":{"checks":[["true"]],"preview":[example("fixture-agent")?,"serve-preview"],"rubric":"Which preview best serves the intended search?"}}))?;
    let path = common::run_path(&run)?;
    h.goto()?;
    h.run_button("Measure approaches with blind review")
        .click()?;
    h.click("Experiment")?;
    h.click("Blind review")?;
    h.click("Start review")?;
    for side in ["A", "B"] {
        h.click(&format!("Load {side}"))?;
        h.preview(b.role("link", &format!("Open {side}")), "result.txt")?;
    }
    h.click("Tie")?;
    b.text("tie").visible()?;
    let head = git(&project, &["rev-parse", "HEAD"])?;
    if h.mobile {
        h.click("Hold auto-land")?;
        h.button("Resume auto-deploy…").visible()?;
    }
    let picker = b.label("Selected implementation");
    picker.select("balanced")?;
    h.click("Cancel selection")?;
    picker.value("")?;
    picker.select("balanced")?;
    if h.mobile {
        h.click("Select implementation")?;
        b.role("group", "Experiment decision")
            .contains("Selected")?;
        h.click("Implementations")?;
    }
    let confirm = b.role("dialog", "Deploy to staging?");
    let open = h.button("Land and deploy…");
    open.click()?;
    confirm.contains("balanced")?;
    confirm.contains("main")?;
    h.button("Cancel").focused()?;
    h.capture("deployment-review")?;
    b.key("\u{e00c}")?;
    confirm.absent()?;
    open.focused()?;
    ensure!(h.svc.get(&path)?["state"] == "review");
    ensure!(git(&project, &["rev-parse", "HEAD"])? == head);
    let live: Value = serde_json::from_slice(&fs::read(h.dir.path().join("live.json"))?)?;
    ensure!(live["digest"] == "sha256:previous");
    let build_gate = adapter.with_extension("wait-for-build");
    let status_gate = adapter.with_extension("wait-for-status");
    if h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":320,"height":568,"deviceScaleFactor":2,"mobile":true}),
        )?;
        b.eval("document.documentElement.style.fontSize = '30px'", vec![])?;
        open.click()?;
        confirm.visible()?;
        ensure!(
            b.eval(
                r#"
            const dialog = document.querySelector('[role="dialog"]');
            const description = document.getElementById(dialog.getAttribute('aria-describedby'));
            return dialog.scrollHeight > dialog.clientHeight && dialog.scrollTop === 0 &&
                document.activeElement === dialog.querySelector('h2') &&
                description?.textContent.includes('balanced');
        "#,
                vec![]
            )? == true,
            "the initial focus hid the deployment details"
        );
        b.key("\u{e00c}")?;
        confirm.absent()?;
        b.eval(
            "document.documentElement.style.removeProperty('font-size')",
            vec![],
        )?;
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":412,"height":839,"deviceScaleFactor":2.625,"mobile":true}),
        )?;
        fs::write(&build_gate, "")?;
        fs::write(&status_gate, "")?;
        h.click("Experiment")?;
        h.click("Resume auto-deploy…")?;
        confirm.contains("balanced")?;
        h.button("Resume auto-deploy").tap()?;
    } else {
        b.key("\u{e007}")?;
        delay_browser_request(b, "POST", &path, false)?;
        h.proxy.inject(Once::CommandFailure("select"));
        h.click("Land and deploy")?;
        wait_for_delayed_request(b)?;
        h.button("Cancel").absent()?;
        h.click("Close")?;
        confirm.absent()?;
        open.focused()?;
        release_browser_request(b)?;
        b.text("Temporarily unavailable").visible()?;
        ensure!(git(&project, &["rev-parse", "HEAD"])? == head);
        open.click()?;
        h.button("Land and deploy").focus()?;
        b.key("\u{e007}")?;
    }
    b.role("group", "Experiment decision").contains("Landed")?;
    if h.mobile {
        // Complete the build between tapping Hold and receiving the command.
        // This forces a conflict with a newer revision of the same release.
        delay_browser_request(b, "POST", &path, false)?;
        h.click("Hold release")?;
        wait_for_delayed_request(b)?;
        fs::remove_file(build_gate)?;
        until("reading the release baseline", || {
            Ok((h.svc.get(&path)?["releases"][0]["state"] == "reading-baseline").then_some(()))
        })?;
        release_browser_request(b)?;
        b.text("On hold").visible()?;
        fs::remove_file(status_gate)?;
        h.button("Cancel release").visible()?;
        let resume = h.button("Resume release…");
        resume.click()?;
        let dialog = b.role("dialog", "Resume release to staging?");
        let commit = git(&project, &["rev-parse", "HEAD"])?;
        dialog.contains(&commit[..10])?;
        h.click("Cancel")?;
        resume.focused()?;
        ensure!(h.svc.get(&path)?["releases"][0]["held"] == true);
        let live: Value = serde_json::from_slice(&fs::read(h.dir.path().join("live.json"))?)?;
        ensure!(live["digest"] == "sha256:previous");
        resume.click()?;
        h.button("Resume release").tap()?;
        dialog.absent()?;
    }
    h.click("View decision details")?;
    valid_commit(b)?;
    h.click("Close dialog")?;
    b.text("Live and healthy").visible()?;
    let live: Value = serde_json::from_slice(&fs::read(h.dir.path().join("live.json"))?)?;
    ensure!(live["healthy"] == true && live["digest"] != "sha256:previous");
    ensure!(git(&project, &["rev-parse", "HEAD"])? != head);
    b.text(live["digest"].as_str().unwrap()).visible()
}
macro_rules! scenario {
    ($desktop:ident,$mobile:ident,$body:ident) => {
        #[test]
        #[ignore = "requires Chrome and ChromeDriver"]
        fn $desktop() -> Result<()> {
            Harness::new(false)?.run($body)
        }
        #[test]
        #[ignore = "requires Chrome and ChromeDriver"]
        fn $mobile() -> Result<()> {
            Harness::new(true)?.run($body)
        }
    };
}
fn approve_host_checks(h: &Harness) -> Result<()> {
    let gate = h.dir.path().join("host-gate");
    let r = h.svc.post(
        "/runs",
        &json!({"path":h.repo("host-check")?,
        "prompt":"Verify using the host runner","delivery":"auto","workers":["writer"],
        "coordinator":"first","recipe":{"checks":[["test","-f",gate]]}}),
    )?;
    let path = common::run_path(&r)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer","text":"private"}))?;
    let blocked = h.svc.wait_state(&path, "blocked")?;
    h.goto()?;
    h.b.xpath("//button[contains(.,'Needs you') and contains(.,'1')]")
        .click()?;
    h.b.text(
        blocked["candidates"][0]["commit"]
            .as_str()
            .context("pinned commit")?,
    )
    .visible()?;
    h.button("Approve one host run").focus()?;
    h.no_overflow()?;
    fs::write(gate, "")?;
    h.b.key("\u{e007}")?;
    h.b.text("No open questions or blockers.").visible()?;
    h.svc.wait_state(&path, "landed")?;
    Ok(())
}
scenario!(desktop_host_checks, mobile_host_checks, approve_host_checks);

scenario!(desktop_session_link, mobile_session_link, requires_link);
scenario!(
    desktop_setup_themes,
    mobile_setup_themes,
    color_and_keyboard
);
scenario!(desktop_setup_recovery, mobile_setup_recovery, failures);

fn agent_messages(h: &Harness) -> Result<()> {
    let goal = "Inspect the assignment map";
    let run = h.svc.post("/runs", &json!({"path":h.repo("mail-view")?,"prompt":goal,"coordinator":"first","workers":["writer","writer-two"],"delivery":"review"}))?;
    let path = common::run_path(&run)?;
    let reviewed = h.svc.wait_state(&path, "review")?;
    let receiving_turn = reviewed["turns"]
        .as_array()
        .context("run turns")?
        .iter()
        .find(|t| t["task"] == "api" && t["role"] == "worker")
        .context("API worker turn")?["id"]
        .as_str()
        .context("worker turn ID")?;
    let worker = json!({"id":"milestone:api","name":"API worker","milestone":"api"});
    let coordinator = json!({"id":"coordinator","name":"Coordinator"});
    let ui = json!({"id":"milestone:ui","name":"UI worker","milestone":"ui"});
    let child = json!({"id":"subagent:turn-x:reviewer","name":"Accessibility reviewer","milestone":"ui","parent":"milestone:ui"});
    let test = json!({"id":"milestone:foundation","name":"Test worker","milestone":"foundation"});
    let first = "a".repeat(64);
    let second = "b".repeat(64);
    let at = jiff::Timestamp::now().as_millisecond();
    let mut question = json!({"id":first,"sequence":1,"round":1,"kind":"question","at":at,"sender":worker,
        "text":"What should the endpoint return on the final page?","replies":1,
        "recipients":[{"identity":coordinator,"state":"included","at":at}]});
    let answer = json!({"id":second,"sequence":2,"round":1,"kind":"reply","at":at+45_000,"sender":coordinator,
        "text":"Omit `next_cursor` on the final page.","reply_to":first,"reply_author":worker,
        "recipients":[{"identity":worker,"state":"acknowledged","at":at,"turn":receiving_turn},
            {"identity":child,"state":"presented","relay":ui,"at":at+54_000},
            {"identity":test,"state":"queued"}]});
    h.proxy.mail(&path, question.clone(), answer.clone());
    h.goto()?;
    h.run_button(goal).click()?;
    h.b.xpath("//section[@aria-label='Agent messages']")
        .contains("Omit next_cursor on the final page.")?;
    h.b.xpath(&format!(
        "//section[@aria-label='Agent messages']//a[contains(@href,'message={second}')]"
    ))
    .click()?;
    h.b.label("Message thread")
        .contains("Omit next_cursor on the final page.")?;
    h.b.eval("history.back()", vec![])?;
    h.b.label("Run dashboard").visible()?;
    h.proxy.inject(Once::MailFailure);
    h.click("Agents")?;
    h.click("Agent messages")?;
    h.b.role("alert", "").contains("Temporarily unavailable")?;
    h.click("Try again")?;

    h.click("Map")?;
    let map = h.b.label("Message map");
    let edge = map.xpath(".//a[contains(@aria-label,'View conversation')]");
    edge.focus()?;
    h.b.key("\u{e007}")?;
    let conversation = h.b.role("region", "Conversation messages");
    conversation.contains("Omit next_cursor on the final page.")?;
    h.click("Earlier messages")?;
    conversation.contains("What should the endpoint return on the final page?")?;
    conversation
        .xpath(".//a[normalize-space(.)='1 reply']")
        .click()?;
    h.b.label("Message thread").visible()?;
    h.click("Back to conversation")?;
    conversation.contains("Omit next_cursor on the final page.")?;
    h.b.reload()?;
    conversation.contains("Omit next_cursor on the final page.")?;
    h.click("Back to map")?;
    h.click("Timeline")?;
    let timeline = h.b.role("region", "Message timeline");
    let reply = timeline.xpath(".//article[.//code='next_cursor']");
    reply.contains("Coordinator")?;
    reply.contains("API worker, Accessibility reviewer")?;
    let more = reply.xpath(".//button[@aria-label='Show 1 more recipients']");
    if h.mobile {
        more.click()?;
    } else {
        more.focus()?;
        h.b.key("\u{e007}")?;
    }
    reply.contains("Acknowledged")?;
    reply.contains("Presented")?;
    reply.contains("Via UI worker")?;
    reply.contains("Test worker")?;
    reply.contains("Queued for next turn")?;
    h.b.role("link", "View turn for API worker").click()?;
    h.b.label("Turn log").visible()?;
    ensure!(h.b.url()?.contains(&format!("turn={receiving_turn}")));
    h.b.eval("history.back()", vec![])?;
    h.click("Earlier messages")?;
    let root = timeline.xpath(&format!(".//article[@data-message='{first}']"));
    root.contains("Included in prompt")?;
    question["recipients"][0]["state"] = json!("acknowledged");
    h.proxy.mail(&path, question, answer);
    h.svc.post(&path, &json!({"kind":"stop"}))?;
    root.contains("Acknowledged")?;
    let link = h.b.role("link", "In reply to API worker");
    link.click()?;
    let thread = h.b.label("Message thread");
    thread.contains("What should the endpoint return on the final page?")?;
    thread.contains("Omit next_cursor on the final page.")?;
    let thread_url = h.b.url()?;
    ensure!(thread_url.contains(&format!("message={first}")));
    if h.mobile {
        timeline.absent()?;
    } else {
        timeline.visible()?;
    }
    h.no_overflow()?;
    h.click("Back to messages")?;
    link.focused()?;

    h.b.goto(&thread_url)?;
    thread.visible()?;
    h.b.reload()?;
    thread.contains("What should the endpoint return on the final page?")?;
    h.click("Back to messages")?;
    h.b.label("Filter by participant")
        .select("milestone:foundation")?;
    timeline.contains("Omit next_cursor on the final page.")?;
    timeline
        .xpath(".//article[.//p[contains(., 'What should the endpoint return')]]")
        .absent()?;
    h.click("Milestones")?;
    h.b.xpath("//button[@data-task='api']").click()?;
    h.click("View messages")?;
    h.b.label("Filter by milestone").value("api")?;
    h.click("Agents")?;
    h.b.xpath("//button[@data-agent-key='milestone:api']")
        .click()?;
    h.click("View messages")?;
    h.b.label("Filter by participant").value("milestone:api")?;
    h.no_overflow()
}
scenario!(
    desktop_agent_messages,
    mobile_agent_messages,
    agent_messages
);

fn blocked_milestone(h: &Harness) -> Result<()> {
    let brief =
        "Goal\nRecover the fixture milestone\n\nRequirements\nUse the reviewed worker files.";
    let run = h.svc.post("/runs",&json!({"path":h.repo("recovery")?,"prompt":brief,"coordinator":"first","workers":["writer"],"token_target":500_000,"recipe":{"checks":[["true"]]}}))?;
    let path = common::run_path(&run)?;
    h.goto()?;
    h.click("Collapse sidebar")?;
    h.run_button("Recover the fixture milestone")
        .xpath(".//span[contains(@class,'state working')]/*[local-name()='svg']")
        .visible()?;
    h.click("Expand sidebar")?;
    h.run_button("Recover the fixture milestone").click()?;
    h.click("Milestones")?;
    h.b.xpath("//button[@data-task='recover-export']").click()?;
    let clock = h.b.xpath("//time[@aria-label='Elapsed time']");
    let initial = clock.attr("datetime")?;
    until("milestone clock advances", || {
        Ok((clock.attr("datetime")? != initial).then_some(()))
    })?;
    let activity = h.b.label("Milestone activity");
    activity.xpath(".//tbody/tr[1]").click()?;
    h.b.label("Turn log").visible()?;
    h.b.key("\u{e00c}")?;
    activity.visible()?;
    fs::write(h.dir.path().join("milestone-gate"), "")?;
    h.b.xpath("//button[normalize-space(.)='Details']")
        .click()?;
    h.b.label("View recovery for Cannot write Git metadata.")
        .click()?;
    let details = h.b.label("Recovery details");
    details.contains("Cannot write Git metadata.")?;
    details
        .xpath(".//button[normalize-space(.)='Open original log']")
        .click()?;
    h.b.label("Turn log").visible()?;
    h.b.key("\u{e00c}")?;
    h.click("Close dialog")?;
    h.click("Dashboard")?;
    h.b.role("link", "View milestone").click()?;
    ensure!(h.b.url()?.contains("milestone=recover-export"));
    h.click("Close dialog")?;
    h.b.xpath("//button[contains(.,'Needs you') and contains(.,'1')]")
        .click()?;
    h.b.role("heading", "recover-export").visible()?;
    h.b.text("Cannot write Git metadata.").visible()?;
    h.click("Dismiss")?;
    h.b.text("No open questions or blockers.").visible()?;
    h.click("Show history")?;
    h.click("Restore to inbox")?;
    let state = h.svc.get(&path)?;
    let workspace = std::path::Path::new(
        state["tasks"][0]["workspace"]
            .as_str()
            .context("worker checkout")?,
    );
    git(workspace, &["add", "export.txt"])?;
    git(workspace, &["commit", "-m", "Record reviewed export"])?;
    delay_browser_request(&h.b, "POST", &path, false)?;
    h.click("Retry milestone")?;
    wait_for_delayed_request(&h.b)?;
    h.svc.post(
        &path,
        &json!({"kind":"rename", "text":"Recover the fixture milestone"}),
    )?;
    release_browser_request(&h.b)?;
    h.run_button("Recover the fixture milestone").click()?;
    h.b.role("heading", "Recover the fixture milestone")
        .visible()?;
    h.click("Milestones")?;
    h.b.xpath("//button[@data-task='recover-export']").click()?;
    h.b.xpath("//button[normalize-space(.)='Details']")
        .click()?;
    h.b.text("Recovered the verified commit from the worker checkout.")
        .visible()?;
    ensure!(h.svc.get(&path)?["input"]["token_target"] == 500_000);
    let duration =
        h.b.xpath("//time[@aria-label='Completed in']")
            .attr("datetime")?;
    h.click("Close dialog")?;
    h.click("Map")?;
    h.b.xpath("//button[contains(@class,'map-select')]")
        .click()?;
    ensure!(
        h.b.xpath("//time[@aria-label='Completed in']")
            .attr("datetime")?
            == duration
    );
    h.click("Close dialog")?;
    h.click("Agents")?;
    h.click("Activity Log")?;
    h.b.label("Activity type").select("recovery")?;
    h.b.label("View recovery for Cannot write Git metadata.")
        .click()?;
    h.b.label("Recovery details")
        .contains("The operator retried")?;
    h.no_overflow()
}
scenario!(
    desktop_blocked_milestone,
    mobile_blocked_milestone,
    blocked_milestone
);

fn retry_at_target(h: &Harness) -> Result<()> {
    // The fixture spends five tokens on the plan and five on the blocked worker.
    let goal = "Recover the fixture milestone";
    fs::write(h.dir.path().join("milestone-gate"), "")?;
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("budget")?, "prompt":goal,"coordinator":"first",
            "workers":["writer"],"token_target":10,"recipe":{"checks":[["true"]]}}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "budget")?;
    h.goto()?;
    if h.mobile {
        h.click("Runs")?;
        h.b.label("All runs").visible()?;
        ensure!(h.b.eval("const cell = document.querySelector('.runs-index tbody td:nth-child(2)'); return cell.clientWidth >= cell.scrollWidth",vec![])? == true,
            "token target status extends past the run card");
    }
    h.run_button(goal).click()?;
    h.click("Milestones")?;
    h.click("Retry milestone")?;
    let review = h.b.role("dialog", "Remove the token target?");
    review.contains("entire run")?;
    h.button("Cancel").focused()?;
    h.b.key("\u{e007}")?;
    review.absent()?;
    h.button("Retry milestone").focused()?;
    ensure!(h.svc.get(&path)?["input"]["token_target"] == 10);
    h.b.xpath("//button[@data-task='recover-export']").click()?;
    h.b.role("dialog", "Recover the export.")
        .xpath(".//button[normalize-space(.)='Retry milestone']")
        .click()?;
    review.visible()?;
    h.click("Remove target and retry")?;
    review.absent()?;
    ensure!(h.svc.get(&path)?["input"]["token_target"] == 0);
    h.no_overflow()
}
scenario!(
    desktop_retry_at_target,
    mobile_retry_at_target,
    retry_at_target
);
fn turn_activity(h: &Harness) -> Result<()> {
    let folder = h.repo("formatted-activity")?.join("packages/cli");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("README.md"), "Expense CLI")?;
    git(&folder, &["add", "README.md"])?;
    git(&folder, &["commit", "-m", "Create the nested project"])?;
    let run = h.svc.post(
        "/runs",
        &json!({
            "path":folder, "prompt":"Add quote export",
            "coordinator":"first", "workers":["writer"]
        }),
    )?;
    let path = common::run_path(&run)?;
    let saved = h.svc.wait_state(&path, "question")?;
    let turn = saved["turns"][0]["id"].as_str().context("plan turn")?;
    let log = h
        .svc
        .state
        .join("runs")
        .join(saved["id"].as_str().unwrap())
        .join("turns")
        .join(turn)
        .join("events.log");
    let stored = h.svc.get(&format!("{path}/turns/{turn}/log"))?;
    ensure!(
        stored["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["at"].is_i64()),
        "native output was not timestamped"
    );
    let two_minutes_ago = jiff::Timestamp::now().as_millisecond() - 120_000;
    // The native adapters save JSON lines. The browser must read both contracts.
    let events = [
        json!({"type":"agent_thought_chunk","text":"private-fixture"}),
        json!({"type":"tool_call","raw":{"update":{"title":format!("/fixture/{}", "long-directory-name/".repeat(30))}}}),
        json!({"type":"system","raw":{"subtype":"init","session_id":"private-fixture"}}),
        json!({"type":"item.completed","raw":{"item":{"type":"reasoning","text":"private-fixture"}}}),
        json!({"type":"assistant","raw":{"message":{"content":[{"type":"thinking","thinking":"private-fixture"},
            {"type":"redacted_thinking","data":"private-fixture"},{"type":"text","text":"Public response."}]}}}),
        json!({"type":"agent_message_chunk","raw":{"update":{"messageId":"reply"}},"text":"Review **"}),
        json!({"type":"agent_message_chunk","raw":{"update":{"messageId":"reply"}},"text":"storage**."}),
        json!({"type":"item.completed","raw":{"item":{"type":"command_execution",
            "command":"cargo test --locked","aggregated_output":"test restart ... ok","exit_code":0}}}),
        json!({"type":"agent_message_chunk","raw":{"update":{"messageId":"receipt"}},"logged_at":two_minutes_ago,"text":"{\"status\":\"ready\",\"files\":[\"src/main.rs\"]}"}),
    ];
    fs::write(
        &log,
        (0..51)
            .map(|i| {
                if i == 50 {
                    json!({"type":"usage_update","raw":{"usage":{"tokens":12}}}).to_string()
                } else {
                    format!("Earlier message {i}")
                }
            })
            .chain(events.iter().map(Value::to_string))
            .collect::<Vec<_>>()
            .join("\n"),
    )?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    let folder_button = h.button("Open project folder");
    folder_button.contains("cli")?;
    ensure!(
        folder_button.attr("title")?.as_str() == Some(folder.canonicalize()?.to_str().unwrap())
    );
    h.click("Agents")?;
    h.click("Activity Log")?;
    h.proxy.inject(Once::LogFailure);
    h.b.role("button", "View log for Create the run plan")
        .click()?;
    h.click("Try again")?;
    let log_file = log;
    let log = h.b.label("Turn log");
    let first = log.xpath(".//article[1]");
    first.contains("src/main.rs")?;
    ensure!(h.b.eval("const title = document.querySelector('.log-event strong[title^=\"/fixture/\"]'); return !!title && title.scrollWidth > title.clientWidth && getComputedStyle(title).textOverflow === 'ellipsis';", vec![])? == true, "long activity titles must truncate");
    first.contains("2 minutes ago")?;
    first.xpath(".//time[@datetime and @title]").visible()?;
    log.xpath(".//strong[.='storage']").visible()?;
    log.xpath(".//code[.='cargo test --locked']").visible()?;
    log.xpath(".//pre[.='test restart ... ok']").visible()?;
    log.xpath(".//dt[.='Files']").visible()?;
    log.contains("src/main.rs")?;
    log.contains("Public response.")?;
    let usage = log.xpath(".//*[@data-slot='collapsible'][button/strong[.='Usage update']]");
    ensure!(usage.attr("data-state")? == "closed");
    usage.xpath(".//button[@aria-expanded]").click()?;
    usage.xpath(".//dt[.='Tokens']").visible()?;
    ensure!(!log.text_content()?.contains("private-fixture"));
    log.contains("Time unavailable")?;
    h.capture("log")?;
    h.button("Older").focus()?;
    h.b.key("\u{e007}")?;
    first.contains("Earlier message 30")?;
    h.click("Older")?;
    first.contains("Earlier message 5")?;
    log.xpath(".//button[normalize-space(.)='Older' and @disabled]")
        .visible()?;
    h.click("Newer")?;
    first.contains("Earlier message 30")?;
    h.click("Latest")?;
    first.contains("src/main.rs")?;
    h.no_overflow()?;
    h.click("Close dialog")?;
    h.b.label("View log for Create the run plan").focused()?;
    fs::write(log_file, "")?;
    h.b.label("View log for Create the run plan").click()?;
    log.contains("No output recorded for this turn.")?;
    h.click("Close dialog")?;
    h.b.label("View log for Create the run plan").focused()
}
scenario!(desktop_turn_activity, mobile_turn_activity, turn_activity);
fn activity_during_run_updates(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("slow-activity")?, "prompt":"Add quote export",
            "coordinator":"first", "workers":["writer"]}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Agents")?;

    let (started, release) = h.proxy.hold_page("/activity");
    h.click("Activity Log")?;
    started.recv_timeout(std::time::Duration::from_secs(10))?;
    let (refreshed, release_refresh) = h.proxy.hold_page("/activity");
    h.svc.post(
        &path,
        &json!({"kind":"rename", "text":"Export with live updates"}),
    )?;
    h.b.role("heading", "Export with live updates").visible()?;

    // The initial page must be usable while the revision refresh is still waiting.
    let _ = release.send(());
    h.b.label("Run activity").contains("Create the run plan")?;
    refreshed.recv_timeout(std::time::Duration::from_secs(10))?;
    let _ = release_refresh.send(());
    Ok(())
}
scenario!(
    desktop_activity_during_run_updates,
    mobile_activity_during_run_updates,
    activity_during_run_updates
);
fn live_turn_log(h: &Harness) -> Result<()> {
    use std::io::Write;
    let run = h.svc.post("/runs", &json!({"path":h.repo("live-log")?,"prompt":"Add quote export","coordinator":"first","workers":["writer"]}))?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.svc
        .post(&path, &json!({"kind":"chat","text":"Stream this answer"}))?;
    h.click("Agents")?;
    h.click("Activity Log")?;
    h.b.label("View log for Stream this answer").click()?;
    let log = h.b.label("Turn log");
    log.contains("The live answer")?;
    let status = log.xpath(".//*[@role='status']");
    status.contains("Newest first · Live")?;
    let saved = h.svc.get(&path)?;
    let turn = saved["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["role"] == "chat")
        .context("chat turn")?;
    let file = h
        .svc
        .state
        .join("runs")
        .join(saved["id"].as_str().unwrap())
        .join("turns")
        .join(turn["id"].as_str().unwrap())
        .join("events.log");
    let mut writer = fs::OpenOptions::new().append(true).open(file)?;
    for i in 0..28 {
        writeln!(
            writer,
            "{}",
            json!({"type":"stdout","text":format!("Live output {i}"),"logged_at":jiff::Timestamp::now().as_millisecond()})
        )?;
    }
    let first = log.xpath(".//article[1]");
    first.contains("Live output 27")?;
    let selected = first.xpath(".//button");
    selected.focus()?;
    status.contains("Newest first · Paused")?;
    if selected.attr("aria-expanded")? != "true" {
        h.b.key("\u{e007}")?;
    }
    let rect = first.rect()?;
    writeln!(
        writer,
        "{}",
        json!({"type":"stdout","text":"Arrived while reading","logged_at":jiff::Timestamp::now().as_millisecond()})
    )?;
    h.button("Show newer output").visible()?;
    selected.focused()?;
    first.contains("Live output 27")?;
    ensure!(
        first.rect()?["y"] == rect["y"],
        "the selected log row moved"
    );
    h.click("Show newer output")?;
    first.contains("Arrived while reading")?;
    status.contains("Newest first · Live")?;
    let region = h.b.role("region", "Log messages");
    region.focus()?;
    h.b.key("\u{e00f}")?; // Page Down
    h.button("Go live").visible()?;
    ensure!(
        h.b.eval(
            "return document.querySelector('.log-messages').scrollTop",
            vec![]
        )?
        .as_f64()
        .unwrap_or(0.)
            > 80.,
        "live updates reset the reading position"
    );
    h.click("Older")?;
    first.contains("Live output 3")?;
    first.xpath(".//button").focus()?;
    writeln!(
        writer,
        "{}",
        json!({"type":"stdout","text":"Another update","logged_at":jiff::Timestamp::now().as_millisecond()})
    )?;
    h.button("Show newer output").visible()?;
    first.contains("Live output 3")?;
    first.xpath(".//button").focused()?;
    h.click("Newer")?;
    first.contains("Arrived while reading")?;
    h.click("Go live")?;
    first.contains("Another update")?;
    h.click("Pause updates")?;
    status.contains("Newest first · Paused")?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    h.button("Go live").absent()?;
    first.contains("Another update")?;
    h.click("Show newer output")?;
    log.contains("is complete.")?;
    h.no_overflow()
}
scenario!(desktop_live_turn_log, mobile_live_turn_log, live_turn_log);
fn run_agents(h: &Harness) -> Result<()> {
    let folder = h.repo("inspect-agents")?;
    let run = h.svc.post("/runs", &json!({
        "path":folder,"prompt":"Delegate the report. Native agent log fixture",
        "coordinator":"first","workers":["writer"],"delivery":"auto",
        "recipe":{"checks":[[example("fixture-agent")?,"check","docs/report.txt","reviewed both sections"]]}
    }))?;
    let path = common::run_path(&run)?;
    h.goto()?;
    h.run_button("Delegate the report").click()?;
    h.click("Agents")?;
    let roster = h.b.role("navigation", "Agent roster");
    roster.contains("Coordinator")?;
    roster.contains("writer")?;
    let review = roster.xpath(".//button[contains(.,'Review delegate')]");
    if h.mobile {
        review.visible()?;
        h.b.eval("document.querySelector('.agent-row[data-agent-key$=\":review\"]').scrollIntoView({block:'center'})", vec![])?;
        review.tap()?;
    } else {
        review.focus()?;
        h.b.key("\u{e007}")?;
        h.b.role("heading", "Review delegate").focused()?;
    }
    let log = h.b.label("Turn log");
    log.contains("Native review stderr.")?;
    log.contains("37 reasoning tokens")?;
    log.contains("Live")?;
    ensure!(!log.text_content()?.contains("Native research stdout."));
    log.xpath(".//button[strong[.='Reasoning summary']]")
        .click()?;
    log.contains("Compare against the report criteria.")?;
    ensure!(h.b.eval(r#"
        const title = [...document.querySelectorAll(".paged-log button strong")]
            .find(label => label.textContent === "Reasoning summary");
        const button = title.closest("button");
        return button.getBoundingClientRect().bottom >= button.querySelector("time").getBoundingClientRect().bottom;
    "#, vec![])? == true, "the timestamp extends outside its log header");
    h.capture("agents")?;
    h.proxy.inject(Once::RawLogFailure);
    h.click("Raw log")?;
    h.b.role("alert", "").contains("Temporarily unavailable")?;
    h.click("Try again")?;
    log.contains(r#""reasoning_tokens":37"#)?;
    log.contains(r#""type":"stderr""#)?;
    let raw_url = h.b.url()?;
    h.b.reload()?;
    log.contains("Native review stderr.")?;
    ensure!(h.b.url()? == raw_url);
    h.click("Pause updates")?;
    h.button("Go live").visible()?;
    if h.mobile {
        h.click("Back to agents")?;
        review.focused()?;
    } else {
        h.click("Agents")?;
    }
    roster
        .xpath(".//button[contains(.,'Result-only delegate')]")
        .click()?;
    h.b.text("No transcript available for this subagent.")
        .visible()?;
    log.contains("Only the result was exposed.")?;
    h.svc
        .post(&path, &json!({"kind":"coordinator","text":"second"}))?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    let landed = h.svc.wait_state(&path, "landed")?;
    h.b.reload()?;
    log.contains("Only the result was exposed.")?;
    if h.mobile {
        h.click("Back to agents")?;
    }
    roster
        .xpath(".//button[contains(.,'Write the first section')]")
        .click()?;
    h.b.role("heading", "Write the first section.").visible()?;
    log.contains("section-one")?;
    if h.mobile {
        h.click("Back to agents")?;
    }
    roster
        .xpath(".//button[.//strong[.='Assemble the final report.']]")
        .click()?;
    h.b.role("combobox", "Turn").visible()?;
    let picker = h.b.role("combobox", "Turn");
    let first = common::rows(&landed["turns"])
        .iter()
        .find(|turn| turn["task"] == "report")
        .and_then(|turn| turn["id"].as_str())
        .context("first report attempt")?;
    picker.select(first)?;
    log.contains("13 reasoning tokens")?;
    ensure!(!log.text_content()?.contains("Native research stdout."));
    h.click("Raw log")?;
    log.contains("Native research stdout.")?;
    h.b.eval("history.back()", vec![])?;
    until("output mode restored by Back", || {
        Ok((h.button("Output").attr("aria-pressed")? == "true").then_some(()))
    })?;
    if h.mobile {
        h.click("Back to agents")?;
    }
    roster
        .xpath(".//button[.//strong[.='first-coordinator']]")
        .click()?;
    h.b.role("heading", "first-coordinator").visible()?;
    log.contains("Page 1")?;
    h.no_overflow()
}

scenario!(desktop_run_agents, mobile_run_agents, run_agents);

fn chat_history(h: &Harness) -> Result<()> {
    let b = &h.b;
    let run = h.svc.post(
        "/runs",
        &json!({
            "path": h.repo("history")?, "prompt": "Add quote export",
            "coordinator": "first", "workers": ["writer"]
        }),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    let mut message = String::from("Review the `total` command.\n\n");
    for n in 1..=45 {
        message.push_str(&format!("- Check row {n}\n"));
    }
    message.push_str("\n![Screenshot](https://example.invalid/private-image)\n");
    h.svc.post(&path, &json!({"kind":"chat","text":message}))?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    b.role("dialog", "Coordinator chat").visible()?;
    let history = b.role("log", "Coordinator conversation");
    history.contains("The export milestone owns the generated CSV.")?;
    history.xpath(".//code[.='total']").visible()?;
    history.xpath(".//img").absent()?;
    history.xpath(".//li[.='Check row 45']").visible()?;
    if h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":640,"height":320,"deviceScaleFactor":2,"mobile":true}),
        )?;
        until("resized chat follows the latest reply", || {
            Ok((b.eval("const el = document.querySelector('.chat-history'); return innerHeight === 320 && el.scrollHeight - el.scrollTop - el.clientHeight < 2", vec![])? == true).then_some(()))
        })?;
    }
    history.focus()?;
    b.key("\u{e011}")?; // Home
    h.button("Latest messages ↓").visible()?;
    if h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":412,"height":839,"deviceScaleFactor":2.625,"mobile":true}),
        )?;
        h.button("Latest messages ↓").visible()?;
        ensure!(
            history.property("scrollTop")? == 0,
            "resizing skipped the earlier messages"
        );
    }
    b.label("Message").fill("Keep this draft")?;
    h.click("Coordinator chat")?;
    h.click("Agent setup")?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    b.role("dialog", "Coordinator chat").visible()?;
    b.label("Message").value("Keep this draft")?;
    h.click("Latest messages ↓")?;
    h.button("Latest messages ↓").absent()?;
    b.label("Message")
        .fill("Line one\u{e008}\u{e007}\u{e000}Line two")?;
    b.label("Message").value("Line one\nLine two")?;
    ensure!(b.eval(r#"const event = new KeyboardEvent("keydown", {key:"Enter",isComposing:true,bubbles:true,cancelable:true});
        return document.activeElement.dispatchEvent(event)"#, vec![])? == true);
    b.label("Message").fill("Stream this answer\u{e007}")?;
    history.contains("The live answer")?;
    b.text("Writing…").visible()?;
    h.loading_bar().contains("Waiting for the coordinator…")?;
    ensure!(
        h.svc.get(&path)?["conversation"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["state"]
            == "running"
    );
    for note in ["Use the CSV fixture", "Include the date format"] {
        b.label("Message").fill(&format!("{note}\u{e007}"))?;
        history.contains(note)?;
    }
    history.contains("Queued")?;
    b.reload()?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    history.contains("The live answer")?;
    b.text("Writing…").visible()?;
    h.click("Minimize chat")?;
    h.click("Agent setup")?;
    h.loading_bar().contains("Waiting for the coordinator…")?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    h.loading_bar().absent()?;
    h.run_button("Quote export").click()?;
    h.button("Coordinator chat").visible()?;
    if h.button("Coordinator chat").attr("aria-expanded")? == "false" {
        h.click("Coordinator chat")?;
    }
    history.contains("The live answer is complete.")?;
    b.text("Writing…").absent()?;
    let state = h.svc.get(&path)?;
    let messages = state["conversation"].as_array().unwrap();
    ensure!(
        messages
            .iter()
            .filter(|m| m["text"] == "Stream this answer")
            .count()
            == 1
    );
    ensure!(
        messages
            .iter()
            .filter(|m| m["text"] == "The live answer is complete.")
            .count()
            == 1
    );
    let queued: Vec<_> = messages
        .iter()
        .filter(|m| {
            matches!(
                m["text"].as_str(),
                Some("Use the CSV fixture" | "Include the date format")
            )
        })
        .collect();
    ensure!(queued.len() == 2 && queued.iter().all(|m| m["state"] == "answered"));
    let replies: Vec<_> = messages
        .iter()
        .filter(|m| queued.iter().any(|q| q["id"] == m["reply_to"]))
        .collect();
    ensure!(
        replies.len() == 2
            && replies[0]["reply_to"] == queued[0]["id"]
            && replies[1]["reply_to"] == queued[1]["id"]
    );
    b.label("Message").value("")?;
    h.svc.post(&path, &json!({"kind":"stop"}))?;
    b.text("Resume the run to send a message.").visible()?;
    h.button("Send").enabled(false)?;
    h.no_overflow()
}
fn explain_context(h: &Harness) -> Result<()> {
    let b = &h.b;
    let run = h.svc.post(
        "/runs",
        &json!({
            "path":h.repo("explain")?, "prompt":"Add quote export", "coordinator":"first",
            "workers":["writer"], "delivery":"review"
        }),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer","text":"private"}))?;
    h.svc.wait_state(&path, "review")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    b.role("dialog", "Coordinator chat").visible()?;
    b.label("Message").fill("An unfinished follow-up")?;
    h.click("Coordinator chat")?;
    h.click("Milestones")?;
    h.click("Map")?;
    h.click("Full screen")?;
    b.xpath("//button[contains(@class,'map-select')]").click()?;
    h.click("Explain this")?;
    b.role("log", "Coordinator conversation")
        .contains("This milestone writes the open quotes export.")?;
    b.label("Message").value("An unfinished follow-up")?;
    h.click("Coordinator chat")?;
    h.click("Implementations")?;
    h.click("View details")?;
    h.click("Explain this")?;
    b.role("log", "Coordinator conversation")
        .contains("This implementation adds the checked export file.")?;
    b.label("Message").value("An unfinished follow-up")?;
    let state = h.svc.get(&path)?;
    let messages = common::rows(&state["conversation"]);
    ensure!(messages.len() == 4);
    ensure!(
        messages[0]["text"] == "Explain this milestone."
            && messages[0]["context"]["id"] == "export"
    );
    ensure!(
        messages[2]["text"] == "Explain this implementation."
            && messages[2]["context"]["kind"] == "implementation"
    );
    ensure!(
        h.svc
            .post(
                &path,
                &json!({"kind":"chat","text":"Explain","task":"missing"})
            )
            .is_err()
    );
    Ok(())
}
scenario!(
    desktop_explain_context,
    mobile_explain_context,
    explain_context
);
scenario!(desktop_chat_history, mobile_chat_history, chat_history);
fn discovered_model(h: &Harness) -> Result<()> {
    let config = h
        .dir
        .path()
        .join("hermes-home/profiles/desktop-work/config.yaml");
    fs::write(
        &config,
        "model:\n  default: local/writer-one\nagent:\n  reasoning_effort: medium\n",
    )?;
    h.goto()?;
    h.click("Settings for Hermes · desktop-work")?;
    h.b.label("Model ID").value("local/writer-one")?;
    h.b.label("Model name on the benchmark")
        .value("local/writer-one")?;
    h.b.label("Agent name on the benchmark").value("Hermes")?;
    h.b.label("Benchmark effort").value("medium")?;
    h.click("Save model settings")?;
    h.b.text("Saved for new runs.").visible()?;
    h.click("Close dialog")?;
    fs::write(
        &config,
        "model: 'local/writer-two'\nagent:\n  reasoning_effort: high\n",
    )?;
    h.click("Check again")?;
    h.button("Use Hermes · desktop-work").enabled(true)?;
    h.click("Settings for Hermes · desktop-work")?;
    h.b.label("Model name on the benchmark")
        .value("local/writer-two")?;
    h.b.label("Benchmark effort").value("high")?;
    h.click("Close dialog")?;

    h.button("Use Codex").absent()?;
    fs::write(h.dir.path().join("signed-in"), "")?;
    delay_browser_request(&h.b, "GET", "/setup/status", true)?;
    h.click("Check again")?;
    wait_for_delayed_request(&h.b)?;
    h.click("Settings for Hermes · desktop-work")?;
    h.b.label("Model ID").fill("local/writer-custom")?;
    h.b.label("Model name on the benchmark")
        .fill("Explicit match")?;
    h.click("Save model settings")?;
    h.b.text("Saved for new runs.").visible()?;
    // The CLI's reported effort belongs to the native default model.
    h.b.label("Benchmark effort").value("")?;
    release_browser_request(&h.b)?;
    h.click("Close dialog")?;
    h.button("Use Codex").visible()?;
    h.click("Settings for Hermes · desktop-work")?;
    h.b.label("Model ID").value("local/writer-custom")?;
    h.b.label("Model name on the benchmark")
        .value("Explicit match")?;
    h.b.label("Benchmark effort").value("")?;
    h.click("Use detected settings")?;
    h.b.label("Model name on the benchmark")
        .value("local/writer-two")?;
    h.click("Close dialog")?;
    h.click("Settings for Hermes · desktop-work")?;
    h.b.label("Model name on the benchmark")
        .fill("First save")?;
    delay_browser_request(&h.b, "POST", "/setup/model", true)?;
    h.click("Save model settings")?;
    wait_for_delayed_request(&h.b)?;
    h.click("Close dialog")?;
    h.click("Settings for Hermes · desktop-work")?;
    h.button("Saving model settings…").enabled(false)?;
    h.b.label("Model name on the benchmark").enabled(false)?;
    release_browser_request(&h.b)?;
    h.b.label("Model name on the benchmark")
        .value("First save")?;
    h.b.label("Model name on the benchmark")
        .fill("Second save")?;
    h.click("Save model settings")?;
    h.b.text("Saved for new runs.").visible()?;
    h.b.label("Model name on the benchmark")
        .value("Second save")?;
    h.no_overflow()
}
scenario!(
    desktop_detected_models,
    mobile_detected_models,
    discovered_model
);

scenario!(desktop_run_form, mobile_run_form, run_form);
scenario!(desktop_export, mobile_export, export);
scenario!(
    desktop_hermes_roles,
    mobile_hermes_roles,
    desktop_profile_roles
);
scenario!(desktop_comparison, mobile_comparison, compare);
scenario!(desktop_blind_review, mobile_blind_review, blind);

// Reopening keeps the session and uses the current launcher’s directory.
#[test]
fn open_reuses_the_listening_service() -> Result<()> {
    use nix::{
        sys::signal::{Signal, kill},
        unistd::Pid,
    };
    use std::{
        env,
        process::{Command, Stdio},
        time::Duration,
    };
    use wait_timeout::ChildExt;
    let base = tempfile::tempdir()?;
    let state = base.path().join("state");
    let opener = base.path().join("opened");
    for name in ["open", "xdg-open"] {
        symlink(example("fixture-agent")?, base.path().join(name))?;
    }
    let path = env::join_paths(
        std::iter::once(base.path().to_owned()).chain(env::split_paths(
            &env::var_os("PATH").context("PATH missing")?,
        )),
    )?;
    let launch = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_swarm"));
        cmd.arg("open")
            .env("PATH", &path)
            .env("SWARM_STATE_DIR", &state)
            .env("SWARM_UPDATE_URL", "off")
            .env("SWARM_TEST_OPENED", &opener)
            .stdout(Stdio::null());
        cmd
    };
    let mut child = launch().spawn()?;
    let check = (|| -> Result<()> {
        let url = until("first open", || {
            Ok(fs::read_to_string(&opener)
                .ok()
                .filter(|s| !s.trim().is_empty()))
        })?;
        let info: Value = serde_json::from_slice(&fs::read(state.join("service.json"))?)?;
        let expected = |cwd: &std::path::Path| -> Result<String> {
            let path = fs::canonicalize(cwd)?;
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("cwd", path.to_str().context("cwd")?)
                .finish();
            Ok(format!(
                "{}/#{}&{query}\n",
                info["url"].as_str().context("URL")?,
                info["token"].as_str().context("token")?
            ))
        };
        ensure!(
            url == expected(&env::current_dir()?)?,
            "incorrect workbench link"
        );
        let second_cwd = base.path().join("new project #2&tests");
        fs::create_dir(&second_cwd)?;
        let mut second = launch().current_dir(&second_cwd).spawn()?;
        let Some(status) = second.wait_timeout(Duration::from_secs(5))? else {
            second.kill()?;
            second.wait()?;
            anyhow::bail!("second open failed to reuse service")
        };
        ensure!(
            status.success() && fs::read_to_string(&opener)? == url + &expected(&second_cwd)?,
            "incorrect reopened link"
        );
        Ok(())
    })();
    let _ = kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM);
    if child.wait_timeout(Duration::from_secs(5))?.is_none() {
        child.kill()?;
        child.wait()?;
    }
    check
}

fn run_dashboard(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("dashboard")?, "prompt":"Add quote export",
        "coordinator":"first","workers":["writer"],"delivery":"review"}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer","text":"private"}))?;
    let review = h.svc.wait_state(&path, "review")?;
    h.goto()?;
    h.proxy.inject(Once::MailFailure);
    h.run_button("Quote export").click()?;
    let b = &h.b;
    let board = b.label("Run dashboard");
    board.contains("Write the open quotes export.")?;
    // Opening Dashboard should not also render an entire hidden milestone table.
    b.xpath("//table[@aria-label='Milestones']").absent()?;
    b.xpath("//section[@aria-label='Agent messages']")
        .contains("Temporarily unavailable")?;
    let url = b.url()?;
    ensure!(url.contains("tab=dashboard"));
    b.reload()?;
    b.xpath("//section[@aria-label='Agent messages']")
        .contains("No messages between agents yet.")?;
    board.contains("first-coordinator")?;
    board.contains("Settled tokens")?;
    board.contains("Elapsed")?;
    board.contains("Agents working")?;
    h.capture("dashboard")?;
    h.button("Settled token breakdown").focus()?;
    b.key("\u{e007}")?;
    b.xpath("//dt[.='Uncategorized']/following-sibling::dd")
        .contains(&review["tokens"].as_u64().unwrap().to_string())?;
    h.click("Settled token breakdown")?;
    b.xpath("//section[@aria-label='Metrics']")
        .contains(&review["tokens"].as_u64().unwrap().to_string())?;
    h.no_overflow()?;
    b.role("link", "Review work").click()?;
    b.label("Successful implementations").visible()?;
    b.eval("history.back()", vec![])?;
    board.visible()?;
    let trend =
        board.xpath(".//*[@role='img' and contains(@aria-label,'Cumulative reported usage')]");
    trend.visible()?;
    let initial_usage = trend.attr("aria-label")?;
    ensure!(
        b.eval(
            r#"
        const card = document.querySelector('.dashboard-feed[aria-label="Activity Log"]');
        const list = card.querySelector('ul');
        return list.scrollHeight > list.clientHeight &&
          Math.abs(card.getBoundingClientRect().bottom - list.getBoundingClientRect().bottom -
            parseFloat(getComputedStyle(card).paddingBottom) - 1) <= 2;
    "#,
            vec![]
        )? == true
    );
    h.click("Run settings")?;
    let name = b.label("Run name");
    name.fill("x".repeat(81).as_str())?;
    b.text("Use 80 characters or fewer.").visible()?;
    name.fill("Export [QA]")?;
    b.key("\u{e007}")?;
    until("renamed run to persist", || {
        Ok((h.svc.get(&path)?["title"] == "Export [QA]").then_some(()))
    })?;
    h.click("Close dialog")?;
    b.role("heading", "Export [QA]").visible()?;
    b.reload()?;
    b.role("heading", "Export [QA]").visible()?;
    ensure!(b.url()? == url);
    let elapsed = board
        .xpath(".//dt[.='Elapsed']/following-sibling::dd")
        .text_content()?;
    board
        .xpath(".//a[contains(@href,'milestone=export')]")
        .click()?;
    b.role("dialog", "Write the open quotes export.")
        .visible()?;
    b.eval("history.back()", vec![])?;
    board
        .xpath(".//a[contains(@href,'agent=worker%3Awriter')]")
        .click()?;
    b.label("Agent views").visible()?;
    b.xpath("//div[@class='agent-detail']//h2[.='writer']")
        .visible()?;
    b.eval("history.back()", vec![])?;
    board.xpath(".//a[contains(@href,'turn=')]").click()?;
    b.label("Turn log").visible()?;
    b.eval("history.back()", vec![])?;
    b.role("link", "See all milestones").click()?;
    b.label("Milestones").visible()?;
    b.eval("history.back()", vec![])?;
    b.role("link", "Open Metrics").click()?;
    ensure!(
        b.xpath("//dt[.='Elapsed time']/following-sibling::dd")
            .text_content()?
            == elapsed
    );
    b.eval("history.back()", vec![])?;
    for (name, tab) in [
        ("Metrics", "metrics"),
        ("Milestones", "milestones"),
        ("Agents", "agents"),
        ("Activity Log", "agents&section=activity"),
        ("Agent messages", "agents&section=messages"),
        ("Coordinator chat", "chat"),
        ("Experiment", "experiment"),
        ("Implementations", "implementations"),
    ] {
        let link = b.role("link", &format!("Open {name}"));
        if h.mobile {
            link.click()?;
        } else {
            link.focus()?;
            b.key("\u{e007}")?;
        }
        ensure!(b.url()?.contains(&format!("tab={tab}")));
        b.eval("history.back()", vec![])?;
        board.visible()?;
        ensure!(b.url()? == url);
    }
    // A second client sends messages while the dashboard remains mounted.
    for n in 1..=4 {
        h.svc.post(&path, &json!({"kind":"chat","id":format!("dashboard-{n}"),"text":format!("Dashboard question {n}")}))?;
    }
    let history = board.xpath(".//section[@aria-label='Coordinator chat']");
    history.contains("Dashboard question 4")?;
    until("token chart to update from new receipts", || {
        Ok((trend.attr("aria-label")? != initial_usage).then_some(()))
    })?;
    ensure!(b.eval("const list = document.querySelector('.dashboard-card[aria-label=\"Coordinator chat\"] ul'); return list.scrollHeight > list.clientHeight", vec![])? == true);
    history
        .xpath(".//a[contains(.,'Dashboard question 2')]")
        .click()?;
    b.xpath("//article[@tabindex='-1'][contains(.,'Dashboard question 2')]")
        .focused()?;
    b.eval("history.back()", vec![])?;
    board
        .xpath(".//a[contains(@href,'detail=files')]")
        .click()?;
    b.role("dialog", "Implementation files").visible()?;
    Ok(())
}
scenario!(desktop_run_dashboard, mobile_run_dashboard, run_dashboard);

fn delay_browser_request(
    browser: &Browser,
    method: &str,
    path: &str,
    forward_first: bool,
) -> Result<()> {
    browser.eval(
        r#"
        const [method, path, forwardFirst] = arguments;
        const forward = window.fetch;
        const send = (url, options) => forward.call(window, url, options);
        window.fetch = async (url, options) => {
            if (url !== path || options?.method !== method) return send(url, options);
            window.fetch = forward;
            const response = forwardFirst ? await send(url, options) : null;
            await new Promise(resolve => { window.releaseRequest = resolve; });
            return response ?? send(url, options);
        };
        "#,
        vec![
            json!(method),
            json!(format!("/api{path}")),
            json!(forward_first),
        ],
    )?;
    Ok(())
}

fn wait_for_delayed_request(browser: &Browser) -> Result<()> {
    until("the delayed request", || {
        Ok(
            (browser.eval("return typeof window.releaseRequest === 'function'", vec![])? == true)
                .then_some(()),
        )
    })
}

fn release_browser_request(browser: &Browser) -> Result<()> {
    browser.eval(
        "window.releaseRequest(); delete window.releaseRequest;",
        vec![],
    )?;
    Ok(())
}

fn answer_stays_with_its_question(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("question-race")?, "prompt":"Build the team export",
            "coordinator":"first", "workers":["writer", "writer-two"]}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.proxy.inject(Once::RevisedPlan);
    h.goto()?;
    h.run_button("Build the team export").click()?;
    let b = &h.b;
    let answer = b.label("Which date format?");
    let choice = h.button("US dates");
    let option = b
        .xpath("//button[contains(.,'preferred date format')]")
        .rect()?;
    let form = b
        .xpath("//form[.//textarea[@aria-label='Which date format?']]")
        .rect()?;
    h.capture("answer-options")?;
    ensure!(
        option["width"].as_f64().unwrap() <= form["width"].as_f64().unwrap(),
        "a suggested answer extends outside the form"
    );
    ensure!(
        option["y"].as_f64().unwrap() + option["height"].as_f64().unwrap()
            <= answer.rect()?["y"].as_f64().unwrap(),
        "the suggested answers squeezed the editor into the button column"
    );
    if h.mobile {
        choice.tap()?;
    } else {
        choice.focus()?;
        b.key("\u{e007}")?;
    }
    answer.value("US dates")?;
    h.click("Milestones")?;
    h.button("ISO dates").visible()?;
    answer.value("US dates")?;
    answer.fill("US dates in the preview")?;
    b.label("Which layout?").absent()?;
    delay_browser_request(b, "POST", &path, false)?;
    h.click("Send answer")?;
    wait_for_delayed_request(b)?;

    h.svc
        .post(&path, &json!({"kind":"answer", "text":"ISO dates"}))?;
    b.label("What should the export optimize?").visible()?;
    release_browser_request(b)?;
    b.text("the run changed; review its current state and retry")
        .visible()?;
    let latest = h.svc.get(&path)?;
    ensure!(latest["question"] == "What should the export optimize?");
    ensure!(latest["inbox"][0]["answer"] == "ISO dates");
    ensure!(latest["inbox"][1]["state"] == "open");

    b.label("What should the export optimize?")
        .fill("readability")?;
    delay_browser_request(b, "POST", &path, false)?;
    h.click("Send answer")?;
    wait_for_delayed_request(b)?;
    h.svc
        .post(&path, &json!({"kind":"rename", "text":"Team export"}))?;
    release_browser_request(b)?;
    until(
        "the answer to the second question to survive a concurrent rename",
        || Ok((h.svc.get(&path)?["inbox"][1]["answer"] == "readability").then_some(())),
    )
}
scenario!(
    desktop_answer_stays_with_its_question,
    mobile_answer_stays_with_its_question,
    answer_stays_with_its_question
);

fn delayed_revision_preserves_destination(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("late-revision")?, "prompt":"Add quote export",
            "coordinator":"first", "workers":["writer"], "delivery":"review"}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer", "text":"private"}))?;
    h.svc.wait_state(&path, "review")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Implementations")?;
    h.click("Request change")?;
    let b = &h.b;
    b.label("What should the team change before you merge?")
        .fill("Clarify the export message.")?;
    delay_browser_request(b, "POST", &path, true)?;
    h.click("Request revision")?;
    wait_for_delayed_request(b)?;

    b.eval("history.back()", vec![])?;
    h.click("Experiment")?;
    h.click("Give feedback")?;
    let field = b.label("Feedback for the coordinator");
    field.fill("A new draft for this view.")?;
    let url = b.url()?;
    ensure!(url.contains("detail=feedback"));
    release_browser_request(b)?;
    h.button("Send feedback").enabled(true)?;
    ensure!(b.url()? == url);
    field.value("A new draft for this view.")
}
scenario!(
    desktop_delayed_revision_preserves_destination,
    mobile_delayed_revision_preserves_destination,
    delayed_revision_preserves_destination
);

fn runs_navigation(h: &Harness) -> Result<()> {
    let seed = |repo, prompt| {
        h.svc.post(
            "/runs",
            &json!({"path":repo,"prompt":prompt,"coordinator":"first","workers":["writer"]}),
        )
    };
    let quote = seed(h.repo("paper-trail")?, "Add quote export")?;
    h.svc.wait_state(&common::run_path(&quote)?, "question")?;
    let team = seed(h.repo("team")?, "Build the team export")?;
    let team_path = common::run_path(&team)?;
    h.svc.wait_state(&team_path, "question")?;
    h.svc.post(&team_path, &json!({"kind":"stop"}))?;
    h.svc.wait_state(&team_path, "stopped")?;
    h.goto()?;
    let newest = h.run_button("Build the team export");
    newest.click()?;
    ensure!(newest.attr("aria-current")? == "page");
    ensure!(
        h.b.eval(
            r#"
        const runs = Array.from(document.querySelectorAll('.run-nav button'));
        if (runs.length !== 2 || runs[0].getAttribute('aria-current') !== 'page') return false;
        return ['.run-name', '.state'].every(selector => {
            const inset = button => button.querySelector(selector).getBoundingClientRect().left
                - button.getBoundingClientRect().left;
            return Math.abs(inset(runs[0]) - inset(runs[1])) < 1;
        });
    "#,
            vec![]
        )? == true,
        "Recent run names and statuses should have the same left inset"
    );
    h.click("Runs")?;
    h.b.label("All runs").visible()?;
    h.b.xpath("//main//h1[normalize-space(text()[1])='Runs']")
        .focused()?;
    h.b.xpath("//nav[contains(@class,'run-nav')]//button[contains(@class,'run-settings-button')]")
        .absent()?;
    h.capture("runs-index")?;
    h.button("New run").visible()?;
    if h.mobile {
        ensure!(h.b.eval("const t=document.querySelector('.runs-index table'); return t.offsetWidth <= t.parentElement.clientWidth && [...t.tBodies[0].rows[0].cells].every(c => c.getBoundingClientRect().right <= innerWidth)",vec![])? == true, "Run data requires horizontal scrolling");
    }
    h.click("New run")?;
    h.b.role("heading", "What should we build?").visible()?;
    h.b.eval("history.back()", vec![])?;
    h.b.label("All runs").visible()?;
    let titles = || {
        h.b.eval("return Array.from(document.querySelectorAll('.runs-index tbody a'), el=>el.textContent)",vec![])
    };
    ensure!(titles()? == json!(["Build the team export", "Quote export"]));
    h.click("Waiting")?;
    ensure!(titles()? == json!(["Quote export"]));
    h.b.reload()?;
    h.button("Waiting").visible()?;
    ensure!(titles()? == json!(["Quote export"]));
    h.click("Landed")?;
    h.b.text("No runs match these filters.").visible()?;
    h.click("Clear filters")?;
    ensure!(titles()? == json!(["Build the team export", "Quote export"]));
    if h.mobile {
        h.b.label("Sort runs by").select("title")?;
    } else {
        h.click("Run")?;
    }
    ensure!(titles()? == json!(["Build the team export", "Quote export"]));
    h.click(if h.mobile { "Sort descending" } else { "Run" })?;
    ensure!(titles()? == json!(["Quote export", "Build the team export"]));
    h.click(if h.mobile { "Sort ascending" } else { "Run" })?;
    ensure!(titles()? == json!(["Build the team export", "Quote export"]));
    if !h.mobile {
        ensure!(
            h.b.xpath("//th[button[contains(.,'Run')]]")
                .attr("aria-sort")?
                == "ascending"
        );
    }
    let on_divider = r#"
        const rail = document.querySelector('.sidebar').getBoundingClientRect();
        const toggle = document.querySelector('.rail-toggle').getBoundingClientRect();
        const header = document.querySelector('.workbench-header').getBoundingClientRect();
        if (Math.abs(header.bottom - rail.top) > 1) return false;
        return innerWidth <= 720
            ? Math.abs(rail.bottom - (toggle.top + toggle.height / 2)) <= 1
            : Math.abs(rail.right - (toggle.left + toggle.width / 2)) <= 1;
    "#;
    ensure!(h.b.eval(on_divider, vec![])? == true);
    h.click("Collapse sidebar")?;
    h.button("Expand sidebar").visible()?;
    ensure!(h.b.eval(on_divider, vec![])? == true);
    h.run_button("Quote export")
        .xpath(".//span[@class='recent-initials' and .='QE']")
        .visible()?;
    let quote_shortcut = h.run_button("Quote export");
    let indicator = quote_shortcut.xpath(".//span[contains(@class,'state question')]");
    let dot = indicator.rect()?;
    ensure!(dot["width"].as_f64().unwrap_or_default() >= 6.);
    indicator.xpath(".//*[local-name()='svg']").absent()?;
    let tooltip = h.b.xpath("//*[@data-slot='tooltip-content']");
    if !h.mobile {
        h.run_button("Build the team export").hover()?;
        tooltip.contains("Build the team export")?;
        tooltip.contains("Stopped")?;
        h.b.key("\u{e00c}")?;
        tooltip.absent()?;
    }
    quote_shortcut.focus()?;
    tooltip.contains("Quote export")?;
    tooltip.contains("Needs an answer")?;
    h.b.key("\u{e00c}")?;
    tooltip.absent()?;
    let search = h.b.label("Search runs by name or project");
    let status = h.b.label("Run status");
    search.fill("quote EXPORT")?;
    ensure!(titles()? == json!(["Quote export"]));
    search.fill("paper-TRAIL")?;
    ensure!(titles()? == json!(["Quote export"]));
    status.select("stopped")?;
    h.b.text("No runs match these filters.").visible()?;
    h.button("Remove status filter Stopped").focus()?;
    h.b.key("\u{e007}")?;
    search.value("paper-TRAIL")?;
    ensure!(titles()? == json!(["Quote export"]));
    status.select("question")?;
    let filtered = h.b.url()?;
    let params = url::Url::parse(&filtered)?;
    ensure!(
        params
            .query_pairs()
            .any(|(key, value)| key == "q" && value == "paper-TRAIL")
    );
    ensure!(
        params
            .query_pairs()
            .any(|(key, value)| key == "status" && value == "question")
    );
    h.no_overflow()?;
    h.b.role("link", "Quote export").click()?;
    ensure!(h.b.url()?.contains(quote["id"].as_str().unwrap()));
    h.b.eval("history.back()", vec![])?;
    h.b.label("All runs").visible()?;
    ensure!(h.b.url()? == filtered);
    h.b.reload()?;
    h.button("Remove search filter paper-TRAIL").visible()?;
    h.button("Remove status filter Needs an answer").visible()?;
    ensure!(titles()? == json!(["Quote export"]));
    h.b.eval("history.forward()", vec![])?;
    h.b.role("heading", "Quote export").visible()?;
    h.click("Expand sidebar")?;
    let tabs = h.b.eval(
        "return Array.from(document.querySelectorAll('.run-tabs button'), el=>el.textContent)",
        vec![],
    )?;
    ensure!(
        tabs == json!([
            "Dashboard",
            "Milestones",
            "Agents",
            "Coordinator chat",
            "Metrics",
            "Experiment"
        ]),
        "Unexpected run tabs: {tabs}"
    );
    h.b.eval("history.back()", vec![])?;
    h.click("Remove search filter paper-TRAIL")?;
    search.value("")?;
    status.value("question")?;
    ensure!(titles()? == json!(["Quote export"]));
    h.click("Remove status filter Needs an answer")?;
    ensure!(titles()? == json!(["Build the team export", "Quote export"]));
    let direct = format!(
        "{}/?page=run&run={}&tab=chat",
        h.proxy.url,
        team["id"].as_str().unwrap()
    );
    h.b.goto(&direct)?;
    h.b.role("heading", "Build the team export").visible()?;
    h.b.role("region", "Coordinator chat").visible()?;
    ensure!(h.b.url()? == direct);
    h.no_overflow()
}
scenario!(
    desktop_runs_navigation,
    mobile_runs_navigation,
    runs_navigation
);

fn delete_from_settings(h: &Harness) -> Result<()> {
    let repo = h.repo("delete")?;
    let run = h.svc.post("/runs", &json!({
        "path":repo,"prompt":"Add quote export","coordinator":"first","workers":["writer"],
        "attachments":[
            {"name":"screenshot.png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNg+M8AAAICAQB7CYF4AAAAAElFTkSuQmCC"},
            {"name":"scope.md","data":"IyMgQXR0YWNobWVudCBub3Rlcw=="},
            {"name":"bytes.bin","data":"AP8="}
        ]
    }))?;
    let path = common::run_path(&run)?;
    let waiting = h.svc.wait_state(&path, "question")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Run settings")?;
    h.b.role("heading", "Run settings").visible()?;
    h.click("View brief")?;
    h.b.reload()?;
    h.b.role("dialog", "Run brief")
        .contains("Add quote export")?;
    h.b.role("heading", "Attachment notes").visible()?;
    let image = h.b.xpath("//img[@alt='screenshot.png']");
    image.visible()?;
    until("brief image preview to decode", || {
        Ok((h.b.eval(
            "return document.querySelector('.brief-attachment img')?.naturalWidth",
            vec![],
        )? == 1)
            .then_some(()))
    })?;
    h.b.role("link", "Download bytes.bin").visible()?;
    ensure!(h.b.role("link", "Download bytes.bin").attr("download")? == "bytes.bin");
    ensure!(h.svc.get(&format!("{path}/brief-attachments/2"))?["data"] == "AP8=");
    h.b.text("This file has no preview.").visible()?;
    ensure!(h.b.eval("return document.querySelector('.run-brief-dialog').clientWidth > document.querySelector('.run-settings-dialog').clientWidth", vec![])? == true);
    h.no_overflow()?;
    h.capture("run-settings")?;
    h.b.key("\u{e00c}")?;
    h.b.role("dialog", "Run settings").visible()?;
    h.click("Close dialog")?;
    h.click("Run settings")?;
    h.click("Pause run")?;
    h.click("Delete run")?;
    h.click("Cancel")?;
    h.b.key("\u{e00c}")?;
    h.button("Run settings").focused()?;
    h.click("Run settings")?;
    h.click("Delete run")?;
    h.click("Delete permanently")?;
    h.b.role("heading", "What should we build?").focused()?;
    h.run_button("Quote export").absent()?;
    ensure!(h.svc.get(&path).is_err());
    ensure!(repo.join(".git").is_dir());
    ensure!(
        !h.svc
            .state
            .join("runs")
            .join(waiting["id"].as_str().unwrap())
            .exists()
    );
    h.no_overflow()
}
scenario!(
    desktop_run_settings,
    mobile_run_settings,
    delete_from_settings
);

fn assignment_map(h: &Harness) -> Result<()> {
    let goal = "Inspect the assignment map";
    let run = h.svc.post("/runs", &json!({"path":h.repo("map")?,"prompt":goal,"coordinator":"first","workers":["writer","writer-two"],"delivery":"review"}))?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "review")?;
    h.goto()?;
    h.run_button(goal).click()?;
    h.click("Milestones")?;
    let b = &h.b;
    b.xpath("//table[@aria-label='Milestones']").visible()?;
    let workspace_bounds = || {
        b.eval(
            "return [document.querySelector('.run-workspace').getBoundingClientRect().x, document.querySelector('.app').clientHeight]",
            vec![],
        )
    };
    let table_width = || -> Result<f64> {
        b.eval(
            "return document.querySelector('.milestone-table').offsetWidth",
            vec![],
        )?
        .as_f64()
        .context("milestone table width")
    };
    let dock = b.role("dialog", "Coordinator chat");
    h.click("Coordinator chat")?;
    dock.visible()?;
    let bounds = workspace_bounds()?;
    let width_with_dock = table_width()?;
    h.click("Coordinator chat")?;
    dock.absent()?;
    ensure!(bounds == workspace_bounds()?);
    let width_without_dock = table_width()?;
    ensure!(width_without_dock == width_with_dock);
    let fits = |table: &str| -> Result<()> {
        ensure!(b.eval(r#"
            const list = document.querySelector('table[aria-label="' + arguments[0] + '"]');
            const container = list.parentElement;
            return container.scrollWidth <= container.clientWidth + 1 &&
                [...list.querySelectorAll('tbody td')].every(cell => cell.scrollWidth <= cell.clientWidth + 1);
        "#, vec![json!(table)])? == true, "{table} hides a field or requires horizontal scrolling");
        Ok(())
    };
    fits("Milestones")?;
    h.capture("milestones")?;
    if h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":320,"height":740,"deviceScaleFactor":2,"mobile":true}),
        )?;
        b.eval("const root = document.documentElement; root.style.fontSize = parseFloat(getComputedStyle(root).fontSize) * 2 + 'px'", vec![])?;
        until(
            "navigation and milestone controls fit with text doubled",
            || {
                Ok((b.eval(r#"
                const controls = document.querySelectorAll('.workspace-nav button, .milestone-views button');
                const brand = document.querySelector('.brand');
                const jump = document.querySelector('.jump-trigger');
                return innerWidth === 320 && controls.length === 6 &&
                    brand.scrollWidth <= brand.clientWidth + 1 &&
                    brand.getBoundingClientRect().right <= jump.getBoundingClientRect().left + 1 &&
                    [...controls].every(button => {
                        const {left, right, width} = button.getBoundingClientRect();
                        return width > 0 && left >= 0 && right <= innerWidth + 1 &&
                            button.scrollWidth <= button.clientWidth + 1;
                    });
            "#, vec![])? == true).then_some(()))
            },
        )?;
        fits("Milestones")?;
        b.eval(
            "document.documentElement.style.removeProperty('font-size')",
            vec![],
        )?;
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":412,"height":839,"deviceScaleFactor":2.625,"mobile":true}),
        )?;
    }
    let order = || {
        b.eval("return Array.from(document.querySelectorAll('.milestone-table tbody [data-task]'), e=>e.dataset.task).join(',')",vec![])
    };
    for column in ["Owner", "Status", "Milestone", "Completed"] {
        let desc = column == "Completed";
        if h.mobile {
            let key = column.to_lowercase();
            b.label("Sort milestones by").select(&key)?;
            h.click(if desc {
                "Sort ascending"
            } else {
                "Sort descending"
            })?;
            b.label("Sort milestones by").value(&key)?;
            h.button(if desc {
                "Sort descending"
            } else {
                "Sort ascending"
            })
            .visible()?;
        } else {
            let head = b.xpath(&format!(
                "//table[@aria-label='Milestones']//th[button[contains(.,'{column}')]]"
            ));
            h.click(column)?;
            ensure!(head.attr("aria-sort")? == if desc { "descending" } else { "ascending" });
            h.click(column)?;
            ensure!(head.attr("aria-sort")? == if desc { "ascending" } else { "descending" });
        }
        if column == "Milestone" {
            ensure!(order()? == "ui,api,foundation");
            h.click("Map")?;
            b.label("Assignment map, scroll to pan").visible()?;
            b.eval("history.back()", vec![])?;
            b.label("Milestones").visible()?;
            ensure!(order()? == "ui,api,foundation");
            b.reload()?;
            b.label("Milestones").visible()?;
            ensure!(order()? == "ui,api,foundation");
        }
    }
    let (received, release) = h.proxy.hold_page("/usage");
    b.xpath("//tr[td/button[@data-task='api']]/td[2]").click()?;
    b.role("dialog", "Add persistence.").visible()?;
    received.recv_timeout(std::time::Duration::from_secs(10))?;
    h.loading_bar().contains("Loading milestone usage…")?;
    let _ = release.send(());
    b.xpath("//table[@aria-label='Milestone activity']//tbody/tr[1]")
        .visible()?;
    fits("Milestone activity")?;
    b.text("The persistence owner can verify the storage contract against the foundation commit.")
        .visible()?;
    h.click("Open milestone foundation")?;
    b.role("dialog", "Create a project explanation.")
        .visible()?;
    b.role("heading", "Create a project explanation.")
        .focused()?;
    b.key("\u{e00c}")?;
    b.xpath("//button[@data-task='api']").focused()?;
    h.click("Map")?;
    b.label("Selected milestone").absent()?;
    let view = b.label("Assignment map, scroll to pan");
    view.visible()?;
    ensure!(
        b.eval(
            "return document.querySelectorAll('.map-world > svg > path').length",
            vec![]
        )? == 2
    );
    h.click("Filter writer-two assignments")?;
    ensure!(b.eval("return document.querySelectorAll('.map-node').length === 3 && document.querySelectorAll('.map-node[data-faded=true]').length === 2",vec![])?==true);
    h.click("All")?;
    h.click("Full screen")?;
    b.role("heading", "Full-screen agent map").visible()?;
    b.key("\u{e00c}")?;
    for _ in 0..6 {
        h.click("Zoom in")?;
    }
    view.focus()?;
    b.key("\u{e014}")?;
    until("keyboard pans the map", || {
        Ok((b
            .eval(
                "return document.querySelector('.map-viewport').scrollLeft",
                vec![],
            )?
            .as_f64()
            .unwrap_or(0.)
            > 0.)
            .then_some(()))
    })?;
    h.click("Fit")?;
    h.click("Milestone 3: Implement the interface.")?;
    ensure!(
        b.eval(
            "return document.querySelectorAll('.map-node[data-faded=true]').length === 1",
            vec![]
        )? == true
    );
    b.role("dialog", "Implement the interface.").visible()?;
    b.xpath("//*[@role='dialog']//button[@aria-label='Open milestone foundation']")
        .visible()?;
    h.button("Explain this").visible()?;
    h.click("Close dialog")?;
    if std::env::var_os("SWARM_TEST_SCREENSHOTS").is_some() {
        view.focus()?;
        h.capture("map")?;
    }
    b.label("Recent run activity").absent()?;
    h.click("Agents")?;
    h.click("Activity Log")?;
    b.label("Activity type").select("coordinator")?;
    b.label("Search activity").fill("nonexistent search")?;
    b.text("No activity matches these filters.").visible()?;
    h.click("Coordinator chat")?;
    let status = h.button("View activity log: Ready for your review");
    if h.mobile {
        status.tap()?;
    } else {
        status.focus()?;
        b.key("\u{e007}")?;
    }
    b.label("Activity type").value("")?;
    b.label("Search activity").value("")?;
    b.label("Run activity").contains("Worker")?;
    b.label("View log for Create the run plan").focus()?;
    b.key("\u{e007}")?;
    b.role("dialog", "Create the run plan").visible()?;
    h.click("Explain this")?;
    b.role("log", "Coordinator conversation")
        .contains("This activity created the run plan.")?;
    h.no_overflow()
}
scenario!(
    desktop_assignment_map,
    mobile_assignment_map,
    assignment_map
);

fn run_metrics(h: &Harness) -> Result<()> {
    let b = &h.b;
    let run = h.svc.post("/runs",&json!({"path":h.repo("metrics")?, "prompt":"Add quote export","coordinator":"first","workers":["writer"]}))?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.goto()?;
    // An idle planning turn may have no usage receipt. Give it a deterministic
    // duration without delaying the browser suite or changing the stored run.
    b.eval(
        r#"const forward = window.fetch, start = Date.parse(arguments[0]);
           window.fetch = async (...args) => {
             if (!args[0].includes("/metrics?")) return forward(...args);
             window.fetch = forward;
             const report = await (await forward(...args)).json();
             report.turns[0].samples = [];
             report.turns[0].finished = start + 125000;
             return Response.json(report);
           };"#,
        vec![run["started"].clone()],
    )?;
    h.run_button("Quote export").click()?;
    b.xpath("//dt[.='Elapsed']/following-sibling::dd[.='2m 5s']")
        .visible()?;
    h.proxy.inject(Once::MetricsFailure);
    b.eval(
        r#"const held = new Promise(resolve => { window.releaseMetrics = resolve });
           const fetch = window.fetch;
           window.fetch = (...args) => {
             if (!args[0].includes("/metrics?")) return fetch(...args);
             window.fetch = fetch;
             return held.then(() => fetch(...args));
           };"#,
        vec![],
    )?;
    h.click("Metrics")?;
    h.loading_bar().contains("Loading usage…")?;
    let tabs_y = || {
        b.eval(
            "return document.querySelector('.run-tabs').getBoundingClientRect().y + scrollY",
            vec![],
        )
    };
    let loading_y = tabs_y()?;
    b.eval("window.releaseMetrics()", vec![])?;
    h.button("Reload usage").visible()?;
    h.loading_bar().absent()?;
    ensure!(
        loading_y == tabs_y()?,
        "Finishing a load moved the run navigation"
    );
    h.click("Reload usage")?;
    let tokens = b.xpath("//dt[.='Tokens used']/following-sibling::dd");
    let active_agents = b.xpath("//dt[.='Agents working']/following-sibling::dd");
    active_agents.contains("0")?;
    tokens.contains("5")?;
    h.loading_bar().absent()?;
    b.role("combobox", "Chart view").select("pie")?;
    b.label("Usage share by agent and model").visible()?;
    b.xpath("//table[@aria-label='Usage by agent and model']//td[normalize-space()='writer']")
        .visible()?;
    b.xpath("//dt[.='Elapsed time']/following-sibling::dd")
        .visible()?;
    b.text("Zoom time range").click()?;
    b.label("From time").focus()?;
    b.key("\u{e014}")?;
    h.click("Reset zoom")?;
    b.role("combobox", "Chart view").select("total")?;
    h.svc
        .post(&path, &json!({"kind":"chat","text":"Stream this answer"}))?;
    tokens.contains("7")?;
    h.click("Settled token breakdown")?;
    b.xpath("//dt[.='Entire run']/following-sibling::dd")
        .contains("5")?;
    active_agents.contains("1")?;
    b.role("combobox", "Model").select("Fixture Chat")?;
    tokens.contains("2")?;
    b.role("combobox", "Agent").select("first-coordinator")?;
    b.role("combobox", "Time range").select("15")?;
    b.role("combobox", "Role").select("plan")?;
    b.text("No usage matches these filters and time range.")
        .visible()?;
    b.role("combobox", "Role").select("chat")?;
    b.role("combobox", "Metric").select("usd")?;
    b.role("combobox", "Chart view").select("interval")?;
    b.xpath("//*[@aria-label='Estimated cost over time, per interval']")
        .visible()?;
    let chat_row = b.xpath(
        "//tbody[.//button[@aria-label='Settled tokens for first-coordinator · Fixture Chat']]",
    );
    chat_row.xpath(".//button").click()?;
    chat_row.contains("No final token counts in the selected time range.")?;
    h.click("Pause live updates")?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    h.click("Resume live updates")?;
    tokens.contains("5")?;
    chat_row
        .xpath(".//dt[.='Uncategorized']/following-sibling::dd[.='5']")
        .visible()?;
    chat_row.xpath(".//button").click()?;
    b.role("combobox", "Model").select("")?;
    b.role("combobox", "Role").select("")?;
    tokens.contains("10")?;
    b.xpath("//dt[.='Uncategorized']/following-sibling::dd")
        .contains("10")?;
    h.click("Settled token breakdown")?;
    active_agents.contains("0")?;
    b.xpath("//dt[.='Estimated cost (USD)']/following-sibling::dd")
        .contains("$0.002")?;
    b.text("Cost unavailable for 1 turn").visible()?;
    b.role("combobox", "Metric").select("tokens")?;
    b.role("combobox", "Chart view").select("total")?;
    b.role("combobox", "Time range").select("all")?;
    b.text("Chart data").focus()?;
    b.key("\u{e007}")?;
    b.xpath("//th[.='Through']").visible()?;
    b.text("Chart data").click()?;
    if std::env::var_os("SWARM_TEST_SCREENSHOTS").is_some() {
        b.eval(
            "document.querySelector('.run-metrics').scrollIntoView();",
            vec![],
        )?;
        h.capture("metrics")?;
    }
    h.click("Milestones")?;
    b.eval(
        "const now = Date.now; Date.now = () => now() + 86400000;",
        vec![],
    )?;
    h.click("Metrics")?;
    b.role("combobox", "Time range").select("60")?;
    tokens.contains("10")?;
    // A copied zoom interval may belong to another run. Keep the chart inside this run.
    b.goto(&(b.url()? + "&from=9000000000000000&to=9000000000000001"))?;
    tokens.contains("10")?;
    b.label("Token usage over time, cumulative").visible()?;
    // Cancellation can publish usage after the stop. Keep those tokens visible
    // without extending the run clock to the later receipt.
    let stopped = h.svc.post(&path, &json!({"kind":"stop"}))?;
    h.button("Pause live updates").absent()?;
    let elapsed = b.xpath("//dt[.='Elapsed time']/following-sibling::dd");
    let frozen = elapsed.text_content()?;
    let chat = common::item(&stopped["turns"], "role", &json!("chat"))?;
    let usage = h
        .svc
        .state
        .join("runs")
        .join(run["id"].as_str().unwrap())
        .join("turns")
        .join(chat["id"].as_str().unwrap())
        .join("usage.json");
    let mut samples: Value = serde_json::from_slice(&fs::read(&usage)?)?;
    let stop = stopped["stopped_at"]
        .as_str()
        .context("stop time")?
        .parse::<jiff::Timestamp>()?;
    samples.as_array_mut().unwrap().last_mut().unwrap()["at"] =
        json!(stop.as_millisecond() + 120_000);
    fs::write(usage, serde_json::to_vec(&samples)?)?;
    b.reload()?;
    tokens.contains("10")?;
    ensure!(elapsed.text_content()? == frozen);
    h.no_overflow()
}
scenario!(desktop_run_metrics, mobile_run_metrics, run_metrics);

fn metrics_during_run_updates(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("slow-metrics")?,
        "prompt":"Add quote export","coordinator":"first","workers":["writer"]}),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.goto()?;
    let (started, release) = h.proxy.hold_page("/metrics");
    h.run_button("Quote export").click()?;
    started.recv_timeout(std::time::Duration::from_secs(10))?;
    let (refreshed, release_refresh) = h.proxy.hold_page("/metrics");
    h.svc
        .post(&path, &json!({"kind":"chat","text":"Stream this answer"}))?;
    let agents = h.b.xpath("//dt[.='Agents working']/following-sibling::dd");
    agents.contains("1")?;

    // Changing the polling interval must not discard the first usable read.
    let _ = release.send(());
    h.click("Settled token breakdown")?;
    let total = h.b.xpath("//dt[.='Entire run']/following-sibling::dd");
    total.contains("5")?;
    refreshed.recv_timeout(std::time::Duration::from_secs(10))?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    agents.contains("0")?;
    let _ = release_refresh.send(());
    total.contains("10")
}
scenario!(
    desktop_metrics_during_run_updates,
    mobile_metrics_during_run_updates,
    metrics_during_run_updates
);

fn settled_token_receipts(h: &Harness) -> Result<()> {
    let run = h.svc.post("/runs", &json!({"path":h.repo("usage")?, "prompt":"Measure tariff lookup", "coordinator":"first","workers":["writer"]}))?;
    let path = common::run_path(&run)?;
    until("price lookup to settle", || {
        Ok((h.svc.get(&path)?["pricing_revision"] == 1).then_some(()))
    })?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    for view in ["Dashboard", "Metrics"] {
        h.click(view)?;
        h.click("Settled token breakdown")?;
        let detail = h.b.label("Settled tokens for the entire run");
        for (label, amount) in [
            ("Entire run", "10"),
            ("Input", "4"),
            ("Other input", "3"),
            ("Cache reads", "1"),
            ("Cache writes", "0"),
            ("Output", "1"),
            ("Uncategorized", "5"),
        ] {
            detail
                .xpath(&format!(
                    ".//dt[.='{label}']/following-sibling::dd[.='{amount}']"
                ))
                .visible()?;
        }
        h.no_overflow()?;
    }
    let b = &h.b;
    let tariff =
        b.xpath("//button[@aria-label='Settled tokens for first-coordinator · Fixture Tariff']");
    let row = tariff.xpath("./ancestor::tbody");
    ensure!(tariff.attr("aria-expanded")? == "false");
    tariff.focus()?;
    if h.mobile {
        // Tap the model cell, outside the agent-name button.
        row.xpath(".//td[.='Fixture Tariff']").tap()?;
    } else {
        b.key("\u{e007}")?;
    }
    for (name, amount) in [
        ("Settled tokens", 5),
        ("Input", 4),
        ("Cache reads", 1),
        ("Output", 1),
    ] {
        row.xpath(&format!(
            ".//dt[.='{name}']/following-sibling::dd[.='{amount}']"
        ))
        .visible()?;
    }
    row.xpath(".//dt[.='Uncategorized']").absent()?;
    h.no_overflow()?;
    tariff.focus()?;
    b.key(" ")?;
    row.xpath(".//dl").absent()?;
    b.role("combobox", "Role").select("pricing")?;
    tariff.absent()?;
    let price_row = b.xpath("//table[@aria-label='Usage by agent and model']/tbody");
    if h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":320,"height":680,"deviceScaleFactor":2,"mobile":true}),
        )?;
    }
    price_row.xpath(".//button").click()?;
    price_row
        .xpath(".//dt[.='Uncategorized']/following-sibling::dd[.='5']")
        .visible()?;
    ensure!(
        b.eval(
            r#"
        const table = document.querySelector('table[aria-label="Usage by agent and model"]');
        const box = table.parentElement;
        const agent = table.querySelector('tbody button');
        return box.scrollWidth <= box.clientWidth + 1 && agent.offsetHeight < 100 &&
          [...table.querySelectorAll('tbody td')].every(c => c.scrollWidth <= c.clientWidth + 1);
    "#,
            vec![]
        )? == true,
        "agent, cost and settled usage must fit together"
    );
    h.capture("agent-receipts")?;
    Ok(())
}
scenario!(
    desktop_settled_token_receipts,
    mobile_settled_token_receipts,
    settled_token_receipts
);

fn concurrent_agent_count(h: &Harness) -> Result<()> {
    let goal = "Count concurrent agents";
    let run = h.svc.post(
        "/runs",
        &json!({"path":h.repo("concurrent-agents")?,"prompt":goal,"coordinator":"first",
            "workers":["writer","writer-two"],"delivery":"review"}),
    )?;
    let path = common::run_path(&run)?;
    h.goto()?;
    h.run_button(goal).click()?;
    let count = "//dt[.='Agents working']/following-sibling::dd";
    let three = h.b.xpath(&format!("{count}[.='3']"));
    three.visible()?;
    h.b.xpath("//section[@aria-label='Agents']//li[1]/a[contains(@href,'worker%3A')]")
        .visible()?;
    h.b.role("link", "Open Metrics").click()?;
    three.visible()?;
    h.b.role("combobox", "Agent").select("writer-two")?;
    three.visible()?;
    fs::write(h.dir.path().join("milestone-gate"), "")?;
    h.svc.wait_state(&path, "review")?;
    h.b.xpath(&format!("{count}[.='0']")).visible()?;
    h.no_overflow()
}
scenario!(
    desktop_concurrent_agent_count,
    mobile_concurrent_agent_count,
    concurrent_agent_count
);

fn stacked_metrics(h: &Harness) -> Result<()> {
    let run = h.svc.post(
        "/runs",
        &json!({
            "path":h.repo("stacked-metrics")?,"prompt":"Add quote export","coordinator":"first",
            "workers":["writer"],"delivery":"review"
        }),
    )?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer","text":"private"}))?;
    let run = h.svc.wait_state(&path, "review")?;
    let at = run["started"]
        .as_str()
        .context("run start")?
        .parse::<jiff::Timestamp>()?
        .as_millisecond();
    let folder = h
        .svc
        .state
        .join("runs")
        .join(run["id"].as_str().unwrap())
        .join("turns");
    let sample = |tokens, usd| json!({"tokens":tokens,"usd":usd});
    for (role, models, next) in [
        (
            "plan",
            json!({"Fixture shared":sample(20,0.01),"Fixture alternate":sample(30,0.03)}),
            json!({"Fixture shared":sample(15,0.008),"Fixture alternate":sample(30,0.03)}),
        ),
        (
            "worker",
            json!({"Fixture shared":sample(40,0.04)}),
            json!({"Fixture shared":sample(45,0.044)}),
        ),
    ] {
        let turn = common::item(&run["turns"], "role", &json!(role))?;
        fs::write(
            folder.join(turn["id"].as_str().unwrap()).join("usage.json"),
            serde_json::to_vec(
                &json!([{"at":at + 1000,"models":models},{"at":at + 30000,"models":next}]),
            )?,
        )?;
    }
    h.goto()?;
    h.run_button("Quote export").click()?;
    let b = &h.b;
    if b.eval(
        "return !!document.querySelector('[aria-label=\"Minimize chat\"]')",
        vec![],
    )? == true
    {
        h.click("Minimize chat")?;
    }
    h.click("Metrics")?;
    b.role("combobox", "Chart view").select("interval")?;
    let chart = b.label("Token usage over time, per interval");
    let first = chart.xpath(".//*[@data-usage-segment and starts-with(@aria-label,'first-coordinator · Fixture shared, 20 tokens')]");
    let alternate = chart.xpath(".//*[@data-usage-segment and starts-with(@aria-label,'first-coordinator · Fixture alternate, 30 tokens')]");
    let worker = chart.xpath(".//*[@data-usage-segment and starts-with(@aria-label,'writer · Fixture shared, 40 tokens')]");
    for bar in [&first, &alternate, &worker] {
        bar.visible()?;
        ensure!(
            bar.attr("x")? == first.attr("x")?,
            "same interval must share a bar"
        );
    }
    ensure!(first.attr("fill")? != worker.attr("fill")?);
    ensure!(first.attr("y")? != worker.attr("y")? && first.attr("y")? != alternate.attr("y")?);
    let correction = chart.xpath(".//*[@data-usage-segment and starts-with(@aria-label,'first-coordinator · Fixture shared, -5 tokens')]");
    let increase = chart.xpath(".//*[@data-usage-segment and starts-with(@aria-label,'writer · Fixture shared, 5 tokens')]");
    correction.visible()?;
    ensure!(correction.attr("x")? == increase.attr("x")?);
    let correction_y: f64 = correction
        .attr("y")?
        .as_str()
        .context("correction position")?
        .parse()?;
    let increase_y: f64 = increase
        .attr("y")?
        .as_str()
        .context("increase position")?
        .parse()?;
    ensure!(
        correction_y > increase_y,
        "negative adjustments stack below zero"
    );
    let tip = b.role("tooltip", "");
    b.eval(
        "document.querySelector('.usage-plot').scrollIntoView({block:'center'})",
        vec![],
    )?;
    if h.mobile {
        worker.tap()?;
        tip.contains("writer · Fixture shared")?;
        tip.contains("40 tokens")?;
        alternate.tap()?;
        tip.contains("first-coordinator · Fixture alternate")?;
    } else {
        worker.hover()?;
        tip.contains("writer · Fixture shared")?;
        tip.contains("40 tokens")?;
        alternate.focus()?;
        tip.contains("first-coordinator · Fixture alternate")?;
        b.key("\u{e014}")?;
        tip.contains("first-coordinator · Fixture shared")?;
        b.key("\u{e00c}")?;
        tip.absent()?;
    }
    if !h.mobile {
        let points = b.eval(
            "const matrix = document.querySelector('.usage-plot svg').getScreenCTM(); return [65, 400].map(x => { const p = new DOMPoint(x, 58).matrixTransform(matrix); return [p.x, p.y]; });",
            vec![],
        )?;
        for (kind, point, buttons) in [
            ("mousePressed", 0, 1),
            ("mouseMoved", 1, 1),
            ("mouseReleased", 1, 0),
        ] {
            b.cdp(
                "Input.dispatchMouseEvent",
                json!({
                    "type":kind, "x":points[point][0], "y":points[point][1], "button":"left",
                    "buttons":buttons, "clickCount":1
                }),
            )?;
        }
        b.role("combobox", "Time range").value("selection")?;
        h.click("Reset zoom")?;
    }
    b.text("Chart data").click()?;
    b.xpath("//table[.//th[.='Through']]//tr[td[.='writer · Fixture shared'] and td[.='40']]")
        .visible()?;
    b.text("Chart data").click()?;
    b.role("combobox", "Metric").select("usd")?;
    let cost = b.label("Estimated cost over time, per interval");
    cost.visible()?;
    b.role("combobox", "Model").select("Fixture shared")?;
    cost.xpath(".//*[@data-usage-segment and contains(@aria-label,'Fixture alternate')]")
        .absent()?;
    cost.xpath(
        ".//*[@data-usage-segment and starts-with(@aria-label,'writer · Fixture shared, $0.04')]",
    )
    .visible()?;
    let worker_row =
        b.xpath("//tbody[.//button[@aria-label='Settled tokens for writer · Fixture shared']]");
    worker_row.xpath(".//button").click()?;
    let charged = common::item(&run["turns"], "role", &json!("worker"))?["settled_tokens"]
        .as_u64()
        .context("charged worker tokens")?;
    worker_row
        .xpath(&format!(
            ".//dt[.='Settled tokens']/following-sibling::dd[.='{charged}']"
        ))
        .visible()?;
    b.goto(&format!("{}&from={}&to={}", b.url()?, at + 500, at + 1500))?;
    worker_row.xpath(".//button").click()?;
    worker_row.contains("No final token counts in the selected time range.")?;
    b.role("combobox", "Time range").select("all")?;
    b.role("combobox", "Metric").select("tokens")?;
    b.role("combobox", "Chart view").select("pie")?;
    let share = b.label("Usage share by agent and model");
    share.visible()?;
    b.goto(&format!(
        "{}&from={}&to={}",
        b.url()?,
        at + 29000,
        at + 31000
    ))?;
    b.role("combobox", "Chart view").value("pie")?;
    b.text("Showing negative usage adjustments in stacked bars.")
        .visible()?;
    share.absent()?;
    correction.visible()?;
    increase.visible()?;
    h.no_overflow()
}
scenario!(
    desktop_stacked_metrics,
    mobile_stacked_metrics,
    stacked_metrics
);

fn full_chat_and_task_proposal(h: &Harness) -> Result<()> {
    let b = &h.b;
    let run = h.svc.post("/runs", &json!({"path":h.repo("proposal")?,"prompt":"Add quote export","coordinator":"first","workers":["writer"],"delivery":"review"}))?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.svc
        .post(&path, &json!({"kind":"answer","text":"private"}))?;
    let review = h.svc.wait_state(&path, "review")?;
    h.svc.post(
        &path,
        &json!({"kind":"land","candidate":review["candidates"][0]["id"]}),
    )?;
    h.svc.wait_state(&path, "landed")?;
    h.goto()?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    b.xpath("//div[@class='coordinator-chat']//span[@class='composer-profile']")
        .contains("first-coordinator · Agent default · Default effort")?;
    ensure!(
        b.xpath("//div[@class='coordinator-chat']//header[@class='chat-header']")
            .text_content()?
            .trim()
            == "Coordinator chat"
    );
    let launcher = h.button("Coordinator chat");
    let minimize = h.button("Minimize chat");
    ensure!(launcher.attr("aria-expanded")? == "true");
    b.label("Message").fill("Read the attachment")?;
    let check_composer = |width, height| -> Result<()> {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,"deviceScaleFactor":2,"mobile":true}),
        )?;
        until("message and Send are reachable on a short screen", || {
            let reachable = b.eval(r#"
                return ['textarea[aria-label=Message]', 'button[aria-label=Send]'].every(selector => {
                    const el = document.querySelector('.chat-panel ' + selector);
                    const r = el.getBoundingClientRect();
                    return r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth &&
                        el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
                });
            "#, vec![])?;
            Ok((reachable == true).then_some(()))
        })?;
        Ok(())
    };
    let portrait = || {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":412,"height":839,"deviceScaleFactor":2.625,"mobile":true}),
        )
    };
    if h.mobile {
        check_composer(640, 320)?;
        h.capture("chat-landscape")?;
        portrait()?;
    }
    minimize.focus()?;
    b.key("\u{e007}")?;
    b.role("dialog", "Coordinator chat").absent()?;
    ensure!(launcher.attr("aria-expanded")? == "false");
    launcher.focused()?;
    launcher.click()?;
    b.label("Message").value("Read the attachment")?;
    h.click("Full screen coordinator chat")?;
    b.xpath("//div[@class='conversation-page']//span[@class='composer-profile']")
        .contains("first-coordinator · Agent default · Default effort")?;
    b.role("region", "Coordinator chat").visible()?;
    b.xpath("//header[@class='chat-header']").absent()?;
    h.button("Return to dock").absent()?;
    if h.mobile {
        check_composer(320, 568)?;
        check_composer(640, 320)?;
        portrait()?;
    }
    b.label("Message").value("Read the attachment")?;
    h.click("Attachment options")?;
    h.button("Attach files").visible()?;
    b.key("\u{e00c}")?;
    ensure!(b.eval("const r=document.querySelector('.conversation-page .chat-composer').getBoundingClientRect(); return r.bottom <= innerHeight && r.bottom > innerHeight - 100 && !!document.querySelector('.composer-profile').textContent.trim()",vec![])? == true, "chat composer must be visible at the foot of the viewport");
    b.eval(r#"const dt = new DataTransfer();
      for (let i = 0; i < 17; i++) dt.items.add(new File(["note"], i + ".txt"));
      const picker = document.querySelector('input[aria-label="Chat attachments"]'); picker.files = dt.files;
      picker.dispatchEvent(new Event("change",{bubbles:true}));"#,vec![])?;
    h.button("Send").enabled(false)?;
    b.label("Message").focus()?;
    b.key("\u{e007}")?;
    h.click("Runs")?;
    h.run_button("Quote export").visible()?;
    b.eval("history.back()", vec![])?;
    b.role("region", "Coordinator chat").visible()?;
    h.button("Send").enabled(false)?;
    h.click("Dismiss")?;
    b.label("Message").value("Read the attachment")?;
    h.button("Send").enabled(true)?;
    b.eval(r#"const dt = new DataTransfer(); dt.items.add(new File(["Measure receipt latency"], "work-notes.txt"));
      const picker = document.querySelector('input[aria-label="Chat attachments"]'); picker.files = dt.files;
      picker.dispatchEvent(new Event("change",{bubbles:true}));"#,vec![])?;
    h.button("Remove work-notes.txt").visible()?;
    // Lose the response after the daemon stored the file. With the initial
    // readback also offline, retry the unchanged draft after leaving the run.
    h.proxy.inject(Once::LostMessageResponse);
    h.proxy.inject(Once::RunReadFailure);
    h.click("Send")?;
    b.text("Couldn’t send. Try again.").visible()?;
    h.click("Runs")?;
    h.run_button("Quote export").click()?;
    h.click("Coordinator chat")?;
    h.click("Full screen coordinator chat")?;
    b.label("Message").value("Read the attachment")?;
    h.button("Remove work-notes.txt").visible()?;
    delay_browser_request(b, "POST", &path, true)?;
    h.click("Send")?;
    wait_for_delayed_request(b)?;
    b.label("Message").fill("Keep this new draft")?;
    release_browser_request(b)?;
    b.role("log", "Coordinator conversation")
        .contains("The notes ask to measure receipt latency.")?;
    h.button("Remove work-notes.txt").absent()?;
    b.label("Message").value("Keep this new draft")?;
    let latest = h.svc.get(&path)?;
    ensure!(
        common::rows(&latest["conversation"])
            .iter()
            .filter(|m| m["role"] == "user" && m["text"] == "Read the attachment")
            .count()
            == 1,
        "retry duplicated a chat message and its attachment"
    );
    h.no_overflow()?;
    h.capture("chat-tab")?;
    b.eval("history.back()", vec![])?;
    b.role("dialog", "Coordinator chat").visible()?;
    minimize.click()?;
    h.click("Milestones")?;
    h.click("Add task")?;
    let task = b.label("Describe the work to add");
    task.focus()?;
    b.cdp("Input.insertText", json!({"text":"é".repeat(3001)}))?;
    ensure!(task.attr("aria-invalid")? == "true");
    h.button("Request milestones").enabled(false)?;
    task.fill("Add a timing milestone after the gate")?;
    b.cdp(
        "Emulation.setEmulatedMedia",
        json!({"features":[{"name":"prefers-reduced-motion","value":if h.mobile {"reduce"} else {"no-preference"}}]}),
    )?;
    let create = h.button("Request milestones");
    // For a lost proposal response, readback should reconnect the dialog to
    // the already-running turn without another click.
    h.proxy.inject(Once::LostMessageResponse);
    if h.mobile {
        create.tap()?;
    } else {
        create.focus()?;
        b.key("\u{e007}")?;
    }
    h.loading_bar()
        .contains("Coordinator is preparing milestones…")?;
    until(
        "coordinator turn running after the milestone request",
        || {
            let run = h.svc.get(&path)?;
            Ok(common::rows(&run["conversation"])
                .iter()
                .any(|message| message["intent"] == "add" && message["state"] == "running")
                .then_some(()))
        },
    )?;
    h.loading_bar()
        .xpath(".//*[@role='progressbar' and @data-state='indeterminate']")
        .visible()?;
    ensure!(
        b.eval(
            r#"const strip = document.querySelector(".window-status[data-loading=true]");
               const {top, width} = strip.getBoundingClientRect();
               const mark = strip.querySelector(".loading-mark");
               const bar = strip.querySelector("[data-slot=progress-indicator]");
               return top === 0 && width === document.documentElement.clientWidth
                 && getComputedStyle(mark).animationName === arguments[0]
                 && getComputedStyle(bar).animationName === arguments[1]"#,
            if h.mobile {
                vec![json!("none"), json!("none")]
            } else {
                vec![json!("loading-pivot"), json!("loading-bar")]
            },
        )? == true,
        "loading strip should span the top of the viewport and follow the motion preference"
    );
    h.no_overflow()?;
    h.capture("milestone-loading")?;
    let chat_tab = h.button("Coordinator chat tab");
    until("pending milestone request in the URL", || {
        let url = b.url()?;
        Ok((url.contains("tab=milestones") && url.contains("proposalRequest=")).then_some(()))
    })?;
    b.reload()?;
    b.label("Describe the work to add")
        .value("Add a timing milestone after the gate")?;
    h.loading_bar()
        .contains("Coordinator is preparing milestones…")?;
    create.enabled(false)?;
    fs::write(h.dir.path().join("chat-gate"), "")?;
    let chat = b.role("region", "Coordinator chat");
    let reply = chat.xpath(".//article[@tabindex='-1']");
    reply.contains("We can record timings after the export is ready.")?;
    reply.contains("Record export timing.")?;
    reply.focused()?;
    ensure!(chat_tab.attr("aria-pressed")? == "true");
    b.role("dialog", "Add task").absent()?;
    h.loading_bar().absent()?;
    let destination = b.url()?;
    ensure!(destination.contains("tab=chat") && destination.contains("reply="));
    b.eval("history.back()", vec![])?;
    h.button("Add task").visible()?;
    b.role("dialog", "Add task").absent()?;
    b.eval("history.forward()", vec![])?;
    reply.focused()?;
    ensure!(b.url()? == destination);
    b.reload()?;
    reply.focused()?;
    let snapshot = h.svc.get(&path)?;
    ensure!(
        common::rows(&snapshot["conversation"])
            .iter()
            .filter(|m| m["intent"] == "add")
            .count()
            == 1
            && common::rows(&snapshot["tasks"])
                .iter()
                .all(|t| t["id"] != "timing"),
        "opening the reply should leave one request pending developer acceptance"
    );
    h.click("Add to run")?;
    reply.contains("Milestones added")?;
    h.click("Milestones")?;
    if !h.mobile {
        b.cdp(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":1280,"height":620,"deviceScaleFactor":1,"mobile":false}),
        )?;
    }
    h.click("Kanban")?;
    b.xpath("//button[@data-slot='card' and @data-task='timing']")
        .click()?;
    ensure!(b.url()?.contains("milestone=timing") && b.url()?.contains("layout=board"));
    b.reload()?;
    b.role("dialog", "Record export timing.").visible()?;
    h.click("Open milestone export")?;
    b.xpath("//*[@role='dialog']//code[.='export']").visible()?;
    b.xpath("//button[@aria-expanded='false' and normalize-space(.)='Details']")
        .visible()?;
    h.click("Close dialog")?;
    let current = h.svc.wait_state(&path, "review")?;
    ensure!(current["round"] == 2 && current["tasks"][1]["round"] == 2);
    h.click("Table")?;
    h.click("Earlier milestones")?;
    if h.mobile {
        b.label("Sort milestones by").select("completed")?;
    } else {
        h.click("Completed")?;
    }
    b.xpath("//table[@aria-label='Milestones']/tbody/tr[1][td/button[@data-task='timing']]/td/time[@datetime]").visible()?;
    h.click(if h.mobile {
        "Sort ascending"
    } else {
        "Completed"
    })?;
    b.xpath("//table[@aria-label='Milestones']/tbody/tr[1][td/button[@data-task='export']]/td/time[@datetime]").visible()?;
    h.click("Kanban")?;
    h.capture("kanban")?;
    h.click("Agents")?;
    h.click("Activity Log")?;
    b.label("Search activity").fill("timing")?;
    b.label("Run activity").contains("Record export timing.")?;
    b.label("Activity agent").select("first-coordinator")?;
    b.label("Run activity").contains("Add a timing milestone")?;
    let filtered = b.url()?;
    b.reload()?;
    h.button("Remove search filter timing").visible()?;
    h.click("Remove agent filter first-coordinator")?;
    b.label("Activity agent").value("")?;
    b.label("Search activity").value("timing")?;
    b.eval("history.back()", vec![])?;
    h.button("Remove agent filter first-coordinator")
        .visible()?;
    ensure!(b.url()? == filtered);
    b.label("Search activity").fill("nonexistent search")?;
    b.text("No activity matches these filters.").visible()?;
    h.click("Milestones")?;
    h.click("Add task")?;
    b.label("Describe the work to add")
        .fill("Try a proposal that fails")?;
    h.click("Request milestones")?;
    let dialog = b.role("dialog", "Add task");
    dialog.contains("The fixture coordinator is unavailable.")?;
    h.loading_bar().absent()?;
    ensure!(b.url()?.contains("tab=milestones"));
    let text = b.label("Describe the work to add");
    text.value("Try a proposal that fails")?;
    text.fill("What would you need to plan another milestone?")?;
    h.click("Request milestones")?;
    reply.contains("The export milestone owns the generated CSV.")?;
    reply.xpath(".//button[.='Add to run']").absent()?;
    h.no_overflow()
}
scenario!(
    desktop_milestone_proposals,
    mobile_milestone_proposals,
    full_chat_and_task_proposal
);

fn jump_to(h: &Harness) -> Result<()> {
    let b = &h.b;
    let run = h.svc.post("/runs", &json!({"path":h.repo("paper-trail")?, "prompt":"Add quote export","coordinator":"first","workers":["writer"]}))?;
    let path = common::run_path(&run)?;
    h.svc.wait_state(&path, "question")?;
    h.goto()?;
    h.click("New run")?;
    let prompt = b.label("Run brief");
    if std::env::var_os("SWARM_TEST_SCREENSHOTS").is_some() {
        b.label("Project folder").fill("/projects/quotes")?;
        prompt.fill("Add a CSV export for open quotes. Include the quote number, customer and total. Keep private quotes out of the export and add a regression test.")?;
        h.capture("new-run")?;
    }
    prompt.fill("Keep my unfinished prompt")?;
    b.shortcut("k")?;
    let search = b.label("Find a run or view");
    search.focused()?;
    search.fill("missing project")?;
    b.text("No matches. Try a run name, project or view.")
        .visible()?;
    b.key("\u{e007}")?;
    b.key("\u{e00c}")?;
    prompt.focused()?;
    prompt.value("Keep my unfinished prompt")?;
    if h.mobile {
        h.button("Jump to").tap()?;
    } else {
        h.click("Jump to")?;
    }
    search.focused()?;
    h.capture("jump")?;
    search.fill("PAPER trail")?;
    b.key("\u{e007}")?;
    b.label("Run dashboard").visible()?;
    if !h.mobile {
        // Check either side of the sidebar breakpoint with the run actions present.
        for width in [320, 720, 721, 900] {
            b.cdp(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":width, "height":780, "deviceScaleFactor":1, "mobile":false}),
            )?;
            let fits = b.eval(
                r#"
                const header = document.querySelector(".workbench-header");
                const right = header.querySelector("select").getBoundingClientRect().right;
                return [header.scrollWidth, right, innerWidth];
            "#,
                vec![],
            )?;
            ensure!(
                fits[0].as_f64() <= fits[2].as_f64() && fits[1].as_f64() <= fits[2].as_f64(),
                "Header overflow at {width}px: {fits}"
            );
        }
        b.cdp("Emulation.clearDeviceMetricsOverride", json!({}))?;
    }
    h.click("Jump to")?;
    search.fill("agent")?;
    b.key("\u{e015}")?;
    b.key("\u{e007}")?;
    b.label("Agent views").visible()?;
    ensure!(b.url()?.contains("tab=agents"));
    b.eval("history.back()", vec![])?;
    b.label("Run dashboard").visible()?;
    b.eval("history.back()", vec![])?;
    prompt.value("Keep my unfinished prompt")?;
    ensure!(h.svc.get("/runs")?.as_array().unwrap().len() == 1);
    h.no_overflow()
}
scenario!(desktop_jump_to, mobile_jump_to, jump_to);
