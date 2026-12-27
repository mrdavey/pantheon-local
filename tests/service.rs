mod common;
use anyhow::{Context, Result, ensure};
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn metadata(daemon: &mut Daemon, path: &std::path::Path) -> Result<Value> {
    let start = Instant::now();
    loop {
        if let Ok(bytes) = fs::read(path) {
            return Ok(serde_json::from_slice(&bytes)?);
        }
        ensure!(
            daemon.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(5),
            "service failed to start"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn loopback_session_protects_reads_and_writes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let launch = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_swarm"));
        c.env("SWARM_STATE_DIR", dir.path())
            .env("SWARM_UPDATE_URL", "off")
            .arg("serve");
        c
    };
    let mut daemon = Daemon(
        launch()
            .args(["--listen", "localhost:0"])
            .stdout(Stdio::null())
            .spawn()?,
    );
    let path = dir.path().join("service.json");
    let session = metadata(&mut daemon, &path)?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
    assert!(!launch().output()?.status.success());
    let url = session["url"].as_str().context("missing URL")?;
    let token = session["token"].as_str().context("missing token")?;
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let endpoint = format!("{url}/api/runs");
    assert_eq!(client.get(&endpoint).send()?.status(), 401);
    assert_eq!(
        client
            .get(&endpoint)
            .bearer_auth(token)
            .header("Host", "wrong.invalid")
            .send()?
            .status(),
        400
    );
    assert_eq!(
        client
            .post(&endpoint)
            .bearer_auth(token)
            .header("Origin", "https://example.invalid")
            .send()?
            .status(),
        403
    );
    assert_eq!(
        client
            .post(&endpoint)
            .bearer_auth(token)
            .json(&serde_json::json!({"unknown_field":true}))
            .send()?
            .status(),
        400
    );
    let ok = client.get(endpoint).bearer_auth(token).send()?;
    assert_eq!(ok.status(), 200);
    assert_eq!(ok.headers()["cache-control"], "no-store");
    assert_eq!(ok.json::<Value>()?, serde_json::json!([]));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn daemon_can_spawn_its_own_supervisor_after_binary_replacement() -> Result<()> {
    use std::{os::unix::fs::symlink, path::PathBuf};
    let tmp = tempfile::tempdir()?;
    let installed = tmp.path().join("swarm");
    let state = tmp.path().join("state");
    fs::create_dir(&state)?;
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_swarm"));
    let fixture = binary
        .parent()
        .context("missing profile directory")?
        .join("examples/fixture-agent");
    fs::write(
        state.join("profiles.json"),
        serde_json::to_vec(
            &serde_json::json!({"profiles":{"fixture":{"kind":"custom","executable":fixture}}}),
        )?,
    )?;
    fs::copy(&binary, &installed)?;
    let mut daemon = Daemon(
        Command::new(&installed)
            .arg("serve")
            .env("SWARM_STATE_DIR", &state)
            .env("SWARM_UPDATE_URL", "off")
            .stdout(Stdio::null())
            .spawn()?,
    );
    let session = metadata(&mut daemon, &state.join("service.json"))?;
    let replacement = tmp.path().join("replacement");
    symlink("/bin/false", &replacement)?;
    fs::rename(replacement, installed)?;
    let response = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?
        .post(format!(
            "{}/api/advice",
            session["url"].as_str().context("missing service URL")?
        ))
        .bearer_auth(session["token"].as_str().context("missing service token")?)
        .json(&serde_json::json!({"profile":"fixture","prompt":"Suggest a brief."}))
        .send()?;
    let status = response.status();
    let body = response.text()?;
    assert!(status.is_success(), "{body}");
    assert!(body.contains("Keep quotes private"), "{body}");
    Ok(())
}

#[test]
fn run_starts_after_launch_directory_disappears() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let start = tmp.path().join("launcher");
    let state = tmp.path().join("state");
    fs::create_dir(&start)?;
    fs::create_dir(&state)?;
    let project = common::repo(&tmp.path().join("project"))?;
    common::git(&project, &["commit", "--allow-empty", "-m", "Base"])?;
    fs::write(
        state.join("profiles.json"),
        r#"{"profiles":{"fixture":{"kind":"custom","executable":"true"}}}"#,
    )?;
    let mut daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_swarm"))
            .current_dir(&start)
            .env("SWARM_STATE_DIR", &state)
            .env("SWARM_UPDATE_URL", "off")
            .arg("serve")
            .stdout(Stdio::null())
            .spawn()?,
    );
    let info = metadata(&mut daemon, &state.join("service.json"))?;
    fs::remove_dir(start)?;
    let response=Client::builder().no_proxy().timeout(Duration::from_secs(10)).build()?
        .post(format!("{}/api/runs",info["url"].as_str().unwrap()))
        .bearer_auth(info["token"].as_str().unwrap())
        .json(&serde_json::json!({"path":project,"prompt":"Test project access","coordinator":"fixture","workers":["fixture"]})).send()?;
    let status = response.status();
    let run = response.json::<Value>()?;
    ensure!(status.is_success(), "{run}");
    assert_eq!(run["state"], "planning");
    Ok(())
}

