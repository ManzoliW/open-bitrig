//! Who a connection acts for, resolved once when it authenticates
//! (docs/decisions/025). Everything that decides what a caller may do asks
//! the [`Principal`]; nothing reads token names.

use std::future::Future;
use std::sync::Arc;

use rig_proto::chat::*;
use rig_proto::hub::*;
use rig_proto::methods::*;

use crate::chat::AgentTurn;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// A program of this machine's user, with the local token.
    Local,
    /// A machine that uses this one as a build node: paired with it
    /// (decision 004), or reaching it through the hub, for `member`.
    Peer {
        name: String,
        member: Option<MemberRef>,
    },
    /// On a hub: a person.
    Member(Member),
    /// On a hub: the agent of a shared thread, for as long as its turn runs.
    /// It has part of the access of the member whose message it answers.
    Agent(Arc<AgentTurn>),
    /// On a hub: a joined machine. It opens links and relays only.
    Machine { id: String, owner: Member },
}

/// What a build node does for its peers.
const NODE_ONLY: [&str; 23] = [
    SyncManifest::NAME,
    SyncBegin::NAME,
    SyncCommit::NAME,
    XcodeListMethod::NAME,
    XcodeBuild::NAME,
    XcodeCancel::NAME,
    SimctlList::NAME,
    SimctlBoot::NAME,
    SimctlScreenshot::NAME,
    SimctlStreamStart::NAME,
    SimctlStreamStop::NAME,
    SimctlRun::NAME,
    SimctlDuo::NAME,
    SimctlSnapshot::NAME,
    SimctlAct::NAME,
    QueueEnter::NAME,
    AndroidList::NAME,
    AndroidBoot::NAME,
    AndroidScreenshot::NAME,
    AndroidStreamStart::NAME,
    AndroidSnapshot::NAME,
    AndroidAct::NAME,
    AndroidRun::NAME,
];

/// What a member may call on the hub, over the internet. A list of what is
/// allowed, so a new method is refused until someone adds it here.
const FOR_MEMBERS: [&str; 50] = [
    NodeInfoMethod::NAME,
    NodeList::NAME,
    ProjectList::NAME,
    ProjectSchemes::NAME,
    ProjectAudit::NAME,
    SyncRun::NAME,
    BuildStart::NAME,
    BuildCancel::NAME,
    RunStart::NAME,
    RunStop::NAME,
    JobList::NAME,
    JobGet::NAME,
    SimList::NAME,
    SimBoot::NAME,
    SimScreenshot::NAME,
    SimStreamStart::NAME,
    SimStreamStop::NAME,
    SimSnapshot::NAME,
    SimAct::NAME,
    SimWait::NAME,
    OrgInfoMethod::NAME,
    InviteCreate::NAME,
    InviteList::NAME,
    InviteRevoke::NAME,
    MemberList::NAME,
    MemberRemove::NAME,
    MemberSetRole::NAME,
    MachineList::NAME,
    MachineRemove::NAME,
    AuditList::NAME,
    // The shared chat, see `crate::chat`.
    ChatList::NAME,
    ChatCreate::NAME,
    ChatOpen::NAME,
    ChatClose::NAME,
    ChatSend::NAME,
    ChatQueueEdit::NAME,
    ChatQueueCancel::NAME,
    ChatQueueResume::NAME,
    ChatStop::NAME,
    ChatApprove::NAME,
    ChatPresenceSet::NAME,
    ChatProjects::NAME,
    ChatLoginList::NAME,
    ChatLoginKey::NAME,
    ChatLoginStart::NAME,
    ChatLoginInput::NAME,
    ChatLoginCancel::NAME,
    ChatLoginClear::NAME,
    // Admins only, see `allows`.
    ProjectOpen::NAME,
    ProjectClose::NAME,
];

/// Of [`FOR_MEMBERS`], what needs an admin before the handler is reached:
/// a project is a folder of the hub, and members only use the open ones.
const FOR_ADMINS: [&str; 2] = [ProjectOpen::NAME, ProjectClose::NAME];

/// What `rig mcp` asks for in a turn of a shared thread.
const FOR_AGENTS: [&str; 12] = [
    ProjectAudit::NAME,
    BuildStart::NAME,
    BuildCancel::NAME,
    RunStart::NAME,
    RunStop::NAME,
    JobList::NAME,
    JobGet::NAME,
    SimList::NAME,
    SimScreenshot::NAME,
    SimSnapshot::NAME,
    SimAct::NAME,
    SimWait::NAME,
];

/// Of [`FOR_MEMBERS`], what takes a folder of the hub in `path`.
const WITH_PATH: [&str; 5] = [
    ProjectSchemes::NAME,
    ProjectAudit::NAME,
    SyncRun::NAME,
    BuildStart::NAME,
    RunStart::NAME,
];

/// Notifications members get besides `job.*`; the rest is about the hub's
/// own agents.
pub const EVENTS_FOR_MEMBERS: [&str; 3] =
    [ProjectChanged::NAME, NodeChanged::NAME, OrgChanged::NAME];

/// Whether `method` is about organizations (served by `crate::hub`).
pub fn is_org_method(method: &str) -> bool {
    ["org.", "invite.", "member.", "machine.", "audit.", "hub."]
        .iter()
        .any(|prefix| method.starts_with(prefix))
}

/// Methods only a joined machine and its hub use between them.
fn is_link_method(method: &str) -> bool {
    method.starts_with("link.") || method.starts_with("relay.")
}

