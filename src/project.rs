mod snapshot;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
pub use snapshot::snapshot;
use std::{
    env, fs,
    io::{Read, Seek},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Repository {
    pub root: String,
    pub common: String,
    pub subdir: String,
    pub head: String,
    pub target: String,
}

fn git_command(dir: &str) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir);
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.env("LC_ALL", "C");
    cmd
}

/// Drop the launcher's repository context from child agents while preserving
/// their normal Git authentication, global preferences and signing setup.
pub(crate) fn clear_git_context(cmd: &mut Command) {
    // Git's rev-parse --local-env-vars, plus namespaces and receive hooks.
    for key in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NAMESPACE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_QUARANTINE_PATH",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        cmd.env_remove(key);
    }
}

fn folder_access_error(path: &Path) -> anyhow::Error {
    let help = if cfg!(target_os = "macos") {
        "Allow the launching terminal to access this folder in System Settings → Privacy & Security → Files & Folders, or choose another folder."
    } else {
        "Check the folder permissions or choose another folder."
    };
    anyhow::anyhow!("Cannot access {}. {help}", path.display())
}

fn output(cmd: &mut Command) -> Result<String> {
    let cwd = cmd.get_current_dir().unwrap_or(Path::new(".")).to_owned();
    let out = cmd.output().map_err(|err| {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            folder_access_error(&cwd)
        } else {
            anyhow::anyhow!("Could not start Git in {}: {err}", cwd.display())
        }
    })?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success()
        && stderr.contains("current working directory")
        && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied"))
    {
        return Err(folder_access_error(&cwd));
    }
    ensure!(
        out.status.success(),
        "Git failed ({}): {}{}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim_end(),
        String::from_utf8_lossy(&out.stdout).trim_end()
    );
    let mut value =
        String::from_utf8(out.stdout).context("Git returned a non-UTF-8 path or response")?;
    if value.ends_with('\n') {
        value.pop();
    }
    Ok(value)
}

pub fn git(dir: &str, args: &[&str]) -> Result<String> {
    output(git_command(dir).args(args))
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("project path must be valid UTF-8")
}

fn common_dir(repo: &str) -> Result<String> {
    git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
}

pub fn discover(path: &str) -> Result<Repository> {
    let path = fs::canonicalize(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            folder_access_error(Path::new(path))
        } else {
            anyhow::anyhow!("Cannot open project folder {path}: {err}")
        }
    })?;
    fs::read_dir(&path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            folder_access_error(&path)
        } else {
            anyhow::anyhow!("Cannot read project folder {}: {err}", path.display())
        }
    })?;
    let root = git(path_text(&path)?, &["rev-parse", "--show-toplevel"])?;
    let common = common_dir(&root)?;
    let target = git(&root, &["symbolic-ref", "--quiet", "HEAD"]).unwrap_or_default();
    let head = match head(&root) {
        Ok(v) => v,
        Err(e) if !target.is_empty() && e.to_string().contains("Needed a single revision") => {
            String::new()
        }
        Err(e) => return Err(e),
    };
    let subdir = path_text(path.strip_prefix(&root)?)?;
    Ok(Repository {
        root,
        common,
        head,
        target,
        subdir: if subdir.is_empty() { "." } else { subdir }.into(),
    })
}

fn check_initial_files(mut git: Command, root: &str, selected: &Path) -> Result<()> {
    let entries = git
        .args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "-z",
        ])
        .output()?;
    ensure!(
        entries.status.success(),
        "Cannot check initial files in {root}: {}",
        String::from_utf8_lossy(&entries.stderr).trim()
    );
    if !entries.stdout.is_empty() {
        let location = if Path::new(root) == selected {
            format!("{root} contains files and has no commits.")
        } else {
            format!(
                "{} belongs to the Git repository at {root}, which contains files and has no commits.",
                selected.display()
            )
        };
        bail!(
            "{location} Choose a separate empty project folder, select files in Advanced settings → Initial import files (CLI: --import), or commit them in Git."
        );
    }
    Ok(())
}

fn git_probe(root: &str, metadata: &Path) -> Result<Command> {
    git(root, &["init", "--bare", "--quiet", path_text(metadata)?])?;
    let mut cmd = git_command(root);
    cmd.arg("--git-dir")
        .arg(metadata)
        .arg("--work-tree")
        .arg(root);
    Ok(cmd)
}

/// List the same untracked, nonignored files Git will accept for the first commit.
pub fn initial_choices(path: &str) -> Result<serde_json::Value> {
    let selected =
        fs::canonicalize(path).with_context(|| format!("Cannot open project folder {path}"))?;
    let temp;
    let (root, mut cmd) = match discover(path) {
        Ok(repo) => {
            ensure!(
                repo.head.is_empty(),
                "This project already has a commit. Workers start from the committed files."
            );
            ensure!(
                git(&repo.root, &["ls-files", "-z"])?.is_empty(),
                "Create the initial commit in Git to preserve your staged work."
            );
            let cmd = git_command(&repo.root);
            (repo.root, cmd)
        }
        Err(err) if err.to_string().contains("not a git repository") => {
            let root = path_text(&selected)?;
            temp = tempfile::tempdir()?;
            let cmd = git_probe(root, temp.path())?;
            (root.to_owned(), cmd)
        }
        Err(err) => return Err(err),
    };
    let names = output(cmd.args(["ls-files", "--others", "--exclude-standard", "-z"]))?;
    let files: Vec<_> = names
        .split_terminator('\0')
        .filter(|name| !name.ends_with('/'))
        .collect();
    Ok(serde_json::json!({"root": root, "files": files}))
}

fn validate_import_paths(root: &str, files: &[String]) -> Result<()> {
    for file in files {
        let local = Path::new(file);
        ensure!(
            !file.is_empty()
                && local
                    .components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
            "initial import requires a repo-relative file: {file}"
        );
        let info = fs::symlink_metadata(Path::new(root).join(local))?;
        ensure!(
            info.is_file() || info.is_symlink(),
            "initial import requires a file"
        );
    }
    Ok(())
}

