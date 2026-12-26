//! The hub: an organization's members, machines and invites, and the links
//! joined machines keep open to it. See docs/decisions/025.
//!
//! The first group of methods is for people: the hub's own CLI, a member's
//! browser, or a member's CLI through the `rigd` of a joined machine, which
//! passes them on. The second group is between a machine and the hub.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::methods::{Method, NodeInfo, NotificationMethod};

macro_rules! method {
    ($(#[$doc:meta])* $name:ident, $wire:literal, $params:ty, $result:ty) => {
        $(#[$doc])*
        pub struct $name;
        impl Method for $name {
            const NAME: &'static str = $wire;
            type Params = $params;
            type Result = $result;
        }
    };
}

macro_rules! notification {
    ($(#[$doc:meta])* $name:ident, $wire:literal, $params:ty) => {
        $(#[$doc])*
        pub struct $name;
        impl NotificationMethod for $name {
            const NAME: &'static str = $wire;
            type Params = $params;
        }
    };
}

/// What a member may do, weakest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize, TS,
)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Role {
    #[default]
    Member,
    /// Also invites and removes members, and reads the audit log.
    Admin,
    /// Also changes roles.
    Owner,
}

/// Who may run code on a machine. Set on the machine itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Sharing {
    /// Only its owner.
    #[default]
    Private,
    /// Its owner, and each member the owner has allowed.
    Ask,
    /// Every member.
    Org,
}

/// Whether one member may use one machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Access {
    Allowed,
    /// The machine's owner has to allow this member first.
    Ask,
    Refused,
}

/// A member, by id and by the name people read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemberRef {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub role: Role,
    /// Unix time in milliseconds.
    #[ts(type = "number")]
    pub joined_ms: u64,
}

/// A machine that joined the organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Machine {
    pub id: String,
    /// Unique in the organization: a second `mac` becomes `mac-2`.
    pub name: String,
    pub owner: MemberRef,
    pub sharing: Sharing,
    /// Whether the member asking may use it.
    pub access: Access,
    /// Set while its link to the hub is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub info: Option<NodeInfo>,
    /// Members waiting for the owner's word (`ask` machines).
    #[serde(default)]
    pub requests: Vec<MemberRef>,
}

/// The machine behind a [`crate::methods::PairedNode`] that joined an
/// organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NodeMachine {
    pub id: String,
    pub owner: MemberRef,
    pub sharing: Sharing,
}

// -------------------------------------------------------- organization

