//! Which machine does the work: this one, or a paired node.
//!
//! A machine fits when it has what the platform needs (Xcode, an Android
//! SDK), as its `node.info` targets say. When only one fits it is used;
//! when several do, the caller has to name one, and the error lists them.
//! A simulator or device named alone is looked up on every machine.
//! See docs/decisions/026-android-on-other-machines.md.

use std::path::Path;
use std::sync::Arc;

use futures_util::future::join_all;
use rig_core::client::{Client, ClientError};
use rig_proto::hub::Access;
use rig_proto::methods::{
    JobStatus, Method, NodeInfo, NodeLink, PLATFORM_ANDROID, PLATFORM_IOS, RunStartParams,
    Simulator, TARGET_ANDROID_DEVICE, TARGET_ANDROID_EMU, TARGET_IOS_SIM, TARGETS,
};
use rig_proto::rpc::{RpcError, code};

use crate::{ServerState, android, build, chat, principal, sim};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Platform::Ios => PLATFORM_IOS,
            Platform::Android => PLATFORM_ANDROID,
        }
    }

    fn apps(self) -> &'static str {
        match self {
            Platform::Ios => "iOS apps",
            Platform::Android => "Android apps",
        }
    }

    pub(crate) fn of(simulator: &Simulator) -> Self {
        if simulator.is_android() {
            Platform::Android
        } else {
            Platform::Ios
        }
    }
}

/// This machine, or a node with its link.
#[derive(Clone)]
pub(crate) struct Machine {
    /// Its name in jobs and simulators, and what `node` params call it.
    pub(crate) name: String,
    client: Option<Arc<Client>>,
}

impl Machine {
    fn here(state: &ServerState) -> Self {
        Self {
            name: state.name().to_owned(),
            client: None,
        }
    }

    /// The link to it; `None` for this machine.
    pub(crate) fn link(&self) -> Option<&Arc<Client>> {
        self.client.as_ref()
    }

    /// `simulator`, saying it is on this machine.
    pub(crate) fn tag(&self, mut simulator: Simulator) -> Simulator {
        simulator.node = Some(self.name.clone());
        simulator
    }

    fn describe(&self) -> String {
        match self.client {
            None => format!("{} (this machine)", self.name),
            Some(_) => self.name.clone(),
        }
    }
}

/// Whether a node's `rigd` is too old to know the method it was asked.
pub(crate) fn is_too_old(e: &ClientError) -> bool {
    matches!(e, ClientError::Rpc(e) if e.code == code::METHOD_NOT_FOUND)
}

/// Asks `node` with `M`, naming it in errors.
pub(crate) async fn call<M: Method>(
    node: &str,
    client: &Client,
    params: M::Params,
) -> Result<M::Result, RpcError> {
    client
        .call::<M>(params)
        .await
        .map_err(|e| RpcError::failed(explain(node, M::NAME, &e)))
}

fn explain(node: &str, method: &str, e: &ClientError) -> String {
    if is_too_old(e) {
        format!("node {node} runs an older rigd that does not know {method}; update rig on it")
    } else {
        format!("node {node}: {e}")
    }
}

// ------------------------------------------------------------ what fits

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Yes,
    /// A Mac that lists no targets: an old `rigd`, or no Xcode.
    Maybe,
    No,
}

fn fit(info: &NodeInfo, platform: Platform) -> Fit {
    let has = |target: &str| info.targets.iter().any(|t| t == target);
    let yes = match platform {
        Platform::Ios => has(TARGET_IOS_SIM),
        Platform::Android => has(TARGET_ANDROID_EMU) || has(TARGET_ANDROID_DEVICE),
    };
    if yes {
        Fit::Yes
    } else if platform == Platform::Ios && info.targets.is_empty() && info.os == "macos" {
        Fit::Maybe
    } else {
        Fit::No
    }
}

/// Why this machine cannot do `platform`, if it cannot.
fn check_here(state: &ServerState, platform: Platform) -> Result<(), RpcError> {
    match platform {
        Platform::Ios => build::xcode(state).map(drop),
        Platform::Android => android::sdk(state).map(drop),
    }
}

