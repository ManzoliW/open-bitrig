//! The hub's database, `~/.rig/hub.db`: the organization, its members,
//! machines, tokens, invites and audit log. Tokens and invite secrets are
//! stored only as BLAKE3 hashes.
//!
//! Rules about people live here, inside the transaction that applies them:
//! who may invite, remove or promote whom. `rigd` adds what needs a network.
//!
//! `crates/rig-chat` keeps its tables in the same file, with its own list of
//! migrations: see [`migrate`].

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rig_proto::hub::{
    AuditEntry, Invite, InviteCreateParams, MachineClaimed, Member, MemberRef, Role, Sharing,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::clean_name;
use crate::auth::{generate_token, write_private_bytes};

pub const DB_FILE: &str = "hub.db";

/// How long an invite works when nothing is said.
pub const INVITE_TTL_S: u32 = 24 * 60 * 60;
const INVITE_TTL_MAX_S: u32 = 30 * 24 * 60 * 60;
const INVITE_USES_MAX: u32 = 100;
/// Audit entries `audit.list` returns.
const AUDIT_SHOWN: u32 = 200;

/// The hub's own tables. Append; never edit one that has shipped.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE org (
        one INTEGER PRIMARY KEY CHECK (one = 1),
        name TEXT NOT NULL,
        -- The member that commands on the hub's own machine act for.
        creator TEXT NOT NULL REFERENCES members (id),
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE members (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        role TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'member')),
        created_ms INTEGER NOT NULL,
        removed_ms INTEGER
    );
    CREATE TABLE machines (
        id TEXT PRIMARY KEY,
        member_id TEXT NOT NULL REFERENCES members (id),
        name TEXT NOT NULL,
        sharing TEXT NOT NULL CHECK (sharing IN ('private', 'ask', 'org')),
        created_ms INTEGER NOT NULL,
        removed_ms INTEGER
    );
    CREATE UNIQUE INDEX machine_names ON machines (name COLLATE NOCASE)
        WHERE removed_ms IS NULL;
    CREATE TABLE tokens (
        hash TEXT PRIMARY KEY,
        member_id TEXT NOT NULL REFERENCES members (id),
        -- Set for a machine's token, NULL for a person's.
        machine_id TEXT REFERENCES machines (id),
        created_ms INTEGER NOT NULL,
        last_used_ms INTEGER,
        revoked_ms INTEGER
    );
    CREATE TABLE invites (
        id TEXT PRIMARY KEY,
        hash TEXT NOT NULL UNIQUE,
        role TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'member')),
        -- Set when it signs in this member instead of adding one.
        device_of TEXT REFERENCES members (id),
        created_by TEXT NOT NULL REFERENCES members (id),
        created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL,
        uses_left INTEGER NOT NULL
    );
    CREATE TABLE audit (
        id INTEGER PRIMARY KEY,
        at_ms INTEGER NOT NULL,
        actor TEXT NOT NULL,
        action TEXT NOT NULL,
        detail TEXT NOT NULL
    );
",
    "ALTER TABLE audit ADD COLUMN actor_id TEXT;",
];

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("the hub's database failed: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("cannot open {path}: {message}")]
    Open { path: PathBuf, message: String },
    #[error("{0} was written by a newer rig; update rigd")]
    Newer(String),
    /// The caller may not do this.
    #[error("{0}")]
    Denied(&'static str),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    /// A wrong, used, expired or revoked invite: they look the same.
    #[error("unauthorized")]
    Unauthorized,
}

type Result<T> = std::result::Result<T, DbError>;

/// Whom a token stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenOwner {
    Member(Member),
    Machine { id: String, owner: Member },
}

/// A machine as the database knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRow {
    pub id: String,
    pub name: String,
    pub owner: MemberRef,
    pub sharing: Sharing,
}

/// What an invite was traded for.
pub struct Claimed {
    pub member: Member,
    pub token: String,
    pub machine: Option<MachineClaimed>,
}

