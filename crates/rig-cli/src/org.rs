//! `rig org`, `rig invite`, `rig join`, `rig leave`, `rig member` and
//! `rig machine`: the hub (docs/decisions/025).
//!
//! On a joined machine the local rigd passes members' and invites' calls on
//! to the hub; sharing is this machine's own setting.

use std::io::Read;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use clap::{Args, Subcommand, ValueEnum};
use rig_core::client::Client;
use rig_core::hub::code::{InviteCode, split_addr};
use rig_proto::hub::*;

/// A code on the command line. Its `Debug` hides it: `rig` logs commands.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
}

impl FromStr for Secret {
    type Err = std::convert::Infallible;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self(text.to_owned()))
    }
}

#[derive(Debug, Subcommand)]
pub enum OrgCommand {
    /// On the hub: create the organization, with you as its owner.
    Create {
        name: String,
        /// Your name, as members see it [default: your user name].
        #[arg(long)]
        owner: Option<String>,
    },
    /// Show which organization this machine serves or belongs to.
    Show,
    /// Show who did what, newest first (admins).
    Audit,
}

#[derive(Debug, Args)]
pub struct InviteArgs {
    #[command(subcommand)]
    pub command: Option<InviteCommand>,
    /// What the new member may do.
    #[arg(long, value_enum, default_value_t = RoleArg::Member)]
    pub role: RoleArg,
    /// When it expires: minutes, hours or days, such as 30m, 24h or 7d.
    #[arg(long, default_value = "24h", value_parser = parse_time)]
    pub expires: Duration,
    /// How many people may use it.
    #[arg(long, default_value_t = 1)]
    pub uses: u32,
    /// Sign yourself in on another device, instead of adding a member.
    #[arg(long, conflicts_with_all = ["role", "uses"])]
    pub device: bool,
}

#[derive(Debug, Subcommand)]
pub enum InviteCommand {
    /// List invites that still work.
    List,
    /// Stop an invite from working.
    Revoke {
        /// Its id, from `rig invite list`.
        id: String,
    },
}

