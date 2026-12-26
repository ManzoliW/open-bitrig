//! `sync.run` on the PC: push a project to a paired node.

use std::sync::Arc;
use std::time::Instant;

use rig_core::sync::{self as core_sync, project_id};
use rig_proto::frame::{FrameHeader, FrameKind, encode_frame};
use rig_proto::methods::{
    SyncBegin, SyncCommit, SyncCommitParams, SyncFilesParams, SyncManifest, SyncReport,
    SyncRunParams,
};
use rig_proto::rpc::RpcError;

use crate::ServerState;

pub async fn run(state: &Arc<ServerState>, params: SyncRunParams) -> Result<SyncReport, RpcError> {
    let started = Instant::now();
    let (node, client) = state.nodes.client(params.node.as_deref()).await?;
    let dir =
        std::path::absolute(&params.path).map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let root = crate::build::checkout_root(state, &dir).await?;
    let project = project_id(&root);
    let cache = state
        .home
        .join("sync-cache")
        .join(format!("{project}.json"));

    let scan_root = root.clone();
    let scan = crate::blocking(move || {
        core_sync::scan(&scan_root, &cache).map_err(|e| RpcError::failed(e.to_string()))
    })
    .await?;
    for skipped in &scan.skipped {
        tracing::warn!(path = skipped, "not synced: not a regular file (symlink?)");
    }

    let rpc = |e: rig_core::client::ClientError| RpcError::failed(format!("node {node}: {e}"));
    let missing = client
        .call::<SyncManifest>(SyncFilesParams {
            project: project.clone(),
            files: scan.files.clone(),
        })
        .await
        .map_err(rpc)?
        .missing;

    let mut sent_bytes = 0;
    let mut stream = None;
    if !missing.is_empty() {
        let send: Vec<_> = scan
            .files
            .iter()
            .filter(|f| missing.contains(&f.path))
            .cloned()
            .collect();
        let id = client
            .call::<SyncBegin>(SyncFilesParams {
                project: project.clone(),
                files: send.clone(),
            })
            .await
            .map_err(rpc)?
            .stream;
        let upload_client = Arc::clone(&client);
        let upload_root = root.clone();
        sent_bytes = crate::blocking(move || {
            let refs: Vec<_> = send.iter().collect();
            let mut sequence = 0;
            core_sync::encode_upload(&upload_root, &refs, |chunk| {
                let header = FrameHeader {
                    kind: FrameKind::FileChunk,
                    stream_id: id,
                    sequence,
                };
                sequence += 1;
                upload_client
                    .send_frame(encode_frame(&header, &chunk))
                    .map_err(|e| std::io::Error::other(e.to_string()))
            })
            .map_err(|e| RpcError::failed(e.to_string()))
        })
        .await?;
        stream = Some(id);
    }

    let committed = client
        .call::<SyncCommit>(SyncCommitParams {
            project: project.clone(),
            stream,
            files: scan.files.clone(),
        })
        .await
        .map_err(rpc)?;
    let report = SyncReport {
        node,
        project,
        files: u32::try_from(scan.files.len()).unwrap_or(u32::MAX),
        sent: missing,
        sent_bytes,
        deleted: committed.deleted,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    };
    tracing::info!(
        node = report.node,
        project = report.project,
        files = report.files,
        sent = report.sent.len(),
        sent_bytes,
        deleted = report.deleted.len(),
        hashed = scan.hashed,
        ms = report.duration_ms,
        "synced"
    );
    Ok(report)
}