#[test]
fn desktop_profile_settings_follow_the_discovered_agent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("hermes-home");
    let profile = home.join("profiles/work");
    fs::create_dir_all(&profile)?;
    fs::write(profile.join("config.yaml"), "")?;
    let svc = common::Service::with_profiles(
        tmp.path(),
        std::collections::BTreeMap::from([("HERMES_HOME".into(), home.clone())]),
        &serde_json::json!({"profiles":{"hermes":{"kind":"hermes","executable":"true"}}}),
    )?;
    let current = svc.get("/setup")?;
    assert_eq!(current["profiles"]["hermes-work"]["hermes_profile"], "work");
    svc.post(
        "/setup/model",
        &serde_json::json!({"profile":"hermes-work","benchmark_model":"fixture"}),
    )?;
    assert_eq!(
        svc.get("/setup")?["profiles"]["hermes-work"]["benchmark_model"],
        "fixture"
    );
    fs::create_dir_all(home.join("profiles/.deleted/work"))?;
    assert!(svc.get("/setup")?["profiles"]["hermes-work"].is_null());
    Ok(())
}

#[test]
fn rejected_parent_leaves_child_free_to_start_its_own_project() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    fs::create_dir(&home)?;
    fs::write(
        home.join(".gitconfig"),
        "[user]\nname = Test\nemail = test@example.invalid\n",
    )?;
    let svc = common::Service::with_env(tmp.path(), [("HOME".into(), home)].into())?;
    let parent = tmp.path().canonicalize()?.join("Downloads");
    let child = parent.join("test");
    fs::create_dir_all(child.join("src"))?;
    fs::write(parent.join("download.txt"), "private")?;
    let mut input = serde_json::json!({"path":parent,"prompt":"Plan an expense CLI","coordinator":"first","workers":["writer"]});
    let err = svc.post("/runs", &input).unwrap_err().to_string();
    assert!(
        err.contains(parent.to_str().unwrap()) && err.contains("Initial import files"),
        "{err}"
    );
    assert!(!parent.join(".git").exists());

    input["path"] = serde_json::json!(child);
    let run = svc.post("/runs", &input)?;
    assert_eq!(run["repo"]["Root"], child.to_str().unwrap());
    assert_eq!(run["repo"]["Subdir"], ".");
    assert_eq!(run["state"], "planning");
    assert!(common::git(&child, &["ls-tree", "-r", "HEAD"])?.is_empty());
    assert!(!parent.join(".git").exists());
    Ok(())
}

