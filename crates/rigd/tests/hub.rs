//! Decision 025: a hub, machines that join it through outbound connections
//! only, and everything a stranger, a member or a removed member must not
//! be able to do.

mod common;
#[path = "hub/shared_chat.rs"]
mod shared_chat;

use std::path::Path;
use std::time::Duration;

use common::{Server, android_repo, job_until, node_config, start_with, test_repo};
use rig_android::Android;
use rig_apple::Xcode;
use rig_core::client::{Client, ClientError, call_on, dial_node};
use rig_core::config::{HubConfig, NodeConfig};
use rig_core::hub::code::{InviteCode, split_addr};
use rig_core::hub::membership::Membership;
use rig_core::tls::Pin;
use rig_core::wire::{Duplex, Wire};
use rig_proto::frame::decode_frame;
use rig_proto::hub::*;
use rig_proto::methods::*;
use rig_proto::rpc::{Request, Response, code};
use rigd::ServerState;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const WAIT: Duration = Duration::from_secs(20);

fn replay(line_delay: Duration) -> Option<Xcode> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rig-apple/fixtures/replay-app");
    Some(Xcode::replay(fixture, line_delay))
}

/// A hub with an organization, and its owner's first invite.
struct Hub {
    server: Server,
    local: Client,
    public: String,
    owner: Member,
    first: InviteCreated,
}

async fn local(server: &Server) -> Client {
    Client::connect(&server.url, &server.token).await.unwrap()
}

async fn start_hub(adjust: impl FnOnce(ServerState) -> ServerState) -> Server {
    let config = HubConfig {
        enabled: true,
        listen: "127.0.0.1:0".into(),
        ..HubConfig::default()
    };
    start_with(move |s| {
        let s = s
            .with_name("hub")
            .with_xcode(None)
            .with_node_config(node_config());
        adjust(s).with_hub(config).unwrap()
    })
    .await
}

async fn hub_server() -> Server {
    start_hub(|s| s).await
}

async fn hub() -> Hub {
    found(hub_server().await).await
}

/// Makes the organization on a new hub.
async fn found(server: Server) -> Hub {
    let local = local(&server).await;
    let created = local
        .call::<OrgCreate>(OrgCreateParams {
            name: "Acme".into(),
            owner: "Olga".into(),
        })
        .await
        .unwrap();
    let info = local.call::<OrgInfoMethod>(()).await.unwrap();
    assert_eq!(info.org.as_deref(), Some("Acme"));
    Hub {
        public: server.people.clone().unwrap(),
        server,
        local,
        owner: created.owner,
        first: created.invite,
    }
}

impl Hub {
    async fn invite(&self) -> InviteCreated {
        self.local
            .call::<InviteCreate>(InviteCreateParams::default())
            .await
            .unwrap()
    }

    /// A socket on the listener for people, as a browser there opens it.
    async fn page(&self) -> Duplex {
        self.page_from(&self.public).await.unwrap()
    }

    async fn page_from(&self, origin: &str) -> Result<Duplex, String> {
        self.page_with(origin, None).await
    }

