//! Writes `methods.ts` next to the ts-rs bindings: every method's wire name
//! mapped to its params and result types, and every notification's name to
//! its params. The UI's typed `call` is built on it. Runs with `cargo test`,
//! like the ts-rs export; CI fails if the file is stale.

use std::any::TypeId;
use std::collections::BTreeSet;

use ts_rs::{Config, TS, TypeVisitor};

use crate::chat::*;
use crate::hub::*;
use crate::methods::*;

/// A TypeScript type expression and the exported types it names.
fn type_ref<T: TS + 'static>(cfg: &Config, imports: &mut BTreeSet<String>) -> String {
    struct Exported<'a>(&'a Config, &'a mut BTreeSet<String>);
    impl TypeVisitor for Exported<'_> {
        fn visit<U: TS + 'static + ?Sized>(&mut self) {
            if U::output_path().is_some() {
                self.1.insert(U::ident(self.0));
            }
        }
    }
    if TypeId::of::<T>() == TypeId::of::<()>() {
        return "null".to_owned();
    }
    let mut visitor = Exported(cfg, imports);
    if T::output_path().is_some() {
        visitor.visit::<T>();
    } else {
        // `Vec<AgentInfo>` and the like: import the element type.
        T::visit_generics(&mut visitor);
    }
    T::name(cfg)
}

fn method<M: Method>(cfg: &Config, imports: &mut BTreeSet<String>) -> String
where
    M::Params: TS + 'static,
    M::Result: TS + 'static,
{
    let params = type_ref::<M::Params>(cfg, imports);
    let result = type_ref::<M::Result>(cfg, imports);
    format!(
        "  \"{}\": {{ params: {params}; result: {result} }};\n",
        M::NAME
    )
}

fn notification<N: NotificationMethod>(cfg: &Config, imports: &mut BTreeSet<String>) -> String
where
    N::Params: TS + 'static,
{
    format!(
        "  \"{}\": {};\n",
        N::NAME,
        type_ref::<N::Params>(cfg, imports)
    )
}