pub fn subdir(base: &Path, relative: &str) -> Result<PathBuf> {
    let base = base
        .canonicalize()
        .context("output folder is unavailable")?;
    let rel = Path::new(if relative.is_empty() { "." } else { relative });
    ensure!(
        rel.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "invalid output folder"
    );
    let folder = base
        .join(rel)
        .canonicalize()
        .context("project folder is unavailable")?;
    ensure!(
        folder.starts_with(&base) && folder.is_dir(),
        "invalid output folder"
    );
    Ok(folder)
}

/// Git omits empty folders. Recreate a selected folder inside the private
/// checkout without following a symlink introduced on a different base.
pub fn checkout_subdir(base: &Path, relative: &str) -> Result<PathBuf> {
    ensure!(
        base.symlink_metadata()?.is_dir(),
        "private checkout has been replaced"
    );
    let mut dir = base
        .canonicalize()
        .context("project checkout is unavailable")?;
    for component in Path::new(relative).components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) => dir.push(name),
            _ => bail!("invalid project subdirectory"),
        }
        match fs::symlink_metadata(&dir) {
            Ok(entry) => ensure!(entry.is_dir(), "invalid project folder {}", dir.display()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&dir)?,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(dir)
}

pub fn within_scope(path: &str, scopes: &[String]) -> bool {
    let clean = |s: &str| -> PathBuf {
        Path::new(s)
            .components()
            .filter(|c| !matches!(c, Component::CurDir))
            .collect()
    };
    let target = clean(path);
    scopes.is_empty() || scopes.iter().any(|s| target.starts_with(clean(s)))
}

pub fn open(path: &str, files: &[String], initialize: bool) -> Result<Repository> {
    let repo = match discover(path) {
        Ok(repo) => repo,
        Err(err) if initialize && err.to_string().contains("not a git repository") => {
            let canonical = fs::canonicalize(path)?;
            for ancestor in canonical.ancestors() {
                match fs::symlink_metadata(ancestor.join(".git")) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    _ => bail!(
                        "cannot open enclosing Git metadata in {}",
                        ancestor.display()
                    ),
                }
            }
            let root = path_text(&canonical)?;
            if !files.is_empty() || fs::read_dir(&canonical)?.next().transpose()?.is_some() {
                let metadata = tempfile::tempdir()?;
                let mut probe = git_probe(root, metadata.path())?;
                if files.is_empty() {
                    check_initial_files(probe, root, &canonical)?;
                } else {
                    validate_import_paths(root, files)?;
                    output(
                        probe
                            .args(["--literal-pathspecs", "add", "--dry-run", "--"])
                            .args(files),
                    )?;
                }
            }
            git(root, &["init", "--quiet"])?;
            discover(path)?
        }
        Err(e) => return Err(e),
    };
    if !repo.head.is_empty() {
        ensure!(
            files.is_empty(),
            "initial files are only accepted on an unborn branch"
        );
        return Ok(repo);
    }
    ensure!(initialize, "initialize or commit a base before starting");
    ensure!(
        git(&repo.root, &["ls-files", "-z"])?.is_empty(),
        "create the initial commit in Git to preserve your staged work"
    );
    if files.is_empty() {
        check_initial_files(
            git_command(&repo.root),
            &repo.root,
            &fs::canonicalize(path)?,
        )?;
    }
    let scratch = tempfile::tempdir()?;
    let indexed = |args: &[&str]| {
        output(
            git_command(&repo.root)
                .env("GIT_INDEX_FILE", scratch.path().join("index"))
                .args(args),
        )
    };
    validate_import_paths(&repo.root, files)?;
    if !files.is_empty() {
        let mut args = vec!["--literal-pathspecs", "add", "--"];
        args.extend(files.iter().map(String::as_str));
        indexed(&args)?;
    }
    indexed(&[
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "Establish the project base",
    ])?;
    if !files.is_empty() {
        let mut args = vec!["--literal-pathspecs", "reset", "--quiet", "HEAD", "--"];
        args.extend(files.iter().map(String::as_str));
        git(&repo.root, &args).map_err(|err| anyhow::anyhow!(
            "The first commit was saved. Restore the selected index entries from HEAD after resolving this Git error, then retry without initial import files. {err}"
        ))?;
    }
    discover(path)
}

pub fn clone_repo(source: &str, dir: &str, base: &str, branch: &str) -> Result<()> {
    let parent = Path::new(dir).parent().context("missing clone parent")?;
    fs::create_dir_all(parent)?;
    git(
        path_text(parent)?,
        &[
            "clone",
            "--no-local",
            "--no-checkout",
            "--quiet",
            "--",
            source,
            dir,
        ],
    )?;
    fetch(dir, source, base)?;
    git(dir, &["checkout", "--quiet", "-B", branch, base])?;
    git(dir, &["remote", "remove", "origin"])?;
    Ok(())
}

/// A missing .git in a nested checkout makes Git silently use the developer's
/// repository. Also reject linked worktrees and redirected work trees or refs.
pub(crate) fn check_private_clone(dir: &str, role: &str) -> Result<()> {
    let path = Path::new(dir);
    ensure!(
        path.symlink_metadata().is_ok_and(|entry| entry.is_dir())
            && path
                .join(".git")
                .symlink_metadata()
                .is_ok_and(|entry| entry.is_dir()),
        "{role} checkout or its .git directory is missing or has been replaced: {dir}"
    );
    let root = path.canonicalize()?;
    let root = path_text(&root)?;
    let locations = git(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ],
    )?;
    ensure!(
        locations == format!("{root}\n{root}/.git\n{root}/.git"),
        "{role} checkout no longer has its own Git repository: {dir}"
    );
    Ok(())
}

