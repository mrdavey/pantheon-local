use super::*;

fn folder_name(run: &Value) -> String {
    format!("Pantheon work {}", s(run, "id"))
}

fn marker(token: &str) -> String {
    if token.is_empty() {
        // Project-side folders from earlier versions have just this ignore rule.
        "*\n".into()
    } else {
        format!("# Pantheon workspace {token}\n*\n")
    }
}

pub(super) fn create(run: &mut Value, project: &Path) -> Result<tempfile::TempDir> {
    let token = uid();
    let mut name = folder_name(run);
    if project.join(&name).symlink_metadata().is_ok() {
        // A developer may have restored a previous round's folder from Trash.
        name = format!("{name} {token}");
    }
    let directory = tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempdir_in(project)?;
    fs::write(directory.path().join(".gitignore"), marker(&token))?;
    run["worker_folder"] = json!(directory.path());
    run["worker_folder_token"] = json!(token);
    run["worker_cleanup_error"] = Value::Null;
    Ok(directory)
}

fn owned_folder_exists(run: &Value, folder: &Path) -> Result<bool> {
    let project = project::subdir(
        Path::new(s(&run["repo"], "Root")),
        s(&run["repo"], "Subdir"),
    )?;
    let name = folder_name(run);
    let token = s(run, "worker_folder_token");
    ensure!(
        folder.parent() == Some(project.as_path())
            && (run["worker_folder"].is_null() || Path::new(s(run, "working_folder")) == project)
            && (folder == project.join(&name)
                || (!token.is_empty() && folder == project.join(format!("{name} {token}")))),
        "the saved worker folder does not match this project and run"
    );
    let metadata = match folder.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    ensure!(metadata.is_dir(), "the worker folder has been replaced");
    let ignore = folder.join(".gitignore");
    let metadata = ignore.symlink_metadata()?;
    let expected = marker(token);
    ensure!(
        metadata.is_file()
            && metadata.len() == expected.len() as u64
            && fs::read(ignore)? == expected.as_bytes(),
        "the worker folder or its ownership marker has changed"
    );
    Ok(true)
}

pub(super) fn check_folder(run: &Value, folder: &Path) -> Result<()> {
    ensure!(
        owned_folder_exists(run, folder)?,
        "the worker folder is missing"
    );
    Ok(())
}

// A follow-up may start before cleanup retries or after it kept a folder.
// Leave the old tasks' paths intact and allocate a fresh folder on demand.
pub(super) fn detach_landed_folder(run: &mut Value) {
    if run["state"] == "landed" && run["worker_folder"].is_string() {
        run["worker_folder"] = Value::Null;
        run["worker_folder_token"] = Value::Null;
        run["worker_cleanup_error"] = Value::Null;
    }
}

fn trash_workspace(run: &Value, folder: &Path) -> Result<()> {
    if !owned_folder_exists(run, folder)? {
        return Ok(());
    }
    ensure!(
        project::git(
            s(&run["repo"], "Root"),
            &[
                "--literal-pathspecs",
                "ls-files",
                "-z",
                "--",
                folder.to_str().context("invalid worker path")?
            ]
        )?
        .is_empty(),
        "the project tracks files in the worker folder"
    );
    let context = trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    let context = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = context;
        context.set_delete_method(DeleteMethod::NsFileManager);
        context
    };
    context
        .delete(folder)
        .context("could not move the worker folder to Trash")
}

impl Engine {
    pub(super) fn check_worker_workspace(&self, run: &Value, dir: &str) -> Result<()> {
        let parent = Path::new(dir)
            .parent()
            .context("missing worker checkout path")?;
        // Earlier project-side runs stored the worker folder in working_folder.
        // Older still, checkouts were kept under the private run directory.
        if let Some(folder) = run["worker_folder"]
            .as_str()
            .or(run["working_folder"].as_str())
        {
            ensure!(parent == Path::new(folder), "worker checkout has moved");
            check_folder(run, parent)?;
        } else if run["repo"]["Root"].is_string() {
            ensure!(
                parent == self.root(run).join("work"),
                "worker checkout has moved"
            );
        }
        project::check_private_clone(dir, "worker")
    }

    pub(super) fn cleanup_landed_workspace(&self, run: &mut Value) -> Result<()> {
        let Some(path) = run["worker_folder"].as_str() else {
            return Ok(());
        };
        if run["state"] != "landed"
            || !s(run, "landing").is_empty()
            || !run["worker_cleanup_error"].is_null()
            || a(&run["turns"])
                .iter()
                .any(|t| t["role"] == "worker" && t["state"] == "running")
        {
            return Ok(());
        }
        let folder = PathBuf::from(path);
        if let Err(error) = trash_workspace(run, &folder) {
            eprintln!("Worker folder kept at {}: {error:#}", folder.display());
            run["worker_cleanup_error"] = json!(format!("{error:#}"));
            return self.save(run, "worker-folder-kept");
        }
        for task in run["tasks"].as_array_mut().into_iter().flatten() {
            if Path::new(s(task, "workspace")).parent() == Some(&folder) {
                task["workspace"] = Value::Null;
            }
        }
        detach_landed_folder(run);
        self.save(run, "worker-folder-cleaned")
    }
}
