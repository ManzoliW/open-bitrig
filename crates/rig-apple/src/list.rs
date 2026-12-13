//! `xcodebuild -list -json` output.

use rig_proto::methods::XcodeList;
use serde::Deserialize;

use crate::{AppleError, Container};

#[derive(Deserialize)]
struct Output {
    project: Option<Entry>,
    workspace: Option<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    schemes: Vec<String>,
    #[serde(default)]
    configurations: Vec<String>,
}

/// Reads the JSON, skipping anything printed before it.
pub fn parse_list(text: &str, container: &Container) -> Result<XcodeList, AppleError> {
    let parse = |message: String| AppleError::Parse {
        tool: "xcodebuild -list",
        message,
    };
    let start = text
        .find('{')
        .ok_or_else(|| parse("no JSON in the output".into()))?;
    let output: Output = serde_json::from_str(&text[start..]).map_err(|e| parse(e.to_string()))?;
    let entry = output
        .project
        .or(output.workspace)
        .ok_or_else(|| parse("neither a project nor a workspace".into()))?;
    Ok(XcodeList {
        container: container.name.clone(),
        schemes: entry.schemes,
        configurations: entry.configurations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContainerKind;

    #[test]
    fn reads_a_project() {
        let container = Container {
            kind: ContainerKind::Project,
            name: "HelloRig.xcodeproj".into(),
        };
        let list = parse_list(include_str!("../fixtures/list-project.json"), &container).unwrap();
        assert_eq!(list.schemes, ["HelloRig"]);
        assert_eq!(list.configurations, ["Debug", "Release"]);
        assert_eq!(list.container, "HelloRig.xcodeproj");
    }

    #[test]
    fn reads_a_workspace_after_noise() {
        let container = Container {
            kind: ContainerKind::Package,
            name: "Package.swift".into(),
        };
        let text =
            "Resolving packages...\n{\"workspace\": {\"name\": \"Kit\", \"schemes\": [\"Kit\"]}}";
        let list = parse_list(text, &container).unwrap();
        assert_eq!(list.schemes, ["Kit"]);
        assert!(list.configurations.is_empty());
        assert!(parse_list("nothing", &container).is_err());
    }
}