/// Resolve the saved integration checkout before reusing it for agents or Git.
pub(crate) fn integration(run_dir: &Path) -> Result<String> {
    ensure!(
        run_dir.symlink_metadata()?.is_dir(),
        "run directory has been replaced"
    );
    let path = run_dir.join("integration");
    let dir = path_text(&path)?;
    check_private_clone(dir, "integration")?;
    Ok(dir.to_owned())
}

pub fn apply_commit_policy(source: &str, target: &str) -> Result<()> {
    for key in [
        "user.name",
        "user.email",
        "user.signingkey",
        "commit.gpgsign",
        "gpg.format",
        "gpg.program",
        "gpg.ssh.program",
    ] {
        if let Ok(val) = git(source, &["config", "--get", key]) {
            git(target, &["config", "--local", key, &val])?;
        }
    }
    let hooks = git(
        source,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?;
    git(target, &["config", "--local", "core.hooksPath", &hooks])?;
    Ok(())
}
pub fn head(dir: &str) -> Result<String> {
    git(dir, &["rev-parse", "--verify", "HEAD^{commit}"])
}
pub fn status(dir: &str) -> Result<String> {
    git(
        dir,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
    )
}
pub fn is_ancestor(dir: &str, base: &str, sha: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", base, sha]).is_ok()
}
pub enum HandoffBase<'a> {
    Milestone(&'a str),
    Merge { head: &'a str, source: &'a Path },
}

/// Record only the worker's explicit handoff, leaving unrelated index entries alone.
pub fn commit_handoff(
    dir: &str,
    handoff: HandoffBase,
    task: &str,
    turn: &str,
    files: &[String],
    scopes: &[String],
    summary: &str,
) -> Result<String> {
    ensure!(
        !files.is_empty() && !summary.trim().is_empty(),
        "a ready milestone needs reviewed files and a validation summary"
    );
    for file in files {
        let path = Path::new(file);
        ensure!(
            !file.is_empty()
                && path.components().all(|c| {
                    matches!(c, Component::Normal(name) if !name.eq_ignore_ascii_case(".git"))
                }),
            "invalid handoff path {file:?}"
        );
        ensure!(
            within_scope(file, scopes),
            "handoff path {file:?} is outside the assigned scope"
        );
        match fs::symlink_metadata(Path::new(dir).join(path)) {
            Ok(metadata) => ensure!(
                metadata.is_file() || metadata.is_symlink(),
                "handoff requires individual files: {file:?}"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    let (base, merge) = match handoff {
        HandoffBase::Milestone(base) => (base, None),
        HandoffBase::Merge { head: base, source } => {
            let source = path_text(source)?;
            let incoming = git(source, &["rev-parse", "--verify", "MERGE_HEAD^{commit}"])?;
            ensure!(head(source)? == base, "the original merge base changed");
            let conflicts = conflicted_paths(source)?;
            ensure!(
                !conflicts.is_empty() && conflicts.iter().all(|path| files.contains(path)),
                "review and name every conflicted file in the merge handoff"
            );
            (base, Some((source, incoming)))
        }
    };
    let receipt = format!("Pantheon-Turn: {turn}");
    let current = head(dir)?;
    if current == base {
        let scratch = tempfile::tempdir()?;
        let indexed = |args: &[&str]| {
            output(
                git_command(dir)
                    .env("GIT_INDEX_FILE", scratch.path().join("index"))
                    .args(args),
            )
        };
        let merge_head = Path::new(dir).join(".git/MERGE_HEAD");
        if let Some((source, incoming)) = &merge {
            ensure!(
                fs::read_to_string(merge_head)?.trim_end() == incoming,
                "worker merge parents changed before the handoff"
            );
            // Start with the coordinator's clean auto-merges and original conflict stages.
            // Extra staged changes in the worker checkout must stay out of the commit.
            let entries = scratch.path().join("merge-entries");
            output(
                git_command(source)
                    .args(["ls-files", "--stage", "-z"])
                    .stdout(fs::File::create(&entries)?),
            )?;
            output(
                git_command(dir)
                    .env("GIT_INDEX_FILE", scratch.path().join("index"))
                    .args(["update-index", "-z", "--index-info"])
                    .stdin(fs::File::open(entries)?),
            )?;
        } else {
            ensure!(
                !merge_head.try_exists()?,
                "unexpected merge in an ordinary milestone"
            );
            indexed(&["read-tree", base])?;
        }
        let mut add = vec!["--literal-pathspecs", "add", "--"];
        add.extend(files.iter().map(String::as_str));
        indexed(&add)?;
        if let Some((source, _)) = &merge {
            let entries = ["ls-files", "--stage", "-z"];
            let unreported = |list: String| {
                paths(list)
                    .into_iter()
                    .filter(|entry| {
                        !entry
                            .split_once('\t')
                            .is_some_and(|(_, path)| files.iter().any(|file| file == path))
                    })
                    .collect::<Vec<_>>()
            };
            ensure!(
                unreported(indexed(&entries)?) == unreported(git(source, &entries)?),
                "merge handoff must name each changed file"
            );
            let mut check = vec![
                "-c",
                "core.whitespace=-blank-at-eol,-blank-at-eof,-space-before-tab",
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--check",
                base,
                "--",
            ];
            check.extend(files.iter().map(String::as_str));
            indexed(&check).context("check the reviewed merge resolution")?;
        } else {
            let staged = paths(indexed(&[
                "diff",
                "--cached",
                "--no-renames",
                "--name-only",
                "-z",
                base,
            ])?);
            ensure!(
                !staged.is_empty() && staged.iter().all(|path| files.contains(path)),
                "handoff must name each changed file"
            );
        }
        indexed(&[
            "commit",
            "-m",
            &format!("Complete {task}"),
            "-m",
            summary,
            "-m",
            &receipt,
        ])?;
    } else {
        // A restart may replay the handoff between committing and recording its receipt.
        ensure!(
            git(dir, &["show", "-s", "--format=%P", &current])?
                == merge.as_ref().map_or_else(
                    || base.to_owned(),
                    |(_, incoming)| format!("{base} {incoming}")
                )
                && git(dir, &["show", "-s", "--format=%B", &current])?
                    .trim_end()
                    .ends_with(&receipt),
            "worker HEAD changed before the handoff"
        );
    }
    let mut reset = vec!["--literal-pathspecs", "reset", "--quiet", "HEAD", "--"];
    reset.extend(files.iter().map(String::as_str));
    git(dir, &reset)?;
    head(dir)
}

/// Accept an abbreviated object ID only when Git resolves it to this commit alone.
pub fn matches_commit_id(dir: &str, reported: &str, expected: &str) -> Result<bool> {
    if expected.eq_ignore_ascii_case(reported) {
        return Ok(true);
    }
    if !(4..expected.len()).contains(&reported.len())
        || !reported.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(false);
    }
    let prefix = reported.to_ascii_lowercase();
    if !expected.starts_with(&prefix) {
        return Ok(false);
    }
    Ok(git(dir, &["rev-parse", &format!("--disambiguate={prefix}")])? == expected)
}

pub fn reported_milestone(dir: &str, base: &str) -> Result<String> {
    let head = head(dir)?;
    ensure!(
        head != base && is_ancestor(dir, base, &head),
        "milestone must commit a descendant of its assigned base"
    );
    ensure!(
        !git(dir, &["diff", "--name-only", "-z", base, &head])?.is_empty(),
        "milestone has no changed files"
    );
    Ok(head)
}
pub fn milestone(dir: &str, base: &str) -> Result<String> {
    ensure!(
        status(dir)?.is_empty(),
        "milestone contains uncommitted files"
    );
    reported_milestone(dir, base)
}
pub fn import_commit(target: &str, source: &str, sha: &str, reference: &str) -> Result<()> {
    fetch(target, source, sha)?;
    if let Err(e) = git(
        target,
        &["update-ref", reference, sha, &"0".repeat(sha.len())],
    ) {
        ensure!(
            git(target, &["rev-parse", "--verify", reference])
                .ok()
                .as_deref()
                == Some(sha),
            "{e}"
        );
    }
    Ok(())
}
pub fn merge(dir: &str, sha: &str) -> Result<()> {
    git(
        dir,
        // Internal assembly must allow independent milestones to diverge even
        // when the user's merge.ff setting requires fast-forwards.
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "merge",
            "--ff",
            "--no-edit",
            sha,
        ],
    )?;
    Ok(())
}
pub fn diff(dir: &str, base: &str, sha: &str) -> Result<String> {
    git_excerpt(dir, &["diff", "--no-ext-diff", base, sha, "--"], 256 * 1024)
}

// Stop Git once the displayed prefix is available, even for large trees and blobs.
fn git_excerpt(dir: &str, args: &[&str], limit: usize) -> Result<String> {
    let mut errors = tempfile::tempfile()?;
    let mut child = git_command(dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(errors.try_clone()?)
        .spawn()?;
    let mut buffer = Vec::new();
    let read = child
        .stdout
        .take()
        .context("missing Git output")?
        .take(limit as u64 + 1)
        .read_to_end(&mut buffer);
    let truncated = buffer.len() > limit;
    if truncated || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    if truncated {
        buffer.truncate(limit);
        return Ok(format!(
            "{}\n[display truncated]\n",
            String::from_utf8_lossy(&buffer)
        ));
    }
    if !status.success() {
        errors.rewind()?;
        let mut message = Vec::new();
        errors.take(8192).read_to_end(&mut message)?;
        bail!(
            "git {} failed: {}",
            args[0],
            String::from_utf8_lossy(&message).trim_end()
        );
    }
    if buffer.last() == Some(&b'\n') {
        buffer.pop();
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}
pub fn branch_ref(target: &str) -> String {
    if target.starts_with("refs/heads/") {
        target.to_owned()
    } else {
        format!("refs/heads/{target}")
    }
}

/// Never follow a saved project path into an enclosing repository, a moved
/// checkout or a replacement worktree from a different clone.
pub fn check_repository(root: &str, common: &str) -> Result<()> {
    let locations = git(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )?;
    let matches = if common.is_empty() {
        // Older snapshots may only have the working tree path.
        let path = Path::new(root);
        path.symlink_metadata()?.is_dir()
            && locations.starts_with(&format!("{}\n", path_text(&path.canonicalize()?)?))
    } else {
        locations == format!("{root}\n{common}")
    };
    ensure!(
        matches,
        "The selected project or its Git directory has moved. Restore the original checkout to continue."
    );
    Ok(())
}

pub fn target_head(repo: &str, reference: &str) -> Result<String> {
    ensure!(
        reference.starts_with("refs/heads/"),
        "choose a local branch"
    );
    // show-ref follows symbolic refs and can accept a different spelling on
    // case-insensitive disks. Both would bypass worktree branch matching.
    let entry = git(
        repo,
        &[
            "for-each-ref",
            "--count=1",
            "--format=%(refname)%00%(symref)%00%(objecttype)%00%(objectname)",
            reference,
        ],
    )?;
    entry
        .strip_prefix(&format!("{reference}\0\0commit\0"))
        .map(str::to_owned)
        .with_context(|| format!("Choose an existing local branch by its exact name: {reference}"))
}

fn check_landing_checkout(repo: &str, checkout: &str, reference: &str) -> Result<()> {
    // A manually moved worktree can leave a stale registration pointing
    // at another clone with the same branch and base.
    let common = common_dir(repo)?;
    ensure!(
        common_dir(checkout)? == common,
        "target checkout no longer belongs to the selected repository"
    );
    let git_dir = git(checkout, &["rev-parse", "--absolute-git-dir"])?;
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
        "HEAD.lock",
        "index.lock",
    ] {
        ensure!(
            !Path::new(&git_dir).join(name).try_exists()?,
            "target checkout has a Git operation in progress"
        );
    }
    // A fast-forward writes the index and files before locking the branch.
    ensure!(
        !Path::new(&common)
            .join(format!("{reference}.lock"))
            .try_exists()?,
        "target branch is locked by another Git operation"
    );
    Ok(())
}

pub fn land(repo: &str, reference: &str, base: &str, candidate: &str) -> Result<()> {
    let current = target_head(repo, reference)?;
    if current == candidate {
        return Ok(());
    }
    ensure!(current == base, "target moved from {base} to {current}");
    ensure!(
        is_ancestor(repo, base, candidate),
        "candidate cannot fast-forward target"
    );
    let worktrees = git(repo, &["worktree", "list", "--porcelain", "-z"])?;
    let mut target = None;
    for record in worktrees.split("\0\0") {
        let mut fields = record.split('\0');
        let Some(path) = fields
            .next()
            .and_then(|field| field.strip_prefix("worktree "))
        else {
            continue;
        };
        let Some(branch) = fields.find_map(|field| field.strip_prefix("branch ")) else {
            continue;
        };
        if branch == reference {
            ensure!(
                target.is_none(),
                "target branch is checked out in multiple worktrees; keep one checkout before landing"
            );
            target = Some(path);
        } else if branch.to_lowercase() == reference.to_lowercase() {
            // HEAD itself may have been checked out with different casing.
            target_head(repo, branch)?;
        }
    }
    if let Some(checkout) = target {
        check_landing_checkout(repo, checkout, reference)?;
        // Git's no-overwrite fast-forward also checks untracked and ignored paths for collisions.
        check_snapshot(checkout, base).context("target checkout has local changes or moved")?;
        ensure!(
            git(checkout, &["symbolic-ref", "--quiet", "HEAD"])? == reference,
            "target checkout changed branches"
        );
        let branch = reference
            .strip_prefix("refs/heads/")
            .context("choose a local branch")?;
        git(
            checkout,
            &[
                "-c",
                &format!("branch.{branch}.mergeoptions="),
                "merge",
                "--ff-only",
                "--no-overwrite-ignore",
                candidate,
            ],
        )?;
        ensure!(
            target_head(repo, reference)? == candidate,
            "target changed during landing; inspect its current revision"
        );
        return Ok(());
    }
    // A rebase or bisect can reserve a branch while its worktree has detached HEAD.
    // Ask Git to check those reservations before the expected-old-value ref update.
    git(
        repo,
        &[
            "fetch",
            "--dry-run",
            "--no-tags",
            "--no-recurse-submodules",
            ".",
            &format!("{candidate}:{reference}"),
        ],
    )?;
    git(repo, &["update-ref", reference, candidate, base])?;
    Ok(())
}
pub fn planning_files(dir: &str, base: &str, subdir: &str) -> Result<String> {
    let subdir = if subdir.is_empty() { "." } else { subdir };
    git_excerpt(
        dir,
        &[
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "--name-only",
            base,
            "--",
            subdir,
        ],
        12_000,
    )
}
pub fn fetch(dir: &str, source: &str, sha: &str) -> Result<()> {
    git(
        dir,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--",
            source,
            sha,
        ],
    )?;
    Ok(())
}
pub fn planning_guidance(dir: &str, base: &str, path: &str) -> Result<String> {
    git_excerpt(dir, &["cat-file", "blob", &format!("{base}:{path}")], 2_000)
}
pub fn check_snapshot(dir: &str, expected: &str) -> Result<()> {
    ensure!(
        head(dir)? == expected,
        "checkout commit does not match the candidate"
    );
    ensure!(
        git(
            dir,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "--untracked-files=no",
                "--ignore-submodules=none"
            ]
        )?
        .is_empty(),
        "candidate has modifications to tracked files"
    );
    Ok(())
}
fn paths(s: String) -> Vec<String> {
    s.split_terminator('\0').map(str::to_owned).collect()
}
pub fn changed_paths(dir: &str, base: &str, sha: &str) -> Result<Vec<String>> {
    Ok(paths(git(
        dir,
        &["diff", "--no-renames", "--name-only", "-z", base, sha, "--"],
    )?))
}
pub fn repair_changes(unresolved: &str, worker: &str, commit: &str) -> Result<Vec<String>> {
    fetch(unresolved, worker, commit)?;
    Ok(paths(git(
        unresolved,
        &[
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            commit,
            "--",
        ],
    )?))
}
pub fn conflicted_paths(dir: &str) -> Result<Vec<String>> {
    Ok(paths(git(
        dir,
        &["diff", "--name-only", "--diff-filter=U", "-z"],
    )?))
}
pub fn pin(dir: &str, reference: &str, sha: &str) -> Result<()> {
    git(dir, &["update-ref", reference, sha])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn init(dir: &Path) -> Result<&str> {
        let dir = path_text(dir)?;
        git(dir, &["init", "-b", "main"])?;
        for (key, val) in [
            ("user.name", "Fixture"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git(dir, &["config", key, val])?;
        }
        Ok(dir)
    }
    #[test]
    fn initial_picker_matches_git_ignores_and_imports_nested_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = path_text(dir.path())?;
        fs::write(dir.path().join(".gitignore"), "*.tmp\n")?;
        fs::create_dir(dir.path().join("nested"))?;
        fs::write(dir.path().join("nested/two words"), "ok")?;
        fs::write(dir.path().join("hidden.tmp"), "ignored")?;
        let choices = initial_choices(root)?;
        assert_eq!(
            choices["files"],
            serde_json::json!([".gitignore", "nested/two words"])
        );
        assert!(!dir.path().join(".git").exists());
        init(dir.path())?;
        let choices = initial_choices(path_text(&dir.path().join("nested"))?)?;
        assert_eq!(choices["root"], path_text(&fs::canonicalize(root)?)?);
        assert_eq!(choices["files"][1], "nested/two words");
        let repo = open(root, &["nested/two words".into()], true)?;
        assert_eq!(git(&repo.root, &["ls-files"])?, "nested/two words");
        assert!(initial_choices(root).is_err());
        Ok(())
    }
    #[test]
    fn recognizes_only_object_ids_for_the_reported_commit() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = init(tmp.path())?;
        git(dir, &["commit", "--allow-empty", "-m", "Base"])?;
        let base = head(dir)?;
        git(dir, &["commit", "--allow-empty", "-m", "Milestone"])?;
        let sha = head(dir)?;
        let short = git(dir, &["rev-parse", "--short", "HEAD"])?;
        assert!(matches_commit_id(dir, &sha, &sha)?);
        assert!(matches_commit_id(dir, &short, &sha)?);
        for invalid in [&base[..7], &sha[..3], "HEAD", "main", "HEAD^", "--all"] {
            assert!(!matches_commit_id(dir, invalid, &sha)?);
        }
        Ok(())
    }

    #[test]
    fn isolate_milestones_and_preserve_dirty_index() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        let repo = open(dir, &[], true)?;
        fs::create_dir(home.path().join("src"))?;
        fs::write(home.path().join("README"), "mine")?;
        git(dir, &["add", "README"])?;
        fs::write(home.path().join("scratch"), "private")?;
        assert_eq!(
            discover(path_text(&home.path().join("src"))?)?.subdir,
            "src"
        );
        let before = status(dir)?;
        let private = tempfile::tempdir()?;
        let checkout = private.path().join("worker");
        let w = path_text(&checkout)?;
        clone_repo(dir, w, &repo.head, "feature")?;
        apply_commit_policy(dir, w)?;
        fs::write(checkout.join("change"), "implementation")?;
        git(w, &["add", "change"])?;
        git(w, &["commit", "-m", "Change"])?;
        let candidate = milestone(w, &repo.head)?;
        let fetch_head = home.path().join(".git/FETCH_HEAD");
        fs::write(&fetch_head, &repo.head)?;
        import_commit(dir, w, &candidate, "refs/heads/swarm-candidate")?;
        assert_eq!(fs::read_to_string(fetch_head)?, repo.head);
        assert!(land(dir, &repo.target, &repo.head, &candidate).is_err());
        assert_eq!(status(dir)?, before);
        git(dir, &["switch", "--detach", &repo.head])?;
        assert!(discover(dir)?.target.is_empty());
        git(dir, &["config", "branch.main.mergeoptions", "--no-ff"])?;
        land(dir, &repo.target, &repo.head, &candidate)?;
        assert_eq!(target_head(dir, &repo.target)?, candidate);
        assert!(within_scope("src/lib.rs", &["./src".into()]));
        assert!(!within_scope("src-other/lib.rs", &["./src".into()]));
        Ok(())
    }
    #[test]
    fn rejected_import_does_not_initialize_the_selected_folder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = path_text(dir.path())?;
        fs::write(dir.path().join(".gitignore"), "ignored\n")?;
        fs::write(dir.path().join("ignored"), "mine")?;
        fs::write(dir.path().join("wanted"), "keep")?;
        fs::create_dir(dir.path().join("folder"))?;
        for path in ["missing", "ignored", "../outside", "folder"] {
            assert!(open(root, &["wanted".into(), path.into()], true).is_err());
            assert!(!dir.path().join(".git").exists(), "after rejecting {path}");
        }
        assert_eq!(fs::read_to_string(dir.path().join("wanted"))?, "keep");
        Ok(())
    }

    #[test]
    fn existing_unborn_parent_reports_the_actual_root_without_changing_it() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path().canonicalize()?;
        let dir = init(&root)?;
        let child = root.join("app");
        fs::create_dir(&child)?;
        fs::write(root.join("private"), "keep")?;
        let err = open(path_text(&child)?, &[], true).unwrap_err().to_string();
        assert!(err.contains(dir) && err.contains(path_text(&child)?));
        assert!(err.contains("belongs to the Git repository"));
        assert!(!child.join(".git").exists());
        assert!(discover(dir)?.head.is_empty());
        assert!(git(dir, &["ls-files"])?.is_empty());
        Ok(())
    }

    #[test]
    fn ready_handoff_preserves_other_edits_and_is_replayable() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        fs::write(home.path().join("remove"), "old")?;
        let repo = open(dir, &["remove".into()], true)?;
        fs::remove_file(home.path().join("remove"))?;
        fs::write(home.path().join("added"), "reviewed")?;
        fs::write(home.path().join("private"), "other")?;
        git(dir, &["add", "private"])?;
        let files = vec!["added".into(), "remove".into()];
        let commit = |wanted: &[String], turn: &str| {
            commit_handoff(
                dir,
                HandoffBase::Milestone(&repo.head),
                "task",
                turn,
                wanted,
                &files,
                "Checked.",
            )
        };
        assert!(commit(&["private".into()], "first").is_err());
        let sha = commit(&files, "first")?;
        assert_eq!(commit(&files, "first")?, sha);
        assert!(commit(&files, "other").is_err());
        assert_eq!(changed_paths(dir, &repo.head, &sha)?, files);
        assert_eq!(git(dir, &["diff", "--cached", "--name-only"])?, "private");
        Ok(())
    }
    #[test]
    fn explicit_initial_import_and_linked_worktree() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        let sub = home.path().join("app");
        fs::create_dir(&sub)?;
        fs::write(home.path().join(".gitignore"), "secret\n")?;
        fs::write(home.path().join("secret"), "private")?;
        fs::write(sub.join("hello"), "public")?;
        assert!(open(dir, &[], true).is_err());
        assert!(open(dir, &["secret".into()], true).is_err());
        assert!(open(dir, &["../secret".into()], true).is_err());
        let repo = open(
            path_text(&sub)?,
            &["app/hello".into(), ".gitignore".into()],
            true,
        )?;
        assert_eq!(repo.subdir, "app");
        assert!(status(dir)?.is_empty());
        let other = tempfile::tempdir()?;
        let linked = other.path().join("linked");
        git(
            dir,
            &["worktree", "add", "-b", "other", path_text(&linked)?],
        )?;
        let other = discover(path_text(&linked)?)?;
        assert_eq!(other.common, repo.common);
        assert!(land(&other.root, &other.target, "moved", "invalid").is_err());
        Ok(())
    }
    #[test]
    fn landing_rejects_branch_aliases_that_bypass_the_active_checkout() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = init(temp.path())?;
        let repo = open(dir, &[], true)?;
        git(dir, &["switch", "-c", "candidate"])?;
        fs::write(temp.path().join("result"), "tested")?;
        git(dir, &["add", "result"])?;
        git(dir, &["commit", "-m", "Candidate"])?;
        let candidate = head(dir)?;
        git(dir, &["switch", "main"])?;
        git(dir, &["symbolic-ref", "refs/heads/alias", &repo.target])?;
        for target in ["refs/heads/alias", "refs/heads/Main"] {
            assert!(land(dir, target, &repo.head, &candidate).is_err());
            assert_eq!(head(dir)?, repo.head);
            assert!(status(dir)?.is_empty());
        }
        // On a case-insensitive disk Git can also record the wrong case in HEAD.
        if git(dir, &["show-ref", "--verify", "refs/heads/Main"]).is_ok() {
            git(dir, &["symbolic-ref", "HEAD", "refs/heads/Main"])?;
            assert!(land(dir, &repo.target, &repo.head, &candidate).is_err());
            assert_eq!(head(dir)?, repo.head);
            assert!(status(dir)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn landing_leaves_a_locked_linked_checkout_and_its_replacement_alone() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = init(temp.path())?;
        let base = open(dir, &[], true)?.head;
        let linked = tempfile::tempdir()?;
        let path = linked.path().join("feature");
        let checkout = path_text(&path)?;
        git(dir, &["worktree", "add", "-b", "feature", checkout])?;
        fs::write(temp.path().join("result"), "tested")?;
        git(dir, &["add", "result"])?;
        git(dir, &["commit", "-m", "Candidate"])?;
        let candidate = head(dir)?;
        let target = "refs/heads/feature";
        let lock = temp.path().join(".git/refs/heads/feature.lock");
        fs::write(&lock, "")?;
        assert!(land(dir, target, &base, &candidate).is_err());
        assert_eq!(head(checkout)?, base);
        assert!(status(checkout)?.is_empty());
        fs::remove_file(lock)?;

        // The worktree registry still names the old path after a manual move.
        fs::rename(&path, linked.path().join("moved"))?;
        clone_repo(dir, checkout, &base, "feature")?;
        assert!(land(dir, target, &base, &candidate).is_err());
        assert_eq!(head(checkout)?, base);
        assert!(status(checkout)?.is_empty());
        assert_eq!(target_head(dir, target)?, base);
        Ok(())
    }

    #[test]
    fn landing_waits_for_a_rebase_in_a_linked_worktree() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = init(temp.path())?;
        fs::write(temp.path().join("shared"), "base")?;
        git(dir, &["add", "shared"])?;
        git(dir, &["commit", "-m", "Base"])?;
        let linked = tempfile::tempdir()?;
        let worker = path_text(linked.path())?;
        git(dir, &["worktree", "add", "-b", "feature", worker])?;
        fs::write(linked.path().join("shared"), "feature")?;
        git(worker, &["commit", "-am", "Feature"])?;
        let base = head(worker)?;
        git(dir, &["switch", "-c", "candidate", "feature"])?;
        git(dir, &["commit", "--allow-empty", "-m", "Tested candidate"])?;
        let candidate = head(dir)?;
        git(dir, &["switch", "main"])?;
        fs::write(temp.path().join("shared"), "main")?;
        git(dir, &["commit", "-am", "Conflicting change"])?;
        assert!(git(worker, &["rebase", "main"]).is_err());
        let conflicts = status(worker)?;
        assert!(!conflicts.is_empty());
        let target = "refs/heads/feature";
        assert!(land(dir, target, &base, &candidate).is_err());
        assert_eq!(target_head(dir, target)?, base);
        assert_eq!(status(worker)?, conflicts);
        git(worker, &["rebase", "--abort"])?;
        land(dir, target, &base, &candidate)?;
        assert_eq!(head(worker)?, candidate);
        Ok(())
    }

    #[test]
    fn landing_preserves_untracked_evidence_and_rejects_collisions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = init(temp.path())?;
        let repo = open(dir, &[], true)?;
        git(dir, &["switch", "-c", "candidate"])?;
        let target = temp.path().join("result");
        fs::write(&target, "candidate")?;
        git(dir, &["add", "result"])?;
        git(dir, &["commit", "-m", "Candidate"])?;
        let candidate = head(dir)?;
        git(dir, &["switch", "main"])?;
        fs::write(&target, "local evidence")?;
        for ignored in [false, true] {
            if ignored {
                fs::write(temp.path().join(".git/info/exclude"), "/result\n")?;
            }
            assert!(land(dir, &repo.target, &repo.head, &candidate).is_err());
            assert_eq!(head(dir)?, repo.head);
            assert_eq!(fs::read_to_string(&target)?, "local evidence");
        }
        let evidence = temp.path().join("campaign evidence");
        fs::rename(&target, &evidence)?;
        land(dir, &repo.target, &repo.head, &candidate)?;
        assert_eq!(head(dir)?, candidate);
        assert_eq!(fs::read_to_string(&evidence)?, "local evidence");
        assert_eq!(fs::read_to_string(&target)?, "candidate");
        Ok(())
    }

    #[test]
    fn landing_waits_until_the_target_has_one_checkout() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = init(temp.path())?;
        let repo = open(dir, &[], true)?;
        git(dir, &["switch", "-c", "candidate"])?;
        fs::write(temp.path().join("result"), "tested")?;
        git(dir, &["add", "result"])?;
        git(dir, &["commit", "-m", "Candidate"])?;
        let candidate = head(dir)?;
        git(dir, &["switch", "main"])?;
        let linked = tempfile::tempdir()?;
        let other = path_text(linked.path())?;
        git(dir, &["worktree", "add", "--force", other, "main"])?;
        assert!(land(dir, &repo.target, &repo.head, &candidate).is_err());
        assert_eq!(target_head(dir, &repo.target)?, repo.head);
        assert!(status(dir)?.is_empty() && status(other)?.is_empty());
        git(other, &["switch", "--detach"])?;
        land(dir, &repo.target, &repo.head, &candidate)?;
        assert_eq!(head(dir)?, candidate);
        assert_eq!(head(other)?, repo.head);
        Ok(())
    }

    #[test]
    fn display_diff_caps_large_or_non_utf8_content() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        let base = open(dir, &[], true)?.head;
        let data = (0..100_000)
            .map(|i| format!("line {i}\n"))
            .collect::<String>();
        fs::write(home.path().join("large.txt"), data)?;
        git(dir, &["add", "large.txt"])?;
        git(dir, &["commit", "-m", "Add large fixture"])?;
        let display = diff(dir, &base, &head(dir)?)?;
        assert!(display.ends_with("[display truncated]\n"));
        assert!(display.len() < 263_000);
        fs::write(home.path().join("raw.txt"), [0xff, b'\n'])?;
        git(dir, &["add", "raw.txt"])?;
        git(dir, &["commit", "-m", "Add non-UTF-8 content"])?;
        assert!(diff(dir, "HEAD^", "HEAD")?.contains('�'));
        assert!(diff(dir, "missing", "HEAD").is_err());
        Ok(())
    }

    #[test]
    fn private_assembly_merges_independent_milestones_under_ff_only() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        git(dir, &["commit", "--allow-empty", "-m", "Base"])?;
        git(dir, &["switch", "-c", "side"])?;
        fs::write(home.path().join("side"), "side")?;
        git(dir, &["add", "side"])?;
        git(dir, &["commit", "-m", "Side"])?;
        let side = head(dir)?;
        git(dir, &["switch", "main"])?;
        fs::write(home.path().join("main"), "main")?;
        git(dir, &["add", "main"])?;
        git(dir, &["commit", "-m", "Main"])?;
        let main = head(dir)?;
        git(dir, &["config", "merge.ff", "only"])?;
        merge(dir, &side)?;
        assert_eq!(
            git(dir, &["show", "-s", "--format=%P", "HEAD"])?,
            format!("{main} {side}")
        );
        assert_eq!(git(dir, &["ls-files"])?, "main\nside");
        Ok(())
    }

    #[test]
    fn conflict_repair_only_touches_unresolved_paths() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = init(home.path())?;
        fs::write(home.path().join("overlap"), "base")?;
        git(dir, &["add", "."])?;
        git(dir, &["commit", "-m", "Base"])?;
        git(dir, &["switch", "-c", "right"])?;
        fs::write(home.path().join("overlap"), "right")?;
        fs::write(home.path().join("clean"), "right only")?;
        git(dir, &["add", "."])?;
        git(dir, &["commit", "-m", "Right"])?;
        let right = head(dir)?;
        git(dir, &["switch", "main"])?;
        fs::write(home.path().join("overlap"), "left")?;
        git(dir, &["commit", "-am", "Left"])?;
        assert!(merge(dir, &right).is_err());
        assert_eq!(conflicted_paths(dir)?, ["overlap"]);
        let other = tempfile::tempdir()?;
        let repair = other.path().join("repair");
        let w = path_text(&repair)?;
        clone_repo(dir, w, &head(dir)?, "repair")?;
        apply_commit_policy(dir, w)?;
        assert!(merge(w, &right).is_err());
        let left = head(w)?;
        let commit = |files: &[String], turn: &str| {
            commit_handoff(
                w,
                HandoffBase::Merge {
                    head: &left,
                    source: home.path(),
                },
                "repair",
                turn,
                files,
                &["overlap".into()],
                "Reviewed merge resolution",
            )
        };
        let files = ["overlap".into()];
        assert!(commit(&["clean".into()], "turn").is_err());
        assert!(commit(&files, "turn").is_err(), "unresolved markers");
        assert_eq!(head(w)?, left);
        assert_eq!(conflicted_paths(w)?, ["overlap"]);
        fs::write(repair.join("overlap"), "both")?;
        fs::write(repair.join("draft"), "private")?;
        git(w, &["add", "draft"])?;
        let sha = commit(&files, "turn")?;
        assert_eq!(commit(&files, "turn")?, sha);
        assert!(commit(&files, "other-turn").is_err());
        assert_eq!(
            git(w, &["show", "-s", "--format=%P", &sha])?,
            format!("{left} {right}")
        );
        assert_eq!(git(w, &["diff", "--cached", "--name-only"])?, "draft");
        git(w, &["reset", "--", "draft"])?;
        assert_eq!(repair_changes(dir, w, &head(w)?)?, ["overlap"]);
        fs::write(repair.join("clean"), "unexpected")?;
        git(w, &["commit", "-am", "Extra"])?;
        assert_eq!(repair_changes(dir, w, &head(w)?)?, ["clean", "overlap"]);
        Ok(())
    }
}
