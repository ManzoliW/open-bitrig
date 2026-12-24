//! Finding files by name and text in a worktree. The files git ignores are
//! left out, and each file is opened as `worktree.read` does, so a search
//! never sees more than the viewer.

use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use rig_proto::methods::{
    WorktreeFileMatches, WorktreeFilesResult, WorktreeLineMatch, WorktreeSearchParams,
    WorktreeSearchResult,
};
use rig_proto::rpc::RpcError;

use crate::worktree_files;

/// The most files that are listed or searched.
const MAX_FILES: usize = 50_000;
/// The most matching lines returned, in all and for one file.
const MAX_LINES: usize = 1000;
const MAX_FILE_LINES: usize = 50;
/// The most matches marked in one line.
const MAX_RANGES: usize = 20;
/// The most characters of a line that are returned.
const MAX_TEXT: usize = 240;
/// How much of a cut line is shown before its first match.
const LEAD: usize = 40;
const MAX_QUERY: usize = 1000;
const TIME_LIMIT: Duration = Duration::from_secs(10);

/// Tells a search that nobody waits for it any more, when dropped or
/// replaced by a newer one.
#[derive(Debug, Default)]
pub struct Running(Arc<AtomicBool>);

impl Running {
    /// What the work looks at.
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.0)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// When to stop.
struct Limit<'a> {
    cancelled: &'a AtomicBool,
    deadline: Instant,
}

impl Limit<'_> {
    fn reached(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }
}

pub fn files(root: &Path, cancelled: &AtomicBool) -> WorktreeFilesResult {
    let limit = Limit {
        cancelled,
        deadline: Instant::now() + TIME_LIMIT,
    };
    walk(root, &limit)
}

fn walk(root: &Path, limit: &Limit) -> WorktreeFilesResult {
    // As for the sync to a Mac (decision 004), but without rig's own ignore
    // file, and without the ignore files of folders around the worktree.
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .ignore(false)
        .git_global(false)
        .parents(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| !entry.file_name().eq_ignore_ascii_case(".git"))
        .build();
    let mut paths = Vec::new();
    let mut truncated = false;
    for entry in walk.flatten() {
        if paths.len() >= MAX_FILES || limit.reached() {
            truncated = true;
            break;
        }
        if entry.file_type().is_some_and(|ty| ty.is_file())
            && let Some(path) = relative(root, entry.path())
        {
            paths.push(path);
        }
    }
    paths.sort_unstable();
    WorktreeFilesResult { paths, truncated }
}

/// With `/` on every OS; `None` for a name that is not Unicode.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    parts.map(|parts| parts.join("/"))
}

pub fn search(
    root: &Path,
    params: &WorktreeSearchParams,
    cancelled: &AtomicBool,
) -> Result<WorktreeSearchResult, RpcError> {
    let pattern = pattern(params)?;
    let limit = Limit {
        cancelled,
        deadline: Instant::now() + TIME_LIMIT,
    };
    let WorktreeFilesResult { paths, truncated } = walk(root, &limit);
    let next = AtomicUsize::new(0);
    let lines = AtomicUsize::new(0);
    let stopped = AtomicBool::new(truncated);
    let found = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if lines.load(Ordering::Relaxed) >= MAX_LINES || limit.reached() {
                        stopped.store(true, Ordering::Relaxed);
                        return;
                    }
                    // Large, binary and vanished files are not searched.
                    let Ok(file) = worktree_files::read(root, path) else {
                        continue;
                    };
                    // Whole files without a match are skipped quickly.
                    if !params.regex && !pattern.is_match(&file.content) {
                        continue;
                    }
                    if let Some(matches) = in_file(path, &file.content, &pattern) {
                        lines.fetch_add(matches.lines.len(), Ordering::Relaxed);
                        found.lock().expect("search results").push(matches);
                    }
                }
            });
        }
    });
    let mut files = found.into_inner().expect("search results");
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(WorktreeSearchResult {
        files,
        truncated: stopped.into_inner(),
    })
}