method!(
    /// `org.create` (on the hub's own machine): make the organization and
    /// its owner. The result holds a code that signs the owner in elsewhere.
    OrgCreate,
    "org.create",
    OrgCreateParams,
    OrgCreated
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OrgCreateParams {
    pub name: String,
    /// The owner's name.
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OrgCreated {
    pub owner: Member,
    pub invite: InviteCreated,
}

method!(
    /// `org.info`: which organization this `rigd` serves or belongs to, and
    /// who the caller is in it.
    OrgInfoMethod,
    "org.info",
    (),
    OrgInfo
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HubRole {
    /// Neither a hub nor joined to one.
    None,
    /// This `rigd` is the hub.
    Hub,
    /// This `rigd` joined a hub.
    Joined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OrgInfo {
    pub hub: HubRole,
    /// The organization's name; not set on a hub before `org.create`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub org: Option<String>,
    /// Where people open the hub; not set while it has no domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_url: Option<String>,
    /// The member the caller acts for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub me: Option<MemberRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub role: Option<Role>,
    /// On a joined machine: itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<JoinedMachine>,
}

/// What a joined machine knows about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JoinedMachine {
    pub id: String,
    pub name: String,
    pub sharing: Sharing,
    /// Members allowed while `sharing` is `ask`, by id.
    pub allowed: Vec<String>,
    /// Why the link to the hub is down; not set while it is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub offline: Option<String>,
}

notification!(
    /// `org.changed` (pushed): members, machines or their access changed;
    /// fetch the lists again.
    OrgChanged,
    "org.changed",
    ()
);

// ------------------------------------------------------------- invites

method!(
    /// `invite.create` (admins): a code that lets someone in.
    InviteCreate,
    "invite.create",
    InviteCreateParams,
    InviteCreated
);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteCreateParams {
    /// The new member's role [default: member]. Only owners may give more.
    #[serde(default)]
    #[ts(optional)]
    pub role: Option<Role>,
    /// Seconds until it expires [default: a day; at most 30 days].
    #[serde(default)]
    #[ts(optional)]
    pub expires_in_s: Option<u32>,
    /// How many people may use it [default: 1; at most 100].
    #[serde(default)]
    #[ts(optional)]
    pub uses: Option<u32>,
    /// Sign the caller in on another device instead of adding a member. Any
    /// member may make one for themselves.
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub device: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Invite {
    pub id: String,
    pub role: Role,
    /// Set when it signs in this member instead of adding one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_of: Option<MemberRef>,
    #[ts(type = "number")]
    pub expires_ms: u64,
    pub uses_left: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteCreated {
    pub invite: Invite,
    /// `rig1.…`, for `rig join`. Holds the secret; shown only once.
    pub code: String,
    /// The same code as a page to open in a browser, if the hub has a domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

method!(
    /// `invite.list` (admins): invites that still work.
    InviteList,
    "invite.list",
    (),
    Vec<Invite>
);

method!(
    /// `invite.revoke` (admins).
    InviteRevoke,
    "invite.revoke",
    InviteIdParams,
    ()
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteIdParams {
    pub id: String,
}

method!(
    /// `invite.claim` (first message, instead of `auth`): trade an invite's
    /// secret for a member token and, for a machine, a machine token.
    InviteClaim,
    "invite.claim",
    InviteClaimParams,
    InviteClaimed
);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteClaimParams {
    pub secret: String,
    /// The new member's name; ignored when the invite is for a device.
    pub name: String,
    /// The joining machine's name. Only accepted on the machine listener.
    #[serde(default)]
    #[ts(optional)]
    pub machine: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteClaimed {
    pub org: String,
    pub member: Member,
    /// Token for `auth` as this member.
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<MachineClaimed>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MachineClaimed {
    pub id: String,
    /// The name the hub gave it.
    pub name: String,
    /// Token for `auth` as this machine.
    pub token: String,
}

// ------------------------------------------------- members and machines

method!(MemberList, "member.list", (), Vec<Member>);

method!(
    /// `member.remove` (admins; only owners remove admins and owners):
    /// revokes the member's tokens, machines and invites, and closes their
    /// connections.
    MemberRemove,
    "member.remove",
    MemberParams,
    ()
);

/// A member, by id or by a name only one member has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemberParams {
    pub member: String,
}

method!(
    /// `member.role` (owners).
    MemberSetRole,
    "member.role",
    MemberRoleParams,
    Member
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MemberRoleParams {
    pub member: String,
    pub role: Role,
}

method!(MachineList, "machine.list", (), Vec<Machine>);

method!(
    /// `machine.remove` (its owner, or admins): revokes its token and closes
    /// its connections.
    MachineRemove,
    "machine.remove",
    MachineParams,
    ()
);

/// A machine, by id or name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MachineParams {
    pub machine: String,
}

method!(
    /// `machine.share` (on the machine itself): who may use it.
    MachineShare,
    "machine.share",
    MachineShareParams,
    JoinedMachine
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MachineShareParams {
    pub sharing: Sharing,
}

method!(
    /// `machine.allow` (on the machine itself): let a member use it while
    /// its sharing is `ask`, or stop letting them.
    MachineAllow,
    "machine.allow",
    MachineAllowParams,
    JoinedMachine
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MachineAllowParams {
    pub member: String,
    pub allow: bool,
}

method!(
    /// `audit.list` (admins): the newest entries first.
    AuditList,
    "audit.list",
    (),
    Vec<AuditEntry>
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AuditEntry {
    #[ts(type = "number")]
    pub at_ms: u64,
    /// The name of the member who did it then. Members choose their names,
    /// and two may have the same.
    pub actor: String,
    /// The member's id; the machine's, for what a machine did by itself.
    /// Unset in entries older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub actor_id: Option<String>,
    /// Such as `member.remove`.
    pub action: String,
    pub detail: String,
}

method!(
    /// `hub.join` (local): join the organization an invite code names.
    HubJoin,
    "hub.join",
    HubJoinParams,
    OrgInfo
);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HubJoinParams {
    pub code: String,
    /// The member's name.
    pub name: String,
}

method!(
    /// `hub.leave` (local): remove this machine from its organization.
    HubLeave,
    "hub.leave",
    (),
    ()
);

// ------------------------------------------- between machines and the hub

method!(
    /// `link.open` (machine to hub, after `auth`): make this the machine's
    /// link. From here on the hub calls and the machine answers.
    LinkOpen,
    "link.open",
    LinkState,
    LinkOpened
);

/// What a machine tells the hub about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkState {
    pub info: NodeInfo,
    pub sharing: Sharing,
    /// Members allowed while `sharing` is `ask`, by id.
    #[serde(default)]
    pub allowed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkOpened {
    pub org: String,
    /// The machine's owner, as the hub knows them now.
    pub member: MemberRef,
    pub role: Role,
}

notification!(
    /// `link.changed` (machine to hub): its sharing or targets changed.
    LinkChanged,
    "link.changed",
    LinkState
);

notification!(
    /// `link.machines` (hub to machine): the organization's other machines
    /// that this machine's owner may use, or may ask for.
    LinkMachines,
    "link.machines",
    LinkMachinesParams
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkMachinesParams {
    pub machines: Vec<Machine>,
}

method!(
    /// `relay.open` (machine to hub, after `auth`, on a socket of its own):
    /// once answered, the socket is spliced to the other machine, which
    /// answers as a paired node would.
    RelayOpen,
    "relay.open",
    MachineParams,
    ()
);

method!(
    /// `relay.accept` (hub to machine, on its link): dial back and present
    /// the ticket. The machine refuses callers its sharing does not allow.
    RelayAccept,
    "relay.accept",
    RelayAcceptParams,
    ()
);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RelayAcceptParams {
    pub ticket: String,
    /// Who calls: a machine's id, or `hub` for the hub itself.
    pub caller: String,
    /// The member the caller acts for.
    pub member: MemberRef,
}

method!(
    /// `relay.join` (machine to hub, after `auth`, on a socket of its own):
    /// the answer to `relay.accept`. A ticket works once, for 15 seconds,
    /// for the machine it was sent to.
    RelayJoin,
    "relay.join",
    RelayJoinParams,
    ()
);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RelayJoinParams {
    pub ticket: String,
}
