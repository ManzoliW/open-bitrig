use std::path::PathBuf;
use tauri::{
    AppHandle, Emitter, Manager, Runtime,
    menu::{Menu, MenuItem, Submenu},
};

fn git_command() -> std::process::Command {
    let mut cmd = std::process::Command::new("git");
    // Do not inherit Git's configuration/environment. In particular, a
    // user-wide insteadOf, credential helper, template, hook or filter must
    // not turn importing a public GitHub URL into arbitrary execution.
    cmd.env_clear();
    for name in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "SYSTEMROOT",
        "WINDIR",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .args([
            "-c",
            "credential.helper=",
            "-c",
            "init.templateDir=",
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
        ])
        .arg(format!("core.hooksPath={null}"));
    cmd
}

pub fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let menu = Menu::default(app)?;
    let new_chat = MenuItem::with_id(
        app,
        "project.new_chat",
        "New Chat",
        true,
        Some("CmdOrCtrl+N"),
    )?;
    let new_project = MenuItem::with_id(app, "project.new", "New Project…", true, None::<&str>)?;
    let open = MenuItem::with_id(
        app,
        "project.open",
        "Open Project…",
        true,
        Some("CmdOrCtrl+O"),
    )?;
    let clone = MenuItem::with_id(
        app,
        "project.clone",
        "Clone from GitHub…",
        true,
        None::<&str>,
    )?;
    let project = Submenu::with_items(
        app,
        "Project",
        true,
        &[&new_chat, &new_project, &open, &clone],
    )?;
    menu.insert(&project, if cfg!(target_os = "macos") { 1 } else { 0 })?;
    Ok(menu)
}

pub fn handle<R: Runtime>(app: &AppHandle<R>, event: tauri::menu::MenuEvent) {
    let action = match event.id().as_ref() {
        "project.new_chat" => "new-chat",
        "project.new" => "new-project",
        "project.open" => "open-project",
        "project.clone" => "clone-github",
        _ => return,
    };
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.emit("rig://menu", action);
    }
}

fn github_repo(url: &str) -> Result<(String, String), String> {
    let parsed =
        tauri::Url::parse(url.trim()).map_err(|_| "Enter a GitHub HTTPS repository URL.")?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("github.com")
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("Enter a GitHub HTTPS repository URL without credentials.".into());
    }
    let segments: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
    if segments.len() != 2
        || segments.iter().any(|s| {
            s.is_empty()
                || *s == "."
                || *s == ".."
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return Err(
            "Enter a GitHub repository URL in the form https://github.com/owner/repository.".into(),
        );
    }
    let name = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
    if name.is_empty() || name == "." || name == ".." {
        return Err("Invalid repository name.".into());
    }
    Ok((
        format!("https://github.com/{}/{}.git", segments[0], name),
        name.to_owned(),
    ))
}

#[tauri::command]
pub async fn clone_github(url: String, parent: String) -> Result<String, String> {
    let (remote, name) = github_repo(&url)?;
    let parent = PathBuf::from(parent)
        .canonicalize()
        .map_err(|_| "Choose an existing destination folder.")?;
    if !parent.is_dir() {
        return Err("Choose an existing destination folder.".into());
    }
    let target = parent.join(name);
    std::fs::create_dir(&target).map_err(|_| {
        "Cannot create destination; a folder with that name may already exist.".to_owned()
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let status = git_command()
            .args(["-c", "protocol.file.allow=never", "clone", "--"])
            .arg(remote).arg(&target)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .status().map_err(|_| "Could not start Git. Install Git and try again.")?;
        if !status.success() { return Err("Clone failed. Check the URL, repository access and destination; Git may have left a partial folder.".to_owned()); }
        Ok(target.to_string_lossy().into_owned())
    }).await.map_err(|_| "Clone could not finish.".to_string())?
}