fn pattern(params: &WorktreeSearchParams) -> Result<Regex, RpcError> {
    if params.query.is_empty() {
        return Err(RpcError::invalid_params("Nothing to search for"));
    }
    if params.query.len() > MAX_QUERY {
        return Err(RpcError::invalid_params("The search text is too long"));
    }
    let source = if params.regex {
        params.query.clone()
    } else {
        regex::escape(&params.query)
    };
    RegexBuilder::new(&source)
        .case_insensitive(!params.match_case)
        .build()
        .map_err(|e| {
            // The last line says what is wrong; the others draw where.
            let text = e.to_string();
            let why = text.lines().last().unwrap_or_default().trim();
            let why = why.strip_prefix("error: ").unwrap_or(why);
            RpcError::invalid_params(format!("Not a valid regular expression: {why}"))
        })
}

fn in_file(path: &str, content: &str, pattern: &Regex) -> Option<WorktreeFileMatches> {
    let mut lines = Vec::new();
    let mut more = false;
    for (index, line) in content.lines().enumerate() {
        let ranges: Vec<(usize, usize)> = pattern
            .find_iter(line)
            .filter(|m| !m.is_empty())
            .take(MAX_RANGES)
            .map(|m| (m.start(), m.end()))
            .collect();
        if ranges.is_empty() {
            continue;
        }
        if lines.len() == MAX_FILE_LINES {
            more = true;
            break;
        }
        let (text, ranges) = shown(line, &ranges);
        lines.push(WorktreeLineMatch {
            line: u32::try_from(index + 1).unwrap_or(u32::MAX),
            text,
            ranges,
        });
    }
    (!lines.is_empty()).then(|| WorktreeFileMatches {
        path: path.to_owned(),
        lines,
        more,
    })
}