pub(crate) fn render(cfg: &Config) -> String {
    let mut imports = BTreeSet::new();
    let methods = [
        method::<Auth>(cfg, &mut imports),
        method::<ProviderDetect>(cfg, &mut imports),
        method::<CodexStart>(cfg, &mut imports),
        method::<CodexStop>(cfg, &mut imports),
        method::<CodexAccount>(cfg, &mut imports),
        method::<CodexLoginStart>(cfg, &mut imports),
        method::<CodexModels>(cfg, &mut imports),
        method::<CodexCapabilities>(cfg, &mut imports),
        method::<CodexUserInputRespond>(cfg, &mut imports),
        method::<CodexThreadStart>(cfg, &mut imports),
        method::<CodexTurnStart>(cfg, &mut imports),
        method::<CodexTurnCancel>(cfg, &mut imports),
        method::<CodexWorktreeCreate>(cfg, &mut imports),
        method::<NodeInfoMethod>(cfg, &mut imports),
        method::<ProjectOpen>(cfg, &mut imports),
        method::<ProjectList>(cfg, &mut imports),
        method::<ProjectClose>(cfg, &mut imports),
        method::<ProjectAudit>(cfg, &mut imports),
        method::<PairStart>(cfg, &mut imports),
        method::<PairClaim>(cfg, &mut imports),
        method::<NodeAdd>(cfg, &mut imports),
        method::<NodeList>(cfg, &mut imports),
        method::<NodeRemove>(cfg, &mut imports),
        method::<SyncRun>(cfg, &mut imports),
        method::<SyncManifest>(cfg, &mut imports),
        method::<SyncBegin>(cfg, &mut imports),
        method::<SyncCommit>(cfg, &mut imports),
        method::<ProjectSchemes>(cfg, &mut imports),
        method::<BuildStart>(cfg, &mut imports),
        method::<BuildCancel>(cfg, &mut imports),
        method::<JobList>(cfg, &mut imports),
        method::<JobGet>(cfg, &mut imports),
        method::<XcodeListMethod>(cfg, &mut imports),
        method::<XcodeBuild>(cfg, &mut imports),
        method::<XcodeCancel>(cfg, &mut imports),
        method::<SimList>(cfg, &mut imports),
        method::<SimBoot>(cfg, &mut imports),
        method::<SimScreenshot>(cfg, &mut imports),
        method::<SimStreamStart>(cfg, &mut imports),
        method::<SimStreamStop>(cfg, &mut imports),
        method::<RunStart>(cfg, &mut imports),
        method::<RunStop>(cfg, &mut imports),
        method::<SimctlList>(cfg, &mut imports),
        method::<SimctlBoot>(cfg, &mut imports),
        method::<SimctlScreenshot>(cfg, &mut imports),
        method::<SimctlStreamStart>(cfg, &mut imports),
        method::<SimctlStreamStop>(cfg, &mut imports),
        method::<SimctlRun>(cfg, &mut imports),
        method::<SimctlDuo>(cfg, &mut imports),
        method::<SimSnapshot>(cfg, &mut imports),
        method::<SimAct>(cfg, &mut imports),
        method::<SimWait>(cfg, &mut imports),
        method::<SimctlSnapshot>(cfg, &mut imports),
        method::<SimctlAct>(cfg, &mut imports),
        method::<QueueEnter>(cfg, &mut imports),
        method::<AndroidList>(cfg, &mut imports),
        method::<AndroidBoot>(cfg, &mut imports),
        method::<AndroidScreenshot>(cfg, &mut imports),
        method::<AndroidStreamStart>(cfg, &mut imports),
        method::<AndroidSnapshot>(cfg, &mut imports),
        method::<AndroidAct>(cfg, &mut imports),
        method::<AndroidRun>(cfg, &mut imports),
        method::<AgentSpawn>(cfg, &mut imports),
        method::<AgentList>(cfg, &mut imports),
        method::<AgentAttach>(cfg, &mut imports),
        method::<AgentDetach>(cfg, &mut imports),
        method::<AgentInput>(cfg, &mut imports),
        method::<AgentResize>(cfg, &mut imports),
        method::<AgentKill>(cfg, &mut imports),
        method::<AgentDiff>(cfg, &mut imports),
        method::<WorktreeDiff>(cfg, &mut imports),
        method::<WorktreeList>(cfg, &mut imports),
        method::<WorktreeRead>(cfg, &mut imports),
        method::<WorktreeFiles>(cfg, &mut imports),
        method::<WorktreeSearch>(cfg, &mut imports),
        method::<AgentShipInfo>(cfg, &mut imports),
        method::<AgentCommit>(cfg, &mut imports),
        method::<AgentMerge>(cfg, &mut imports),
        method::<AgentDiscard>(cfg, &mut imports),
        method::<AgentPr>(cfg, &mut imports),
        method::<AgentSeen>(cfg, &mut imports),
        method::<OrgCreate>(cfg, &mut imports),
        method::<OrgInfoMethod>(cfg, &mut imports),
        method::<InviteCreate>(cfg, &mut imports),
        method::<InviteList>(cfg, &mut imports),
        method::<InviteRevoke>(cfg, &mut imports),
        method::<InviteClaim>(cfg, &mut imports),
        method::<MemberList>(cfg, &mut imports),
        method::<MemberRemove>(cfg, &mut imports),
        method::<MemberSetRole>(cfg, &mut imports),
        method::<MachineList>(cfg, &mut imports),
        method::<MachineRemove>(cfg, &mut imports),
        method::<MachineShare>(cfg, &mut imports),
        method::<MachineAllow>(cfg, &mut imports),
        method::<AuditList>(cfg, &mut imports),
        method::<HubJoin>(cfg, &mut imports),
        method::<HubLeave>(cfg, &mut imports),
        method::<LinkOpen>(cfg, &mut imports),
        method::<RelayOpen>(cfg, &mut imports),
        method::<RelayAccept>(cfg, &mut imports),
        method::<RelayJoin>(cfg, &mut imports),
        method::<ChatList>(cfg, &mut imports),
        method::<ChatCreate>(cfg, &mut imports),
        method::<ChatOpen>(cfg, &mut imports),
        method::<ChatClose>(cfg, &mut imports),
        method::<ChatSend>(cfg, &mut imports),
        method::<ChatQueueEdit>(cfg, &mut imports),
        method::<ChatQueueCancel>(cfg, &mut imports),
        method::<ChatQueueResume>(cfg, &mut imports),
        method::<ChatStop>(cfg, &mut imports),
        method::<ChatApprove>(cfg, &mut imports),
        method::<ChatPresenceSet>(cfg, &mut imports),
        method::<ChatProjects>(cfg, &mut imports),
        method::<ChatLoginList>(cfg, &mut imports),
        method::<ChatLoginKey>(cfg, &mut imports),
        method::<ChatLoginStart>(cfg, &mut imports),
        method::<ChatLoginInput>(cfg, &mut imports),
        method::<ChatLoginCancel>(cfg, &mut imports),
        method::<ChatLoginClear>(cfg, &mut imports),
    ]
    .concat();
    let notifications = [
        notification::<CodexEvent>(cfg, &mut imports),
        notification::<AgentOutput>(cfg, &mut imports),
        notification::<AgentExit>(cfg, &mut imports),
        notification::<JobStarted>(cfg, &mut imports),
        notification::<JobQueued>(cfg, &mut imports),
        notification::<JobLog>(cfg, &mut imports),
        notification::<JobDiagnostic>(cfg, &mut imports),
        notification::<JobDone>(cfg, &mut imports),
        notification::<AgentChanged>(cfg, &mut imports),
        notification::<AgentRemoved>(cfg, &mut imports),
        notification::<ProjectChanged>(cfg, &mut imports),
        notification::<NodeChanged>(cfg, &mut imports),
        notification::<OrgChanged>(cfg, &mut imports),
        notification::<LinkChanged>(cfg, &mut imports),
        notification::<LinkMachines>(cfg, &mut imports),
        notification::<ChatEventMsg>(cfg, &mut imports),
        notification::<ChatLoginOutput>(cfg, &mut imports),
        notification::<ChatLoginDone>(cfg, &mut imports),
    ]
    .concat();

    let mut out = String::from(
        "// Generated by rig-proto (src/ts_methods.rs) during `cargo test`. Do not edit.\n\n",
    );
    for name in &imports {
        out.push_str(&format!("import type {{ {name} }} from \"./{name}\";\n"));
    }
    out.push_str("\n/** Every method: its params and result. */\nexport type Methods = {\n");
    out.push_str(&methods);
    out.push_str(
        "};\n\n/** Every notification rigd pushes: its params. */\nexport type Notifications = {\n",
    );
    out.push_str(&notifications);
    out.push_str("};\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_method_map() {
        let cfg = Config::from_env();
        let text = render(&cfg);
        assert!(text.contains("\"agent.list\": { params: null; result: Array<AgentInfo> };"));
        assert!(text.contains("import type { AgentInfo } from \"./AgentInfo\";"));
        std::fs::create_dir_all(cfg.out_dir()).unwrap();
        std::fs::write(cfg.out_dir().join("methods.ts"), text).unwrap();
    }
}