pub struct HubDb {
    conn: Mutex<Connection>,
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Brings the tables of `component` up to date. Every component that keeps
/// tables in `hub.db` has its own list; entry N runs once, in order.
pub fn migrate(conn: &mut Connection, component: &str, migrations: &[&str]) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_versions (
            component TEXT PRIMARY KEY, version INTEGER NOT NULL)",
    )?;
    let done: usize = tx
        .query_row(
            "SELECT version FROM schema_versions WHERE component = ?1",
            [component],
            |r| r.get::<_, u32>(0),
        )
        .optional()?
        .unwrap_or(0) as usize;
    if done > migrations.len() {
        return Err(DbError::Newer(DB_FILE.to_owned()));
    }
    for sql in &migrations[done..] {
        tx.execute_batch(sql)?;
    }
    tx.execute(
        "INSERT INTO schema_versions (component, version) VALUES (?1, ?2)
         ON CONFLICT (component) DO UPDATE SET version = excluded.version",
        params![component, u32::try_from(migrations.len()).unwrap_or(0)],
    )?;
    tx.commit()?;
    Ok(())
}

fn hash(secret: &str) -> String {
    blake3::hash(secret.as_bytes()).to_hex().to_string()
}

fn random() -> Result<String> {
    generate_token().map_err(|e| DbError::Invalid(e.to_string()))
}

/// A short random id, such as `m-3f2a9c04d17be655`.
fn new_id(prefix: &str) -> Result<String> {
    Ok(format!("{prefix}-{}", &random()?[..16]))
}

fn role_text(role: Role) -> &'static str {
    match role {
        Role::Owner => "owner",
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

fn role_from(text: &str) -> Role {
    match text {
        "owner" => Role::Owner,
        "admin" => Role::Admin,
        _ => Role::Member,
    }
}

fn sharing_text(sharing: Sharing) -> &'static str {
    match sharing {
        Sharing::Private => "private",
        Sharing::Ask => "ask",
        Sharing::Org => "org",
    }
}

fn sharing_from(text: &str) -> Sharing {
    match text {
        "org" => Sharing::Org,
        "ask" => Sharing::Ask,
        _ => Sharing::Private,
    }
}

/// Reads a member from columns `id, name, role, created_ms` at `from`.
fn member_at(row: &Row<'_>, from: usize) -> rusqlite::Result<Member> {
    Ok(Member {
        id: row.get(from)?,
        name: row.get(from + 1)?,
        role: role_from(&row.get::<_, String>(from + 2)?),
        joined_ms: row.get(from + 3)?,
    })
}

fn active_member(conn: &Connection, id: &str) -> Result<Option<Member>> {
    Ok(conn
        .query_row(
            "SELECT id, name, role, created_ms FROM members
             WHERE id = ?1 AND removed_ms IS NULL",
            [id],
            |r| member_at(r, 0),
        )
        .optional()?)
}

/// The member as they are now, not as they were when their connection
/// opened: every change of the database asks again.
fn acting(conn: &Connection, id: &str) -> Result<Member> {
    active_member(conn, id)?.ok_or(DbError::Denied("you are no longer a member"))
}

fn acting_admin(conn: &Connection, id: &str) -> Result<Member> {
    let member = acting(conn, id)?;
    if member.role < Role::Admin {
        return Err(DbError::Denied("only admins and owners may do that"));
    }
    Ok(member)
}

fn members(conn: &Connection) -> Result<Vec<Member>> {
    let mut statement = conn.prepare(
        "SELECT id, name, role, created_ms FROM members
         WHERE removed_ms IS NULL ORDER BY created_ms, id",
    )?;
    let rows = statement.query_map([], |r| member_at(r, 0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn find_member(conn: &Connection, wanted: &str) -> Result<Member> {
    let all = members(conn)?;
    if let Some(member) = all.iter().find(|m| m.id == wanted) {
        return Ok(member.clone());
    }
    let mut named = all
        .into_iter()
        .filter(|m| m.name.to_lowercase() == wanted.to_lowercase());
    match (named.next(), named.next()) {
        (Some(member), None) => Ok(member),
        (None, _) => Err(DbError::NotFound(format!("no member called {wanted}"))),
        _ => Err(DbError::Invalid(format!(
            "several members are called {wanted}; use an id from `rig member list`"
        ))),
    }
}

/// Who did something, for the audit log: names are not unique, ids are.
pub struct Actor<'a> {
    pub id: &'a str,
    pub name: &'a str,
}

impl<'a> From<&'a Member> for Actor<'a> {
    fn from(member: &'a Member) -> Self {
        Self {
            id: &member.id,
            name: &member.name,
        }
    }
}

impl<'a> From<&'a MemberRef> for Actor<'a> {
    fn from(member: &'a MemberRef) -> Self {
        Self {
            id: &member.id,
            name: &member.name,
        }
    }
}

