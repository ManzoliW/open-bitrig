//! `rig project`: the project list kept by the local rigd.

use std::path::Path;

use anyhow::Context;
use rig_core::client::Client;
use rig_proto::methods::{Project, ProjectClose, ProjectList, ProjectOpen, ProjectPathParams};

/// rigd runs in another folder, so relative paths are resolved here.
fn params(path: &Path) -> anyhow::Result<ProjectPathParams> {
    let path =
        std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    Ok(ProjectPathParams {
        path: path.to_string_lossy().into_owned(),
    })
}

pub async fn open(client: &Client, path: &Path) -> anyhow::Result<()> {
    let project = client.call::<ProjectOpen>(params(path)?).await?;
    println!("Opened {} ({})", project.name, project.path);
    Ok(())
}

pub async fn close(client: &Client, path: &Path) -> anyhow::Result<()> {
    client.call::<ProjectClose>(params(path)?).await?;
    println!("Closed {}", path.display());
    Ok(())
}

pub async fn list(client: &Client) -> anyhow::Result<()> {
    let projects = client.call::<ProjectList>(()).await?;
    if projects.is_empty() {
        println!("No projects yet; add one with `rig project open <folder>`.");
    } else {
        print!("{}", format_list(&projects));
    }
    Ok(())
}

fn format_list(projects: &[Project]) -> String {
    let width = projects
        .iter()
        .map(|p| p.name.chars().count())
        .max()
        .unwrap_or(0)
        .max("NAME".len());
    let mut out = format!("{:width$}  PATH\n", "NAME");
    for p in projects {
        out.push_str(&format!("{:width$}  {}\n", p.name, p.path));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_lines_up() {
        let projects = [
            Project {
                name: "MyApp".into(),
                path: "/src/MyApp".into(),
            },
            Project {
                name: "rig".into(),
                path: "/src/rig".into(),
            },
        ];
        assert_eq!(
            format_list(&projects),
            "NAME   PATH\nMyApp  /src/MyApp\nrig    /src/rig\n"
        );
    }

    #[test]
    fn relative_paths_become_absolute() {
        let p = params(Path::new(".")).unwrap();
        assert!(Path::new(&p.path).is_absolute());
    }
}