#[test]
fn new_project_import_commits_only_the_validated_literal_selection() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    fs::create_dir(&home)?;
    fs::write(
        home.join(".gitconfig"),
        "[user]\nname = Test\nemail = test@example.invalid\n",
    )?;
    let svc = common::Service::with_env(tmp.path(), [("HOME".into(), home)].into())?;
    let folder = tmp.path().join("project");
    fs::create_dir(&folder)?;
    fs::write(folder.join("notes[1]"), "wanted")?;
    fs::write(folder.join("notes1"), "unselected")?;
    let input = serde_json::json!({"path":folder,"prompt":"Review notes","coordinator":"first","workers":["writer"],"initial_files":["notes[1]"]});
    svc.post("/runs", &input)?;
    assert_eq!(common::git(&folder, &["ls-files"])?, "notes[1]");
    assert_eq!(
        common::git(&folder, &["status", "--porcelain"])?,
        "?? notes1"
    );
    Ok(())
}

#[test]
fn first_import_keeps_the_commit_if_index_sync_fails() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("home");
    let hooks = home.join("hooks");
    fs::create_dir_all(&hooks)?;
    fs::write(
        home.join(".gitconfig"),
        format!(
            "[user]\nname = Fixture\nemail = test@example.invalid\n[core]\nhooksPath = {}\n",
            hooks.display()
        ),
    )?;
    let hook = hooks.join("post-commit");
    fs::write(&hook, "#!/bin/sh\ntouch .git/index.lock\n")?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    let svc = common::Service::with_env(tmp.path(), [("HOME".into(), home)].into())?;
    let folder = tmp.path().join("notes");
    fs::create_dir(&folder)?;
    fs::write(folder.join("first.txt"), "first version")?;
    let mut input = serde_json::json!({"path":folder,"prompt":"Review notes","coordinator":"first","workers":["writer"],"initial_files":["first.txt"]});
    let error = svc.post("/runs", &input).unwrap_err().to_string();
    assert!(error.contains("index.lock"), "{error}");
    assert_eq!(
        common::git(&folder, &["show", "HEAD:first.txt"])?,
        "first version"
    );
    fs::remove_file(folder.join(".git/index.lock"))?;
    common::git(&folder, &["reset", "--quiet", "HEAD", "--", "first.txt"])?;
    input.as_object_mut().unwrap().remove("initial_files");
    let run = svc.post("/runs", &input)?;
    assert_eq!(
        run["repo"]["Head"],
        common::git(&folder, &["rev-parse", "HEAD"])?
    );
    Ok(())
}

#[test]
fn subproject_plan_lists_selected_files_and_inherits_committed_guidance() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = common::repo(&tmp.path().join("mono"))?;
    let app = repo.join("apps/notes[2]");
    fs::create_dir_all(&app)?;
    for (path, text) in [
        ("AGENTS.md", "Root convention"),
        ("apps/AGENTS.md", "Apps convention"),
        ("apps/notes[2]/AGENTS.md", "Notes convention"),
        ("apps/notes[2]/src.txt", "selected project"),
        ("apps/notes2.txt", "sibling project"),
    ] {
        fs::write(repo.join(path), text)?;
    }
    common::git(&repo, &["add", "."])?;
    common::git(&repo, &["commit", "-m", "Seed projects"])?;
    fs::write(repo.join("AGENTS.md"), "Uncommitted convention")?;
    let svc = common::Service::new(tmp.path())?;
    let run = svc.post("/runs", &serde_json::json!({"path":app,"prompt":"Review notes","coordinator":"first","workers":["writer"]}))?;
    let url = common::run_path(&run)?;
    let turn = common::until(common::TIMEOUT, || {
        Ok(common::rows(&svc.get(&url)?["turns"])
            .iter()
            .find(|t| t["role"] == "plan")
            .cloned())
    })?;
    let file = svc
        .state
        .join("runs")
        .join(run["id"].as_str().unwrap())
        .join("turns")
        .join(turn["id"].as_str().unwrap())
        .join("job.json");
    let job: Value = serde_json::from_slice(&fs::read(file)?)?;
    let checkout = svc
        .state
        .join("runs")
        .join(run["id"].as_str().unwrap())
        .join("integration")
        .join("apps/notes[2]")
        .canonicalize()?;
    assert_eq!(job["request"]["dir"], checkout.to_str().unwrap());
    assert_eq!(
        fs::read_to_string(checkout.join("AGENTS.md"))?,
        "Notes convention"
    );
    let advice = svc.post(
        "/advice",
        &serde_json::json!({"profile":"first","path":app,
        "prompt":"Report the fixture project instructions"}),
    )?;
    assert_eq!(advice, "Notes convention");
    let prompt = job["request"]["prompt"].as_str().context("plan prompt")?;
    assert!(prompt.contains("apps/notes[2]/src.txt"));
    assert!(!prompt.contains("apps/notes2.txt"));
    for convention in ["Root convention", "Apps convention", "Notes convention"] {
        assert!(prompt.contains(convention), "{convention} missing");
    }
    assert!(!prompt.contains("Uncommitted convention"));
    Ok(())
}

