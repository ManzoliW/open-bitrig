//! An Xcode project's app targets: their Release build settings and the
//! files they compile and copy.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::plist::{Node, Value, parse_openstep};
use super::source::read_text;
use super::{files_under, normalize};

/// A value read from a project, as far as it can be known without building.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Setting {
    /// The value, with build variables filled in, and its line in the
    /// project file.
    Set(String, Option<u32>),
    Missing,
    /// It is set somewhere rig does not evaluate: why.
    Unknown(String),
}

impl Setting {
    pub(super) fn is_yes(&self) -> bool {
        matches!(self, Self::Set(v, _) if ["YES", "TRUE", "1"].contains(&v.to_ascii_uppercase().as_str()))
    }
}

pub(super) struct Project {
    /// `project.pbxproj`.
    pub file: PathBuf,
    /// The folder paths are relative to.
    pub dir: PathBuf,
    root: Node,
    /// Files and folders by object id.
    paths: HashMap<String, PathBuf>,
}

impl Project {
    /// Reads `<name>.xcodeproj/project.pbxproj`; `None` if it is not a
    /// project file.
    pub(super) fn read(file: &Path) -> Option<Self> {
        let root = parse_openstep(&read_text(file)?)?;
        let mut dir = file.parent()?.parent()?.to_owned();
        let project = object(&root, root.text("rootObject")?)?;
        if let Some(sub) = project.text("projectDirPath").filter(|p| !p.is_empty()) {
            dir = normalize(&dir.join(sub));
        }
        let mut paths = HashMap::new();
        // The group tree, without recursion: the file is not trusted.
        let mut todo = vec![(project.text("mainGroup")?.to_owned(), dir.clone())];
        while let Some((id, parent)) = todo.pop() {
            let Some(node) = object(&root, &id) else {
                continue;
            };
            let base = match node.text("sourceTree") {
                Some("SOURCE_ROOT") => &dir,
                Some("<group>" | "<absolute>") | None => &parent,
                // The SDK's and the build's own files.
                Some(_) => continue,
            };
            let path = match node.text("path") {
                Some(path) => normalize(&base.join(path)),
                None => base.clone(),
            };
            if paths.insert(id, path.clone()).is_some() {
                continue;
            }
            todo.extend(
                node.list("children")
                    .into_iter()
                    .map(|c| (c.to_owned(), path.clone())),
            );
        }
        Some(Self {
            file: file.to_owned(),
            dir,
            root,
            paths,
        })
    }

    /// The targets that build an app (or an App Clip).
    pub(super) fn apps(&self) -> Vec<Target<'_>> {
        let project = object(&self.root, self.root.text("rootObject").unwrap_or(""));
        let ids = project.map(|p| p.list("targets")).unwrap_or_default();
        ids.into_iter()
            .filter_map(|id| {
                let node = object(&self.root, id)?;
                let kind = node.text("productType")?;
                let clip = match kind {
                    "com.apple.product-type.application" => false,
                    "com.apple.product-type.application.on-demand-install-capable" => true,
                    _ => return None,
                };
                Some(Target {
                    project: self,
                    id: id.to_owned(),
                    node,
                    name: node.text("name").unwrap_or("app").to_owned(),
                    clip,
                    layers: [Some(node), project]
                        .into_iter()
                        .flatten()
                        .filter_map(|n| self.release(n))
                        .collect(),
                    files: OnceCell::new(),
                })
            })
            .collect()
    }

    /// The configuration an archive uses: `Release`, else the default one.
    fn release(&self, owner: &Node) -> Option<&Node> {
        let list = object(&self.root, owner.text("buildConfigurationList")?)?;
        let all: Vec<&Node> = list
            .list("buildConfigurations")
            .into_iter()
            .filter_map(|id| object(&self.root, id))
            .collect();
        let named = |name: &str| all.iter().find(|c| c.text("name") == Some(name));
        named("Release")
            .or_else(|| named(list.text("defaultConfigurationName")?))
            .or(all.last())
            .copied()
    }
}

fn object<'a>(root: &'a Node, id: &str) -> Option<&'a Node> {
    root.get("objects")?.get(id)
}

pub(super) struct Target<'a> {
    pub project: &'a Project,
    pub name: String,
    /// An App Clip, which ships inside its app.
    pub clip: bool,
    id: String,
    node: &'a Node,
    /// The target's configuration, then the project's.
    layers: Vec<&'a Node>,
    files: OnceCell<Vec<PathBuf>>,
}