fn cannot(node: &str, platform: Platform) -> String {
    match platform {
        Platform::Ios => {
            format!("node {node} cannot build Apple apps: it is not a Mac with Xcode")
        }
        Platform::Android => format!(
            "node {node} has no Android SDK (or its rigd is too old): install Android Studio \
             there, or set ANDROID_HOME to the SDK's folder, then restart its rigd"
        ),
    }
}

/// Every machine that can do `platform` now, this one first.
///
/// Machines of the organization that ask their owner first are left out:
/// asking is for whoever names one.
async fn fitting(state: &ServerState, platform: Platform) -> Vec<Machine> {
    let mut sure = Vec::new();
    let mut maybe = Vec::new();
    for node in state.nodes.list() {
        let NodeLink::Connected { info } = &node.link else {
            continue;
        };
        let list = match fit(info, platform) {
            Fit::Yes => &mut sure,
            Fit::Maybe => &mut maybe,
            Fit::No => continue,
        };
        if state.nodes.access(&node.entry.name) == Access::Allowed {
            list.push(node.entry.name);
        }
    }
    let here = check_here(state, platform).is_ok();
    let names = if sure.is_empty() && !here {
        maybe
    } else {
        sure
    };
    // Each may need a connection through the hub first.
    let clients = names
        .iter()
        .map(|name| async move { state.nodes.client(Some(name)).await.ok() });
    let nodes = join_all(clients)
        .await
        .into_iter()
        .flatten()
        .map(|(name, client)| Machine {
            name,
            client: Some(client),
        });
    here.then(|| Machine::here(state))
        .into_iter()
        .chain(nodes)
        .collect()
}

/// The machine called `name`, if it can do `platform`.
async fn named(state: &ServerState, platform: Platform, name: &str) -> Result<Machine, RpcError> {
    let here =
        (name == state.name()).then(|| check_here(state, platform).map(|()| Machine::here(state)));
    if let Some(Ok(here)) = here {
        return Ok(here);
    }
    let (paired, client) = match (state.nodes.client(Some(name)).await, here) {
        (Ok(found), _) => found,
        // No node of the same name either.
        (Err(_), Some(here)) => return here,
        (Err(e), None) => return Err(e),
    };
    let fits = state.nodes.list().into_iter().any(|node| {
        node.entry.name == paired
            && matches!(&node.link, NodeLink::Connected { info } if fit(info, platform) != Fit::No)
    });
    if !fits {
        return Err(RpcError::failed(cannot(&paired, platform)));
    }
    Ok(Machine {
        name: paired,
        client: Some(client),
    })
}

/// Why no machine can do `platform`, and what to do about it.
async fn nobody(state: &ServerState, platform: Platform) -> RpcError {
    let mut reasons: Vec<String> = Vec::new();
    for node in state.nodes.list() {
        let name = &node.entry.name;
        let access = state.nodes.access(name);
        reasons.push(match &node.link {
            _ if access == Access::Refused => continue,
            NodeLink::Connected { info }
                if access == Access::Ask && fit(info, platform) != Fit::No =>
            {
                format!("{name} asks its owner first; name it (`--node {name}`) to ask")
            }
            NodeLink::Connected { .. } => cannot(name, platform),
            NodeLink::Offline { error } if node.machine.is_some() => format!("{name}: {error}"),
            _ => match state.nodes.client(Some(name)).await {
                Err(e) => e.message,
                Ok(_) => cannot(name, platform),
            },
        });
    }
    match platform {
        Platform::Ios => {
            if let Err(e) = check_here(state, platform)
                && state.xcode.is_some()
            {
                // A Mac, only without Xcode.
                reasons.insert(0, e.message);
            }
            if reasons.is_empty() {
                return state.nodes.client(None).await.err().unwrap_or_else(|| {
                    RpcError::failed("no machine with Xcode is connected; try again")
                });
            }
        }
        Platform::Android => {
            if let Err(e) = check_here(state, platform) {
                reasons.insert(0, format!("{}; or pair a machine that has one", e.message));
            }
        }
    }
    RpcError::failed(reasons.join("; "))
}

fn several(what: &str, machines: &[&Machine]) -> RpcError {
    let names: Vec<String> = machines.iter().map(|m| m.describe()).collect();
    RpcError::invalid_params(format!(
        "several machines {what}: {}; name one (`--node <name>`)",
        names.join(", ")
    ))
}