    /// `ip` is what the reverse proxy says.
    async fn page_with(&self, origin: &str, ip: Option<&str>) -> Result<Duplex, String> {
        let url = format!("{}/rpc", self.public.replacen("http", "ws", 1));
        let mut request = url.into_client_request().unwrap();
        if !origin.is_empty() {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        if let Some(ip) = ip {
            let ip = ip.parse().unwrap();
            request.headers_mut().insert("x-forwarded-for", ip);
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((socket, _)) => Ok(Duplex::dialled(socket)),
            Err(e) => Err(e.to_string()),
        }
    }

    /// A socket on the TLS listener.
    async fn machine_socket(&self) -> Duplex {
        let code = InviteCode::parse(&self.first.code).unwrap();
        let (host, port) = split_addr(&code.addr).unwrap();
        let pin = std::sync::Arc::new(Pin::Exact(code.fingerprint));
        dial_node(&host, port, pin).await.unwrap()
    }

    /// Joins as a new member, without a `rigd`.
    async fn member(&self, name: &str) -> InviteClaimed {
        let invite = self.invite().await;
        claim(&mut self.page().await, &invite.code, name, None)
            .await
            .unwrap()
    }

    /// Joins as a new member with a machine, without a `rigd`.
    async fn machine(&self, name: &str) -> InviteClaimed {
        let invite = self.invite().await;
        let mut socket = self.machine_socket().await;
        claim(&mut socket, &invite.code, name, Some("mac"))
            .await
            .unwrap()
    }

    async fn signed_in(&self, token: &str) -> Client {
        let mut client = Client::over(self.page().await, false);
        client.authenticate(token).await.unwrap();
        client
    }

    async fn authed_machine_socket(&self, token: &str) -> Duplex {
        let mut socket = self.machine_socket().await;
        auth(&mut socket, token).await.unwrap();
        socket
    }

    async fn remove(&self, member: &str) {
        self.local
            .call::<MemberRemove>(MemberParams {
                member: member.into(),
            })
            .await
            .unwrap();
    }

    async fn audit(&self) -> Vec<String> {
        let log = self.local.call::<AuditList>(()).await.unwrap();
        log.into_iter().map(|e| e.action).collect()
    }
}

async fn claim(
    socket: &mut Duplex,
    code: &str,
    name: &str,
    machine: Option<&str>,
) -> Result<InviteClaimed, ClientError> {
    let params = InviteClaimParams {
        secret: InviteCode::parse(code).unwrap().secret,
        name: name.into(),
        machine: machine.map(str::to_owned),
    };
    call_on::<InviteClaim>(socket, params).await
}

async fn auth(socket: &mut Duplex, token: &str) -> Result<AuthResult, ClientError> {
    let params = AuthParams {
        token: token.into(),
    };
    call_on::<Auth>(socket, params).await
}

#[track_caller]
fn refused<T>(result: Result<T, ClientError>, wanted: i32) {
    match result {
        Err(ClientError::Rpc(e)) => assert_eq!(e.code, wanted, "{e:?}"),
        Err(e) => panic!("expected error {wanted}, got {e}"),
        Ok(_) => panic!("expected error {wanted}, got a result"),
    }
}

/// Waits until `check` gives something.
async fn until<T, F: Future<Output = Option<T>>>(what: &str, mut check: impl FnMut() -> F) -> T {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(found) = check().await {
            return found;
        }
        assert!(tokio::time::Instant::now() < deadline, "never saw: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A `rigd` that joined with `code`; nothing else can connect to it.
async fn joined(name: &str, xcode: Option<Xcode>, code: &str, person: &str) -> (Server, Client) {
    joined_with(code, person, |s| s.with_name(name).with_xcode(xcode)).await
}

async fn joined_with(
    code: &str,
    person: &str,
    adjust: impl FnOnce(ServerState) -> ServerState,
) -> (Server, Client) {
    let server = start_with(adjust).await;
    let client = local(&server).await;
    let info = client
        .call::<HubJoin>(HubJoinParams {
            code: code.into(),
            name: person.into(),
        })
        .await
        .unwrap();
    assert_eq!(info.org.as_deref(), Some("Acme"));
    until("the link", || async {
        let info = client.call::<OrgInfoMethod>(()).await.unwrap();
        info.machine.unwrap().offline.is_none().then_some(())
    })
    .await;
    (server, client)
}

async fn share(machine: &Client, sharing: Sharing) {
    machine
        .call::<MachineShare>(MachineShareParams { sharing })
        .await
        .unwrap();
}

async fn sees(client: &Client, name: &str) {
    until(name, || async {
        let list = client.call::<NodeList>(()).await.unwrap().paired;
        list.iter().any(|n| n.entry.name == name).then_some(())
    })
    .await;
}

fn app_repo() -> tempfile::TempDir {
    let repo = test_repo();
    let app = repo.path().join("ios");
    std::fs::create_dir_all(app.join("App.xcodeproj")).unwrap();
    std::fs::write(app.join("App.xcodeproj/project.pbxproj"), "// project\n").unwrap();
    std::fs::create_dir_all(app.join("Sources/App")).unwrap();
    std::fs::write(app.join("Sources/App/View.swift"), "struct View {}\n").unwrap();
    repo
}

fn build_on(repo: &Path, node: &str) -> BuildStartParams {
    BuildStartParams {
        path: repo.join("ios").to_string_lossy().into_owned(),
        node: Some(node.into()),
        build: BuildOptions::default(),
    }
}

async fn finished(client: &Client, job: &str) -> JobDetail {
    until("the job's end", || async {
        let params = JobIdParams { job_id: job.into() };
        let detail = client.call::<JobGet>(params).await.unwrap();
        (detail.info.status != JobStatus::Running).then_some(detail)
    })
    .await
}

#[tokio::test]
async fn without_a_domain_no_link_is_offered_that_works_nowhere_else() {
    let hub = hub().await;
    assert_eq!(hub.first.url, None);
    let info = hub.local.call::<OrgInfoMethod>(()).await.unwrap();
    assert_eq!(info.public_url, None);
    let (_pc, pc) = joined("pc", None, &hub.first.code, "Olga").await;
    let info = pc.call::<OrgInfoMethod>(()).await.unwrap();
    assert_eq!(info.public_url, None);

    let config = HubConfig {
        enabled: true,
        listen: "127.0.0.1:0".into(),
        public_url: Some("https://rig.example.com".into()),
        node_address: Some("203.0.113.7:7421".into()),
        ..HubConfig::default()
    };
    let named = start_with(|s| s.with_node_config(node_config()).with_hub(config).unwrap()).await;
    let named = found(named).await;
    let code = InviteCode::parse(&named.first.code).unwrap();
    assert_eq!(code.addr, "203.0.113.7:7421");
    let link = format!("https://rig.example.com/join#{}", named.first.code);
    assert_eq!(named.first.url, Some(link));
}

/// The end-to-end check: neither machine listens for the other, or for the
/// hub, and one builds on the other.
#[tokio::test]
async fn one_joined_machine_builds_on_another_through_the_hub() {
    let hub = hub().await;
    let (mac_home, mac) = joined("mac", replay(Duration::ZERO), &hub.first.code, "ignored").await;
    let invite = hub.invite().await;
    let (_pc_home, pc) = joined("pc", None, &invite.code, "Ana").await;
    let repo = app_repo();

    // Private until its owner says otherwise.
    refused(
        pc.call::<BuildStart>(build_on(repo.path(), "mac")).await,
        code::NOT_FOUND,
    );

    // `ask`: the owner hears of it, and allows Ana.
    share(&mac, Sharing::Ask).await;
    sees(&pc, "mac").await;
    refused(
        pc.call::<BuildStart>(build_on(repo.path(), "mac")).await,
        code::FORBIDDEN,
    );
    let machines = mac.call::<MachineList>(()).await.unwrap();
    let mine = machines.iter().find(|m| m.name == "mac").unwrap();
    assert_eq!(mine.owner.name, "Olga", "a device invite keeps its member");
    assert_eq!(mine.requests.len(), 1);
    assert_eq!(mine.requests[0].name, "Ana");
    mac.call::<MachineAllow>(MachineAllowParams {
        member: "ana".into(),
        allow: true,
    })
    .await
    .unwrap();

    let job = until("a build the hub lets through", || async {
        pc.call::<BuildStart>(build_on(repo.path(), "mac"))
            .await
            .ok()
    })
    .await;
    assert_eq!(job.node, "mac");
    assert_eq!(job.started_by.as_ref().unwrap().name, "Ana");
    let detail = finished(&pc, &job.id).await;
    // The recording ends with a planted error, mapped to the PC's own file.
    assert!(detail.log.contains("** BUILD FAILED **"), "{}", detail.log);
    let error = detail
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap();
    assert_eq!(error.file.as_deref(), Some("ios/Sources/App/View.swift"));
    assert!(Path::new(error.path.as_deref().unwrap()).is_file());

    // The Mac keeps Ana's copy apart from everyone else's.
    let copies: Vec<String> = std::fs::read_dir(mac_home.home.path().join("sync"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(copies.len(), 1);
    assert!(copies[0].starts_with("org-m-"), "{copies:?}");
    assert!(hub.audit().await.contains(&"relay.open".to_owned()));

    // Naming no machine picks the only one that can do it.
    let mut any = build_on(repo.path(), "");
    any.node = None;
    let job = pc.call::<BuildStart>(any).await.unwrap();
    assert_eq!(job.node, "mac");
}

#[tokio::test]
async fn a_member_builds_on_a_machine_from_the_hub() {
    let hub = hub().await;
    let (_mac, mac) = joined("mac", replay(Duration::ZERO), &hub.first.code, "Olga").await;
    let ana = hub.member("Ana").await;
    let ana = hub.signed_in(&ana.token).await;
    let repo = app_repo();

    // Only open projects of the hub, whatever the path looks like.
    refused(
        ana.call::<BuildStart>(build_on(repo.path(), "mac")).await,
        code::FORBIDDEN,
    );
    let open = ProjectPathParams {
        path: repo.path().to_string_lossy().into_owned(),
    };
    refused(
        ana.call::<ProjectOpen>(open.clone()).await,
        code::METHOD_NOT_FOUND,
    );
    hub.local.call::<ProjectOpen>(open).await.unwrap();
    let mut outside = build_on(repo.path(), "mac");
    outside.path = repo.path().join("..").to_string_lossy().into_owned();
    refused(ana.call::<BuildStart>(outside).await, code::FORBIDDEN);

    // The hub refuses a private machine for Ana, not for its owner.
    refused(
        ana.call::<BuildStart>(build_on(repo.path(), "mac")).await,
        code::NOT_FOUND,
    );
    let job = hub
        .local
        .call::<BuildStart>(build_on(repo.path(), "mac"))
        .await
        .unwrap();
    assert_eq!(job.started_by.unwrap().id, hub.owner.id);
    finished(&hub.local, &job.id).await;

    share(&mac, Sharing::Org).await;
    let job = until("the hub to hear of it", || async {
        ana.call::<BuildStart>(build_on(repo.path(), "mac"))
            .await
            .ok()
    })
    .await;
    assert_eq!(job.started_by.unwrap().name, "Ana");
    let detail = finished(&ana, &job.id).await;
    assert!(detail.log.contains("** BUILD FAILED **"), "{}", detail.log);
}

#[tokio::test]
async fn taking_sharing_back_stops_a_running_build() {
    let hub = hub().await;
    let slow = replay(Duration::from_millis(300));
    let (_mac, mac) = joined("mac", slow, &hub.first.code, "Olga").await;
    let invite = hub.invite().await;
    let (_pc, pc) = joined("pc", None, &invite.code, "Ana").await;
    share(&mac, Sharing::Org).await;
    sees(&pc, "mac").await;
    let repo = app_repo();
    let job = pc
        .call::<BuildStart>(build_on(repo.path(), "mac"))
        .await
        .unwrap();
    until("the build to run", || async {
        let params = JobIdParams {
            job_id: job.id.clone(),
        };
        let log = pc.call::<JobGet>(params).await.unwrap().log;
        log.contains("rig: synced").then_some(())
    })
    .await;
    share(&mac, Sharing::Private).await;
    let detail = finished(&pc, &job.id).await;
    assert_eq!(detail.info.status, JobStatus::Failed);
    assert!(!detail.log.contains("BUILD FAILED"), "{}", detail.log);
}

#[tokio::test]
async fn invites_that_are_spent_or_revoked_all_fail_alike() {
    let hub = hub().await;
    let spent = hub.invite().await;
    claim(&mut hub.page().await, &spent.code, "Ana", None)
        .await
        .unwrap();
    let revoked = hub.invite().await;
    hub.local
        .call::<InviteRevoke>(InviteIdParams {
            id: revoked.invite.id.clone(),
        })
        .await
        .unwrap();
    let mut wrong = InviteCode::parse(&spent.code).unwrap();
    wrong.secret = "0".repeat(64);

    let mut replies = Vec::new();
    for code in [spent.code, revoked.code, wrong.encode()] {
        for machine in [None, Some("pc")] {
            let mut socket = hub.machine_socket().await;
            match claim(&mut socket, &code, "Eve", machine).await {
                Err(ClientError::Rpc(e)) => replies.push(e),
                other => panic!("{:?}", other.err()),
            }
        }
    }
    assert_eq!(replies[0].code, code::UNAUTHORIZED);
    assert!(replies.iter().all(|e| *e == replies[0]), "{replies:?}");
    let members = hub.local.call::<MemberList>(()).await.unwrap();
    assert_eq!(members.len(), 2);
}

#[tokio::test]
async fn machines_join_on_the_tls_listener_only() {
    let hub = hub().await;
    let invite = hub.invite().await;
    let mut page = hub.page().await;
    refused(
        claim(&mut page, &invite.code, "Ana", Some("pc")).await,
        code::INVALID_PARAMS,
    );
    let ana = hub.machine("Ana").await;
    let mut page = hub.page().await;
    refused(
        auth(&mut page, &ana.machine.unwrap().token).await,
        code::UNAUTHORIZED,
    );
}

#[tokio::test]
async fn guessing_is_stopped_without_locking_members_out() {
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let good = hub.invite().await;
    let mut wrong = InviteCode::parse(&good.code).unwrap();
    wrong.secret = "0".repeat(64);
    for _ in 0..10 {
        refused(
            claim(&mut hub.page().await, &wrong.encode(), "Eve", None).await,
            code::UNAUTHORIZED,
        );
    }
    // Even a right one now, on either listener.
    let mut page = hub.page().await;
    refused(
        claim(&mut page, &good.code, "Eve", None).await,
        code::FAILED,
    );
    let mut tls = hub.machine_socket().await;
    refused(
        claim(&mut tls, &good.code, "Eve", Some("pc")).await,
        code::FAILED,
    );
    let ana = hub.signed_in(&ana.token).await;
    ana.call::<NodeInfoMethod>(()).await.unwrap();
}

#[tokio::test]
async fn members_cannot_do_what_admins_and_the_hub_do() {
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let bea = hub.member("Bea").await;
    let client = hub.signed_in(&ana.token).await;

    refused(
        client
            .call::<InviteCreate>(InviteCreateParams::default())
            .await,
        code::FORBIDDEN,
    );
    refused(client.call::<InviteList>(()).await, code::FORBIDDEN);
    refused(client.call::<AuditList>(()).await, code::FORBIDDEN);
    refused(
        client
            .call::<MemberRemove>(MemberParams {
                member: bea.member.id.clone(),
            })
            .await,
        code::FORBIDDEN,
    );
    refused(
        client
            .call::<MemberSetRole>(MemberRoleParams {
                member: ana.member.id.clone(),
                role: Role::Owner,
            })
            .await,
        code::FORBIDDEN,
    );
    // The hub's own machine: terminals, files, pairing, keys.
    for method in [
        AgentList::NAME,
        AgentSpawn::NAME,
        AgentInput::NAME,
        CodexStart::NAME,
        WorktreeRead::NAME,
        ProviderDetect::NAME,
        PairStart::NAME,
        NodeAdd::NAME,
        NodeRemove::NAME,
        OrgCreate::NAME,
        HubJoin::NAME,
        HubLeave::NAME,
        MachineShare::NAME,
        MachineAllow::NAME,
        XcodeBuild::NAME,
        SyncCommit::NAME,
        LinkOpen::NAME,
        RelayOpen::NAME,
        RelayJoin::NAME,
    ] {
        refused(
            client.call_raw(method, serde_json::json!({})).await,
            code::METHOD_NOT_FOUND,
        );
    }
    // A joined machine's token opens links and nothing else.
    let cy = hub.machine("Cy").await;
    for method in [MemberList::NAME, AgentSpawn::NAME, NodeInfoMethod::NAME] {
        let mut socket = hub
            .authed_machine_socket(&cy.machine.as_ref().unwrap().token)
            .await;
        let request = Request::new(1, method, ());
        let reply = raw_call(&mut socket, &request).await;
        assert_eq!(
            reply.into_result::<serde_json::Value>().unwrap_err().code,
            code::METHOD_NOT_FOUND
        );
    }
}

async fn raw_call(socket: &mut Duplex, request: &Request) -> Response {
    let text = serde_json::to_string(request).unwrap();
    socket.send_text(text).await.unwrap();
    match socket.next_message().await {
        Some(Wire::Text(text)) => serde_json::from_str(&text).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_local_token_works_on_the_local_listener_only() {
    let hub = hub().await;
    let token = &hub.server.token;
    refused(auth(&mut hub.page().await, token).await, code::UNAUTHORIZED);
    refused(
        auth(&mut hub.machine_socket().await, token).await,
        code::UNAUTHORIZED,
    );
    // And a member's token does not make its holder this machine's user.
    let ana = hub.member("Ana").await;
    assert!(
        Client::connect(&hub.server.url, &ana.token).await.is_err(),
        "members do not use the local listener"
    );
}

#[tokio::test]
async fn a_local_listener_open_to_the_network_gives_no_hub_rights() {
    let config = HubConfig {
        enabled: true,
        listen: "127.0.0.1:0".into(),
        ..HubConfig::default()
    };
    let server = start_with(move |s| {
        s.with_loopback_only(false)
            .with_node_config(node_config())
            .with_hub(config)
            .unwrap()
    })
    .await;
    let client = local(&server).await;
    for method in [
        OrgCreate::NAME,
        OrgInfoMethod::NAME,
        HubJoin::NAME,
        "chat.list",
        "chat.login.list",
    ] {
        refused(
            client.call_raw(method, serde_json::json!({})).await,
            code::METHOD_NOT_FOUND,
        );
    }
}

#[tokio::test]
async fn other_sites_and_host_names_are_refused() {
    let hub = hub().await;
    for origin in [
        "",
        "null",
        "https://evil.example",
        "http://127.0.0.1",
        "http://localhost:7422",
    ] {
        let error = hub.page_from(origin).await.err().expect(origin);
        assert!(error.contains("403"), "{origin}: {error}");
    }
    let addr = hub.public.trim_start_matches("http://");
    let status = |host: String| async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply[9..12].to_owned()
    };
    assert_eq!(status(addr.to_owned()).await, "200");
    assert_eq!(status("evil.example".into()).await, "403");
    assert_eq!(status("127.0.0.1:1".into()).await, "403");
}

/// Reads until the socket closes; returns the close code, if it gave one.
async fn close_code(socket: &mut Duplex) -> Option<u16> {
    close_frame(socket).await.map(|(code, _)| code)
}

async fn close_frame(socket: &mut Duplex) -> Option<(u16, String)> {
    use futures_util::StreamExt;
    let read = async {
        loop {
            match socket.stream.next().await {
                Some(Wire::Close(frame)) => return frame,
                None => return None,
                Some(_) => {}
            }
        }
    };
    tokio::time::timeout(WAIT, read)
        .await
        .expect("the hub closes the socket")
}

#[tokio::test]
async fn removing_a_member_closes_their_open_sockets() {
    let hub = hub().await;
    let bea = hub.member("Bea").await;
    let bea_client = hub.signed_in(&bea.token).await;
    let ana = hub.machine("Ana").await;
    let machine = ana.machine.as_ref().unwrap();

    let mut page = hub.page().await;
    auth(&mut page, &ana.token).await.unwrap();
    let mut tls = hub.machine_socket().await;
    auth(&mut tls, &ana.token).await.unwrap();
    let mut link = hub.authed_machine_socket(&machine.token).await;
    call_on::<LinkOpen>(&mut link, link_state(&hub, Sharing::Org).await)
        .await
        .unwrap();
    // Not yet told what it is for.
    let mut fresh = hub.authed_machine_socket(&machine.token).await;

    hub.remove(&ana.member.id).await;
    assert_eq!(close_code(&mut page).await, Some(1008));
    assert_eq!(close_code(&mut tls).await, Some(1008));
    close_code(&mut link).await;
    close_code(&mut fresh).await;

    for token in [&ana.token, &machine.token] {
        refused(
            auth(&mut hub.machine_socket().await, token).await,
            code::UNAUTHORIZED,
        );
    }
    refused(
        auth(&mut hub.page().await, &ana.token).await,
        code::UNAUTHORIZED,
    );
    assert!(hub.local.call::<MachineList>(()).await.unwrap().is_empty());
    // Nobody else noticed.
    assert!(!bea_client.is_closed());
    bea_client.call::<MemberList>(()).await.unwrap();
}

/// macOS drops what a reset connection had not read yet. Linux does not, but
/// there too the sender sees the reset: its next messages fail.
#[tokio::test]
async fn a_removed_member_who_keeps_sending_still_reads_why_it_ended() {
    use futures_util::SinkExt;
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let mut page = hub.page().await;
    auth(&mut page, &ana.token).await.unwrap();
    let mut tls = hub.machine_socket().await;
    auth(&mut tls, &ana.token).await.unwrap();
    let request = Request::new(7, MemberList::NAME, serde_json::Value::Null);
    let request = serde_json::to_string(&request).unwrap();

    hub.remove(&ana.member.id).await;
    for _ in 0..50 {
        for socket in [&mut page, &mut tls] {
            let sent = socket.sink.send(Wire::Text(request.clone())).await;
            sent.expect("the connection is not reset");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for socket in [&mut page, &mut tls] {
        let reason = (1008, "access removed".to_owned());
        assert_eq!(close_frame(socket).await, Some(reason));
    }
}

#[tokio::test]
async fn a_removed_member_cannot_hold_the_connection() {
    use futures_util::SinkExt;
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let mut page = hub.page().await;
    auth(&mut page, &ana.token).await.unwrap();
    hub.remove(&ana.member.id).await;
    // Never reads, so never answers the close frame.
    let sending = async {
        while page.sink.send(Wire::Text("{}".into())).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(4), sending).await;
    ended.expect("the hub drops the socket");
}

#[tokio::test]
async fn what_a_removed_member_still_sends_is_not_done() {
    use futures_util::SinkExt;
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let role = MemberRoleParams {
        member: ana.member.id.clone(),
        role: Role::Admin,
    };
    hub.local.call::<MemberSetRole>(role).await.unwrap();
    let repos = tempfile::tempdir().unwrap();
    let open = |name: &str| {
        let path = repos.path().join(name);
        std::fs::create_dir(&path).unwrap();
        common::git(&path, &["init", "-q"]);
        let params = serde_json::json!({ "path": path });
        serde_json::to_string(&Request::new(8, ProjectOpen::NAME, params)).unwrap()
    };
    let mut page = hub.page().await;
    auth(&mut page, &ana.token).await.unwrap();
    let count = async || hub.local.call::<ProjectList>(()).await.unwrap().len();
    // An admin may do this.
    page.sink.send(Wire::Text(open("before"))).await.unwrap();
    until("the project is open", async || {
        (count().await == 1).then_some(())
    })
    .await;

    hub.remove(&ana.member.id).await;
    page.sink.send(Wire::Text(open("after"))).await.unwrap();
    assert_eq!(close_code(&mut page).await, Some(1008));
    assert_eq!(count().await, 1);
}

#[tokio::test]
async fn a_refused_client_that_keeps_sending_still_reads_why() {
    use futures_util::{SinkExt, StreamExt};
    let hub = hub().await;
    let mut socket = hub.machine_socket().await;
    let wrong = serde_json::json!({ "token": "0".repeat(64) });
    let request = serde_json::to_string(&Request::new(1, Auth::NAME, wrong)).unwrap();
    for _ in 0..50 {
        let sent = socket.sink.send(Wire::Text(request.clone())).await;
        sent.expect("the connection is not reset");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let answer = tokio::time::timeout(WAIT, socket.stream.next()).await;
    assert!(matches!(answer.unwrap(), Some(Wire::Text(_))));
    let reason = (1008, "unauthorized".to_owned());
    assert_eq!(close_frame(&mut socket).await, Some(reason));
}

#[tokio::test]
async fn a_new_role_needs_a_new_connection() {
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let role = |role| MemberRoleParams {
        member: ana.member.id.clone(),
        role,
    };
    let client = hub.signed_in(&ana.token).await;
    hub.local
        .call::<MemberSetRole>(role(Role::Admin))
        .await
        .unwrap();
    tokio::time::timeout(WAIT, client.closed()).await.unwrap();
    let admin = hub.signed_in(&ana.token).await;
    admin.call::<InviteList>(()).await.unwrap();
    hub.local
        .call::<MemberSetRole>(role(Role::Member))
        .await
        .unwrap();
    tokio::time::timeout(WAIT, admin.closed()).await.unwrap();
    let client = hub.signed_in(&ana.token).await;
    refused(client.call::<InviteList>(()).await, code::FORBIDDEN);
}

#[tokio::test]
async fn removing_a_machine_drops_its_link_and_what_it_relays() {
    let hub = hub().await;
    let slow = replay(Duration::from_millis(300));
    let (_mac, mac) = joined("mac", slow, &hub.first.code, "Olga").await;
    let invite = hub.invite().await;
    let (_pc, pc) = joined("pc", None, &invite.code, "Ana").await;
    share(&mac, Sharing::Org).await;
    sees(&pc, "mac").await;
    let repo = app_repo();
    let job = pc
        .call::<BuildStart>(build_on(repo.path(), "mac"))
        .await
        .unwrap();
    // The one that is building through the hub.
    hub.local
        .call::<MachineRemove>(MachineParams {
            machine: "pc".into(),
        })
        .await
        .unwrap();
    assert_eq!(finished(&pc, &job.id).await.info.status, JobStatus::Failed);
    until("the machine to notice", || async {
        let info = pc.call::<OrgInfoMethod>(()).await.unwrap();
        let offline = info.machine.unwrap().offline?;
        offline.contains("no longer accepts").then_some(())
    })
    .await;
    assert!(pc.call::<NodeList>(()).await.unwrap().paired.is_empty());
    // Leaving still works, and so does joining again.
    pc.call::<HubLeave>(()).await.unwrap();
    let info = pc.call::<OrgInfoMethod>(()).await.unwrap();
    assert_eq!(info.hub, HubRole::None);
}

async fn link_state(hub: &Hub, sharing: Sharing) -> LinkState {
    LinkState {
        info: hub.local.call::<NodeInfoMethod>(()).await.unwrap(),
        sharing,
        allowed: Vec::new(),
    }
}

/// The next request the hub makes on a link.
async fn hub_asks(link: &mut Duplex) -> Request {
    loop {
        let message = tokio::time::timeout(WAIT, link.next_message()).await;
        if let Some(Wire::Text(text)) = message.expect("the hub asks")
            && let Ok(request) = serde_json::from_str::<Request>(&text)
        {
            return request;
        }
    }
}

#[tokio::test]
async fn a_relay_ticket_works_once_and_for_its_machine_only() {
    let hub = hub().await;
    let target = hub.machine("Ana").await.machine.unwrap();
    let caller = hub.machine("Bea").await.machine.unwrap();
    let mut link = hub.authed_machine_socket(&target.token).await;
    let state = link_state(&hub, Sharing::Org).await;
    call_on::<LinkOpen>(&mut link, state).await.unwrap();

    let mut open = hub.authed_machine_socket(&caller.token).await;
    let wanted = MachineParams {
        machine: target.id.clone(),
    };
    let request = Request::new(5, RelayOpen::NAME, wanted.clone());
    let text = serde_json::to_string(&request).unwrap();
    open.send_text(text.clone()).await.unwrap();
    let accept = hub_asks(&mut link).await;
    assert_eq!(accept.method, RelayAccept::NAME);
    let ticket: RelayAcceptParams = serde_json::from_value(accept.params).unwrap();
    assert_eq!(ticket.caller, caller.id);
    assert_eq!(ticket.member.name, "Bea");
    let yes = serde_json::to_string(&Response::ok(accept.id, ())).unwrap();
    link.send_text(yes).await.unwrap();

    let join = |ticket: &str| RelayJoinParams {
        ticket: ticket.into(),
    };
    let mut back = hub.authed_machine_socket(&target.token).await;
    call_on::<RelayJoin>(&mut back, join(&ticket.ticket))
        .await
        .unwrap();
    let Some(Wire::Text(reply)) = open.next_message().await else {
        panic!("relay.open is answered");
    };
    let reply: Response = serde_json::from_str(&reply).unwrap();
    reply.into_result::<()>().unwrap();
    // Spliced, both ways.
    open.send_text("to the mac".into()).await.unwrap();
    assert_eq!(
        back.next_message().await,
        Some(Wire::Text("to the mac".into()))
    );
    back.sink_send(vec![1, 2]).await;
    assert_eq!(open.next_message().await, Some(Wire::Binary(vec![1, 2])));

    // Replayed, by the same machine.
    let mut again = hub.authed_machine_socket(&target.token).await;
    refused(
        call_on::<RelayJoin>(&mut again, join(&ticket.ticket)).await,
        code::UNAUTHORIZED,
    );

    // Stolen, by another one.
    let mut open = hub.authed_machine_socket(&caller.token).await;
    open.send_text(text).await.unwrap();
    let accept = hub_asks(&mut link).await;
    let ticket: RelayAcceptParams = serde_json::from_value(accept.params).unwrap();
    let mut thief = hub.authed_machine_socket(&caller.token).await;
    refused(
        call_on::<RelayJoin>(&mut thief, join(&ticket.ticket)).await,
        code::UNAUTHORIZED,
    );
}

trait SinkSend {
    async fn sink_send(&mut self, bytes: Vec<u8>);
}

impl SinkSend for Duplex {
    async fn sink_send(&mut self, bytes: Vec<u8>) {
        use futures_util::SinkExt;
        self.sink.send(Wire::Binary(bytes)).await.unwrap();
    }
}

#[tokio::test]
async fn the_hub_refuses_a_private_machine_without_asking_it() {
    let hub = hub().await;
    let target = hub.machine("Ana").await.machine.unwrap();
    let caller = hub.machine("Bea").await.machine.unwrap();
    let mut link = hub.authed_machine_socket(&target.token).await;
    let state = link_state(&hub, Sharing::Private).await;
    call_on::<LinkOpen>(&mut link, state).await.unwrap();
    let mut open = hub.authed_machine_socket(&caller.token).await;
    let wanted = MachineParams {
        machine: target.id.clone(),
    };
    refused(
        call_on::<RelayOpen>(&mut open, wanted).await,
        code::FORBIDDEN,
    );
    let asked = tokio::time::timeout(Duration::from_millis(300), async {
        hub_asks(&mut link).await.method
    });
    assert!(asked.await.is_err(), "the machine heard nothing");
}

#[tokio::test]
async fn two_machines_with_one_host_name_stay_apart() {
    let hub = hub().await;
    let invite = hub.invite().await;
    let (first, a) = joined("mac", replay(Duration::ZERO), &hub.first.code, "Olga").await;
    let (second, _b) = joined("mac", replay(Duration::ZERO), &invite.code, "Ana").await;
    let machines = hub.local.call::<MachineList>(()).await.unwrap();
    let mut names: Vec<_> = machines.iter().map(|m| m.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["mac", "mac-2"]);
    let id = |server: &Server| {
        Membership::load(server.home.path())
            .unwrap()
            .unwrap()
            .machine_id
    };
    assert_ne!(id(&first), id(&second));
    assert!(machines.iter().all(|m| m.info.is_some()), "both linked");
    a.call::<NodeInfoMethod>(()).await.unwrap();
}

// ------------------------------------------ Android, phones and the queue

const PHONE: &str = "R58M123ABC";

/// A hub that has an Android SDK itself.
async fn hub_with(android: Android, config: NodeConfig) -> Hub {
    found(start_hub(move |s| s.with_node_config(config).with_android(Some(android))).await).await
}

/// A machine with these emulators and phones, joined with `code`.
async fn android_box(android: Android, code: &str, person: &str) -> (Server, Client) {
    joined_with(code, person, |s| {
        s.with_name("box")
            .with_xcode(None)
            .with_android(Some(android))
    })
    .await
}

fn run_on(repo: &Path, node: Option<&str>) -> RunStartParams {
    RunStartParams {
        path: repo.join("android").to_string_lossy().into_owned(),
        node: node.map(str::to_owned),
        ..RunStartParams::default()
    }
}

fn on(node: Option<&str>, simulator: Option<&str>) -> SimParams {
    SimParams {
        node: node.map(str::to_owned),
        simulator: simulator.map(str::to_owned),
    }
}

/// A Gradle project whose build goes on until it is cancelled.
fn endless_repo() -> tempfile::TempDir {
    let repo = android_repo();
    std::fs::write(repo.path().join("android").join("REPLAY_HOLD"), "").unwrap();
    repo
}

fn job(info: &JobInfo) -> JobIdParams {
    JobIdParams {
        job_id: info.id.clone(),
    }
}

async fn running(client: &Client, info: &JobInfo) {
    job_until(client, &info.id, |j| j.log.contains("Task :app")).await;
}

async fn queued(client: &Client, info: &JobInfo, ahead: Option<u32>) {
    job_until(client, &info.id, |j| j.info.queued == ahead).await;
}

impl Hub {
    async fn open(&self, repo: &Path) {
        let path = repo.to_string_lossy().into_owned();
        self.local
            .call::<ProjectOpen>(ProjectPathParams { path })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn one_joined_machine_runs_android_on_another_and_drives_it() {
    let hub = hub().await;
    let (_box, owner) = android_box(Android::replay(), &hub.first.code, "Olga").await;
    let invite = hub.invite().await;
    let (_pc, pc) = joined("pc", None, &invite.code, "Ana").await;
    let repo = android_repo();

    // Looking for a machine asks nobody; naming one does.
    share(&owner, Sharing::Ask).await;
    sees(&pc, "box").await;
    let error = pc.call::<RunStart>(run_on(repo.path(), None)).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("box asks its owner first"), "{error}");
    let machines = owner.call::<MachineList>(()).await.unwrap();
    assert!(machines.iter().all(|m| m.requests.is_empty()));

    share(&owner, Sharing::Org).await;
    let info = until("the hub to hear of it", || async {
        pc.call::<RunStart>(run_on(repo.path(), None)).await.ok()
    })
    .await;
    assert_eq!(info.node, "box");
    let phone = info.simulator.clone().unwrap();
    assert_eq!(phone.udid, "emulator-5554");
    let ran = job_until(&pc, &info.id, |j| j.log.contains("HelloRig started")).await;
    assert!(ran.log.contains("rig: synced in"), "{}", ran.log);

    let mut frames = pc.take_frames().unwrap();
    let stream = pc
        .call::<SimStreamStart>(SimParams::default())
        .await
        .unwrap();
    assert_eq!(stream.simulator, phone);
    let frame = tokio::time::timeout(WAIT, frames.recv()).await;
    let frame = frame.expect("a frame in time").unwrap();
    let (header, image) = decode_frame(&frame).unwrap();
    assert_eq!(header.stream_id, stream.stream);
    assert!(image.starts_with(b"\x89PNG"), "not a PNG");

    let seen = pc.call::<SimSnapshot>(SimParams::default()).await.unwrap();
    assert_eq!(seen.simulator, phone);
    let tap = SimActParams {
        node: None,
        simulator: None,
        action: UiAction::Tap {
            target: UiTarget::by_ref("e2"),
        },
    };
    let acted = pc.call::<SimAct>(tap).await.unwrap();
    assert_eq!(acted.done, "tapped button \"Tapped 0 times\"");
    job_until(&pc, &info.id, |j| j.log.contains("tapped 1 times")).await;

    pc.call::<RunStop>(job(&info)).await.unwrap();
    let ended = finished(&pc, &info.id).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
    assert!(ended.log.contains("rig: stopping"), "{}", ended.log);
}

#[tokio::test]
async fn members_do_not_reach_a_phone_plugged_into_the_hub() {
    let hub = hub_with(Android::replay_with_phones(), node_config()).await;
    let repo = android_repo();
    hub.open(repo.path()).await;
    let phone_run = || RunStartParams {
        simulator: Some(PHONE.into()),
        ..run_on(repo.path(), None)
    };
    // Its own user does.
    let own = hub.local.call::<RunStart>(phone_run()).await.unwrap();
    job_until(&hub.local, &own.id, |j| j.log.contains("HelloRig started")).await;

    // Members do not, nor does the hub's owner from another device.
    let ana = hub.member("Ana").await;
    let olga = claim(&mut hub.page().await, &hub.first.code, "", None)
        .await
        .unwrap();
    assert_eq!(olga.member.id, hub.owner.id);
    for token in [ana.token, olga.token] {
        let client = hub.signed_in(&token).await;
        let sims = client.call::<SimList>(NodeParams::default()).await.unwrap();
        assert!(!sims.is_empty() && sims.iter().all(|s| !s.physical));
        for wanted in [PHONE, "r58m123abc", "Replay S21", "ZY22LOCKED"] {
            for node in [None, Some("hub")] {
                let act = SimActParams {
                    node: node.map(str::to_owned),
                    simulator: Some(wanted.into()),
                    action: UiAction::Tap {
                        target: UiTarget::by_ref("e2"),
                    },
                };
                let run = RunStartParams {
                    simulator: Some(wanted.into()),
                    ..run_on(repo.path(), node)
                };
                let on = || on(node, Some(wanted));
                for error in [
                    client.call::<SimBoot>(on()).await.err(),
                    client.call::<SimScreenshot>(on()).await.err(),
                    client.call::<SimSnapshot>(on()).await.err(),
                    client.call::<SimStreamStart>(on()).await.err(),
                    client.call::<SimAct>(act).await.err(),
                    client.call::<RunStart>(run).await.err(),
                ] {
                    let error = error.expect(wanted).to_string();
                    assert!(error.contains("share_phones"), "{error}");
                }
            }
        }
        let any_phone = RunStartParams {
            target: Some(TARGET_ANDROID_DEVICE.into()),
            ..run_on(repo.path(), None)
        };
        assert!(client.call::<RunStart>(any_phone).await.is_err());
    }
    let still = hub.local.call::<JobGet>(job(&own)).await.unwrap();
    assert_eq!(still.info.status, JobStatus::Running);
}

#[tokio::test]
async fn a_shared_phone_is_there_for_members_too() {
    let config = NodeConfig {
        share_phones: true,
        ..node_config()
    };
    let hub = hub_with(Android::replay_with_phones(), config).await;
    let ana = hub.member("Ana").await;
    let ana = hub.signed_in(&ana.token).await;
    ana.call::<SimScreenshot>(on(None, Some(PHONE)))
        .await
        .unwrap();
}

#[tokio::test]
async fn two_members_wait_in_one_machines_line() {
    let hub = hub().await;
    let (_box, owner) = android_box(Android::replay(), &hub.first.code, "Olga").await;
    share(&owner, Sharing::Org).await;
    let invite = hub.invite().await;
    let (_pc, bea) = joined("pc", None, &invite.code, "Bea").await;
    sees(&bea, "box").await;
    let ana = hub.member("Ana").await;
    let ana = hub.signed_in(&ana.token).await;
    let (endless, quick) = (endless_repo(), android_repo());
    hub.open(endless.path()).await;
    hub.open(quick.path()).await;

    // Ana from the hub, Bea from her own machine, Olga on the box itself.
    let first = ana.call::<RunStart>(run_on(endless.path(), Some("box")));
    let first = first.await.unwrap();
    running(&ana, &first).await;
    let second = bea.call::<RunStart>(run_on(quick.path(), None));
    let second = second.await.unwrap();
    queued(&bea, &second, Some(1)).await;
    let third = owner.call::<RunStart>(run_on(quick.path(), None));
    let third = third.await.unwrap();
    queued(&owner, &third, Some(2)).await;

    // Bea gives up while waiting: the one behind her moves.
    bea.call::<RunStop>(job(&second)).await.unwrap();
    let gone = finished(&bea, &second.id).await;
    assert_eq!(gone.info.status, JobStatus::Cancelled);
    assert!(!gone.log.contains("Task :app"), "{}", gone.log);
    queued(&owner, &third, Some(1)).await;
    ana.call::<RunStop>(job(&first)).await.unwrap();
    job_until(&owner, &third.id, |j| j.log.contains("HelloRig started")).await;
}

#[tokio::test]
async fn removing_a_member_cancels_what_they_build_and_what_waits() {
    let config = NodeConfig {
        queue_places: 1,
        ..node_config()
    };
    let hub = hub_with(Android::replay(), config).await;
    let invite = hub.invite().await;
    let (_box, bea) = android_box(Android::replay(), &invite.code, "Bea").await;
    share(&bea, Sharing::Org).await;
    let ana_id = hub.member("Ana").await;
    let ana = hub.signed_in(&ana_id.token).await;
    let repos = [(); 3].map(|()| endless_repo());
    for repo in &repos {
        hub.open(repo.path()).await;
    }
    let run = |repo: usize, node| ana.call::<RunStart>(run_on(repos[repo].path(), Some(node)));

    let here = run(0, "hub").await.unwrap();
    running(&hub.local, &here).await;
    let waiting = run(1, "hub").await.unwrap();
    queued(&hub.local, &waiting, Some(1)).await;
    // Members are limited on the hub as machines are elsewhere.
    let refused = run(2, "hub").await.unwrap();
    let refused = finished(&ana, &refused.id).await;
    assert_eq!(refused.info.status, JobStatus::Failed);
    assert!(refused.log.contains("queue_places"), "{}", refused.log);
    let there = until("the box to be shared", || async {
        run(0, "box").await.ok()
    })
    .await;
    running(&hub.local, &there).await;
    let own = hub
        .local
        .call::<RunStart>(run_on(repos[2].path(), Some("hub")))
        .await
        .unwrap();
    queued(&hub.local, &own, Some(2)).await;

    // Her jobs go on without her connection, but not without her.
    drop(ana);
    hub.remove(&ana_id.member.id).await;
    for info in [&here, &waiting, &there] {
        let ended = finished(&hub.local, &info.id).await;
        assert_eq!(ended.info.status, JobStatus::Cancelled, "{}", ended.log);
    }
    // Nobody else's.
    running(&hub.local, &own).await;
}

#[tokio::test]
async fn a_job_is_stopped_by_its_starter_its_machines_owner_or_an_admin() {
    let hub = hub_with(Android::replay(), node_config()).await;
    let ana = hub.member("Ana").await;
    let bea = hub.member("Bea").await;
    let (ana, bea_client) = (
        hub.signed_in(&ana.token).await,
        hub.signed_in(&bea.token).await,
    );
    let repo = endless_repo();
    hub.open(repo.path()).await;
    let start = |node| ana.call::<RunStart>(run_on(repo.path(), Some(node)));

    let info = start("hub").await.unwrap();
    refused(
        bea_client.call::<RunStop>(job(&info)).await,
        code::FORBIDDEN,
    );
    refused(
        bea_client.call::<BuildCancel>(job(&info)).await,
        code::FORBIDDEN,
    );
    // Nor by running the same project herself.
    let hers = bea_client.call::<RunStart>(run_on(repo.path(), Some("hub")));
    let hers = hers.await.unwrap();
    queued(&bea_client, &hers, Some(1)).await;
    let still = ana.call::<JobGet>(job(&info)).await.unwrap();
    assert_eq!(still.info.status, JobStatus::Running);
    ana.call::<RunStop>(job(&info)).await.unwrap();
    finished(&ana, &info.id).await;

    // An admin may stop hers.
    let role = MemberRoleParams {
        member: bea.member.id.clone(),
        role: Role::Admin,
    };
    let info = start("hub").await.unwrap();
    hub.local.call::<MemberSetRole>(role.clone()).await.unwrap();
    let admin = hub.signed_in(&bea.token).await;
    admin.call::<RunStop>(job(&info)).await.unwrap();
    let ended = finished(&ana, &info.id).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);

    // Bea as a plain member again, with a machine of her own.
    let role = MemberRoleParams {
        role: Role::Member,
        ..role
    };
    hub.local.call::<MemberSetRole>(role).await.unwrap();
    let bea = hub.signed_in(&bea.token).await;
    let device = InviteCreateParams {
        device: true,
        ..InviteCreateParams::default()
    };
    let device = bea.call::<InviteCreate>(device).await.unwrap();
    let (_box, owner) = android_box(Android::replay(), &device.code, "").await;
    share(&owner, Sharing::Org).await;
    let info = until("the box to be shared", || async { start("box").await.ok() }).await;
    bea.call::<BuildCancel>(job(&info)).await.unwrap();
    let ended = finished(&ana, &info.id).await;
    assert_eq!(ended.info.status, JobStatus::Cancelled);
}

// ----------------------------------------------------- before a token

/// Sends `text` first; whether the hub let the caller in.
async fn answered(mut socket: Duplex, text: String) -> bool {
    if socket.send_text(text).await.is_err() {
        return false;
    }
    let reply = tokio::time::timeout(WAIT, socket.next_message()).await;
    let Some(Wire::Text(reply)) = reply.expect("the hub answers or closes") else {
        return false;
    };
    let reply: Response = serde_json::from_str(&reply).unwrap();
    reply.into_result::<AuthResult>().is_ok()
}

#[tokio::test]
async fn strangers_send_little_and_members_send_more() {
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let padded = |bytes: usize| {
        let params = serde_json::json!({ "token": ana.token, "pad": "x".repeat(bytes) });
        serde_json::to_string(&Request::new(1, Auth::NAME, params)).unwrap()
    };
    // The token is right, so only the size is refused.
    assert!(answered(hub.machine_socket().await, padded(1000)).await);
    assert!(answered(hub.page().await, padded(1000)).await);
    assert!(!answered(hub.machine_socket().await, padded(80 * 1024)).await);
    assert!(!answered(hub.page().await, padded(80 * 1024)).await);

    // Once signed in, a message as large as a big project's file list.
    let mut client = Client::over(hub.machine_socket().await, false);
    client.authenticate(&ana.token).await.unwrap();
    let long = JobIdParams {
        job_id: "x".repeat(5 << 20),
    };
    refused(client.call::<JobGet>(long).await, code::NOT_FOUND);
}

#[tokio::test]
async fn one_address_cannot_take_every_place_at_the_door() {
    let hub = hub().await;
    let ana = hub.member("Ana").await;
    let from = |ip: &'static str| hub.page_with(&hub.public, Some(ip));
    let mut held = Vec::new();
    for _ in 0..16 {
        held.push(from("203.0.113.1").await.unwrap());
    }
    let error = from("203.0.113.1").await.err().unwrap();
    assert!(error.contains("429"), "{error}");
    // Others are let in, and so is that address once one of its own is.
    from("203.0.113.2").await.unwrap();
    auth(&mut held[0], &ana.token).await.unwrap();
    let freed = until("a place to be free", || async {
        from("203.0.113.1").await.ok()
    });
    freed.await;

    // The TLS listener counts from the first byte.
    let code = InviteCode::parse(&hub.first.code).unwrap();
    let mut silent = Vec::new();
    for _ in 0..16 {
        silent.push(tokio::net::TcpStream::connect(&code.addr).await.unwrap());
    }
    let mut extra = tokio::net::TcpStream::connect(&code.addr).await.unwrap();
    let mut byte = [0; 1];
    let read = tokio::io::AsyncReadExt::read(&mut extra, &mut byte);
    let closed = tokio::time::timeout(Duration::from_secs(5), read).await;
    assert!(matches!(closed, Ok(Ok(0) | Err(_))), "{closed:?}");
    drop(silent);
    until("the places to be free again", || async {
        let (host, port) = split_addr(&code.addr).unwrap();
        let pin = std::sync::Arc::new(Pin::Exact(code.fingerprint.clone()));
        dial_node(&host, port, pin).await.ok()
    })
    .await;
}