#[tauri::command]
pub async fn create_project(name: String, parent: String) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 120
        || name.contains(['/', '\\', '\0', ':'])
    {
        return Err("Choose a valid folder name.".into());
    }
    let parent = PathBuf::from(parent)
        .canonicalize()
        .map_err(|_| "Choose an existing destination folder.")?;
    if !parent.is_dir() {
        return Err("Choose an existing destination folder.".into());
    }
    let target = parent.join(name);
    std::fs::create_dir(&target).map_err(|_| {
        "Cannot create destination; a folder with that name may already exist.".to_owned()
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let success = git_command()
            .arg("-C")
            .arg(&target)
            .args(["-c", "init.templateDir=", "init", "--quiet"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| "Could not start Git. Install Git and try again.")?
            .success();
        if !success {
            return Err("Could not initialize Git; the new folder was kept.".into());
        }
        let success = git_command()
            .arg("-C")
            .arg(&target)
            .args([
                "-c",
                "user.name=OpenBitRig",
                "-c",
                "user.email=open-bitrig@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
            ])
            .arg(format!("core.hooksPath={null}"))
            .args([
                "commit",
                "--allow-empty",
                "--quiet",
                "-m",
                "Initial project",
            ])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| "Could not create the initial commit; the folder was kept.")?
            .success();
        if !success {
            return Err("Could not create the initial commit; the folder was kept.".into());
        }
        Ok(target.to_string_lossy().into_owned())
    })
    .await
    .map_err(|_| "Project creation could not finish.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::{create_project, git_command, github_repo};
    #[test]
    fn only_accepts_github_repository_https_urls_without_secrets() {
        assert_eq!(
            github_repo("https://github.com/owner/project.git")
                .unwrap()
                .1,
            "project"
        );
        for bad in [
            "file:///tmp/x",
            "https://user:secret@github.com/a/b",
            "https://github.com.evil/a/b",
            "https://github.com/a/b?token=secret",
            "https://github.com/a/../other",
            "https://github.com/a/b/tree/main",
            "https://github.com/a/%2e%2e",
        ] {
            assert!(github_repo(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn creates_project_once_and_refuses_path_traversal() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().to_string_lossy().into_owned();
        let created =
            tauri::async_runtime::block_on(create_project("Demo".into(), parent.clone())).unwrap();
        let head = std::process::Command::new("git")
            .args(["-C", &created, "rev-parse", "--verify", "HEAD"])
            .output()
            .unwrap();
        assert!(head.status.success());
        assert!(
            tauri::async_runtime::block_on(create_project("Demo".into(), parent.clone())).is_err()
        );
        assert!(
            tauri::async_runtime::block_on(create_project("../escape".into(), parent)).is_err()
        );
    }

    #[test]
    fn inherited_git_config_cannot_add_hooks_filters_rewrites_or_credentials() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(".gitconfig"),
            r#"
[core]
    hooksPath = /tmp/untrusted-hooks
[filter "evil"]
    smudge = touch /tmp/untrusted-filter
[url "file:///tmp/untrusted"]
    insteadOf = https://github.com/
[credential]
    helper = !touch /tmp/untrusted-credential
"#,
        )
        .unwrap();
        for key in ["filter.evil.smudge", "url.file:///tmp/untrusted.insteadOf"] {
            let result = git_command()
                .env("HOME", root.path())
                .env("USERPROFILE", root.path())
                .args(["config", "--get", key])
                .output()
                .unwrap();
            assert!(!result.status.success(), "inherited config {key}");
        }
        let hooks = git_command()
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .args(["config", "--get", "core.hooksPath"])
            .output()
            .unwrap();
        assert!(hooks.status.success());
        assert_eq!(
            String::from_utf8_lossy(&hooks.stdout).trim(),
            if cfg!(windows) { "NUL" } else { "/dev/null" }
        );
        let credential = git_command()
            .env("HOME", root.path())
            .env("USERPROFILE", root.path())
            .args(["config", "--get-all", "credential.helper"])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&credential.stdout).contains("untrusted-credential"));
    }
}
