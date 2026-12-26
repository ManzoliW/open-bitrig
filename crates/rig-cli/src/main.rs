//! `rig`: command-line client for the local `rigd`.
//!
//! Every action in the desktop app is also available here (PRD FR11).

use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use rig_core::client::{Client, ClientError, local_url};
use rig_core::{Config, auth, config};
use rig_proto::methods::NodeInfoMethod;

mod agent;
mod audit;
mod backup;
mod build;
mod hub;
mod new;
mod node;
mod org;
mod project;
mod run;
mod screen;
mod service;
mod skills;

/// Code on any OS, build Apple apps on a paired Mac.
#[derive(Debug, Parser)]
#[command(name = "rig", version, propagate_version = true)]
struct Cli {
    /// Config file to use instead of ~/.rig/config.toml.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show whether the local rigd is running and which nodes it knows.
    Status,
    /// On a machine to build on (a Mac, or one with an Android SDK): print a
    /// one-time pairing code.
    Pair,
    /// Manage paired machines.
    #[command(subcommand)]
    Node(NodeCommand),
    /// Create or show the organization of a hub.
    #[command(subcommand)]
    Org(org::OrgCommand),
    /// Print a code that lets someone into the organization (admins).
    #[command(args_conflicts_with_subcommands = true)]
    Invite(org::InviteArgs),
    /// Add this machine to the organization that an invite code names.
    Join(org::JoinArgs),
    /// Take this machine out of its organization.
    Leave,
    /// Manage the organization's members.
    #[command(subcommand)]
    Member(org::MemberCommand),
    /// Manage the organization's machines, and who may use this one.
    #[command(subcommand)]
    Machine(org::MachineCommand),
    /// Open and inspect projects.
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Open the rig web UI in your browser, signed in to the local rigd.
    Ui {
        /// Print the address instead of opening a browser. It holds the
        /// local token: treat it like a password.
        #[arg(long)]
        print: bool,
    },
    /// Build a scheme on a build node.
    Build(BuildArgs),
    /// Check an app project for problems that commonly get it refused at
    /// upload or rejected in review. Reads files only: no store account,
    /// Xcode or Gradle needed. Exits with 0 when there are no errors, 1 when
    /// there are, and 2 when the audit could not run.
    Audit {
        /// The project's folder (iOS, Android or both).
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Print JSON instead.
        #[arg(long)]
        json: bool,
        /// Exit with 1 for warnings too.
        #[arg(long)]
        strict: bool,
    },
    /// Build, install and launch the app on an iOS simulator or an Android
    /// emulator, here or on a paired machine, and stream its output. Ctrl-C
    /// stops the app.
    Run(RunArgs),
    /// Save a PNG screenshot of a running simulator or Android device.
    Shot {
        /// Output file.
        #[arg(short, long, default_value = "shot.png")]
        output: PathBuf,
        /// Simulator or Android device: name or id [default: the one the
        /// running run uses, else the booted one].
        #[arg(long, conflicts_with = "display")]
        simulator: Option<String>,
        /// For an emulated iPhone Duo run (`rig run --duo`): `cover` (folded)
        /// or `inner` (unfolded) [default: cover].
        #[arg(long, value_parser = ["cover", "inner"])]
        display: Option<String>,
        /// Machine, this one's name included [default: the run's, else the
        /// only one that has it].
        #[arg(long)]
        node: Option<String>,
    },
    /// Print the running app's screen as accessibility elements, each with
    /// a ref (`e4`) that `rig tap` and `rig fill` take. On iOS the app must
    /// have been started by `rig run`; on Android it is whatever is in front.
    Snapshot {
        #[command(flatten)]
        which: screen::Which,
        /// Print JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Tap an element of the running app: a ref from `rig snapshot`, text
    /// it shows, `--id` or `--at X,Y`.
    Tap {
        #[command(flatten)]
        target: screen::Target,
        #[command(flatten)]
        which: screen::Which,
    },
    /// Replace a text field's text, as typing over it would (Android: one
    /// line of ASCII).
    Fill {
        #[command(flatten)]
        target: screen::Target,
        /// The new text.
        #[arg(long, short)]
        text: String,
        #[command(flatten)]
        which: screen::Which,
    },
    /// Type into the field that has the keyboard focus (Android: one line
    /// of ASCII).
    Type {
        text: String,
        #[command(flatten)]
        which: screen::Which,
    },
    /// Press a key in the focused field: return, delete, tab, space, or
    /// escape (hides the keyboard); on Android also back.
    Press {
        key: String,
        #[command(flatten)]
        which: screen::Which,
    },
    /// Scroll most of a page, in an element's scroll view or the largest
    /// one on screen.
    Scroll {
        #[arg(value_parser = ["up", "down", "left", "right"])]
        direction: String,
        /// An element in the scroll view: a ref or text, as for `rig tap`.
        #[arg(long = "in", value_name = "ELEMENT")]
        within: Option<String>,
        #[command(flatten)]
        which: screen::Which,
    },
    /// Wait until the running app shows some text (or, with --gone, no
    /// longer does).
    Wait {
        text: String,
        #[arg(long)]
        gone: bool,
        /// Seconds, at most 120.
        #[arg(long, default_value_t = 10.0)]
        timeout: f64,
        #[command(flatten)]
        which: screen::Which,
    },
    /// List or boot iOS simulators and Android emulators and
    /// devices (here).
    #[command(subcommand)]
    Sim(SimCommand),
    /// Stop a run, or cancel a build.
    Stop {
        /// Job id [default: the newest build or run still going].
        job: Option<String>,
    },
    /// Print a build's or a run's log.
    Logs {
        /// Job id [default: the newest job].
        job: Option<String>,
        /// Keep printing until the job ends.
        #[arg(short, long)]
        follow: bool,
    },
    /// Run coding agents in their own git worktrees.
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Start rigd at login.
    #[command(subcommand)]
    Service(service::ServiceCommand),
    /// Run this Linux server as your organization's hub: a system service
    /// with a user of its own.
    #[command(subcommand)]
    Hub(hub::HubCommand),
    /// Back up the rig home: settings, pairing, tokens, chats and members.
    ///
    /// Safe while rigd runs. Left out: agents' worktrees, synced copies of
    /// projects, and logs. The file holds this machine's keys and tokens:
    /// keep it as safe as a password. On a hub: `rig hub backup`.
    Backup {
        /// The file to write, or `-` for standard output [default:
        /// rig-backup-<time>.tar.zst in this folder].
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Put a backup back into the rig home, while rigd is stopped.
    ///
    /// Checks the whole file first. What it replaces moves to a
    /// `before-restore-<time>` folder in the rig home. On a hub:
    /// `rig hub restore`.
    Restore {
        /// A file made by `rig backup`, or `-` for standard input.
        file: PathBuf,
    },
    /// Run the MCP server on stdio, for coding agents.
    Mcp,
    /// Create a minimal app that builds and runs with rig.
    New {
        /// The app's name, as people see it: spaces and accents are fine.
        name: String,
        /// The project's folder, new or empty [default: named after the app].
        path: Option<PathBuf>,
        #[arg(short, long, value_enum, default_value = "ios")]
        template: new::Template,
        /// Bundle ID or application ID, such as com.you.app [default: a
        /// com.example placeholder].
        #[arg(long)]
        id: Option<String>,
    },
    /// Task guides (skills) that teach coding agents to work with rig.
    #[command(subcommand)]
    Skills(SkillsCommand),
    /// Push a project's files to a paired node (only what changed).
    Sync {
        /// Any folder inside the project's git repository.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Node to sync to [default: the only paired node].
        #[arg(long)]
        node: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum SkillsCommand {
    /// List the skills that come with rig.
    List,
    /// Install or update skills where coding agents find them. Files you
    /// changed are kept.
    Install {
        /// Skills to install [default: all].
        names: Vec<String>,
        /// For this project (its git checkout, else this folder): the default.
        #[arg(long, conflicts_with = "user")]
        project: bool,
        /// For all your projects.
        #[arg(long)]
        user: bool,
        /// Only for this agent [default: all of them].
        #[arg(long, value_enum)]
        agent: Vec<skills::Agent>,
        /// Replace files you changed too.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
enum NodeCommand {
    /// Pair with a Mac using the code printed by `rig pair`.
    Add {
        /// Host name, IP address, or a name from `rig node list`.
        host: String,
        /// One-time pairing code.
        code: org::Secret,
        /// Port of the Mac's node listener [default: 7421].
        #[arg(long)]
        port: Option<u16>,
    },
    /// List paired and discovered nodes.
    List,
    /// Forget a paired node.
    Remove {
        /// Node name or host.
        node: String,
    },
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// Add a git repository to the project list and, when a node is
    /// paired, list the folder's Xcode schemes.
    Open {
        /// Any folder inside the repository.
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// List the Xcode schemes of the project in a folder.
    Schemes {
        /// Folder holding the .xcodeproj, .xcworkspace or Package.swift.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Machine to ask [default: the only one that can].
        #[arg(long)]
        node: Option<String>,
    },
    /// List open projects.
    List,
    /// Remove a project from the list; its worktrees are kept.
    Close {
        /// The project's folder.
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Debug, clap::Args)]
struct BuildArgs {
    /// Folder holding the .xcodeproj, .xcworkspace or Package.swift.
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Scheme to build [default: the only one, or the one named like the
    /// project].
    #[arg(short, long)]
    scheme: Option<String>,
    /// `ios` (any iOS simulator), `macos`, or an xcodebuild -destination
    /// value [default: an iOS simulator if installed, else the Mac].
    #[arg(short, long)]
    destination: Option<String>,
    /// Build configuration [default: Debug].
    #[arg(short = 'c', long)]
    configuration: Option<String>,
    /// Machine to build on [default: the only one that can].
    #[arg(long)]
    node: Option<String>,
}

#[derive(Debug, clap::Args)]
struct RunArgs {
    /// Folder holding the .xcodeproj or .xcworkspace, or the Android
    /// project's gradlew.
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Scheme to build [default: the only one, or the one named like the
    /// project]; for Android, the Gradle module [default: the app's].
    #[arg(short, long)]
    scheme: Option<String>,
    /// Build configuration [default: Debug].
    #[arg(short = 'c', long)]
    configuration: Option<String>,
    /// Simulator or Android device: name or id [default: a booted iPhone,
    /// else the newest iPhone; for Android, a booted emulator].
    #[arg(short = 'd', long, visible_alias = "destination")]
    simulator: Option<String>,
    /// What to run on [default: what -d names; else what the folder holds;
    /// else ios-sim when a Mac can run it; else android-emu].
    #[arg(short, long, value_parser = rig_proto::methods::TARGETS)]
    target: Option<String>,
    /// Emulate Apple's foldable iPhone Duo (layout only): run on two iOS
    /// simulators at once, a small iPhone for its cover display and an iPad
    /// mini for its inner display. The Mac picks them, or creates them.
    #[arg(long, conflicts_with = "simulator")]
    duo: bool,
    /// Machine to run on [default: the only one that can].
    #[arg(long)]
    node: Option<String>,
    /// Return once the app is launching and leave it running (for scripts
    /// and agents).
    #[arg(long)]
    detach: bool,
}

#[derive(Debug, Subcommand)]
enum SimCommand {
    /// List the iOS simulators and Android emulators and devices.
    List {
        #[arg(long)]
        node: Option<String>,
        /// Only `ios` or only `android` [default: both].
        #[arg(long, value_parser = [rig_proto::methods::PLATFORM_IOS, rig_proto::methods::PLATFORM_ANDROID])]
        platform: Option<String>,
    },
    /// Boot a simulator and wait until it is ready.
    Boot {
        /// Name or UDID [default: the one `rig run` would use].
        simulator: Option<String>,
        #[arg(long)]
        node: Option<String>,
    },
}

impl BuildArgs {
    fn options(&self) -> rig_proto::methods::BuildOptions {
        rig_proto::methods::BuildOptions {
            scheme: self.scheme.clone(),
            destination: self.destination.clone(),
            configuration: self.configuration.clone(),
        }
    }
}

#[derive(Debug, Subcommand)]
enum AgentCommand {
    /// Start an agent in a new git worktree.
    New {
        /// Command to run, such as `claude` or `codex`.
        #[arg(long)]
        cmd: String,
        /// Branch for the worktree: created if missing [default: rig/<cmd>-<id>].
        #[arg(long)]
        branch: Option<String>,
        /// Commit a new branch starts from [default: HEAD].
        #[arg(long)]
        base: Option<String>,
        /// Any folder in the git repository to work on.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// Attach this terminal right away.
        #[arg(short, long)]
        attach: bool,
        /// Arguments for the command, after `--`.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// List agent sessions.
    List,
    /// Attach this terminal to an agent session.
    Attach {
        /// Session id.
        id: String,
    },
    /// Stop an agent session.
    Stop {
        /// Session id.
        id: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = match &cli.config {
        Some(path) => Config::load_from(path),
        None => Config::load(),
    }
    .context("loading config");
    let config = match config {
        // Its 1 means that the project has errors.
        Err(e) if matches!(cli.command, Command::Audit { .. }) => {
            std::process::exit(audit::exit_code(Err(e), false))
        }
        config => config?,
    };
    rig_core::logging::init(&config.log.level);
    tracing::debug!(?cli.command, "parsed command");

    match cli.command {
        Command::Status => status(&config).await,
        Command::Agent(command) => {
            let client = connect_local(&config).await?;
            let result = match command {
                AgentCommand::New {
                    cmd,
                    branch,
                    base,
                    repo,
                    attach,
                    args,
                } => {
                    let options = agent::NewOptions {
                        cmd,
                        args,
                        repo: &repo,
                        branch,
                        base,
                        attach,
                    };
                    agent::new(&client, options).await
                }
                AgentCommand::List => agent::list(&client).await,
                AgentCommand::Attach { id } => agent::attach(&client, &id).await,
                AgentCommand::Stop { id } => agent::stop(&client, &id).await,
            };
            client.close().await;
            result
        }
        Command::Project(command) => {
            let client = connect_local(&config).await?;
            let result = match command {
                ProjectCommand::Open { path } => project::open(&client, &path).await,
                ProjectCommand::Schemes { path, node } => {
                    project::schemes(&client, &path, node).await
                }
                ProjectCommand::List => project::list(&client).await,
                ProjectCommand::Close { path } => project::close(&client, &path).await,
            };
            client.close().await;
            result
        }
        Command::Ui { print } => ui(&config, print).await,
        Command::Service(command) => service::run(command, &config, cli.config.as_deref()),
        Command::Hub(command) => hub::run(command),
        Command::Backup { output } => backup::backup(output.as_deref(), cli.config.as_deref()),
        Command::Restore { file } => backup::restore(&file, config.daemon.port),
        Command::Build(args) => {
            let client = connect_local(&config).await?;
            let result = build::build(&client, &args.path, args.node.clone(), args.options()).await;
            client.close().await;
            result
        }
        Command::Audit { path, json, strict } => {
            let result = match connect_local(&config).await {
                Ok(client) => {
                    let result = audit::audit(&client, &path, json).await;
                    client.close().await;
                    result
                }
                Err(e) => Err(e),
            };
            std::process::exit(audit::exit_code(result, strict));
        }
        Command::Run(args) => {
            let client = connect_local(&config).await?;
            let options = run::RunOptions {
                node: args.node,
                simulator: args.simulator,
                target: args.target,
                device: args
                    .duo
                    .then(|| rig_proto::presets::DEVICE_IPHONE_DUO.to_owned()),
                build: rig_proto::methods::BuildOptions {
                    scheme: args.scheme,
                    destination: None,
                    configuration: args.configuration,
                },
                detach: args.detach,
            };
            let result = run::run(&client, &args.path, options).await;
            client.close().await;
            result
        }
        Command::Shot {
            output,
            simulator,
            display,
            node,
        } => {
            let client = connect_local(&config).await?;
            let result = run::shot(&client, &output, node, simulator, display).await;
            client.close().await;
            result
        }
        Command::Snapshot { .. }
        | Command::Tap { .. }
        | Command::Fill { .. }
        | Command::Type { .. }
        | Command::Press { .. }
        | Command::Scroll { .. }
        | Command::Wait { .. } => {
            let client = connect_local(&config).await?;
            let result = match cli.command {
                Command::Snapshot { which, json } => screen::snapshot(&client, which, json).await,
                Command::Tap { target, which } => screen::tap(&client, which, target).await,
                Command::Fill {
                    target,
                    text,
                    which,
                } => screen::fill(&client, which, target, text).await,
                Command::Type { text, which } => {
                    screen::act(&client, which, rig_proto::methods::UiAction::Type { text }).await
                }
                Command::Press { key, which } => {
                    screen::act(&client, which, rig_proto::methods::UiAction::Press { key }).await
                }
                Command::Scroll {
                    direction,
                    within,
                    which,
                } => {
                    let target = screen::Target {
                        element: within,
                        ..screen::Target::default()
                    };
                    screen::scroll(&client, which, direction, target).await
                }
                Command::Wait {
                    text,
                    gone,
                    timeout,
                    which,
                } => screen::wait(&client, which, text, gone, timeout).await,
                _ => unreachable!("matched above"),
            };
            client.close().await;
            result
        }
        Command::Sim(command) => {
            let client = connect_local(&config).await?;
            let result = match command {
                SimCommand::List { node, platform } => run::sim_list(&client, node, platform).await,
                SimCommand::Boot { simulator, node } => {
                    run::sim_boot(&client, node, simulator).await
                }
            };
            client.close().await;
            result
        }
        Command::Stop { job } => {
            let client = connect_local(&config).await?;
            let result = run::stop(&client, job).await;
            client.close().await;
            result
        }
        Command::Logs { job, follow } => {
            let client = connect_local(&config).await?;
            let result = run::logs(&client, job, follow).await;
            client.close().await;
            result
        }
        Command::Pair | Command::Node(_) | Command::Sync { .. } => {
            let client = connect_local(&config).await?;
            let result = match cli.command {
                Command::Pair => node::pair(&client).await,
                Command::Node(NodeCommand::Add { host, code, port }) => {
                    node::add(&client, host, code.0, port).await
                }
                Command::Node(NodeCommand::List) => node::list(&client).await,
                Command::Node(NodeCommand::Remove { node }) => node::remove(&client, node).await,
                Command::Sync { path, node } => node::sync(&client, &path, node).await,
                _ => unreachable!("matched above"),
            };
            client.close().await;
            result
        }
        Command::Org(_)
        | Command::Invite(_)
        | Command::Join(_)
        | Command::Leave
        | Command::Member(_)
        | Command::Machine(_) => {
            let client = connect_local(&config).await?;
            let result = match cli.command {
                Command::Org(command) => org::org(&client, command).await,
                Command::Invite(args) => org::invite(&client, args).await,
                Command::Join(args) => org::join(&client, args).await,
                Command::Leave => org::leave(&client).await,
                Command::Member(command) => org::member(&client, command).await,
                Command::Machine(command) => org::machine(&client, command).await,
                _ => unreachable!("matched above"),
            };
            client.close().await;
            result
        }
        Command::New {
            name,
            path,
            template,
            id,
        } => new::new(&name, template, id.as_deref(), path),
        Command::Skills(SkillsCommand::List) => {
            skills::list();
            Ok(())
        }
        Command::Skills(SkillsCommand::Install {
            names,
            project: _,
            user,
            agent,
            force,
        }) => skills::install(skills::InstallOptions {
            names,
            user,
            agents: agent,
            force,
        }),
        Command::Mcp => {
            let cwd = std::env::current_dir().context("cannot read the working folder")?;
            // Set by a hub for the agent of a shared thread.
            let given = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
            if let (Some(url), Some(token)) = (given(auth::MCP_URL_ENV), given(auth::MCP_TOKEN_ENV))
            {
                let server = rig_mcp::RigMcp::new(url, token, cwd).keeping_runs();
                return rig_mcp::serve_stdio(server).await;
            }
            let home = config::rig_home()?;
            let token = auth::read_local_token(&home).with_context(|| {
                format!(
                    "no local token in {}; start `rigd` once to create it",
                    home.display()
                )
            })?;
            let server = rig_mcp::RigMcp::new(local_url(config.daemon.port), token, cwd);
            rig_mcp::serve_stdio(server).await
        }
    }
}

/// Connects to the local rigd with the local token.
async fn connect_local(config: &Config) -> anyhow::Result<Client> {
    let home = config::rig_home()?;
    let token = auth::read_local_token(&home).with_context(|| {
        format!(
            "no local token in {}; start `rigd` once to create it",
            home.display()
        )
    })?;
    let url = local_url(config.daemon.port);
    match Client::connect(&url, &token).await {
        Ok(client) => Ok(client),
        Err(e) if e.is_connection_refused() => bail!(
            "rigd is not running on port {}; start it with `rigd`",
            config.daemon.port
        ),
        Err(ClientError::Rpc(e)) => bail!("rigd refused the local token: {e}"),
        Err(e) => Err(e.into()),
    }
}

/// `rig ui`: the UI's address, with the local token in the fragment, which
/// browsers never send to the server.
async fn ui(config: &Config, print: bool) -> anyhow::Result<()> {
    // Fail here, not in the browser, when rigd is down or refuses the token.
    connect_local(config).await?.close().await;
    let token = auth::read_local_token(&config::rig_home()?)?;
    let url = format!("http://127.0.0.1:{}/#token={token}", config.daemon.port);
    if print {
        println!("{url}");
        return Ok(());
    }
    open_browser(&url)
        .context("cannot open a browser; run `rig ui --print` and open the address yourself")?;
    println!("Opened the rig UI in your browser.");
    Ok(())
}

fn open_browser(url: &str) -> std::io::Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        // `start` would need cmd.exe and its quoting rules.
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let status = command.arg(url).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "browser launcher failed: {status}"
        )))
    }
}

async fn status(config: &Config) -> anyhow::Result<()> {
    let client = connect_local(config).await?;
    let info = client.call::<NodeInfoMethod>(()).await?;
    let nodes = client.call::<rig_proto::methods::NodeList>(()).await?;
    client.close().await;

    println!("rigd {} is running on {}", info.version, info.name);
    println!("  address   {}", local_url(config.daemon.port));
    println!("  system    {} {}", info.os, info.arch);
    println!("  protocol  {}", info.protocol_version);
    println!("  uptime    {}", format_uptime(info.uptime_ms));
    println!("  targets   {}", targets_text(&info.targets));
    if nodes.paired.is_empty() {
        println!("  nodes     none paired (`rig pair` on the other machine, then `rig node add`)");
    }
    for node in &nodes.paired {
        let targets = match &node.link {
            rig_proto::methods::NodeLink::Connected { info } => {
                format!(", targets: {}", targets_text(&info.targets))
            }
            _ => String::new(),
        };
        println!(
            "  node      {} {}{targets}",
            node::name_text(node),
            node::link_text(&node.link)
        );
    }
    Ok(())
}

/// `ios-sim, android-emu`, or why there are none.
fn targets_text(targets: &[String]) -> String {
    if targets.is_empty() {
        "none reported (no Xcode or Android SDK, or an older rigd)".to_owned()
    } else {
        targets.join(", ")
    }
}

fn format_uptime(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn uptime_is_human_readable() {
        assert_eq!(format_uptime(5_400), "5s");
        assert_eq!(format_uptime(125_000), "2m 5s");
        assert_eq!(format_uptime(7_380_000), "2h 3m");
    }

    #[test]
    fn parses_every_fr11_command() {
        for args in [
            &["rig", "status"][..],
            &["rig", "pair"],
            &["rig", "node", "add", "mac.local", "123456"],
            &["rig", "node", "list"],
            &["rig", "org", "create", "Acme", "--owner", "Olga"],
            &["rig", "org", "show"],
            &["rig", "org", "audit"],
            &["rig", "invite"],
            &["rig", "invite", "--role", "admin", "--expires", "7d"],
            &["rig", "invite", "--device"],
            &["rig", "invite", "list"],
            &["rig", "invite", "revoke", "i-1"],
            &["rig", "join", "rig1.abc", "--name", "Ana"],
            &["rig", "join", "-"],
            &["rig", "leave"],
            &["rig", "member", "list"],
            &["rig", "member", "remove", "Ana"],
            &["rig", "member", "role", "Ana", "admin"],
            &["rig", "machine", "list"],
            &["rig", "machine", "remove", "mac"],
            &["rig", "machine", "share", "ask"],
            &["rig", "machine", "allow", "Ana", "--revoke"],
            &["rig", "node", "remove", "mac"],
            &["rig", "project", "open", "examples/HelloRig"],
            &["rig", "project", "list"],
            &["rig", "project", "close", "."],
            &["rig", "ui", "--print"],
            &["rig", "snapshot"],
            &["rig", "snapshot", "--json", "--display", "inner"],
            &["rig", "tap", "e4"],
            &["rig", "tap", "Tapped 0 times", "--simulator", "iPhone 17"],
            &["rig", "tap", "--id", "save"],
            &["rig", "tap", "--at", "120,300"],
            &["rig", "fill", "--id", "name", "--text", "Ada"],
            &["rig", "fill", "e3", "-t", ""],
            &["rig", "type", "hello"],
            &["rig", "press", "return"],
            &["rig", "scroll", "down"],
            &["rig", "scroll", "up", "--in", "e7"],
            &["rig", "wait", "Saved", "--timeout", "30"],
            &["rig", "wait", "Loading", "--gone"],
            &["rig", "build", "--scheme", "HelloRig"],
            &[
                "rig",
                "build",
                "examples/HelloRig",
                "-d",
                "macos",
                "-c",
                "Release",
                "--node",
                "mac",
            ],
            &["rig", "project", "schemes", "examples/HelloRig"],
            &["rig", "audit"],
            &["rig", "audit", "examples/HelloRig", "--json", "--strict"],
            &["rig", "run", "-s", "HelloRig", "-d", "iPhone 17"],
            &[
                "rig",
                "run",
                "examples/HelloRig",
                "--detach",
                "--simulator",
                "ABCD-1234",
            ],
            &["rig", "shot", "-o", "out.png"],
            &["rig", "run", "examples/HelloRigDuo", "--duo"],
            &["rig", "shot", "--display", "inner", "-o", "inner.png"],
            &["rig", "shot", "--simulator", "iPhone 17", "--node", "mac"],
            &["rig", "sim", "list"],
            &["rig", "sim", "list", "--platform", "android"],
            &["rig", "run", "--target", "android-emu"],
            &[
                "rig",
                "run",
                "examples/HelloRigAndroid",
                "-t",
                "android-device",
                "-d",
                "emulator-5554",
            ],
            &["rig", "sim", "boot", "iPhone 17"],
            &["rig", "logs", "--follow"],
            &["rig", "logs", "3"],
            &["rig", "stop"],
            &["rig", "stop", "3"],
            &["rig", "agent", "new", "--cmd", "claude"],
            &[
                "rig", "agent", "new", "--cmd", "codex", "-a", "--branch", "x", "--", "--yolo",
            ],
            &["rig", "agent", "list"],
            &["rig", "agent", "attach", "1"],
            &["rig", "agent", "stop", "1"],
            &["rig", "service", "install"],
            &["rig", "service", "install", "--keep-awake", "--env", "A"],
            &["rig", "service", "status"],
            &["rig", "service", "restart"],
            &["rig", "service", "uninstall"],
            &["rig", "mcp"],
            &["rig", "new", "My App"],
            &["rig", "new", "Olá", "apps/ola", "--template", "android"],
            &["rig", "new", "Hello", "-t", "ios", "--id", "com.you.hello"],
            &["rig", "skills", "list"],
            &["rig", "skills", "install"],
            &["rig", "skills", "install", "test-app-with-rig", "--project"],
            &["rig", "skills", "install", "--user", "--agent", "codex"],
            &["rig", "skills", "install", "--agent", "claude", "--force"],
            &[
                "rig",
                "node",
                "add",
                "mac.local",
                "ABCD-EFGH-IJKL-MNOP",
                "--port",
                "7421",
            ],
            &["rig", "sync"],
            &["rig", "sync", "path/to/repo", "--node", "mac"],
        ] {
            Cli::try_parse_from(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        }
    }
}
