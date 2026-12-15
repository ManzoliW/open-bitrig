//! The project list, saved as `~/.rig/projects.toml`.
//!
//! ```toml
//! [[project]]
//! name = "MyApp"
//! path = "/Users/me/src/MyApp"
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rig_proto::methods::Project;
use serde::{Deserialize, Serialize};

/// File name of the project list inside rig's home folder.
pub const PROJECTS_FILE: &str = "projects.toml";

#[derive(Debug, thiserror::Error)]
pub enum ProjectsError {
    #[error("cannot read {path}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid project list in {path}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("cannot write {path}")]
    Write { path: PathBuf, source: io::Error },
}

/// Projects in the order they were opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectStore {
    #[serde(default, rename = "project")]
    projects: Vec<StoredProject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredProject {
    name: String,
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_checkout: Option<String>,
}

impl ProjectStore {
    /// Reads the list from `home`; a missing file is an empty list.
    pub fn load(home: &Path) -> Result<Self, ProjectsError> {
        let path = home.join(PROJECTS_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|source| ProjectsError::Parse {
                path,
                source: Box::new(source),
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ProjectsError::Read { path, source }),
        }
    }

    /// Writes the list to `home`.
    pub fn save(&self, home: &Path) -> Result<(), ProjectsError> {
        let path = home.join(PROJECTS_FILE);
        let text = toml::to_string(self).expect("project list always serializes");
        fs::create_dir_all(home)
            .and_then(|()| fs::write(&path, text))
            .map_err(|source| ProjectsError::Write { path, source })
    }

    pub fn list(&self) -> Vec<Project> {
        self.projects
            .iter()
            .map(|p| Project {
                name: p.name.clone(),
                path: p.path.clone(),
                selected_checkout: p.selected_checkout.clone(),
            })
            .collect()
    }

    /// Adds the repository at `repo_root`; returns its entry and whether it
    /// was new.
    pub fn add(&mut self, repo_root: &Path) -> (Project, bool) {
        self.add_with_checkout(repo_root, repo_root)
    }

    /// Adds or updates a project's selected checkout. Caller verifies that
    /// both paths belong to the same repository.
    pub fn add_with_checkout(&mut self, repo_root: &Path, checkout: &Path) -> (Project, bool) {
        let path = repo_root.to_string_lossy().into_owned();
        let selected_checkout = checkout.to_string_lossy().into_owned();
        if let Some(p) = self.projects.iter_mut().find(|p| same(&p.path, &path)) {
            let changed = p
                .selected_checkout
                .as_ref()
                .is_none_or(|old| !same(old, &selected_checkout));
            p.selected_checkout = Some(selected_checkout);
            let project = Project {
                name: p.name.clone(),
                path: p.path.clone(),
                selected_checkout: p.selected_checkout.clone(),
            };
            return (project, changed);
        }
        let name = repo_root
            .file_name()
            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        self.projects.push(StoredProject {
            name: name.clone(),
            path: path.clone(),
            selected_checkout: Some(selected_checkout.clone()),
        });
        (
            Project {
                name,
                path,
                selected_checkout: Some(selected_checkout),
            },
            true,
        )
    }

    /// Removes the project at `repo_root`; returns whether it was listed.
    pub fn remove(&mut self, repo_root: &Path) -> bool {
        let path = repo_root.to_string_lossy();
        let before = self.projects.len();
        self.projects.retain(|p| !same(&p.path, &path));
        self.projects.len() != before
    }
}

/// Whether two listed paths name the same folder. Early versions on
/// Windows saved `C:/Users/me/app`, later ones `C:\Users\me\app`.
fn same(a: &str, b: &str) -> bool {
    key(a, cfg!(windows)) == key(b, cfg!(windows))
}

/// A path to compare: on Windows `/` is `\` and case does not matter
/// (NTFS folders are case-insensitive); a trailing separator is dropped.
fn key(path: &str, windows: bool) -> String {
    if windows {
        let path = path.replace('/', "\\").to_lowercase();
        // `C:\` itself keeps its separator.
        match path.strip_suffix('\\') {
            Some(rest) if !rest.ends_with(':') => rest.to_owned(),
            _ => path,
        }
    } else {
        match path.strip_suffix('/') {
            Some(rest) if !rest.is_empty() => rest.to_owned(),
            _ => path.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_list_remove_and_reload() {
        let home = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::load(home.path()).unwrap();
        assert!(store.list().is_empty());

        let repo = home.path().join("src").join("MyApp");
        let (project, new) = store.add(&repo);
        assert!(new);
        assert_eq!(project.name, "MyApp");
        assert!(!store.add(&repo).1, "opening twice keeps one entry");
        store.add(&home.path().join("Other"));
        store.save(home.path()).unwrap();

        let mut store = ProjectStore::load(home.path()).unwrap();
        let names: Vec<_> = store.list().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["MyApp", "Other"]);
        assert!(store.remove(&repo));
        assert!(!store.remove(&repo));
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn old_projects_load_and_selection_updates_persist() {
        let home = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join(PROJECTS_FILE),
            "[[project]]\nname = 'repo'\npath = '/repo'\n",
        )
        .unwrap();
        let mut store = ProjectStore::load(home.path()).unwrap();
        assert_eq!(store.list()[0].selected_checkout, None);
        let (project, changed) = store.add_with_checkout(Path::new("/repo"), Path::new("/linked"));
        assert!(changed);
        assert_eq!(project.selected_checkout.as_deref(), Some("/linked"));
        assert!(
            !store
                .add_with_checkout(Path::new("/repo"), Path::new("/linked"))
                .1
        );
        store.save(home.path()).unwrap();
        let loaded = ProjectStore::load(home.path()).unwrap();
        assert_eq!(loaded.list().len(), 1);
        assert_eq!(
            loaded.list()[0].selected_checkout.as_deref(),
            Some("/linked")
        );
    }

    #[test]
    fn windows_paths_match_whatever_the_slashes_or_case() {
        let saved = key("C:/Users/William/rig-demo", true);
        assert_eq!(saved, key("C:\\Users\\William\\rig-demo", true));
        assert_eq!(saved, key("c:\\users\\william\\RIG-DEMO\\", true));
        assert_ne!(saved, key("C:\\Users\\William\\rig-demo2", true));
        assert_eq!(key("C:\\", true), "c:\\");
        // Elsewhere only a trailing slash is ignored: case matters.
        assert_eq!(key("/src/App/", false), "/src/App");
        assert_ne!(key("/src/App", false), key("/src/app", false));
        assert_eq!(key("/", false), "/");
    }

    #[test]
    fn bad_file_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join(PROJECTS_FILE), "project = 3").unwrap();
        assert!(matches!(
            ProjectStore::load(home.path()),
            Err(ProjectsError::Parse { .. })
        ));
    }
}