#[derive(Debug, Args)]
pub struct JoinArgs {
    /// The code from `rig invite`, or `-` to read it from standard input,
    /// which keeps it out of the shell's history.
    pub code: Secret,
    /// Your name, as members see it [default: your user name].
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum MemberCommand {
    /// List the organization's members.
    List,
    /// Remove a member: their tokens stop working and their connections
    /// close at once.
    Remove {
        /// Name or id.
        member: String,
    },
    /// Change what a member may do (owners).
    Role {
        /// Name or id.
        member: String,
        #[arg(value_enum)]
        role: RoleArg,
    },
}

#[derive(Debug, Subcommand)]
pub enum MachineCommand {
    /// List the organization's machines.
    List,
    /// Remove a machine from the organization.
    Remove {
        /// Name or id.
        machine: String,
    },
    /// Choose who may run code on this machine.
    Share {
        #[arg(value_enum)]
        with: SharingArg,
    },
    /// Let a member use this machine while it is shared as `ask`.
    Allow {
        /// Name or id.
        member: String,
        /// Stop letting them instead.
        #[arg(long)]
        revoke: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RoleArg {
    Member,
    Admin,
    Owner,
}

impl From<RoleArg> for Role {
    fn from(role: RoleArg) -> Self {
        match role {
            RoleArg::Member => Role::Member,
            RoleArg::Admin => Role::Admin,
            RoleArg::Owner => Role::Owner,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SharingArg {
    /// Only you.
    Private,
    /// You, and each member you allow.
    Ask,
    /// Every member.
    Org,
}

impl From<SharingArg> for Sharing {
    fn from(sharing: SharingArg) -> Self {
        match sharing {
            SharingArg::Private => Sharing::Private,
            SharingArg::Ask => Sharing::Ask,
            SharingArg::Org => Sharing::Org,
        }
    }
}

fn parse_time(text: &str) -> Result<Duration, String> {
    let bad = || format!("`{text}` is not a time such as 30m, 24h or 7d");
    let unit = match text.chars().last() {
        Some('m') => 60,
        Some('h') => 60 * 60,
        Some('d') => 24 * 60 * 60,
        _ => return Err(bad()),
    };
    let count: u32 = text[..text.len() - 1].parse().map_err(|_| bad())?;
    if count == 0 {
        return Err(bad());
    }
    Ok(Duration::from_secs(u64::from(count) * unit))
}

fn role_text(role: Role) -> &'static str {
    match role {
        Role::Member => "member",
        Role::Admin => "admin",
        Role::Owner => "owner",
    }
}

fn sharing_text(sharing: Sharing) -> &'static str {
    match sharing {
        Sharing::Private => "private",
        Sharing::Ask => "ask",
        Sharing::Org => "org",
    }
}

fn your_name(given: Option<String>) -> anyhow::Result<String> {
    given
        .or_else(|| std::env::var("USER").ok())
        .or_else(|| std::env::var("USERNAME").ok())
        .filter(|name| !name.trim().is_empty())
        .context("say who you are with --name (or --owner)")
}

/// How long until `at_ms`, for people.
fn time_left(at_ms: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let minutes = at_ms.saturating_sub(now) / 60_000;
    match minutes {
        0 => "under a minute".to_owned(),
        m if m < 120 => format!("{m} min"),
        m if m < 48 * 60 => format!("{} h", m / 60),
        m => format!("{} days", m / (24 * 60)),
    }
}

fn invite_text(created: &InviteCreated) -> String {
    let mut out = format!("On a computer with rig:\n  rig join {}\n\n", created.code);
    if works_here_only(&created.code) {
        out.push_str(
            "That works on the hub's own computer only. For others, set `node_address` under \
             [hub] in the hub's config.toml to an address they can reach, such as \
             \"203.0.113.7:7421\", restart rigd, and make a new invite.\n\n",
        );
    }
    match &created.url {
        Some(url) => out.push_str(&format!("In a browser:\n  {url}\n\n")),
        None => out.push_str(
            "There is no link for a browser: that needs a domain with HTTPS, set as `public_url` \
             under [hub] (docs/SELF-HOSTING.md).\n\n",
        ),
    }
    out.push_str(&format!(
        "Expires in {}. Send it privately: whoever has it can use it.\n",
        time_left(created.invite.expires_ms)
    ));
    out
}

fn works_here_only(code: &str) -> bool {
    let addr = InviteCode::parse(code).ok().map(|code| code.addr);
    addr.and_then(|addr| split_addr(&addr))
        .is_some_and(|(host, _)| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

fn print_invite(created: &InviteCreated) {
    print!("{}", invite_text(created));
}

pub async fn org(client: &Client, command: OrgCommand) -> anyhow::Result<()> {
    match command {
        OrgCommand::Create { name, owner } => {
            let owner = your_name(owner)?;
            let created = client
                .call::<OrgCreate>(OrgCreateParams { name, owner })
                .await?;
            println!("Created the organization; {} owns it.", created.owner.name);
            println!("To sign in as {} on your own machine:", created.owner.name);
            println!();
            print_invite(&created.invite);
        }
        OrgCommand::Show => {
            let info = client.call::<OrgInfoMethod>(()).await?;
            print!("{}", format_info(&info));
        }
        OrgCommand::Audit => {
            for entry in client.call::<AuditList>(()).await? {
                let id = entry
                    .actor_id
                    .map(|id| format!(" ({id})"))
                    .unwrap_or_default();
                println!("{}{id}  {}  {}", entry.actor, entry.action, entry.detail);
            }
        }
    }
    Ok(())
}

fn format_info(info: &OrgInfo) -> String {
    let org = info.org.as_deref().unwrap_or("none yet");
    let mut out = match info.hub {
        HubRole::None => {
            return "This machine is in no organization. Join one with `rig join <code>`, or make \
                    this rigd a hub (`enabled = true` under `[hub]` in config.toml).\n"
                .to_owned();
        }
        HubRole::Hub if info.org.is_none() => {
            "This is a hub without an organization; run `rig org create <name>`.\n".to_owned()
        }
        HubRole::Hub => format!("This is the hub of {org}\n"),
        HubRole::Joined => format!("This machine is in {org}\n"),
    };
    match &info.public_url {
        Some(url) => out.push_str(&format!("  address   {url}\n")),
        None if info.hub == HubRole::Hub => {
            out.push_str("  address   none: browsers need a domain (docs/SELF-HOSTING.md)\n");
        }
        None => {}
    }
    if let Some(me) = &info.me {
        let role = info.role.map_or("member", role_text);
        out.push_str(&format!("  you       {} ({role})\n", me.name));
    }
    if let Some(machine) = &info.machine {
        out.push_str(&format!(
            "  machine   {}, shared: {}\n",
            machine.name,
            sharing_text(machine.sharing)
        ));
        let link = match &machine.offline {
            Some(error) => format!("offline: {error}"),
            None => "connected".to_owned(),
        };
        out.push_str(&format!("  hub       {link}\n"));
    }
    out
}

pub async fn invite(client: &Client, args: InviteArgs) -> anyhow::Result<()> {
    match args.command {
        None => {}
        Some(InviteCommand::List) => {
            let invites = client.call::<InviteList>(()).await?;
            if invites.is_empty() {
                println!("No invites.");
            }
            for invite in invites {
                let who = match &invite.device_of {
                    Some(member) => format!("a device of {}", member.name),
                    None => role_text(invite.role).to_owned(),
                };
                println!(
                    "{}  {who}, {} left, expires in {}",
                    invite.id,
                    invite.uses_left,
                    time_left(invite.expires_ms)
                );
            }
            return Ok(());
        }
        Some(InviteCommand::Revoke { id }) => {
            client.call::<InviteRevoke>(InviteIdParams { id }).await?;
            println!("Revoked. Whoever already used it stays a member.");
            return Ok(());
        }
    }
    let expires = u32::try_from(args.expires.as_secs()).context("that is too long")?;
    let created = client
        .call::<InviteCreate>(InviteCreateParams {
            role: (!args.device).then(|| args.role.into()),
            expires_in_s: Some(expires),
            uses: (!args.device).then_some(args.uses),
            device: args.device,
        })
        .await?;
    if args.device {
        println!("This signs in as you. Do not give it to anyone else.");
    } else {
        println!("Agents and builds on the hub run as its own user, so being a member means");
        println!("having shell access to the hub. Invite only people you trust with that.");
    }
    println!();
    print_invite(&created);
    Ok(())
}

pub async fn join(client: &Client, args: JoinArgs) -> anyhow::Result<()> {
    let mut code = args.code.0;
    if code == "-" {
        code.clear();
        std::io::stdin()
            .take(8192)
            .read_to_string(&mut code)
            .context("cannot read the code from standard input")?;
    }
    if code.trim().is_empty() {
        bail!("the code is empty");
    }
    let info = client
        .call::<HubJoin>(HubJoinParams {
            code,
            name: your_name(args.name)?,
        })
        .await?;
    print!("{}", format_info(&info));
    println!();
    println!("Only you can run code on this machine. To let others build on it:");
    println!("  rig machine share ask    # each member asks, you allow them once");
    println!("  rig machine share org    # every member");
    Ok(())
}

pub async fn leave(client: &Client) -> anyhow::Result<()> {
    client.call::<HubLeave>(()).await?;
    println!("This machine left the organization.");
    Ok(())
}

pub async fn member(client: &Client, command: MemberCommand) -> anyhow::Result<()> {
    match command {
        MemberCommand::List => {
            for member in client.call::<MemberList>(()).await? {
                println!("{}  {}  {}", member.id, role_text(member.role), member.name);
            }
        }
        MemberCommand::Remove { member } => {
            let params = MemberParams {
                member: member.clone(),
            };
            client.call::<MemberRemove>(params).await?;
            println!("Removed {member}. Their tokens and machines no longer work.");
        }
        MemberCommand::Role { member, role } => {
            let params = MemberRoleParams {
                member,
                role: role.into(),
            };
            let member = client.call::<MemberSetRole>(params).await?;
            println!("{} is now {}.", member.name, role_text(member.role));
        }
    }
    Ok(())
}

pub async fn machine(client: &Client, command: MachineCommand) -> anyhow::Result<()> {
    match command {
        MachineCommand::List => {
            let machines = client.call::<MachineList>(()).await?;
            print!("{}", format_machines(&machines));
        }
        MachineCommand::Remove { machine } => {
            let params = MachineParams {
                machine: machine.clone(),
            };
            client.call::<MachineRemove>(params).await?;
            println!("Removed {machine}.");
        }
        MachineCommand::Share { with } => {
            let params = MachineShareParams {
                sharing: with.into(),
            };
            let machine = client.call::<MachineShare>(params).await?;
            match machine.sharing {
                Sharing::Private => println!("Only you can run code on {}.", machine.name),
                Sharing::Ask => println!(
                    "Members you allow can run code on {}; see `rig machine list` for who asks, \
                     and `rig machine allow <name>`.",
                    machine.name
                ),
                Sharing::Org => println!("Every member can run code on {}.", machine.name),
            }
        }
        MachineCommand::Allow { member, revoke } => {
            let params = MachineAllowParams {
                member: member.clone(),
                allow: !revoke,
            };
            let machine = client.call::<MachineAllow>(params).await?;
            let may = if revoke { "can no longer" } else { "can" };
            println!("{member} {may} run code on {}.", machine.name);
            if machine.sharing != Sharing::Ask {
                println!(
                    "This counts while it is shared as `ask`; it is `{}` now.",
                    sharing_text(machine.sharing)
                );
            }
        }
    }
    Ok(())
}

fn format_machines(machines: &[Machine]) -> String {
    if machines.is_empty() {
        return "No machines yet. Run `rig join <code>` on one.\n".to_owned();
    }
    let mut out = String::new();
    for machine in machines {
        let link = match &machine.info {
            Some(info) => format!("connected ({} {})", info.os, info.arch),
            None => "offline".to_owned(),
        };
        let access = match machine.access {
            Access::Allowed => "you can use it",
            Access::Ask => "ask its owner",
            Access::Refused => "not shared with you",
        };
        out.push_str(&format!(
            "{}  {}, {}'s, {}, {access}, {link}\n",
            machine.id,
            machine.name,
            machine.owner.name,
            sharing_text(machine.sharing)
        ));
        for member in &machine.requests {
            out.push_str(&format!(
                "  {} asks to use it: run `rig machine allow {}` there\n",
                member.name, member.id
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_offers_only_what_works_on_another_computer() {
        let invite = |addr: &str, url: Option<&str>| {
            let secret = "s".to_owned();
            let code = InviteCode::new(addr.into(), "ab".repeat(32), String::new(), secret);
            invite_text(&InviteCreated {
                invite: Invite {
                    id: "i".into(),
                    role: Role::Member,
                    uses_left: 1,
                    expires_ms: u64::MAX,
                    device_of: None,
                },
                code: code.encode(),
                url: url.map(str::to_owned),
            })
        };
        let bare = invite("127.0.0.1:7421", None);
        assert!(!bare.contains("http://"), "{bare}");
        assert!(bare.contains("needs a domain"), "{bare}");
        assert!(bare.contains("`node_address`"), "{bare}");
        let reachable = invite("203.0.113.7:7421", None);
        assert!(!reachable.contains("`node_address`"), "{reachable}");
        let named = invite(
            "rig.example.com:7421",
            Some("https://rig.example.com/join#c"),
        );
        assert!(named.contains("In a browser:\n  https://rig.example.com/join#c"));
        assert!(!named.contains("domain with HTTPS"), "{named}");
    }

    #[test]
    fn codes_never_reach_the_log() {
        let code = Secret::from_str("rig1.abc").unwrap();
        assert_eq!(format!("{code:?}"), "<hidden>");
    }

    #[test]
    fn times_have_a_unit() {
        assert_eq!(parse_time("30m").unwrap().as_secs(), 1800);
        assert_eq!(parse_time("7d").unwrap().as_secs(), 604_800);
        for bad in ["", "7", "d", "0h", "-1h", "7w", "1é"] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_owner_sees_who_asks() {
        let person = |id: &str, name: &str| MemberRef {
            id: id.into(),
            name: name.into(),
        };
        let text = format_machines(&[Machine {
            id: "m-1".into(),
            name: "mac".into(),
            owner: person("u-1", "Olga"),
            sharing: Sharing::Ask,
            access: Access::Allowed,
            info: None,
            requests: vec![person("u-2", "Ana")],
        }]);
        assert!(text.contains("mac, Olga's, ask, you can use it, offline"));
        assert!(text.contains("rig machine allow u-2"));
    }
}
