//! `rig audit`: known store problems in a project, found by the local rigd.

use std::path::Path;

use rig_core::audit::{format_finding, headline};
use rig_core::client::Client;
use rig_proto::methods::{AuditReport, ProjectAudit};

use crate::project;

/// Audits `path` and prints the report.
pub async fn audit(client: &Client, path: &Path, json: bool) -> anyhow::Result<AuditReport> {
    let report = client.call::<ProjectAudit>(project::params(path)?).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(report);
    }
    let cwd = std::env::current_dir().ok();
    for finding in &report.findings {
        println!("{}", format_finding(finding, cwd.as_deref()));
    }
    if !report.findings.is_empty() {
        println!();
    }
    println!("{}", headline(&report));
    println!("Only known problems are checked; a store can still refuse the app.");
    Ok(report)
}

/// 0: nothing to fix; 1: errors (or, when strict, warnings); 2: the audit
/// could not run, so a script does not take that for a clean project.
pub fn exit_code(result: anyhow::Result<AuditReport>, strict: bool) -> i32 {
    match result {
        Ok(report) => i32::from(report.errors > 0 || (strict && report.warnings > 0)),
        Err(e) => {
            eprintln!("Error: {e:?}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_tell_problems_from_failures() {
        let report = |errors, warnings| {
            Ok(AuditReport {
                root: String::new(),
                apps: Vec::new(),
                findings: Vec::new(),
                errors,
                warnings,
                infos: 1,
                summary: String::new(),
            })
        };
        assert_eq!(exit_code(report(0, 0), true), 0);
        assert_eq!(exit_code(report(0, 2), false), 0);
        assert_eq!(exit_code(report(0, 2), true), 1);
        assert_eq!(exit_code(report(1, 0), false), 1);
        assert_eq!(exit_code(Err(anyhow::anyhow!("x")), false), 2);
    }
}