#[test]
fn notifies_cli_and_workbench_when_a_newer_release_is_available() -> Result<()> {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let tmp = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let endpoint = format!("http://{addr}/releases/latest");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            let Ok(mut sock) = incoming else {
                break;
            };
            let mut reader = BufReader::new(&sock);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
            }
            let body = serde_json::json!({
                "tag_name": "v9.1.0",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/mrdavey/pantheon-local/releases/tag/v9.1.0"
            })
            .to_string();
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });

    let svc = common::Service::with_env(
        tmp.path(),
        [("SWARM_UPDATE_URL".into(), PathBuf::from(&endpoint))].into(),
    )?;
    let expected = serde_json::json!({
        "current": env!("CARGO_PKG_VERSION"),
        "latest": "9.1.0",
        "url": "https://github.com/mrdavey/pantheon-local/releases/tag/v9.1.0"
    });
    let report = svc.get("/setup/status")?;
    assert_eq!(report["setup"]["update"], expected);
    assert_eq!(svc.get("/setup")?["update"], expected);

    let status_out = Command::new(env!("CARGO_BIN_EXE_swarm"))
        .arg("status")
        .env("SWARM_STATE_DIR", &svc.state)
        .env("SWARM_UPDATE_URL", &endpoint)
        .output()?;
    assert!(status_out.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&status_out.stdout)?,
        serde_json::json!([])
    );
    let status_err = String::from_utf8(status_out.stderr)?;
    assert!(
        status_err.contains("Update available: Pantheon Local v9.1.0")
            && status_err.contains("https://github.com/mrdavey/pantheon-local/releases/tag/v9.1.0"),
        "{status_err}"
    );

    let doctor_out = Command::new(env!("CARGO_BIN_EXE_swarm"))
        .arg("doctor")
        .env("SWARM_STATE_DIR", &svc.state)
        .env("SWARM_UPDATE_URL", &endpoint)
        .output()?;
    assert!(doctor_out.status.success());
    let doctor_err = String::from_utf8(doctor_out.stderr)?;
    assert!(
        doctor_err.contains("Update available: Pantheon Local v9.1.0"),
        "{doctor_err}"
    );

    stop.store(true, Ordering::Release);
    let _ = TcpStream::connect(addr);
    let _ = server.join();
    Ok(())
}