fn audit<'a>(
    conn: &Connection,
    by: impl Into<Actor<'a>>,
    action: &str,
    detail: &str,
) -> Result<()> {
    let by = by.into();
    conn.execute(
        "INSERT INTO audit (at_ms, actor, actor_id, action, detail)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now_ms(), by.name, by.id, action, detail],
    )?;
    Ok(())
}

fn add_member(tx: &Transaction<'_>, name: &str, role: Role) -> Result<Member> {
    let member = Member {
        id: new_id("u")?,
        name: clean_name(name).ok_or_else(|| DbError::Invalid("a member needs a name".into()))?,
        role,
        joined_ms: now_ms(),
    };
    tx.execute(
        "INSERT INTO members (id, name, role, created_ms) VALUES (?1, ?2, ?3, ?4)",
        params![member.id, member.name, role_text(role), member.joined_ms],
    )?;
    Ok(member)
}

fn add_token(tx: &Transaction<'_>, member: &str, machine: Option<&str>) -> Result<String> {
    let token = random()?;
    tx.execute(
        "INSERT INTO tokens (hash, member_id, machine_id, created_ms) VALUES (?1, ?2, ?3, ?4)",
        params![hash(&token), member, machine, now_ms()],
    )?;
    Ok(token)
}

fn add_machine(tx: &Transaction<'_>, owner: &str, name: &str) -> Result<MachineClaimed> {
    let base = clean_name(name).unwrap_or_else(|| "machine".to_owned());
    let taken = |name: &str| {
        tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM machines
             WHERE name = ?1 COLLATE NOCASE AND removed_ms IS NULL)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    let mut name = base.clone();
    let mut n = 2;
    while taken(&name)? {
        name = format!("{base}-{n}");
        n += 1;
    }
    let id = new_id("m")?;
    tx.execute(
        "INSERT INTO machines (id, member_id, name, sharing, created_ms)
         VALUES (?1, ?2, ?3, 'private', ?4)",
        params![id, owner, name, now_ms()],
    )?;
    let token = add_token(tx, owner, Some(&id))?;
    Ok(MachineClaimed { id, name, token })
}

fn add_invite(
    tx: &Transaction<'_>,
    by: &Member,
    params: &InviteCreateParams,
) -> Result<(Invite, String)> {
    let secret = random()?;
    let seconds = params
        .expires_in_s
        .unwrap_or(INVITE_TTL_S)
        .clamp(1, INVITE_TTL_MAX_S);
    let device_of = params.device.then(|| MemberRef {
        id: by.id.clone(),
        name: by.name.clone(),
    });
    let invite = Invite {
        id: new_id("i")?,
        role: if params.device {
            by.role
        } else {
            params.role.unwrap_or_default()
        },
        expires_ms: now_ms() + u64::from(seconds) * 1000,
        uses_left: params.uses.unwrap_or(1).clamp(1, INVITE_USES_MAX),
        device_of,
    };
    tx.execute(
        "INSERT INTO invites
         (id, hash, role, device_of, created_by, created_ms, expires_ms, uses_left)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            invite.id,
            hash(&secret),
            role_text(invite.role),
            invite.device_of.as_ref().map(|m| &m.id),
            by.id,
            now_ms(),
            invite.expires_ms,
            invite.uses_left
        ],
    )?;
    let kind = if params.device { "device" } else { "member" };
    audit(
        tx,
        by,
        "invite.create",
        &format!("{} ({kind}, {})", invite.id, role_text(invite.role)),
    )?;
    Ok((invite, secret))
}

/// Revokes a machine's tokens and frees its name.
fn drop_machine(tx: &Transaction<'_>, id: &str) -> Result<()> {
    tx.execute(
        "UPDATE machines SET removed_ms = ?2 WHERE id = ?1 AND removed_ms IS NULL",
        params![id, now_ms()],
    )?;
    tx.execute(
        "UPDATE tokens SET revoked_ms = ?2 WHERE machine_id = ?1 AND revoked_ms IS NULL",
        params![id, now_ms()],
    )?;
    Ok(())
}

impl HubDb {
    pub fn open(home: &Path) -> Result<Self> {
        let path = home.join(DB_FILE);
        let failed = |message: String| DbError::Open {
            path: path.clone(),
            message,
        };
        std::fs::create_dir_all(home).map_err(|e| failed(e.to_string()))?;
        if !path.exists() {
            // SQLite would make it readable by others; its `-wal` and `-shm`
            // files copy the mode of the database.
            write_private_bytes(&path, b"").map_err(|e| failed(e.to_string()))?;
        }
        Self::with(Connection::open(&path)?)
    }

