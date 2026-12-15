//! Git worktrees for agent sessions, made with the `git` CLI.
//!
//! Each session gets its own worktree under
//! `<worktrees root>/<repo name>-<hash>/<branch>`, so agents never edit the
//! same checkout. The hash keeps two repos with the same folder name apart.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use rig_proto::methods::{AgentDiffResult, AgentMergeResult, DiffFile, DiffStatus};
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    #[error("cannot run git (is it installed and on PATH?)")]
    GitMissing(#[source] std::io::Error),
    #[error("`git {args}` failed: {stderr}")]
    Git { args: String, stderr: String },
    #[error("`{0}` is not a valid branch name")]
    InvalidBranch(String),
    #[error("a worktree already exists at {0}")]
    Exists(PathBuf),
    #[error("nothing to commit: the worktree has no changes")]
    NothingToCommit,
    #[error(
        "the main checkout {} has uncommitted changes ({}); commit or stash them first",
        .path.display(),
        brief_list(.files)
    )]
    DirtyCheckout { path: PathBuf, files: Vec<String> },
    #[error("the agent's worktree has uncommitted changes ({}); commit first", brief_list(.0))]
    AgentUncommitted(Vec<String>),
    #[error("{0}")]
    Refused(String),
}

/// `a, b, c and 4 more`.
fn brief_list(files: &[String]) -> String {
    const SHOWN: usize = 3;
    let mut text = files
        .iter()
        .take(SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > SHOWN {
        text.push_str(&format!(" and {} more", files.len() - SHOWN));
    }
    text
}

/// A worktree made for a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// The repository's main checkout.
    pub repo: PathBuf,
    pub path: PathBuf,
    pub branch: String,
}