impl Target<'_> {
    /// A build setting's value in a Release build for iOS devices.
    pub(super) fn setting(&self, name: &str) -> Setting {
        self.setting_at(name, 0)
    }

    fn setting_at(&self, name: &str, depth: u32) -> Setting {
        for config in &self.layers {
            let settings = config.get("buildSettings");
            let hit = settings.and_then(|s| {
                // `NAME[sdk=iphoneos*]` wins over `NAME` on a device.
                s.dict()?
                    .iter()
                    .find(|(k, _)| {
                        k.strip_prefix(name)
                            .is_some_and(|rest| rest.starts_with("[sdk=iphoneos"))
                    })
                    .map(|(_, v)| v)
                    .or_else(|| s.get(name))
            });
            if let Some(node) = hit {
                let text = node.strings().join(" ");
                if text.trim() != "$(inherited)" {
                    return match self.expand(&text, depth) {
                        Some(value) => Setting::Set(value, Some(node.line)),
                        None => Setting::Unknown(format!("it is set to `{text}`")),
                    };
                }
            }
            if let Some(file) = self.xcconfig(config, name) {
                return Setting::Unknown(format!("it may come from {file}"));
            }
        }
        Setting::Missing
    }

    /// The configuration file that sets `name`, or may.
    fn xcconfig(&self, config: &Node, name: &str) -> Option<String> {
        if config.get("baseConfigurationReferenceAnchor").is_some() {
            return Some("an xcconfig file".to_owned());
        }
        let id = config.text("baseConfigurationReference")?;
        let Some(path) = self.project.paths.get(id) else {
            return Some("an xcconfig file".to_owned());
        };
        let file = path.file_name()?.to_string_lossy().into_owned();
        // CocoaPods' files hold search paths and flags only.
        let pods = |name: &str| name.starts_with("Pods-");
        if pods(&file) {
            return None;
        }
        let Some(text) = read_text(path) else {
            return Some(file);
        };
        text.lines()
            .map(str::trim)
            .any(|line| {
                if let Some(include) = line.strip_prefix("#include") {
                    let included = include.trim_matches(|c: char| "?\" \t".contains(c));
                    return !included.rsplit(['/', '\\']).next().is_some_and(pods);
                }
                line.strip_prefix(name)
                    .is_some_and(|rest| rest.trim_start().starts_with(['=', '[']))
            })
            .then_some(file)
    }

    /// `text` with its `$(VARIABLES)` filled in; `None` if one is not known.
    pub(super) fn expand(&self, text: &str, depth: u32) -> Option<String> {
        if depth > 8 {
            return None;
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let close = match after.chars().next() {
                Some('(') => ')',
                Some('{') => '}',
                _ => return None,
            };
            let end = after.find(close)?;
            let (name, modifier) = match after[1..end].split_once(':') {
                Some((name, modifier)) => (name, Some(modifier)),
                None => (&after[1..end], None),
            };
            let value = match name {
                "TARGET_NAME" | "TARGETNAME" => self.name.clone(),
                "SRCROOT" | "PROJECT_DIR" | "SOURCE_ROOT" => {
                    self.project.dir.to_string_lossy().into_owned()
                }
                _ => match self.setting_at(name, depth + 1) {
                    Setting::Set(value, _) => value,
                    Setting::Missing if name == "PRODUCT_NAME" => self.name.clone(),
                    Setting::Missing | Setting::Unknown(_) => return None,
                },
            };
            match modifier {
                None => out.push_str(&value),
                Some("rfc1034identifier") => out.extend(value.chars().map(|c| {
                    if c.is_ascii_alphanumeric() || c == '.' {
                        c
                    } else {
                        '-'
                    }
                })),
                Some(_) => return None,
            }
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }

    /// The files this target compiles and copies, folders expanded.
    pub(super) fn files(&self) -> &[PathBuf] {
        self.files.get_or_init(|| {
            let mut out = BTreeSet::new();
            let mut add = |path: &Path| {
                if path.is_dir() {
                    out.extend(files_under(path));
                } else if path.is_file() {
                    out.insert(path.to_owned());
                }
            };
            let root = &self.project.root;
            let paths = &self.project.paths;
            for phase in self.node.list("buildPhases") {
                let Some(phase) = object(root, phase) else {
                    continue;
                };
                if !matches!(
                    phase.text("isa"),
                    Some("PBXSourcesBuildPhase" | "PBXResourcesBuildPhase")
                ) {
                    continue;
                }
                for id in phase.list("files") {
                    let file = object(root, id).and_then(|f| f.text("fileRef"));
                    let Some(file) = file else { continue };
                    let node = object(root, file);
                    if node.and_then(|n| n.text("isa")) == Some("PBXVariantGroup") {
                        // One file per language.
                        for child in node.map(|n| n.list("children")).unwrap_or_default() {
                            if let Some(path) = paths.get(child) {
                                add(path);
                            }
                        }
                    } else if let Some(path) = paths.get(file) {
                        add(path);
                    }
                }
            }
            out.extend(self.synchronized());
            out.into_iter().collect()
        })
    }

    /// Files of the folders Xcode 16 keeps in sync with the disk. A folder
    /// belongs to targets, and lists exceptions per target: files left out
    /// of its own targets, or added to others.
    fn synchronized(&self) -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        let root = &self.project.root;
        let own = self.node.list("fileSystemSynchronizedGroups");
        let empty = BTreeMap::new();
        let objects = root.get("objects").and_then(Node::dict).unwrap_or(&empty);
        for (id, group) in objects {
            if group.text("isa") != Some("PBXFileSystemSynchronizedRootGroup") {
                continue;
            }
            let Some(dir) = self.project.paths.get(id) else {
                continue;
            };
            let exceptions: Vec<PathBuf> = group
                .list("exceptions")
                .into_iter()
                .filter_map(|e| object(root, e))
                .filter(|e| e.text("target") == Some(&self.id))
                .flat_map(|e| e.list("membershipExceptions"))
                .map(|p| normalize(&dir.join(p)))
                .collect();
            let excepted = |file: &Path| exceptions.iter().any(|e| file.starts_with(e));
            let owned = own.contains(&id.as_str());
            if owned || !exceptions.is_empty() {
                out.extend(
                    files_under(dir)
                        .into_iter()
                        .filter(|f| excepted(f) != owned),
                );
            }
        }
        out
    }
}

/// A plist value as a flag: Xcode writes both `<true/>` and `YES`.
pub(super) fn is_true(node: &Node) -> bool {
    match &node.value {
        Value::Bool(b) => *b,
        Value::String(s) => ["YES", "TRUE", "1"].contains(&s.to_ascii_uppercase().as_str()),
        _ => false,
    }
}
