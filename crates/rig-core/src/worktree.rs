//! Git worktrees for agent sessions, made with the `git` CLI.
//!
//! Each session gets its own worktree under
//! `<worktrees root>/<repo name>-<hash>/<branch>`, so agents never edit the
//! same checkout. The hash keeps two repos with the same folder name apart.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use rig_proto::methods::{AgentDiffResult, DiffFile, DiffStatus};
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