/// Runs git with `args` and returns its trimmed stdout.
async fn git<I, S>(args: I) -> Result<String, WorktreeError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let output = Command::new("git")
        .args(&args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(WorktreeError::GitMissing)?;
    if !output.status.success() {
        return Err(WorktreeError::Git {
            args: args
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Runs git in `dir` (paths printed unquoted) and returns its raw output,
/// whether it succeeded or not.
async fn output_in<S: AsRef<OsStr>>(
    dir: &Path,
    args: &[S],
) -> Result<std::process::Output, WorktreeError> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(WorktreeError::GitMissing)
}

/// Runs git in `dir` and returns its stdout without trailing whitespace
/// (leading spaces matter in `git status --porcelain`); failing is an error.
async fn git_in<S: AsRef<OsStr>>(dir: &Path, args: &[S]) -> Result<String, WorktreeError> {
    let output = output_in(dir, args).await?;
    if !output.status.success() {
        return Err(WorktreeError::Git {
            args: args
                .iter()
                .map(|a| a.as_ref().to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned())
}

/// The top folder of the repository that contains `dir`.
///
/// For a folder inside a linked worktree this is the main checkout, so new
/// worktrees always hang off the same repository.
pub async fn repo_root(dir: &Path) -> Result<PathBuf, WorktreeError> {
    let common = git([
        OsStr::new("-C"),
        dir.as_os_str(),
        OsStr::new("rev-parse"),
        OsStr::new("--path-format=absolute"),
        OsStr::new("--git-common-dir"),
    ])
    .await?;
    // Git prints `C:/x/y` on Windows; rebuilding from the components gives
    // the native `C:\x\y`, so paths built from the root are not mixed.
    let common: PathBuf = PathBuf::from(common).components().collect();
    // `<root>/.git` for normal repos; a bare repo has no checkout to use.
    match common.file_name() {
        Some(name) if name == ".git" => Ok(common.parent().unwrap_or(&common).to_owned()),
        _ => Err(WorktreeError::Git {
            args: "rev-parse --git-common-dir".into(),
            stderr: format!(
                "{} is not a normal repository with a checkout",
                dir.display()
            ),
        }),
    }
}

/// Checks `branch` with `git check-ref-format --branch`.
pub async fn validate_branch(branch: &str) -> Result<(), WorktreeError> {
    if branch.starts_with('-') {
        return Err(WorktreeError::InvalidBranch(branch.to_owned()));
    }
    git(["check-ref-format", "--branch", branch])
        .await
        .map(|_| ())
        .map_err(|_| WorktreeError::InvalidBranch(branch.to_owned()))
}

async fn branch_exists(repo: &Path, branch: &str) -> Result<bool, WorktreeError> {
    let reference = format!("refs/heads/{branch}");
    match git([
        OsStr::new("-C"),
        repo.as_os_str(),
        OsStr::new("show-ref"),
        OsStr::new("--verify"),
        OsStr::new("--quiet"),
        OsStr::new(&reference),
    ])
    .await
    {
        Ok(_) => Ok(true),
        Err(WorktreeError::Git { .. }) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Where the worktree for `branch` of `repo` goes.
pub fn worktree_path(worktrees_root: &Path, repo: &Path, branch: &str) -> PathBuf {
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".to_owned());
    let hash = blake3::hash(repo.to_string_lossy().as_bytes()).to_hex();
    let folder: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    worktrees_root
        .join(format!("{name}-{}", &hash[..8]))
        .join(folder)
}

/// The first `<prefix><n>` (n = 1, 2, ...) that is neither a branch of the
/// repository containing `dir` nor an existing worktree folder.
///
/// Used for default branch names, so they never collide with an earlier
/// session's branch, even across `rigd` restarts.
pub async fn free_branch(
    dir: &Path,
    prefix: &str,
    worktrees_root: &Path,
) -> Result<String, WorktreeError> {
    let repo = repo_root(dir).await?;
    for n in 1u32.. {
        let branch = format!("{prefix}{n}");
        if !branch_exists(&repo, &branch).await?
            && !worktree_path(worktrees_root, &repo, &branch).exists()
        {
            return Ok(branch);
        }
    }
    unreachable!("u32 branch numbers ran out")
}

/// Makes a worktree of the repository containing `dir`, on `branch`.
///
/// The branch is created from `base` (default `HEAD`) if it does not exist,
/// and checked out if it does.
pub async fn create(
    dir: &Path,
    branch: &str,
    base: Option<&str>,
    worktrees_root: &Path,
) -> Result<Worktree, WorktreeError> {
    validate_branch(branch).await?;
    let repo = repo_root(dir).await?;
    let path = worktree_path(worktrees_root, &repo, branch);
    if path.exists() {
        return Err(WorktreeError::Exists(path));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(WorktreeError::GitMissing)?;
    }

    let mut args: Vec<&OsStr> = vec![
        OsStr::new("-C"),
        repo.as_os_str(),
        OsStr::new("worktree"),
        OsStr::new("add"),
    ];
    if branch_exists(&repo, branch).await? {
        args.extend([path.as_os_str(), OsStr::new(branch)]);
    } else {
        args.extend([OsStr::new("-b"), OsStr::new(branch), path.as_os_str()]);
        if let Some(base) = base {
            args.push(OsStr::new(base));
        }
    }
    git(args).await?;
    tracing::info!(branch, path = %path.display(), "created worktree");
    Ok(Worktree {
        repo,
        path,
        branch: branch.to_owned(),
    })
}

/// Creates a new branch and worktree from `base`. Unlike [`create`], an
/// existing branch is an error. Git performs the exclusive branch creation,
/// so a concurrent creator cannot silently change the intended starting point.
pub async fn create_new(
    dir: &Path,
    branch: &str,
    base: &str,
    worktrees_root: &Path,
) -> Result<Worktree, WorktreeError> {
    validate_branch(branch).await?;
    let repo = repo_root(dir).await?;
    let path = worktree_path(worktrees_root, &repo, branch);
    if path.exists() {
        return Err(WorktreeError::Exists(path));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(WorktreeError::GitMissing)?;
    }
    git([
        OsStr::new("-C"),
        repo.as_os_str(),
        OsStr::new("worktree"),
        OsStr::new("add"),
        OsStr::new("-b"),
        OsStr::new(branch),
        path.as_os_str(),
        OsStr::new(base),
    ])
    .await?;
    tracing::info!(branch, path = %path.display(), "created worktree");
    Ok(Worktree {
        repo,
        path,
        branch: branch.to_owned(),
    })
}

/// The commit checked out in `dir`.
pub async fn head(dir: &Path) -> Result<String, WorktreeError> {
    git([
        OsStr::new("-C"),
        dir.as_os_str(),
        OsStr::new("rev-parse"),
        OsStr::new("HEAD"),
    ])
    .await
}

/// Files with uncommitted changes in the checkout at `dir`, as git prints
/// them; untracked files count only when `untracked` is set.
pub async fn uncommitted(dir: &Path, untracked: bool) -> Result<Vec<String>, WorktreeError> {
    let mode = if untracked {
        "--untracked-files=all"
    } else {
        "--untracked-files=no"
    };
    let text = git_in(dir, &["status", "--porcelain", "-z", mode]).await?;
    Ok(parse_status(&text))
}

/// `git status --porcelain -z`: `XY path\0`, and for a rename or copy
/// `XY new\0old\0`.
fn parse_status(text: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut tokens = text.split('\0');
    while let Some(entry) = tokens.next() {
        let Some(path) = entry.get(3..).filter(|p| !p.is_empty()) else {
            continue;
        };
        if entry.starts_with(['R', 'C']) {
            tokens.next();
        }
        files.push(path.to_owned());
    }
    files
}

/// The branch checked out in `dir`, or `None` for a detached `HEAD`.
pub async fn current_branch(dir: &Path) -> Result<Option<String>, WorktreeError> {
    let output = output_in(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).await?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok((output.status.success() && !name.is_empty()).then_some(name))
}

/// How many commits `branch` has that `into` does not.
pub async fn ahead(repo: &Path, into: &str, branch: &str) -> Result<u32, WorktreeError> {
    let range = format!("refs/heads/{into}..refs/heads/{branch}");
    let count = git_in(repo, &["rev-list", "--count", &range]).await?;
    Ok(count.parse().unwrap_or(0))
}

/// Stages everything in the worktree at `dir` (`git add -A`) and commits it
/// with the user's git identity; returns the new commit's hash.
pub async fn commit_all(dir: &Path, message: &str) -> Result<String, WorktreeError> {
    if message.trim().is_empty() {
        return Err(WorktreeError::Refused("the commit message is empty".into()));
    }
    git_in(dir, &["add", "-A"]).await?;
    let staged = git_in(dir, &["diff", "--cached", "--name-only", "-z"]).await?;
    if staged.trim_matches('\0').is_empty() {
        return Err(WorktreeError::NothingToCommit);
    }
    git_in(dir, &["commit", "-q", "-m", message]).await?;
    head(dir).await
}

/// Merges `branch` (checked out in the worktree at `worktree`) into the
/// branch checked out in the main checkout `repo`.
///
/// Refuses when the main checkout has uncommitted changes to tracked files
/// or the worktree has any uncommitted changes. Fast-forwards when it can,
/// else makes a merge commit; a conflicting merge is aborted, leaving the
/// main checkout as it was, and its paths are returned.
pub async fn merge(
    repo: &Path,
    worktree: &Path,
    branch: &str,
) -> Result<AgentMergeResult, WorktreeError> {
    let into = current_branch(repo).await?.ok_or_else(|| {
        WorktreeError::Refused(format!(
            "the main checkout {} is not on a branch; check out the branch to merge into",
            repo.display()
        ))
    })?;
    if into == branch {
        return Err(WorktreeError::Refused(format!(
            "the main checkout is already on {branch}"
        )));
    }
    // Untracked files are left out: git itself refuses to overwrite them.
    let dirty = uncommitted(repo, false).await?;
    if !dirty.is_empty() {
        return Err(WorktreeError::DirtyCheckout {
            path: repo.to_owned(),
            files: dirty,
        });
    }
    let pending = uncommitted(worktree, true).await?;
    if !pending.is_empty() {
        return Err(WorktreeError::AgentUncommitted(pending));
    }
    if ahead(repo, &into, branch).await? == 0 {
        return Ok(AgentMergeResult::UpToDate { into });
    }

    let theirs = format!("refs/heads/{branch}");
    let ours = format!("refs/heads/{into}");
    let can_fast_forward = output_in(repo, &["merge-base", "--is-ancestor", &ours, &theirs])
        .await?
        .status
        .success();
    if can_fast_forward {
        git_in(repo, &["merge", "--ff-only", "-q", &theirs]).await?;
        return Ok(AgentMergeResult::FastForward {
            commit: head(repo).await?,
            into,
        });
    }

    let message = format!("Merge branch '{branch}' into {into}");
    let output = output_in(
        repo,
        &[
            "merge",
            "--no-ff",
            "--no-edit",
            "-q",
            "-m",
            &message,
            &theirs,
        ],
    )
    .await?;
    if output.status.success() {
        return Ok(AgentMergeResult::MergeCommit {
            commit: head(repo).await?,
            into,
        });
    }
    let conflicts = git_in(repo, &["diff", "--name-only", "--diff-filter=U", "-z"]).await?;
    let paths: Vec<String> = conflicts
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    let merging = output_in(repo, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .await?
        .status
        .success();
    if merging {
        git_in(repo, &["merge", "--abort"]).await?;
    }
    if paths.is_empty() {
        return Err(WorktreeError::Git {
            args: format!("merge {branch}"),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    tracing::info!(
        branch,
        into,
        conflicts = paths.len(),
        "merge aborted on conflicts"
    );
    Ok(AgentMergeResult::Conflict { into, paths })
}

/// Removes the worktree at `path` (uncommitted work included) and deletes
/// `branch` from the repository `repo`.
pub async fn remove(repo: &Path, path: &Path, branch: &str) -> Result<(), WorktreeError> {
    // Windows keeps a folder busy for a moment after the process using it
    // ends, so removal is retried briefly.
    let mut tries = 0;
    while path.exists() {
        let args = [
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            path.as_os_str(),
        ];
        match git_in(repo, &args).await {
            Ok(_) => break,
            Err(e) if tries >= 5 => return Err(e),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
        }
    }
    // A folder deleted by hand leaves a stale entry; prune forgets it.
    git_in(repo, &["worktree", "prune"]).await?;
    if branch_exists(repo, branch).await? {
        git_in(repo, &["branch", "-D", branch]).await?;
    }
    tracing::info!(branch, path = %path.display(), "removed worktree and branch");
    Ok(())
}

/// The program `name` on `PATH` (with `.exe` on Windows), if there is one.
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
}

/// Pushes `branch` from the worktree at `dir` to `origin` and opens a pull
/// request for it with the GitHub CLI; returns the pull request's address.
pub async fn open_pr(
    dir: &Path,
    branch: &str,
    title: Option<&str>,
) -> Result<String, WorktreeError> {
    let gh = find_on_path("gh")
        .ok_or_else(|| WorktreeError::Refused("the GitHub CLI (`gh`) is not on PATH".into()))?;
    let pending = uncommitted(dir, true).await?;
    if !pending.is_empty() {
        return Err(WorktreeError::AgentUncommitted(pending));
    }
    git_in(dir, &["push", "-u", "origin", branch]).await?;
    let mut args = vec!["pr", "create", "--head", branch];
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => args.extend(["--title", title, "--body", ""]),
        None => args.push("--fill"),
    }
    let output = Command::new(gh)
        .args(&args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(WorktreeError::GitMissing)?;
    if !output.status.success() {
        return Err(WorktreeError::Git {
            args: format!("(gh) {}", args.join(" ")),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    // `gh pr create` prints the address last.
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_owned())
}

/// Runs git in `dir` with a different index file; returns raw stdout.
async fn git_with_index(dir: &Path, index: &Path, args: &[&str]) -> Result<Vec<u8>, WorktreeError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotePath=false", "-c", "core.safecrlf=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_INDEX_FILE", index)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(WorktreeError::GitMissing)?;
    if !output.status.success() {
        return Err(WorktreeError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    Ok(output.stdout)
}

/// Removes the scratch index when the diff is done, even on error.
struct TempIndex(PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(lock);
    }
}

/// What changed in the worktree at `dir` since commit `base`: commits,
/// uncommitted edits and untracked files that are not ignored.
///
/// The worktree's own index is never touched: git stages everything into a
/// copy of it (cheap, as the copy's file stamps are still valid) and diffs
/// that against `base`. `max_patch` caps the patch text in bytes.
pub async fn diff(
    dir: &Path,
    base: &str,
    max_patch: usize,
) -> Result<AgentDiffResult, WorktreeError> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let index = git([
        OsStr::new("-C"),
        dir.as_os_str(),
        OsStr::new("rev-parse"),
        OsStr::new("--path-format=absolute"),
        OsStr::new("--git-path"),
        OsStr::new("index"),
    ])
    .await?;
    let index = PathBuf::from(index);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut scratch = index.clone().into_os_string();
    scratch.push(format!(".rig-diff-{}-{n}", std::process::id()));
    let scratch = TempIndex(PathBuf::from(scratch));
    match std::fs::copy(&index, &scratch.0) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(WorktreeError::GitMissing(e)),
    }

    git_with_index(dir, &scratch.0, &["add", "-A", "--", "."]).await?;
    let names = git_with_index(
        dir,
        &scratch.0,
        &["diff", "--cached", "-M", "--name-status", "-z", base],
    )
    .await?;
    let counts = git_with_index(
        dir,
        &scratch.0,
        &["diff", "--cached", "-M", "--numstat", "-z", base],
    )
    .await?;
    let patch = git_with_index(
        dir,
        &scratch.0,
        &[
            "diff",
            "--cached",
            "-M",
            "--no-color",
            "--no-ext-diff",
            base,
        ],
    )
    .await?;

    let (patch, truncated) = cap_patch(&patch, max_patch);
    Ok(AgentDiffResult {
        base: base.to_owned(),
        files: parse_changes(
            &String::from_utf8_lossy(&names),
            &String::from_utf8_lossy(&counts),
        ),
        patch,
        truncated,
    })
}

/// The patch as text, cut at the last whole line within `max` bytes.
fn cap_patch(patch: &[u8], max: usize) -> (String, bool) {
    if patch.len() <= max {
        return (String::from_utf8_lossy(patch).into_owned(), false);
    }
    let cut = patch[..max]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    (String::from_utf8_lossy(&patch[..cut]).into_owned(), true)
}

/// Joins `--name-status -z` and `--numstat -z` output into a file list.
fn parse_changes(names: &str, counts: &str) -> Vec<DiffFile> {
    // numstat: `add\tdel\tpath\0`, or `add\tdel\t\0old\0new\0` for a rename.
    let mut stats = std::collections::HashMap::new();
    let mut tokens = counts.split('\0');
    while let Some(token) = tokens.next() {
        let mut parts = token.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let path = if path.is_empty() {
            let _old = tokens.next();
            tokens.next().unwrap_or_default()
        } else {
            path
        };
        let binary = add == "-" && del == "-";
        stats.insert(
            path.to_owned(),
            (
                add.parse::<u32>().unwrap_or(0),
                del.parse::<u32>().unwrap_or(0),
                binary,
            ),
        );
    }

    // name-status: `M\0path\0`, or `R100\0old\0new\0`.
    let mut files = Vec::new();
    let mut tokens = names.split('\0').filter(|t| !t.is_empty());
    while let Some(code) = tokens.next() {
        let Some(first) = tokens.next() else { break };
        let (status, path, old_path) = match code.as_bytes()[0] {
            b'A' => (DiffStatus::Added, first, None),
            b'D' => (DiffStatus::Deleted, first, None),
            b'R' => match tokens.next() {
                Some(new) => (DiffStatus::Renamed, new, Some(first.to_owned())),
                None => break,
            },
            b'C' => match tokens.next() {
                Some(new) => (DiffStatus::Added, new, None),
                None => break,
            },
            _ => (DiffStatus::Modified, first, None),
        };
        let (additions, deletions, binary) = stats.get(path).copied().unwrap_or_default();
        files.push(DiffFile {
            path: path.to_owned(),
            old_path,
            status,
            additions,
            deletions,
            binary,
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with one commit, in a temp folder.
    async fn test_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().to_string_lossy().into_owned();
        git(["init", "-q", &p]).await.unwrap();
        // The identity `commit_all` and `merge` use, as a user's own would be.
        for (key, value) in [
            ("user.name", "rig test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            git(["-C", &p, "config", key, value]).await.unwrap();
        }
        std::fs::write(dir.path().join("README.md"), "hi\n").unwrap();
        git(["-C", &p, "add", "."]).await.unwrap();
        git([
            "-C",
            &p,
            "-c",
            "user.name=rig test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-q",
            "-m",
            "init",
        ])
        .await
        .unwrap();
        dir
    }

    async fn current_branch(dir: &Path) -> String {
        git([
            OsStr::new("-C"),
            dir.as_os_str(),
            OsStr::new("branch"),
            OsStr::new("--show-current"),
        ])
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn two_worktrees_on_two_branches() {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();

        let a = create(repo.path(), "rig/a", None, root.path())
            .await
            .unwrap();
        let b = create(repo.path(), "feature-b", None, root.path())
            .await
            .unwrap();

        assert_ne!(a.path, b.path);
        assert_eq!(current_branch(&a.path).await, "rig/a");
        assert_eq!(current_branch(&b.path).await, "feature-b");
        assert!(a.path.join("README.md").exists());
        assert!(a.path.starts_with(root.path()));
    }

    #[tokio::test]
    async fn existing_branch_is_checked_out_and_root_found_from_worktree() {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();
        let a = create(repo.path(), "one", None, root.path()).await.unwrap();

        // From inside worktree `one`, the repo root is still the main checkout.
        assert_eq!(
            std::fs::canonicalize(repo_root(&a.path).await.unwrap()).unwrap(),
            std::fs::canonicalize(repo.path()).unwrap()
        );

        // A branch made elsewhere is checked out rather than recreated.
        git([
            OsStr::new("-C"),
            repo.path().as_os_str(),
            OsStr::new("branch"),
            OsStr::new("two"),
        ])
        .await
        .unwrap();
        let b = create(&a.path, "two", None, root.path()).await.unwrap();
        assert_eq!(current_branch(&b.path).await, "two");
    }

    #[tokio::test]
    async fn bad_branch_and_duplicate_are_refused() {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();
        for bad in ["", "-x", "a..b", "has space", "end.lock"] {
            assert!(
                matches!(
                    create(repo.path(), bad, None, root.path()).await,
                    Err(WorktreeError::InvalidBranch(_))
                ),
                "{bad:?}"
            );
        }
        create(repo.path(), "dup", None, root.path()).await.unwrap();
        assert!(matches!(
            create(repo.path(), "dup", None, root.path()).await,
            Err(WorktreeError::Exists(_))
        ));
    }

    #[tokio::test]
    async fn free_branch_skips_used_names() {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();
        let first = free_branch(repo.path(), "rig/x-", root.path())
            .await
            .unwrap();
        assert_eq!(first, "rig/x-1");
        create(repo.path(), &first, None, root.path())
            .await
            .unwrap();
        // A plain branch with the next name is skipped too.
        git(["-C", &repo.path().to_string_lossy(), "branch", "rig/x-2"])
            .await
            .unwrap();
        assert_eq!(
            free_branch(repo.path(), "rig/x-", root.path())
                .await
                .unwrap(),
            "rig/x-3"
        );
    }

    #[tokio::test]
    async fn root_uses_native_separators() {
        let repo = test_repo().await;
        let root = repo_root(repo.path()).await.unwrap();
        let text = root.to_string_lossy();
        if cfg!(windows) {
            assert!(!text.contains('/'), "{text}");
        }
        assert!(root.join("README.md").exists(), "{text}");
    }

    #[tokio::test]
    async fn not_a_repo_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(repo_root(dir.path()).await.is_err());
    }

    #[tokio::test]
    async fn diff_covers_commits_edits_and_untracked_files() {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();
        let p = repo.path().to_string_lossy().into_owned();
        std::fs::write(repo.path().join("gone.txt"), "bye\n").unwrap();
        std::fs::write(repo.path().join("old.txt"), "a\nb\nc\nd\ne\n").unwrap();
        git(["-C", &p, "add", "."]).await.unwrap();
        git([
            "-C",
            &p,
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e.invalid",
            "commit",
            "-q",
            "-m",
            "more",
        ])
        .await
        .unwrap();

        let tree = create(repo.path(), "rig/d", None, root.path())
            .await
            .unwrap();
        let base = head(&tree.path).await.unwrap();
        let empty = diff(&tree.path, &base, 1 << 20).await.unwrap();
        assert!(empty.files.is_empty() && empty.patch.is_empty());

        let w = tree.path.to_string_lossy().into_owned();
        // A commit on the branch, an uncommitted edit, a delete, a rename
        // and an untracked file.
        std::fs::write(tree.path.join("README.md"), "hi\nthere\n").unwrap();
        git(["-C", &w, "add", "README.md"]).await.unwrap();
        git([
            "-C",
            &w,
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e.invalid",
            "commit",
            "-q",
            "-m",
            "edit",
        ])
        .await
        .unwrap();
        std::fs::write(tree.path.join("README.md"), "hello\nthere\n").unwrap();
        std::fs::remove_file(tree.path.join("gone.txt")).unwrap();
        std::fs::rename(tree.path.join("old.txt"), tree.path.join("new.txt")).unwrap();
        std::fs::create_dir(tree.path.join("src")).unwrap();
        std::fs::write(tree.path.join("src").join("ünï.rs"), "fn main() {}\n").unwrap();

        let d = diff(&tree.path, &base, 1 << 20).await.unwrap();
        let find = |path: &str| d.files.iter().find(|f| f.path == path).unwrap().clone();
        let readme = find("README.md");
        assert_eq!(readme.status, DiffStatus::Modified);
        assert_eq!((readme.additions, readme.deletions), (2, 1));
        assert_eq!(find("gone.txt").status, DiffStatus::Deleted);
        let renamed = find("new.txt");
        assert_eq!(renamed.status, DiffStatus::Renamed);
        assert_eq!(renamed.old_path.as_deref(), Some("old.txt"));
        let added = find("src/ünï.rs");
        assert_eq!(added.status, DiffStatus::Added);
        assert_eq!((added.additions, added.deletions), (1, 0));
        assert_eq!(d.files.len(), 4, "{:?}", d.files);
        assert!(d.patch.contains("+hello"), "{}", d.patch);
        assert!(d.patch.contains("+fn main() {}"));
        assert!(!d.truncated);

        // The worktree's own index is left alone: the new file is still untracked.
        let status = git(["-C", &w, "status", "--porcelain"]).await.unwrap();
        assert!(status.contains("?? src/"), "{status}");

        let small = diff(&tree.path, &base, 64).await.unwrap();
        assert!(small.truncated);
        assert!(small.patch.len() <= 64);
        assert!(small.patch.is_empty() || small.patch.ends_with('\n'));
    }

    /// A repo with a worktree on `rig/s` and the temp folders to keep alive.
    async fn repo_with_tree() -> (tempfile::TempDir, tempfile::TempDir, Worktree) {
        let repo = test_repo().await;
        let root = tempfile::tempdir().unwrap();
        let tree = create(repo.path(), "rig/s", None, root.path())
            .await
            .unwrap();
        (repo, root, tree)
    }

    async fn log_subjects(dir: &Path) -> String {
        git_in(dir, &["log", "--format=%s"]).await.unwrap()
    }

    #[tokio::test]
    async fn commit_stages_everything_and_refuses_when_clean() {
        let (_repo, _root, tree) = repo_with_tree().await;
        assert!(matches!(
            commit_all(&tree.path, "nothing").await,
            Err(WorktreeError::NothingToCommit)
        ));
        std::fs::write(tree.path.join("README.md"), "changed\n").unwrap();
        std::fs::create_dir(tree.path.join("src")).unwrap();
        std::fs::write(tree.path.join("src").join("new.rs"), "fn x() {}\n").unwrap();
        assert!(matches!(
            commit_all(&tree.path, "  ").await,
            Err(WorktreeError::Refused(_))
        ));

        let commit = commit_all(&tree.path, "Agent work\n\nDetails.")
            .await
            .unwrap();
        assert_eq!(commit, head(&tree.path).await.unwrap());
        assert!(uncommitted(&tree.path, true).await.unwrap().is_empty());
        assert!(log_subjects(&tree.path).await.starts_with("Agent work\n"));
        let files = git_in(&tree.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap();
        assert!(
            files.contains("README.md") && files.contains("src/new.rs"),
            "{files}"
        );
    }

    #[tokio::test]
    async fn merge_fast_forwards() {
        let (repo, _root, tree) = repo_with_tree().await;
        let into = super::current_branch(repo.path()).await.unwrap().unwrap();
        assert_eq!(
            merge(repo.path(), &tree.path, "rig/s").await.unwrap(),
            AgentMergeResult::UpToDate { into: into.clone() }
        );

        std::fs::write(tree.path.join("agent.txt"), "from the agent\n").unwrap();
        // Uncommitted agent work is refused.
        assert!(matches!(
            merge(repo.path(), &tree.path, "rig/s").await,
            Err(WorktreeError::AgentUncommitted(f)) if f == ["agent.txt"]
        ));
        let commit = commit_all(&tree.path, "add agent.txt").await.unwrap();
        assert_eq!(ahead(repo.path(), &into, "rig/s").await.unwrap(), 1);

        // An untracked file in the main checkout does not block the merge.
        std::fs::write(repo.path().join("scratch.txt"), "mine\n").unwrap();
        let done = merge(repo.path(), &tree.path, "rig/s").await.unwrap();
        assert_eq!(done, AgentMergeResult::FastForward { into, commit });
        assert!(repo.path().join("agent.txt").exists());
    }

    #[tokio::test]
    async fn merge_makes_a_merge_commit_when_both_moved() {
        let (repo, _root, tree) = repo_with_tree().await;
        std::fs::write(tree.path.join("agent.txt"), "a\n").unwrap();
        commit_all(&tree.path, "agent").await.unwrap();
        std::fs::write(repo.path().join("user.txt"), "u\n").unwrap();
        commit_all(repo.path(), "user").await.unwrap();

        let done = merge(repo.path(), &tree.path, "rig/s").await.unwrap();
        let AgentMergeResult::MergeCommit { into, commit } = done else {
            panic!("{done:?}");
        };
        assert_eq!(commit, head(repo.path()).await.unwrap());
        let parents = git_in(repo.path(), &["rev-list", "--parents", "-n", "1", "HEAD"])
            .await
            .unwrap();
        assert_eq!(parents.split(' ').count(), 3, "{parents}");
        assert!(
            log_subjects(repo.path())
                .await
                .starts_with(&format!("Merge branch 'rig/s' into {into}"))
        );
        assert!(repo.path().join("agent.txt").exists() && repo.path().join("user.txt").exists());
    }

    #[tokio::test]
    async fn conflicting_merge_is_aborted_with_its_paths() {
        let (repo, _root, tree) = repo_with_tree().await;
        std::fs::write(tree.path.join("README.md"), "agent\n").unwrap();
        commit_all(&tree.path, "agent").await.unwrap();
        std::fs::write(repo.path().join("README.md"), "user\n").unwrap();
        let before = commit_all(repo.path(), "user").await.unwrap();

        let done = merge(repo.path(), &tree.path, "rig/s").await.unwrap();
        let AgentMergeResult::Conflict { paths, .. } = done else {
            panic!("{done:?}");
        };
        assert_eq!(paths, ["README.md"]);
        // Aborted: same commit, clean checkout, no merge in progress.
        assert_eq!(head(repo.path()).await.unwrap(), before);
        assert!(uncommitted(repo.path(), true).await.unwrap().is_empty());
        // (`core.autocrlf` may give the restored file CRLF endings.)
        assert_eq!(
            std::fs::read_to_string(repo.path().join("README.md"))
                .unwrap()
                .replace('\r', ""),
            "user\n"
        );
    }

    #[tokio::test]
    async fn merge_refuses_a_dirty_main_checkout() {
        let (repo, _root, tree) = repo_with_tree().await;
        std::fs::write(tree.path.join("agent.txt"), "a\n").unwrap();
        commit_all(&tree.path, "agent").await.unwrap();
        std::fs::write(repo.path().join("README.md"), "half done\n").unwrap();

        let err = merge(repo.path(), &tree.path, "rig/s").await.unwrap_err();
        assert!(
            matches!(&err, WorktreeError::DirtyCheckout { files, .. } if files == &["README.md"]),
            "{err:?}"
        );
        assert!(err.to_string().contains("README.md"), "{err}");
        assert!(!repo.path().join("agent.txt").exists());
    }

    #[tokio::test]
    async fn remove_deletes_worktree_and_branch() {
        let (repo, _root, tree) = repo_with_tree().await;
        std::fs::write(tree.path.join("wip.txt"), "unsaved\n").unwrap();
        commit_all(&tree.path, "wip").await.unwrap();
        std::fs::write(tree.path.join("more.txt"), "uncommitted\n").unwrap();

        remove(repo.path(), &tree.path, "rig/s").await.unwrap();
        assert!(!tree.path.exists());
        assert!(!branch_exists(repo.path(), "rig/s").await.unwrap());
        let list = git_in(repo.path(), &["worktree", "list"]).await.unwrap();
        assert_eq!(list.lines().count(), 1, "{list}");
        // A second discard of the same session is harmless.
        remove(repo.path(), &tree.path, "rig/s").await.unwrap();
    }

    #[test]
    fn status_and_lists_parse() {
        let status = " M a.txt\0R  new.txt\0old.txt\0?? dir/x y.rs\0";
        assert_eq!(parse_status(status), ["a.txt", "new.txt", "dir/x y.rs"]);
        let files: Vec<String> = ["a", "b", "c", "d", "e"].map(String::from).into();
        assert_eq!(brief_list(&files), "a, b, c and 2 more");
        assert_eq!(brief_list(&files[..2]), "a, b");
    }

    #[test]
    fn change_lists_parse() {
        let names = "M\0a.txt\0R087\0old name\0new name\0A\0bin.png\0";
        let counts = "3\t1\ta.txt\0".to_owned() + "2\t2\t\0old name\0new name\0-\t-\tbin.png\0";
        let files = parse_changes(names, &counts);
        assert_eq!(files.len(), 3);
        assert_eq!((files[0].additions, files[0].deletions), (3, 1));
        assert_eq!(files[1].path, "new name");
        assert_eq!(files[1].old_path.as_deref(), Some("old name"));
        assert_eq!(files[1].status, DiffStatus::Renamed);
        assert_eq!(files[1].additions, 2);
        assert!(files[2].binary);
        assert_eq!(files[2].status, DiffStatus::Added);
        assert_eq!(cap_patch(b"ab\ncd\nef", 7), ("ab\ncd\n".to_owned(), true));
        assert_eq!(cap_patch(b"ab\n", 7), ("ab\n".to_owned(), false));
    }

    #[test]
    fn paths_are_safe_folder_names() {
        let p = worktree_path(Path::new("wt"), Path::new("/src/my app"), "rig/claude-1");
        assert_eq!(p.file_name().unwrap(), "rig-claude-1");
        let parent = p.parent().unwrap().file_name().unwrap().to_string_lossy();
        assert!(parent.starts_with("my app-"));
        assert_eq!(parent.len(), "my app-".len() + 8);
    }
}
