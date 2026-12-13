//! Which Xcode workspace, project or Swift package a folder holds.

use std::path::Path;

use crate::AppleError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContainerKind {
    Workspace,
    Project,
    Package,
}

/// The thing `xcodebuild` is pointed at, in the folder it was found in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub kind: ContainerKind,
    /// File name: `App.xcworkspace`, `App.xcodeproj` or `Package.swift`.
    pub name: String,
}

impl Container {
    /// The name without its extension; for a package, empty.
    pub fn stem(&self) -> &str {
        match self.kind {
            ContainerKind::Package => "",
            _ => self.name.rsplit_once('.').map_or(&self.name, |(s, _)| s),
        }
    }

    /// `xcodebuild` arguments that select it.
    pub fn args(&self) -> Vec<String> {
        match self.kind {
            ContainerKind::Workspace => vec!["-workspace".into(), self.name.clone()],
            ContainerKind::Project => vec!["-project".into(), self.name.clone()],
            // xcodebuild finds Package.swift in the working folder.
            ContainerKind::Package => vec![],
        }
    }
}

/// Looks in `dir` (not below it) for a workspace, else a project, else a
/// `Package.swift`. With several of one kind, the one named like the folder
/// wins, else the first by name.
pub fn find_container(dir: &Path) -> Result<Container, AppleError> {
    let mut found: Vec<Container> = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppleError::NoContainer(dir.to_owned())
        } else {
            AppleError::Io(e)
        }
    })?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = if name.ends_with(".xcworkspace") {
            ContainerKind::Workspace
        } else if name.ends_with(".xcodeproj") {
            ContainerKind::Project
        } else if name == "Package.swift" {
            ContainerKind::Package
        } else {
            continue;
        };
        found.push(Container { kind, name });
    }
    let folder = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    found.sort_by(|a, b| {
        (a.kind, a.stem() != folder, &a.name).cmp(&(b.kind, b.stem() != folder, &b.name))
    });
    found
        .into_iter()
        .next()
        .ok_or_else(|| AppleError::NoContainer(dir.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str) {
        if name.contains('.') && !name.ends_with(".swift") {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        } else {
            std::fs::write(dir.join(name), "").unwrap();
        }
    }

    #[test]
    fn prefers_workspace_then_project_then_package() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("App");
        std::fs::create_dir(&dir).unwrap();
        assert!(matches!(
            find_container(&dir),
            Err(AppleError::NoContainer(_))
        ));
        touch(&dir, "Package.swift");
        assert_eq!(find_container(&dir).unwrap().kind, ContainerKind::Package);
        touch(&dir, "Zed.xcodeproj");
        touch(&dir, "App.xcodeproj");
        let project = find_container(&dir).unwrap();
        assert_eq!(project.name, "App.xcodeproj");
        assert_eq!(project.args(), ["-project", "App.xcodeproj"]);
        touch(&dir, "App.xcworkspace");
        assert_eq!(find_container(&dir).unwrap().name, "App.xcworkspace");
    }

    #[test]
    fn missing_folder_is_no_container() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            find_container(&tmp.path().join("gone")),
            Err(AppleError::NoContainer(_))
        ));
    }
}