impl Principal {
    /// Whether this caller may use `method` at all; handlers may refuse for
    /// other reasons.
    pub fn allows(&self, method: &str) -> bool {
        match self {
            Principal::Local => !NODE_ONLY.contains(&method) && !is_link_method(method),
            Principal::Peer { .. } => NODE_ONLY.contains(&method) || method == NodeInfoMethod::NAME,
            Principal::Member(member) => {
                FOR_MEMBERS.contains(&method)
                    && (member.role >= Role::Admin || !FOR_ADMINS.contains(&method))
            }
            Principal::Agent(_) => FOR_AGENTS.contains(&method),
            Principal::Machine { .. } => false,
        }
    }

    /// Whether `method`'s `path` must be checked against the open projects.
    pub fn must_stay_in_projects(&self, method: &str) -> bool {
        matches!(self, Principal::Member(_) | Principal::Agent(_)) && WITH_PATH.contains(&method)
    }

    /// The name this caller's synced copies are kept under.
    pub fn peer_name(&self) -> &str {
        match self {
            Principal::Peer { name, .. } => name,
            _ => "local",
        }
    }

    /// This caller, as the work it has done here knows it.
    pub fn guest(&self) -> Guest {
        match self {
            Principal::Peer { name, member } => Guest {
                name: name.clone(),
                counted: member.as_ref().map_or(name, |m| &m.id).clone(),
            },
            _ => Guest::default(),
        }
    }
}

/// Whom this machine builds for. The default is its own user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guest {
    /// Keeps synced copies and job ids of different callers apart.
    pub name: String,
    /// Whose places in the build queue are counted together: a member, from
    /// whichever machine, or a paired machine. Empty for nobody.
    pub counted: String,
}

/// Whom the current request is for. `dispatch` sets it, so that starting a
/// job and reaching another machine ask the same question everywhere,
/// however deep the call.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// Unset for a paired peer, and on a `rigd` outside any organization.
    pub member: Option<MemberRef>,
    /// The connection's entry in `Sessions`, if it has one.
    pub session: Option<u64>,
    /// A program of this machine's own user. Never set for members and other
    /// machines, whoever they act for.
    pub local: bool,
    /// Set for the agent of a shared thread.
    pub turn: Option<Arc<AgentTurn>>,
}

impl Caller {
    /// The caller, for work done here without a node link in between.
    pub fn guest(&self) -> Guest {
        let member = self.member.as_ref().filter(|_| !self.local);
        Guest {
            name: String::new(),
            counted: member.map(|m| m.id.clone()).unwrap_or_default(),
        }
    }
}

tokio::task_local! {
    static CALLER: Caller;
}

/// The current caller. Outside a request this is nobody, whom the
/// organization's machines refuse.
pub fn caller() -> Caller {
    CALLER.try_with(Clone::clone).unwrap_or_default()
}

pub async fn acting_for<F: Future>(caller: Caller, work: F) -> F::Output {
    CALLER.scope(caller, work).await
}

/// Keeps the current caller for work that goes on in a task of its own.
pub fn carry<F: Future>(work: F) -> impl Future<Output = F::Output> {
    CALLER.scope(caller(), work)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(role: Role) -> Principal {
        Principal::Member(Member {
            id: "u-1".into(),
            name: "Ana".into(),
            role,
            joined_ms: 0,
        })
    }

    #[test]
    fn members_get_builds_but_not_the_hubs_terminals_or_pairing() {
        let ana = member(Role::Member);
        for method in [
            "build.start",
            "job.list",
            "member.list",
            "org.info",
            "chat.send",
            "chat.login.key",
        ] {
            assert!(ana.allows(method), "{method}");
        }
        for method in [
            "agent.spawn",
            "agent.input",
            "agent.list",
            "codex.start",
            "chat.nope",
            "worktree.read",
            "provider.detect",
            "pair.start",
            "node.add",
            "node.remove",
            "org.create",
            "hub.join",
            "machine.share",
            "machine.allow",
            "xcode.build",
            "queue.enter",
            "android.list",
            "android.run",
            "sync.commit",
            "relay.open",
            "link.open",
            "project.open",
            "no.such",
        ] {
            assert!(!ana.allows(method), "{method}");
        }
        assert!(member(Role::Admin).allows("project.open"));
        assert!(!member(Role::Owner).allows("agent.spawn"));
    }

    #[test]
    fn peers_get_node_methods_only_and_machines_none() {
        let peer = Principal::Peer {
            name: "pc".into(),
            member: None,
        };
        assert!(peer.allows("xcode.build") && peer.allows("node.info"));
        assert!(!peer.allows("build.start") && !peer.allows("member.list"));
        for method in NODE_ONLY {
            assert!(peer.allows(method), "{method}");
            assert!(!Principal::Local.allows(method), "{method}");
            assert!(!member(Role::Owner).allows(method), "{method}");
        }
        assert!(!Principal::Local.allows("relay.accept"));
        let Principal::Member(owner) = member(Role::Owner) else {
            unreachable!()
        };
        let machine = Principal::Machine {
            id: "m-1".into(),
            owner,
        };
        assert!(!machine.allows("node.info"));
    }

    #[tokio::test]
    async fn a_task_keeps_its_caller_only_when_carried() {
        let ana = Caller {
            member: Some(MemberRef {
                id: "u-1".into(),
                name: "Ana".into(),
            }),
            ..Caller::default()
        };
        let id = || caller().member.map(|m| m.id);
        acting_for(ana, async {
            let carried = tokio::spawn(carry(async move { id() })).await.unwrap();
            assert_eq!(carried.as_deref(), Some("u-1"));
            assert_eq!(tokio::spawn(async move { id() }).await.unwrap(), None);
        })
        .await;
    }
}
