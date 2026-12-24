//! `project.audit` over the protocol: any folder on this machine, whether or
//! not it is a listed project or a git repository.

mod common;

use common::start;
use rig_core::client::{Client, ClientError};
use rig_proto::methods::{AuditSeverity, ProjectAudit, ProjectPathParams};
use rig_proto::rpc::code;

#[tokio::test]
async fn a_folder_is_audited_without_opening_it() {
    let server = start().await;
    let client = Client::connect(&server.url, &server.token).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("build.gradle"),
        "plugins { id 'com.android.application' }\nandroid { defaultConfig {\n  applicationId 'com.example.app'\n} }\n",
    )
    .unwrap();
    let audit = |path: String| client.call::<ProjectAudit>(ProjectPathParams { path });
    let path = dir.path().to_string_lossy().into_owned();
    let report = audit(path).await.unwrap();
    let first = report
        .findings
        .iter()
        .find(|f| f.id == "android.application-id")
        .unwrap();
    assert_eq!(first.severity, AuditSeverity::Error);
    assert_eq!(first.file.as_deref(), Some("build.gradle"));
    assert_eq!(first.line, Some(3));
    assert!(std::path::Path::new(first.path.as_deref().unwrap()).is_file());

    let error = audit(".".into()).await.unwrap_err();
    assert!(matches!(&error, ClientError::Rpc(e) if e.code == code::INVALID_PARAMS));
    let empty = tempfile::tempdir().unwrap();
    let error = audit(empty.path().to_string_lossy().into_owned())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no Xcode project"), "{error}");
}