#[test]
fn foreground_launcher_keeps_the_link_and_updates_on_screen() -> Result<()> {
    use std::io::Write;

    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let transcript = tmp.path().join("terminal");
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let opened = tmp.path().join("opened");
    let opener = tmp.path().join(opener);
    fs::write(
        &opener,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$TEST_BROWSER_LOG\"\nexit 1\n",
    )?;
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o700))?;
    fs::create_dir(&state)?;
    let project = common::repo(&tmp.path().join("project"))?;
    common::git(&project, &["commit", "--allow-empty", "-m", "Base"])?;
    let gate = tmp.path().join("milestone-gate");
    let profile =
        serde_json::json!({"kind":"custom","executable":common::example("fixture-agent")?});
    fs::write(
        state.join("profiles.json"),
        serde_json::to_vec(&serde_json::json!({
            "profiles":{"first":profile,"writer":profile,"writer-two":profile}
        }))?,
    )?;
    let release = "https://github.com/mrdavey/pantheon-local/releases/tag/v9.1.0";
    fs::write(
        state.join("update-check.json"),
        serde_json::to_vec(
            &serde_json::json!({"latest":"9.1.0","checked":jiff::Timestamp::now(),"url":release}),
        )?,
    )?;
    let path = std::env::join_paths(std::iter::once(tmp.path().to_owned()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))?;
    // BSD and util-linux script both give the launcher a controlling terminal.
    let command = r#"stty ixon rows 31 cols 84; exec "$PANTHEON_TEST_BIN""#;
    let launch_terminal = |transcript: &std::path::Path, reduce_motion: bool| -> Result<Daemon> {
        let mut script = Command::new("script");
        if cfg!(target_os = "macos") {
            script.args(["-q", "/dev/null", "/bin/sh", "-c", command]);
        } else {
            script.args(["-q", "-e", "-c", command, "/dev/null"]);
        }
        Ok(Daemon(
            script
                .env("PANTHEON_TEST_BIN", env!("CARGO_BIN_EXE_swarm"))
                .env("PATH", &path)
                .env("TERM", "xterm-256color")
                .env_remove("SWARM_PLAIN")
                .env("REDUCE_MOTION", if reduce_motion { "1" } else { "0" })
                .env("SWARM_TEST_MILESTONE_GATE", &gate)
                .env_remove("NO_COLOR")
                .env("SWARM_STATE_DIR", &state)
                .env("SWARM_UPDATE_URL", "http://127.0.0.1:1")
                .env("TEST_BROWSER_LOG", &opened)
                .stdin(Stdio::piped())
                .stdout(fs::File::create(transcript)?)
                .spawn()?,
        ))
    };
    let mut daemon = launch_terminal(&transcript, false)?;
    let session = metadata(&mut daemon, &state.join("service.json"))?;
    let wait_text = |transcript: &std::path::Path, needle: &str| -> Result<String> {
        let start = Instant::now();
        loop {
            let data = fs::read(transcript)?;
            let text = String::from_utf8_lossy(&data);
            if text.contains(needle) {
                return Ok(text.into_owned());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "terminal did not render {needle:?}"
            );
            thread::sleep(Duration::from_millis(30));
        }
    };
    let first = wait_text(&transcript, "Stop service")?;
    for key in ["Enter", "Ctrl+C"] {
        assert!(first.contains(&format!("\x1b[1;36m{key}\x1b[0m")));
    }
    for description in ["Open browser", "Stop service"] {
        assert!(first.contains(&format!("H  {description}")));
    }
    assert!(first.contains("Workbench online"));
    assert!(first.contains("\x1b[?1049h"));
    let token = session["token"].as_str().context("session token")?;
    assert!(first.contains("Keep this window open while using Pantheon Local."));
    wait_text(&transcript, "Browser did not open")?;
    let updates = wait_text(&transcript, "Update available · v9.1.0")?;
    assert!(updates.contains(release));
    let opened_once = fs::read_to_string(&opened)?;
    let signed = opened_once.trim_end();
    assert!(signed.contains(token));
    let origin = session["url"].as_str().context("workbench URL")?;
    let terminal_link = format!("\x1b]8;;{signed}\x1b\\{origin}\x1b]8;;\x1b\\");
    assert!(first.contains(&terminal_link));
    assert!(!first.replace(&terminal_link, origin).contains(token));
    let session_check = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?
        .get(format!("{origin}/api/session"))
        .bearer_auth(token);
    // XOFF pauses terminal output while the browser keeps using the daemon.
    daemon.0.stdin.as_mut().unwrap().write_all(b"\x13")?;
    thread::sleep(Duration::from_millis(350));
    let during_pause = session_check.try_clone().unwrap().send();
    daemon.0.stdin.as_mut().unwrap().write_all(b"\x11\n")?;
    assert_eq!(during_pause?.status(), 204);
    let start = Instant::now();
    while fs::read_to_string(&opened)?.lines().count() < 2 {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "Enter did not reopen the browser"
        );
        thread::sleep(Duration::from_millis(30));
    }
    assert!(
        fs::read_to_string(&opened)?
            .lines()
            .all(|target| target == signed)
    );
    assert!(!String::from_utf8_lossy(&fs::read(&transcript)?).contains("\x1b[?1049l"));
    assert_eq!(session_check.send()?.status(), 204);
    let second_log = tmp.path().join("second-terminal");
    let mut attached = launch_terminal(&second_log, true)?;
    let second = wait_text(&second_log, "Close view")?;
    assert!(second.contains(&terminal_link));
    assert!(second.contains("Keep the service window open."));
    wait_text(&transcript, "No runs yet")?;
    wait_text(&second_log, "No runs yet")?;
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let run: Value = client.post(format!("{origin}/api/runs")).bearer_auth(token)
        .json(&serde_json::json!({"path":project,"prompt":"Count concurrent agents","coordinator":"first",
            "workers":["writer","writer-two"],"delivery":"review"})).send()?.error_for_status()?.json()?;
    let id = run["id"].as_str().context("run ID")?;
    let label = format!("Run {} · In progress", &id[..6]);
    let read_run = || -> Result<Value> {
        Ok(client
            .get(format!("{origin}/api/runs/{id}"))
            .bearer_auth(token)
            .send()?
            .error_for_status()?
            .json()?)
    };
    // Preparing three Git checkouts can take longer than rendering a frame.
    // Keep the workers at the gate until both terminals show the live count.
    common::until(common::TIMEOUT, || {
        let run = read_run()?;
        let running = common::rows(&run["turns"])
            .iter()
            .filter(|turn| turn["state"] == "running" && turn["role"] == "worker")
            .count();
        Ok((running == 3).then_some(()))
    })
    .context("three concurrent workers did not reach the gate")?;
    for log in [&transcript, &second_log] {
        let working = wait_text(log, "3 agents working")?;
        assert!(working.contains(&label));
        assert!(working.contains("Settled tokens 5"));
    }
    fs::write(gate, "")?;
    let settled = common::until(common::TIMEOUT, || {
        let run = read_run()?;
        Ok((run["state"] == "review"
            && common::rows(&run["turns"])
                .iter()
                .all(|t| t["state"] != "running"))
        .then_some(run))
    })?;
    let total = settled["tokens"].as_u64().context("settled tokens")?;
    assert!(total > 5);
    for log in [&transcript, &second_log] {
        wait_text(log, &format!("0 agents working  ·  Settled tokens {total}"))?;
        wait_text(log, "Ready to review")?;
    }
    attached.0.stdin.as_mut().unwrap().write_all(b"\x03")?;
    wait_text(&second_log, "Terminal view closed.")?;
    wait_text(&second_log, "\x1b[?1049l")?;
    assert!(state.join("service.json").is_file());
    daemon.0.stdin.as_mut().unwrap().write_all(b"\x03")?;
    let start = Instant::now();
    while daemon.0.try_wait()?.is_none() {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "Ctrl+C did not return to the shell"
        );
        thread::sleep(Duration::from_millis(30));
    }
    // A nonblocking animation frame can end midway through a glyph under backpressure.
    let bytes = fs::read(&transcript)?;
    let exit_text = String::from_utf8_lossy(&bytes);
    let after_screen = exit_text
        .rsplit_once("\x1b[?1049l")
        .context("alternate screen not restored")?
        .1;
    assert!(
        after_screen.contains("Local service stopped.")
            && after_screen.contains("Thanks for using Pantheon Local.")
            && after_screen.contains("You can now close this window.")
    );
    assert!(!state.join("service.json").exists());
    Ok(())
}
