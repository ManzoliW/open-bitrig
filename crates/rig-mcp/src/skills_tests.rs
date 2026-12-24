//! The guides in skills/ call these tools by name: `run {"path": "ios"}`.

use super::*;

const SKILLS: &[(&str, &str)] = &[
    (
        "port-kotlin-to-swift",
        include_str!("../../../skills/port-kotlin-to-swift/SKILL.md"),
    ),
    (
        "port-swift-to-kotlin",
        include_str!("../../../skills/port-swift-to-kotlin/SKILL.md"),
    ),
    (
        "test-app-with-rig",
        include_str!("../../../skills/test-app-with-rig/SKILL.md"),
    ),
];

/// Every tool call written in a skill names a real tool, with arguments it
/// has and none missing.
#[test]
fn skills_call_real_tools() {
    let tools = RigMcp::tool_router().list_all();
    for (skill, text) in SKILLS {
        let mut calls = 0;
        for code in text
            .lines()
            .flat_map(|line| line.split('`').skip(1).step_by(2))
        {
            let Some((name, args)) = code.split_once(" {\"") else {
                continue;
            };
            calls += 1;
            let args: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&format!("{{\"{args}"))
                    .unwrap_or_else(|e| panic!("{skill}: {code}: {e}"));
            let tool = tools
                .iter()
                .find(|tool| tool.name == name)
                .unwrap_or_else(|| panic!("{skill}: no tool {name}"));
            let known = tool.input_schema["properties"].as_object().unwrap();
            for arg in args.keys() {
                assert!(known.contains_key(arg), "{skill}: {name} has no {arg}");
            }
            for required in tool
                .input_schema
                .get("required")
                .and_then(|r| r.as_array())
                .into_iter()
                .flatten()
            {
                let required = required.as_str().unwrap();
                assert!(
                    args.contains_key(required),
                    "{skill}: {code}: no {required}"
                );
            }
        }
        assert!(calls > 3, "{skill}: only {calls} tool calls found");
    }
}