    /// A database that is gone when this is dropped, for tests.
    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, "hub", MIGRATIONS)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn write<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let done = work(&tx)?;
        tx.commit()?;
        Ok(done)
    }

    // -------------------------------------------------- organization

    /// The organization's name, once there is one.
    pub fn org(&self) -> Result<Option<String>> {
        Ok(self
            .lock()
            .query_row("SELECT name FROM org", [], |r| r.get(0))
            .optional()?)
    }

    /// The member that commands on the hub's own machine act for: whoever
    /// made the organization, while they are a member.
    pub fn creator(&self) -> Result<Option<Member>> {
        let conn = self.lock();
        let id: Option<String> = conn
            .query_row("SELECT creator FROM org", [], |r| r.get(0))
            .optional()?;
        match id {
            Some(id) => active_member(&conn, &id),
            None => Ok(None),
        }
    }

    pub fn create_org(&self, name: &str, owner: &str) -> Result<(Member, Invite, String)> {
        let name = clean_name(name)
            .ok_or_else(|| DbError::Invalid("an organization needs a name".into()))?;
        self.write(|tx| {
            if tx.query_row("SELECT EXISTS (SELECT 1 FROM org)", [], |r| r.get(0))? {
                return Err(DbError::Invalid(
                    "this hub already has an organization".into(),
                ));
            }
            let owner = add_member(tx, owner, Role::Owner)?;
            tx.execute(
                "INSERT INTO org (one, name, creator, created_ms) VALUES (1, ?1, ?2, ?3)",
                params![name, owner.id, now_ms()],
            )?;
            audit(tx, &owner, "org.create", &name)?;
            let device = InviteCreateParams {
                device: true,
                ..InviteCreateParams::default()
            };
            let (invite, secret) = add_invite(tx, &owner, &device)?;
            Ok((owner, invite, secret))
        })
    }

    // -------------------------------------------------------- tokens

    /// Whom `token` stands for, if it is accepted. The lookup is by hash, so
    /// the time it takes says nothing about a guess.
    pub fn verify(&self, token: &str) -> Result<Option<TokenOwner>> {
        let hash = hash(token);
        let conn = self.lock();
        let owner = conn
            .query_row(
                "SELECT t.machine_id, m.id, m.name, m.role, m.created_ms
                 FROM tokens t JOIN members m ON m.id = t.member_id
                 LEFT JOIN machines x ON x.id = t.machine_id
                 WHERE t.hash = ?1 AND t.revoked_ms IS NULL AND m.removed_ms IS NULL
                   AND x.removed_ms IS NULL",
                [&hash],
                |r| {
                    let member = member_at(r, 1)?;
                    Ok(match r.get::<_, Option<String>>(0)? {
                        Some(id) => TokenOwner::Machine { id, owner: member },
                        None => TokenOwner::Member(member),
                    })
                },
            )
            .optional()?;
        if owner.is_some() {
            conn.execute(
                "UPDATE tokens SET last_used_ms = ?2 WHERE hash = ?1",
                params![hash, now_ms()],
            )?;
        }
        Ok(owner)
    }

    /// The member with this id, unless they were removed.
    pub fn member(&self, id: &str) -> Result<Option<Member>> {
        active_member(&self.lock(), id)
    }

    // ------------------------------------------------------- invites

    pub fn create_invite(&self, by: &str, params: &InviteCreateParams) -> Result<(Invite, String)> {
        self.write(|tx| {
            let by = acting(tx, by)?;
            if !params.device {
                if by.role < Role::Admin {
                    return Err(DbError::Denied("only admins and owners may invite members"));
                }
                if params.role.unwrap_or_default() > Role::Member && by.role < Role::Owner {
                    return Err(DbError::Denied("only owners may invite admins and owners"));
                }
            }
            add_invite(tx, &by, params)
        })
    }

    pub fn invites(&self, by: &str) -> Result<Vec<Invite>> {
        let conn = self.lock();
        acting_admin(&conn, by)?;
        let mut statement = conn.prepare(
            "SELECT i.id, i.role, m.id, m.name, i.expires_ms, i.uses_left
             FROM invites i LEFT JOIN members m ON m.id = i.device_of
             WHERE i.uses_left > 0 AND i.expires_ms > ?1 ORDER BY i.created_ms",
        )?;
        let rows = statement.query_map([now_ms()], |r| {
            let device: Option<String> = r.get(2)?;
            Ok(Invite {
                id: r.get(0)?,
                role: role_from(&r.get::<_, String>(1)?),
                device_of: match device {
                    Some(id) => Some(MemberRef {
                        id,
                        name: r.get(3)?,
                    }),
                    None => None,
                },
                expires_ms: r.get(4)?,
                uses_left: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn revoke_invite(&self, by: &str, id: &str) -> Result<()> {
        self.write(|tx| {
            let by = acting_admin(tx, by)?;
            let changed = tx.execute(
                "UPDATE invites SET uses_left = 0 WHERE id = ?1 AND uses_left > 0",
                [id],
            )?;
            if changed == 0 {
                return Err(DbError::NotFound(format!("no open invite {id}")));
            }
            audit(tx, &by, "invite.revoke", id)
        })
    }

    /// Trades an invite's secret for tokens. `machine` is the joining
    /// machine's name, if one joins.
    pub fn claim(&self, secret: &str, name: &str, machine: Option<&str>) -> Result<Claimed> {
        self.write(|tx| {
            let (id, role, device_of) = tx
                .query_row(
                    "SELECT id, role, device_of FROM invites
                     WHERE hash = ?1 AND uses_left > 0 AND expires_ms > ?2",
                    params![hash(secret), now_ms()],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            role_from(&r.get::<_, String>(1)?),
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?
                .ok_or(DbError::Unauthorized)?;
            tx.execute(
                "UPDATE invites SET uses_left = uses_left - 1 WHERE id = ?1",
                [&id],
            )?;
            let member = match device_of {
                Some(member) => active_member(tx, &member)?.ok_or(DbError::Unauthorized)?,
                None => add_member(tx, name, role)?,
            };
            let token = add_token(tx, &member.id, None)?;
            let machine = machine
                .map(|name| add_machine(tx, &member.id, name))
                .transpose()?;
            let with = machine
                .as_ref()
                .map(|m| format!(" with {} ({})", m.name, m.id))
                .unwrap_or_default();
            audit(
                tx,
                &member,
                "invite.claim",
                &format!("{id}: {}{with}", member.id),
            )?;
            Ok(Claimed {
                member,
                token,
                machine,
            })
        })
    }

    // ------------------------------------------------------- members

    pub fn members(&self) -> Result<Vec<Member>> {
        members(&self.lock())
    }

    /// Removes a member; returns them. Their machines, tokens and the
    /// invites they made stop working.
    pub fn remove_member(&self, by: &str, member: &str) -> Result<Member> {
        self.write(|tx| {
            let by = acting(tx, by)?;
            let gone = find_member(tx, member)?;
            // Anyone may leave.
            if by.id != gone.id {
                if by.role < Role::Admin {
                    return Err(DbError::Denied("only admins and owners may do that"));
                }
                if gone.role > Role::Member && by.role < Role::Owner {
                    return Err(DbError::Denied("only owners may remove admins and owners"));
                }
            }
            keep_an_owner(tx, &gone)?;
            let now = now_ms();
            tx.execute(
                "UPDATE members SET removed_ms = ?2 WHERE id = ?1",
                params![gone.id, now],
            )?;
            tx.execute(
                "UPDATE machines SET removed_ms = ?2 WHERE member_id = ?1 AND removed_ms IS NULL",
                params![gone.id, now],
            )?;
            tx.execute(
                "UPDATE tokens SET revoked_ms = ?2 WHERE member_id = ?1 AND revoked_ms IS NULL",
                params![gone.id, now],
            )?;
            void_invites(tx, &gone.id)?;
            audit(
                tx,
                &by,
                "member.remove",
                &format!("{} ({})", gone.name, gone.id),
            )?;
            Ok(gone)
        })
    }

    pub fn set_role(&self, by: &str, member: &str, role: Role) -> Result<Member> {
        self.write(|tx| {
            let by = acting(tx, by)?;
            if by.role < Role::Owner {
                return Err(DbError::Denied("only owners may change roles"));
            }
            let mut member = find_member(tx, member)?;
            if role < member.role {
                keep_an_owner(tx, &member)?;
                // An invite must not outlive the right to make it.
                void_invites(tx, &member.id)?;
            }
            tx.execute(
                "UPDATE members SET role = ?2 WHERE id = ?1",
                params![member.id, role_text(role)],
            )?;
            member.role = role;
            audit(
                tx,
                &by,
                "member.role",
                &format!("{} ({}): {}", member.name, member.id, role_text(role)),
            )?;
            Ok(member)
        })
    }

    // ------------------------------------------------------ machines

    pub fn machines(&self) -> Result<Vec<MachineRow>> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT x.id, x.name, m.id, m.name, x.sharing
             FROM machines x JOIN members m ON m.id = x.member_id
             WHERE x.removed_ms IS NULL ORDER BY x.created_ms, x.id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok(MachineRow {
                id: r.get(0)?,
                name: r.get(1)?,
                owner: MemberRef {
                    id: r.get(2)?,
                    name: r.get(3)?,
                },
                sharing: sharing_from(&r.get::<_, String>(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Finds a machine by id or name.
    pub fn machine(&self, wanted: &str) -> Result<MachineRow> {
        let all = self.machines()?;
        all.iter()
            .find(|m| m.id == wanted)
            .or_else(|| {
                all.iter()
                    .find(|m| m.name.to_lowercase() == wanted.to_lowercase())
            })
            .cloned()
            .ok_or_else(|| DbError::NotFound(format!("no machine called {wanted}")))
    }

    /// Removes a machine; returns it.
    pub fn remove_machine(&self, by: &str, wanted: &str) -> Result<MachineRow> {
        let machine = self.machine(wanted)?;
        self.write(|tx| {
            let by = acting(tx, by)?;
            if machine.owner.id != by.id && by.role < Role::Admin {
                return Err(DbError::Denied(
                    "only its owner, admins and owners may remove a machine",
                ));
            }
            drop_machine(tx, &machine.id)?;
            audit(
                tx,
                &by,
                "machine.remove",
                &format!("{} ({})", machine.name, machine.id),
            )
        })?;
        Ok(machine)
    }

    /// Records the sharing a machine reported.
    pub fn set_sharing(&self, machine: &str, sharing: Sharing) -> Result<()> {
        self.write(|tx| {
            let changed = tx.execute(
                "UPDATE machines SET sharing = ?2
                 WHERE id = ?1 AND sharing <> ?2 AND removed_ms IS NULL",
                params![machine, sharing_text(sharing)],
            )?;
            if changed > 0 {
                let by = Actor {
                    id: machine,
                    name: machine,
                };
                audit(tx, by, "machine.share", sharing_text(sharing))?;
            }
            Ok(())
        })
    }

    // --------------------------------------------------------- audit

    pub fn audit(&self, by: &MemberRef, action: &str, detail: &str) -> Result<()> {
        audit(&self.lock(), by, action, detail)
    }

    pub fn audit_log(&self, by: &str) -> Result<Vec<AuditEntry>> {
        let conn = self.lock();
        acting_admin(&conn, by)?;
        let mut statement = conn.prepare(
            "SELECT at_ms, actor, actor_id, action, detail
             FROM audit ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([AUDIT_SHOWN], |r| {
            Ok(AuditEntry {
                at_ms: r.get(0)?,
                actor: r.get(1)?,
                actor_id: r.get(2)?,
                action: r.get(3)?,
                detail: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn void_invites(tx: &Transaction<'_>, member: &str) -> Result<()> {
    tx.execute(
        "UPDATE invites SET uses_left = 0 WHERE created_by = ?1 OR device_of = ?1",
        [member],
    )?;
    Ok(())
}

fn keep_an_owner(tx: &Transaction<'_>, member: &Member) -> Result<()> {
    let owners: u32 = tx.query_row(
        "SELECT COUNT(*) FROM members WHERE role = 'owner' AND removed_ms IS NULL",
        [],
        |r| r.get(0),
    )?;
    if member.role == Role::Owner && owners < 2 {
        return Err(DbError::Denied(
            "an organization needs an owner; make someone else an owner first",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(db: &HubDb, by: &str, role: Role) -> String {
        let params = InviteCreateParams {
            role: Some(role),
            ..Default::default()
        };
        db.create_invite(by, &params).unwrap().1
    }

    /// A hub with an owner, an admin and a member.
    fn org() -> (HubDb, Member, Claimed, Claimed) {
        let db = HubDb::in_memory().unwrap();
        let (owner, _, _) = db.create_org("Acme", "Ana").unwrap();
        let admin = db
            .claim(&invite(&db, &owner.id, Role::Admin), "Bo", None)
            .unwrap();
        let member = db
            .claim(
                &invite(&db, &admin.member.id, Role::Member),
                "Cy",
                Some("mac"),
            )
            .unwrap();
        (db, owner, admin, member)
    }

    fn denied<T>(result: Result<T>) -> bool {
        matches!(result, Err(DbError::Denied(_)))
    }

    fn unauthorized<T>(result: Result<T>) -> bool {
        matches!(result, Err(DbError::Unauthorized))
    }

    #[test]
    fn an_invite_works_once_and_not_after_it_expires_or_is_revoked() {
        let (db, owner, ..) = org();
        let secret = invite(&db, &owner.id, Role::Member);
        assert!(unauthorized(db.claim("wrong", "Di", None)));
        db.claim(&secret, "Di", None).unwrap();
        assert!(unauthorized(db.claim(&secret, "Ed", None)), "used");

        let params = InviteCreateParams {
            uses: Some(2),
            ..Default::default()
        };
        let (two, secret) = db.create_invite(&owner.id, &params).unwrap();
        db.claim(&secret, "Ed", None).unwrap();
        db.revoke_invite(&owner.id, &two.id).unwrap();
        assert!(unauthorized(db.claim(&secret, "Flo", None)), "revoked");
        assert!(db.revoke_invite(&owner.id, &two.id).is_err());

        let (late, secret) = db.create_invite(&owner.id, &params).unwrap();
        db.lock()
            .execute(
                "UPDATE invites SET expires_ms = ?1 WHERE id = ?2",
                params![now_ms() - 1, late.id],
            )
            .unwrap();
        assert!(unauthorized(db.claim(&secret, "Flo", None)), "expired");
        assert!(
            db.invites(&owner.id)
                .unwrap()
                .iter()
                .all(|i| i.id != late.id)
        );
    }

    #[test]
    fn the_audit_log_tells_members_of_one_name_apart() {
        let (db, owner, ..) = org();
        let role = InviteCreateParams {
            role: Some(Role::Admin),
            uses: Some(2),
            ..Default::default()
        };
        let (_, secret) = db.create_invite(&owner.id, &role).unwrap();
        let ids = [(); 2].map(|()| db.claim(&secret, "Ana", None).unwrap().member.id);
        for id in &ids {
            db.create_invite(id, &InviteCreateParams::default())
                .unwrap();
        }
        let log = db.audit_log(&owner.id).unwrap();
        let made = |id: &String| {
            let mut by = log.iter().filter(|e| e.actor_id.as_ref() == Some(id));
            by.any(|e| e.action == "invite.create" && e.actor == "Ana")
        };
        assert!(ids.iter().all(made), "{log:?}");
        assert!(log.iter().all(|e| e.actor_id.is_some()));
    }

    #[test]
    fn a_hub_from_before_audit_ids_keeps_its_log() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, "hub", &MIGRATIONS[..1]).unwrap();
        conn.execute(
            "INSERT INTO audit (at_ms, actor, action, detail) VALUES (1, 'Ana', 'x', 'y')",
            [],
        )
        .unwrap();
        let db = HubDb::with(conn).unwrap();
        let (owner, ..) = db.create_org("Acme", "Ana").unwrap();
        let log = db.audit_log(&owner.id).unwrap();
        let old = log.last().unwrap();
        assert_eq!((old.actor.as_str(), &old.actor_id), ("Ana", &None));
    }

    #[test]
    fn a_failed_claim_does_not_spend_the_invite() {
        let (db, owner, ..) = org();
        let secret = invite(&db, &owner.id, Role::Member);
        assert!(db.claim(&secret, "\u{1b}", None).is_err());
        db.claim(&secret, "Di", None).unwrap();
    }

    #[test]
    fn roles_limit_what_members_do_to_each_other() {
        let (db, owner, admin, member) = org();
        let (admin, member) = (admin.member, member.member);
        let role = |role| InviteCreateParams {
            role: Some(role),
            ..Default::default()
        };
        assert!(denied(db.create_invite(&member.id, &role(Role::Member))));
        assert!(denied(db.create_invite(&admin.id, &role(Role::Admin))));
        assert!(denied(db.invites(&member.id)));
        assert!(denied(db.audit_log(&member.id)));
        assert!(denied(db.set_role(&admin.id, &member.id, Role::Admin)));
        assert!(denied(db.set_role(&member.id, &member.id, Role::Owner)));
        assert!(denied(db.remove_member(&member.id, &admin.id)));
        assert!(denied(db.remove_member(&admin.id, &owner.id)));
        assert!(denied(db.remove_member(&owner.id, &owner.id)), "last owner");
        assert!(denied(db.set_role(&owner.id, &owner.id, Role::Member)));
        assert!(denied(db.create_invite("u-nobody", &role(Role::Member))));

        db.set_role(&owner.id, "cy", Role::Owner).unwrap();
        db.remove_member(&member.id, &owner.id).unwrap();
        assert_eq!(db.creator().unwrap(), None, "the hub's CLI acts for nobody");
    }

    #[test]
    fn removing_a_member_revokes_everything_they_had() {
        let (db, owner, admin, member) = org();
        let by_admin = invite(&db, &admin.member.id, Role::Member);
        let device = InviteCreateParams {
            device: true,
            ..Default::default()
        };
        let (_, own_device) = db.create_invite(&member.member.id, &device).unwrap();
        let machine = member.machine.unwrap();
        assert!(matches!(
            db.verify(&machine.token).unwrap(),
            Some(TokenOwner::Machine { id, .. }) if id == machine.id
        ));

        db.remove_member(&owner.id, &member.member.id).unwrap();
        db.remove_member(&owner.id, "Bo").unwrap();
        for token in [&member.token, &machine.token, &admin.token] {
            assert_eq!(db.verify(token).unwrap(), None);
        }
        assert!(unauthorized(db.claim(&by_admin, "Di", None)));
        assert!(unauthorized(db.claim(&own_device, "Cy", None)));
        assert!(db.machines().unwrap().is_empty());
    }

    #[test]
    fn a_device_invite_signs_in_the_same_member() {
        let (db, _, _, member) = org();
        let device = InviteCreateParams {
            device: true,
            role: Some(Role::Owner),
            ..Default::default()
        };
        let (_, secret) = db.create_invite(&member.member.id, &device).unwrap();
        let again = db.claim(&secret, "Someone else", Some("mac")).unwrap();
        assert_eq!(again.member, member.member);
        assert_eq!(again.machine.unwrap().name, "mac-2", "names are unique");
    }

    #[test]
    fn a_machine_is_removed_by_its_owner_or_an_admin() {
        let (db, owner, _, member) = org();
        let other = db
            .claim(&invite(&db, &owner.id, Role::Member), "Di", None)
            .unwrap();
        assert!(denied(db.remove_machine(&other.member.id, "mac")));
        db.remove_machine(&member.member.id, "MAC").unwrap();
        assert_eq!(db.verify(&member.machine.unwrap().token).unwrap(), None);
        assert!(db.verify(&member.token).unwrap().is_some());
    }

    #[test]
    fn the_file_is_private_keeps_no_secrets_and_reopens() {
        let home = tempfile::tempdir().unwrap();
        let (secret, token) = {
            let db = HubDb::open(home.path()).unwrap();
            let (owner, _, device) = db.create_org("Acme", "Ana").unwrap();
            let token = db.claim(&device, "", None).unwrap().token;
            (invite(&db, &owner.id, Role::Member), token)
        };
        for entry in std::fs::read_dir(home.path()).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            let has = |s: &str| bytes.windows(s.len()).any(|w| w == s.as_bytes());
            assert!(!has(&secret) && !has(&token), "{}", path.display());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0, "{}", path.display());
            }
        }
        let db = HubDb::open(home.path()).unwrap();
        assert_eq!(db.org().unwrap().as_deref(), Some("Acme"));
        assert!(db.verify(&token).unwrap().is_some());
        assert!(db.create_org("Other", "Eve").is_err());
    }

    #[test]
    fn each_component_migrates_on_its_own() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, "a", &["CREATE TABLE a1 (x)"]).unwrap();
        migrate(&mut conn, "b", &["CREATE TABLE b1 (x)"]).unwrap();
        migrate(
            &mut conn,
            "a",
            &["CREATE TABLE a1 (x)", "CREATE TABLE a2 (x)"],
        )
        .unwrap();
        assert!(matches!(
            migrate(&mut conn, "a", &["CREATE TABLE a1 (x)"]),
            Err(DbError::Newer(_))
        ));
    }
}