/// The part of a line to show, and where the matches are in it.
fn shown(line: &str, ranges: &[(usize, usize)]) -> (String, Vec<(u32, u32)>) {
    let first = ranges[0].0;
    let indent = line.len() - line.trim_start().len();
    let mut start = indent.min(first);
    let mut cut = "";
    if line[start..first].chars().count() > MAX_TEXT / 2 {
        start = line[..first]
            .char_indices()
            .rev()
            .nth(LEAD - 1)
            .map_or(start, |(at, _)| at);
        cut = "…";
    }
    let end = line[start..]
        .char_indices()
        .nth(MAX_TEXT)
        .map_or(line.len(), |(at, _)| start + at);
    let units = |to: usize| {
        let before = cut.encode_utf16().count() + line[start..to].encode_utf16().count();
        u32::try_from(before).unwrap_or(u32::MAX)
    };
    let marks = ranges
        .iter()
        .filter(|(from, _)| *from < end)
        .map(|(from, to)| (units(*from), units((*to).min(end))))
        .collect();
    let rest = if end < line.len() { "…" } else { "" };
    (format!("{cut}{}{rest}", &line[start..end]), marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        dir
    }

    fn find(dir: &Path, query: &str) -> WorktreeSearchResult {
        let params = WorktreeSearchParams {
            query: query.into(),
            ..WorktreeSearchParams::default()
        };
        search(dir, &params, &AtomicBool::new(false)).unwrap()
    }

    fn places(result: &WorktreeSearchResult) -> Vec<(&str, u32)> {
        let line = |f: &'_ WorktreeFileMatches| f.lines.iter().map(|l| l.line).collect::<Vec<_>>();
        result
            .files
            .iter()
            .flat_map(|f| line(f).into_iter().map(|l| (&*f.path, l)))
            .collect()
    }

    /// The marked parts of a line, as JavaScript would cut them.
    fn marked(line: &WorktreeLineMatch) -> Vec<String> {
        let units: Vec<u16> = line.text.encode_utf16().collect();
        line.ranges
            .iter()
            .map(|(a, b)| String::from_utf16(&units[*a as usize..*b as usize]).unwrap())
            .collect()
    }

    #[test]
    fn ignored_files_and_git_metadata_are_left_out() {
        let dir = tree(&[
            (".gitignore", "build/\n*.log\n"),
            (".git/config", "needle"),
            (".github/ci.yml", "needle"),
            ("build/out.txt", "needle"),
            ("a.log", "needle"),
            ("src/deep/a.swift", "needle"),
            ("src/.gitignore", "b.swift\n"),
            ("src/b.swift", "needle"),
            ("bin", "needle\0"),
        ]);
        let listed = files(dir.path(), &AtomicBool::new(false));
        assert_eq!(
            listed.paths,
            [
                ".github/ci.yml",
                ".gitignore",
                "bin",
                "src/.gitignore",
                "src/deep/a.swift"
            ]
        );
        assert!(!listed.truncated);
        let found = find(dir.path(), "needle");
        assert_eq!(
            places(&found),
            [(".github/ci.yml", 1), ("src/deep/a.swift", 1)]
        );
        assert!(!found.truncated);
    }

    /// Worktrees are under the rig home, which may be in a repository of
    /// dotfiles that ignores everything.
    #[test]
    fn ignore_files_around_the_worktree_do_not_count() {
        let dir = tree(&[(".gitignore", "*\n"), ("tree/a.txt", "needle")]);
        let found = find(&dir.path().join("tree"), "needle");
        assert_eq!(places(&found), [("a.txt", 1)]);
    }

    #[test]
    fn text_is_literal_and_ignores_case_unless_told() {
        let dir = tree(&[("a.txt", "Foo(1)\r\nfoo.1.\r\nÉCOLE foo(1) FOO(1)")]);
        assert_eq!(
            places(&find(dir.path(), "foo(1)")),
            [("a.txt", 1), ("a.txt", 3)]
        );
        assert_eq!(places(&find(dir.path(), "école")), [("a.txt", 3)]);
        let run = |query: &str, match_case, regex| {
            let params = WorktreeSearchParams {
                query: query.into(),
                match_case,
                regex,
                ..WorktreeSearchParams::default()
            };
            search(dir.path(), &params, &AtomicBool::new(false))
        };
        assert_eq!(
            places(&run("foo", true, false).unwrap()),
            [("a.txt", 2), ("a.txt", 3)]
        );
        // `^` and `$` are a line's, also with Windows line ends.
        assert_eq!(
            places(&run(r"^foo\S+$", false, true).unwrap()),
            [("a.txt", 1), ("a.txt", 2)]
        );
        // A pattern that matches nothing at all marks nothing.
        assert!(run("x*", false, true).unwrap().files.is_empty());
        let error = run("foo(", false, true).unwrap_err().message;
        assert_eq!(error, "Not a valid regular expression: unclosed group");
        assert!(run("", false, false).is_err());
        assert!(run(&"x".repeat(1001), false, false).is_err());
    }

    #[test]
    fn matches_are_marked_where_javascript_counts() {
        let long = format!("{}🎉 needle {}", "é".repeat(500), "x".repeat(500));
        let dir = tree(&[("a.txt", &format!("\t\t🎉 needle and needle\n{long}"))]);
        let found = find(dir.path(), "needle");
        let [short, cut] = &found.files[0].lines[..] else {
            panic!("{found:?}");
        };
        assert_eq!(short.text, "🎉 needle and needle");
        assert_eq!(marked(short), ["needle", "needle"]);
        assert!(cut.text.starts_with('…') && cut.text.ends_with('…'));
        assert!(cut.text.chars().count() <= MAX_TEXT + 2);
        assert_eq!(marked(cut), ["needle"]);
        // A search for the indentation itself.
        assert_eq!(
            marked(&find(dir.path(), "\t").files[0].lines[0]),
            ["\t", "\t"]
        );
    }

    #[test]
    fn many_matches_and_a_newer_search_end_it() {
        let many = "needle\n".repeat(200);
        let names: Vec<String> = (0..100).map(|i| format!("{i:03}.txt")).collect();
        let all: Vec<(&str, &str)> = names.iter().map(|n| (&**n, &*many)).collect();
        let dir = tree(&all);
        let found = find(dir.path(), "needle");
        assert!(found.truncated);
        assert!(
            found
                .files
                .iter()
                .all(|f| f.more && f.lines.len() == MAX_FILE_LINES)
        );
        let lines: usize = found.files.iter().map(|f| f.lines.len()).sum();
        // Each thread may finish the file it is on.
        assert!(
            (MAX_LINES..=MAX_LINES + 3 * MAX_FILE_LINES).contains(&lines),
            "{lines}"
        );

        let running = Running::default();
        let flag = running.flag();
        drop(running);
        let params = WorktreeSearchParams {
            query: "needle".into(),
            ..WorktreeSearchParams::default()
        };
        let ended = search(dir.path(), &params, &flag).unwrap();
        assert!(ended.truncated && ended.files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let outside = tree(&[("secret.txt", "needle")]);
        let dir = tree(&[("a.txt", "needle")]);
        std::os::unix::fs::symlink(outside.path(), dir.path().join("folder")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            dir.path().join("link.txt"),
        )
        .unwrap();
        assert_eq!(places(&find(dir.path(), "needle")), [("a.txt", 1)]);
    }
}