/// `machine`, once an agent's member lets it use another one than the hub
/// itself, where it runs already. See `crate::chat::may_use`.
async fn granted(state: &ServerState, machine: Machine) -> Result<Machine, RpcError> {
    if machine.link().is_some() {
        chat::may_use(state, &machine.name).await?;
    }
    Ok(machine)
}

async fn granted_place(state: &ServerState, place: Place) -> Result<Place, RpcError> {
    Ok(Place {
        machine: granted(state, place.machine).await?,
        ..place
    })
}

/// The machine for `platform`: the one named, else the only one that fits.
pub(crate) async fn pick(
    state: &ServerState,
    platform: Platform,
    node: Option<&str>,
) -> Result<Machine, RpcError> {
    granted(state, fitting_one(state, platform, node).await?).await
}

async fn fitting_one(
    state: &ServerState,
    platform: Platform,
    node: Option<&str>,
) -> Result<Machine, RpcError> {
    if let Some(name) = node {
        return named(state, platform, name).await;
    }
    let mut machines = fitting(state, platform).await;
    match machines.len() {
        0 => Err(nobody(state, platform).await),
        1 => Ok(machines.remove(0)),
        _ => Err(several(
            &format!("can run {}", platform.apps()),
            &machines.iter().collect::<Vec<_>>(),
        )),
    }
}

/// Every platform and machine a call may mean: those of `node` when named,
/// only `platform` when given. Never empty.
pub(crate) async fn all(
    state: &ServerState,
    platform: Option<Platform>,
    node: Option<&str>,
) -> Result<Vec<(Platform, Machine)>, RpcError> {
    let platforms = platform.map_or_else(|| vec![Platform::Ios, Platform::Android], |p| vec![p]);
    let mut found = Vec::new();
    let mut error = None;
    for &platform in &platforms {
        match node {
            Some(name) => match named(state, platform, name).await {
                Ok(machine) => found.push((platform, machine)),
                Err(e) => {
                    error.get_or_insert(e);
                }
            },
            None => found.extend(
                fitting(state, platform)
                    .await
                    .into_iter()
                    .map(|m| (platform, m)),
            ),
        }
    }
    if found.is_empty() {
        return Err(match error {
            Some(error) => error,
            None => nobody(state, platforms[0]).await,
        });
    }
    Ok(found)
}

// -------------------------------------------------- simulators by name

/// The simulator or device a call is about: where it is, and what to call
/// it there (`None`: the booted one).
pub(crate) struct Place {
    pub(crate) platform: Platform,
    pub(crate) machine: Machine,
    pub(crate) wanted: Option<String>,
}

type Listing = (Platform, Machine, Result<Vec<Simulator>, RpcError>);

/// What `places` have, asked at once.
pub(crate) async fn listings(
    state: &ServerState,
    places: Vec<(Platform, Machine)>,
) -> Vec<Listing> {
    join_all(places.into_iter().map(|(platform, machine)| async move {
        let sims = sim::sims_on(state, platform, &machine).await;
        (platform, machine, sims)
    }))
    .await
}

fn is_called(simulator: &Simulator, wanted: &str) -> bool {
    simulator.udid.eq_ignore_ascii_case(wanted)
        || simulator.name.eq_ignore_ascii_case(wanted)
        || wanted
            .strip_prefix("avd:")
            .is_some_and(|avd| simulator.is_android() && simulator.name == avd)
}

