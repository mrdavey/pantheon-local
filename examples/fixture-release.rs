//! Disposable filesystem implementation of the release adapter protocol.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
fn field<'a>(request: &'a Value, name: &str) -> Result<&'a str> {
    request[name]
        .as_str()
        .with_context(|| format!("missing {name}"))
}
fn main() -> Result<()> {
    let phase = env::args().nth(1).context("missing release phase")?;
    let req: Value = serde_json::from_reader(io::stdin().lock())?;
    let artifact = Path::new(field(&req, "artifact")?);
    // Browser tests can pause their own adapter before and after the build.
    // The build process never receives deployment environment variables.
    if matches!(phase.as_str(), "build" | "status") {
        let gate = env::current_exe()?.with_extension(format!("wait-for-{phase}"));
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while gate.exists() {
            ensure!(
                std::time::Instant::now() < deadline,
                "release {phase} timed out"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
    match phase.as_str() {
        "build" => {
            fs::copy(
                Path::new(field(&req, "source")?).join("result.txt"),
                artifact,
            )?;
        }
        "verify" => ensure!(
            format!("sha256:{:x}", Sha256::digest(fs::read(artifact)?)) == field(&req, "digest")?,
            "artifact digest mismatch"
        ),
        "status" | "deploy" | "rollback" => {
            let live = env::var("SWARM_TEST_LIVE")?;
            let marker = |suffix: &str| PathBuf::from(format!("{live}.{suffix}"));
            match phase.as_str() {
                "status" => {
                    ensure!(!marker("unavailable").exists(), "status unavailable");
                    let status = fs::read_to_string(&live)?;
                    let recover = marker("recover-after-read").exists();
                    if marker("replace-after-read").exists() {
                        fs::rename(marker("replace-after-read"), &live)?;
                    } else if recover || marker("degrade-after-read").exists() {
                        let mut receipt: Value = serde_json::from_str(&status)?;
                        receipt["healthy"] = json!(recover);
                        fs::write(&live, serde_json::to_vec(&receipt)?)?;
                    }
                    print!("{status}")
                }
                "deploy" => {
                    if marker("forbid-promotion").exists() {
                        fs::write(marker("unexpected-promotion"), "")?;
                        bail!("unexpected deployment")
                    }
                    fs::write(&live,json!({"digest":field(&req,"digest")?,"healthy":!marker("unhealthy").exists()}).to_string())?;
                    if marker("interrupt").exists() {
                        thread::sleep(Duration::from_secs(4));
                        bail!("deployment interrupted")
                    }
                }
                _ => fs::write(
                    &live,
                    json!({"digest":field(&req,"previous")?,"healthy":true}).to_string(),
                )?,
            }
        }
        _ => bail!("unknown release phase {phase}"),
    }
    Ok(())
}
