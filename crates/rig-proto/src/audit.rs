//! `project.audit`: problems that commonly get an app refused at upload or
//! rejected in review, found by reading the project's files (decision 019).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::methods::{Method, ProjectPathParams};

/// `project.audit` (local): checks the iOS and Android apps in a folder for
/// known store problems. Offline, on this machine; no Xcode or Gradle.
pub struct ProjectAudit;

impl Method for ProjectAudit {
    const NAME: &'static str = "project.audit";
    type Params = ProjectPathParams;
    type Result = AuditReport;
}

/// How much a finding matters. The order is the report's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AuditSeverity {
    /// Refused at upload, or a crash in ordinary use.
    Error,
    /// Often questioned or rejected in review, or due to become an error.
    Warning,
    /// Worth knowing, or a value that could not be verified.
    Info,
}

/// One problem and how to fix it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditFinding {
    /// Stable, such as `ios.icon`; listed in decision 019.
    pub id: String,
    pub severity: AuditSeverity,
    pub message: String,
    pub fix: String,
    /// Where: relative to the audited folder, with `/` separators, when the
    /// file is in it, else an absolute path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file: Option<String>,
    /// The file's absolute path on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// 1-based.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
}

/// An app that was checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditApp {
    /// [`crate::methods::PLATFORM_IOS`] or
    /// [`crate::methods::PLATFORM_ANDROID`].
    pub platform: String,
    /// The Xcode target or the Gradle module.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditReport {
    /// The folder that was audited, absolute.
    pub root: String,
    pub apps: Vec<AuditApp>,
    /// Errors first.
    pub findings: Vec<AuditFinding>,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
    /// One line, such as `2 errors, 1 warning` or `no known problems
    /// found`. Never a promise that a store accepts the app.
    pub summary: String,
}