/// Whether `id` looks like a simulator's UDID, which no Android device has.
fn looks_ios(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The platform only `id` itself gives away.
fn platform_of_id(id: &str) -> Option<Platform> {
    if android::looks_android(id) {
        Some(Platform::Android)
    } else if looks_ios(id) {
        Some(Platform::Ios)
    } else {
        None
    }
}

/// Where the newest run still going shows its app, among those on `node`
/// and on the simulator `wanted`, as far as they are named. On a hub only
/// the caller's own runs count: nobody means someone else's unasked.
async fn of_a_run(state: &ServerState, node: Option<&str>, wanted: Option<&str>) -> Option<Place> {
    let me = principal::caller().member.map(|m| m.id);
    let (platform, node, udid) = state
        .jobs
        .list()
        .into_iter()
        .filter(|job| job.started_by.as_ref().map(|m| &m.id) == me.as_ref())
        .filter(|job| job.kind == "run" && job.status == JobStatus::Running)
        .filter(|job| node.is_none_or(|node| node == job.node))
        .find_map(|job| {
            let main = job.simulator?;
            let shown = match (wanted, &job.duo) {
                (None, _) => main.clone(),
                (Some(wanted), Some(duo)) => [&duo.cover, &duo.inner]
                    .into_iter()
                    .find(|s| is_called(s, wanted))?
                    .clone(),
                (Some(wanted), None) => is_called(&main, wanted).then_some(main)?,
            };
            Some((Platform::of(&shown), job.node, shown.udid))
        })?;
    Some(Place {
        platform,
        machine: named(state, platform, &node).await.ok()?,
        wanted: Some(udid),
    })
}

/// Finds what a call means by `simulator` and `node`: the run's going on
/// it, else the machine that has it; with neither named, the newest run's,
/// else the machine where an iOS simulator is booted, else an emulator.
pub(crate) async fn find(
    state: &ServerState,
    node: Option<&str>,
    simulator: Option<&str>,
) -> Result<Place, RpcError> {
    let place = match (of_a_run(state, node, simulator).await, simulator) {
        (Some(place), _) => place,
        (None, Some(wanted)) => holder(state, None, node, wanted).await?,
        (None, None) => booted(state, node).await?,
    };
    granted_place(state, place).await
}

/// The machine (on `platform`, of `node`, when given) that has `wanted`.
async fn holder(
    state: &ServerState,
    platform: Option<Platform>,
    node: Option<&str>,
    wanted: &str,
) -> Result<Place, RpcError> {
    let mut places = all(state, platform.or_else(|| platform_of_id(wanted)), node).await?;
    let place = |(platform, machine)| Place {
        platform,
        machine,
        wanted: Some(wanted.to_owned()),
    };
    if places.len() == 1 {
        // It says itself what it has when there is no such thing.
        return Ok(place(places.remove(0)));
    }
    let with_nodes = places
        .iter()
        .any(|(p, machine)| *p == Platform::Android && machine.link().is_some());
    let mut holders = Vec::new();
    let mut others = Vec::new();
    let mut error = None;
    for (platform, machine, sims) in listings(state, places).await {
        match sims {
            Ok(sims) if sims.iter().any(|s| is_called(s, wanted)) => {
                holders.push((platform, machine));
            }
            Ok(sims) => others.extend(sims),
            Err(e) => error = Some(e),
        }
    }
    match holders.len() {
        1 => Ok(place(holders.remove(0))),
        0 => Err(match error {
            // It may well be on the machine that did not answer.
            Some(e) if others.is_empty() => e,
            error => {
                let mut names: Vec<String> = others
                    .iter()
                    .map(|s| match &s.node {
                        Some(node) => format!("{} on {node}", s.name),
                        None => s.name.clone(),
                    })
                    .collect();
                names.dedup();
                let mut also = error.map_or_else(String::new, |e| format!(" ({})", e.message));
                if with_nodes {
                    also = format!("{also} ({})", android::PHONES_ARE_PRIVATE);
                }
                RpcError::failed(format!(
                    "no simulator called {wanted:?}; there are: {}{also}",
                    names.join(", ")
                ))
            }
        }),
        _ => Err(several(
            &format!("have {wanted}"),
            &holders.iter().map(|(_, m)| m).collect::<Vec<_>>(),
        )),
    }
}

async fn booted(state: &ServerState, node: Option<&str>) -> Result<Place, RpcError> {
    let place = |(platform, machine)| Place {
        platform,
        machine,
        wanted: None,
    };
    let mut places = all(state, None, node).await?;
    if places.len() == 1 {
        return Ok(place(places.remove(0)));
    }
    let mut running: Vec<(Platform, Machine)> = Vec::new();
    let mut idle: Vec<(Platform, Machine)> = Vec::new();
    let mut error = None;
    for (platform, machine, sims) in listings(state, places).await {
        match sims {
            // Phones are always on, and never picked unasked.
            Ok(sims) if sims.iter().any(|s| s.is_booted() && !s.physical) => {
                running.push((platform, machine));
            }
            Ok(_) => idle.push((platform, machine)),
            Err(e) => error = Some(e),
        }
    }
    for (platform, what) in [
        (Platform::Ios, "have a simulator running"),
        (Platform::Android, "have an emulator running"),
    ] {
        let mut on: Vec<(Platform, Machine)> = running
            .iter()
            .filter(|(p, _)| *p == platform)
            .cloned()
            .collect();
        match on.len() {
            0 => {}
            1 => return Ok(place(on.remove(0))),
            _ => {
                return Err(several(
                    what,
                    &on.iter().map(|(_, m)| m).collect::<Vec<_>>(),
                ));
            }
        }
    }
    // That machine says that nothing is running, and what to do.
    match (idle.is_empty(), error) {
        (true, Some(error)) => Err(error),
        _ => Ok(place(idle.remove(0))),
    }
}

/// Where to boot a simulator: the machine that has the one named, else the
/// one a run would use.
pub(crate) async fn find_to_boot(
    state: &ServerState,
    node: Option<&str>,
    simulator: Option<&str>,
) -> Result<Place, RpcError> {
    if let Some(wanted) = simulator {
        let place = match of_a_run(state, node, simulator).await {
            Some(place) => place,
            None => holder(state, None, node, wanted).await?,
        };
        return granted_place(state, place).await;
    }
    let platform = all(state, None, node).await?[0].0;
    Ok(Place {
        platform,
        machine: pick(state, platform, node).await?,
        wanted: None,
    })
}

// ---------------------------------------------------------------- runs

fn has_gradle(dir: &Path) -> bool {
    [
        "gradlew",
        "gradlew.bat",
        "settings.gradle",
        "settings.gradle.kts",
    ]
    .iter()
    .any(|name| dir.join(name).is_file())
}

/// What the folder is a project of, when it is one thing only.
fn platform_of_folder(dir: &Path) -> Option<Platform> {
    let apple = rig_apple::container::find_container(dir).is_ok();
    match (apple, has_gradle(dir)) {
        (true, false) => Some(Platform::Ios),
        (false, true) => Some(Platform::Android),
        _ => None,
    }
}

/// The target and machine of a `run.start`. The target is the one asked
/// for; else what the simulator named is; else what the folder holds; else
/// iOS when a machine can run it; else the Android emulator.
pub(crate) async fn for_run(
    state: &ServerState,
    params: &RunStartParams,
) -> Result<(&'static str, Machine), RpcError> {
    let (target, machine) = target_and_machine(state, params).await?;
    Ok((target, granted(state, machine).await?))
}

async fn target_and_machine(
    state: &ServerState,
    params: &RunStartParams,
) -> Result<(&'static str, Machine), RpcError> {
    let node = params.node.as_deref();
    let target = match &params.target {
        None => None,
        Some(asked) => Some(TARGETS.into_iter().find(|t| t == asked).ok_or_else(|| {
            RpcError::invalid_params(format!(
                "unknown target {asked}; use {}",
                TARGETS.join(", ")
            ))
        })?),
    };
    let platform = match target {
        Some(TARGET_IOS_SIM) => Some(Platform::Ios),
        Some(_) => Some(Platform::Android),
        // Only iOS simulators are emulated devices.
        None if params.device.is_some() => Some(Platform::Ios),
        None => None,
    };
    let default_target = |platform| match platform {
        Platform::Ios => TARGET_IOS_SIM,
        Platform::Android => TARGET_ANDROID_EMU,
    };
    if let Some(wanted) = params.simulator.as_deref()
        && params.device.is_none()
    {
        let place = match of_a_run(state, node, Some(wanted)).await {
            Some(place) if platform.is_none_or(|p| p == place.platform) => place,
            _ => holder(state, platform, node, wanted).await?,
        };
        let target = target.unwrap_or_else(|| default_target(place.platform));
        return Ok((target, place.machine));
    }
    if let Some(platform) = platform {
        let target = target.unwrap_or_else(|| default_target(platform));
        if target == TARGET_ANDROID_DEVICE && node.is_none() {
            return Ok((target, with_a_phone(state).await?));
        }
        return Ok((target, pick(state, platform, node).await?));
    }
    let platform = match platform_of_folder(Path::new(&params.path)) {
        Some(platform) => platform,
        None => match all(state, None, node).await {
            Ok(places) => places[0].0,
            Err(e) if node.is_some() || !state.nodes.is_empty() => return Err(e),
            Err(_) => {
                return Err(RpcError::failed(
                    "nothing to run on: install Xcode (on a Mac) or the Android SDK (or set \
                     ANDROID_HOME) here, or pair a machine that has one (`rig pair` there, then \
                     `rig node add`)",
                ));
            }
        },
    };
    Ok((default_target(platform), pick(state, platform, node).await?))
}

/// The machine for a run on a phone: of several with an SDK, the one that
/// has a phone plugged in.
async fn with_a_phone(state: &ServerState) -> Result<Machine, RpcError> {
    let mut places = all(state, Some(Platform::Android), None).await?;
    if places.len() == 1 {
        return Ok(places.remove(0).1);
    }
    let mut with: Vec<Machine> = listings(state, places)
        .await
        .into_iter()
        .filter(|(_, _, sims)| {
            sims.as_ref()
                .is_ok_and(|sims| sims.iter().any(|s| s.physical))
        })
        .map(|(_, machine, _)| machine)
        .collect();
    match with.len() {
        0 => Err(RpcError::failed(format!(
            "no Android device is connected to any machine; plug one in with USB debugging on, \
             or pair one with `adb pair` ({})",
            android::PHONES_ARE_PRIVATE
        ))),
        1 => Ok(with.remove(0)),
        _ => Err(several(
            "have an Android device",
            &with.iter().collect::<Vec<_>>(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(os: &str, targets: &[&str]) -> NodeInfo {
        NodeInfo {
            name: "n".into(),
            version: "0.1.0".into(),
            protocol_version: 1,
            os: os.into(),
            arch: "x".into(),
            uptime_ms: 0,
            targets: targets.iter().map(|t| (*t).to_owned()).collect(),
        }
    }

    #[test]
    fn a_node_fits_by_its_targets() {
        let both = info("macos", &[TARGET_IOS_SIM, TARGET_ANDROID_EMU]);
        assert!(fit(&both, Platform::Ios) == Fit::Yes);
        assert!(fit(&both, Platform::Android) == Fit::Yes);
        // An old rigd lists nothing; a Mac may still have Xcode.
        assert!(fit(&info("macos", &[]), Platform::Ios) == Fit::Maybe);
        assert!(fit(&info("macos", &[]), Platform::Android) == Fit::No);
        assert!(fit(&info("linux", &[]), Platform::Ios) == Fit::No);
        // It lists Android only: this Mac has no Xcode.
        assert!(fit(&info("macos", &[TARGET_ANDROID_EMU]), Platform::Ios) == Fit::No);
    }

    #[test]
    fn a_method_an_old_node_lacks_asks_for_an_update() {
        let old = ClientError::Rpc(RpcError::method_not_found("android.list"));
        let says = explain("mac", "android.list", &old);
        assert!(
            says.contains("node mac runs an older rigd") && says.contains("update rig"),
            "{says}"
        );
        let other = explain("mac", "android.list", &ClientError::Closed);
        assert_eq!(other, "node mac: rigd closed the connection");
    }

    #[test]
    fn ids_give_their_platform_away() {
        assert_eq!(platform_of_id("emulator-5554"), Some(Platform::Android));
        assert_eq!(platform_of_id("avd:Pixel_9"), Some(Platform::Android));
        assert_eq!(
            platform_of_id("0D6C1C1B-1A3E-4C2B-9F3B-0F4E3C3F6E21"),
            Some(Platform::Ios)
        );
        assert_eq!(platform_of_id("R58M123ABC"), None);
        assert_eq!(platform_of_id("iPhone 17"), None);
    }

    #[test]
    fn a_folder_gives_its_platform_away_when_it_is_one_thing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(platform_of_folder(dir.path()), None);
        std::fs::write(dir.path().join("settings.gradle.kts"), "").unwrap();
        assert_eq!(platform_of_folder(dir.path()), Some(Platform::Android));
        std::fs::create_dir(dir.path().join("App.xcodeproj")).unwrap();
        assert_eq!(platform_of_folder(dir.path()), None);
        assert_eq!(platform_of_folder(&dir.path().join("none")), None);
    }
}
