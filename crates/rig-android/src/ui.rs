//! Reads and drives an Android screen with what every device has:
//! `uiautomator dump` for its elements, `input` for taps, keys and swipes.
//! See docs/decisions/020-android-ui-control.md.
//!
//! uiautomator gives a picture of the screen, not handles to its views. So
//! an action on an element first reads the screen again and finds the
//! element there: a ref whose element is gone is refused, never tapped
//! where it used to be. A bare point (a click on the preview) needs no
//! reading, and is quick.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rig_proto::methods::{UiAction, UiRect, UiTarget, UiTree};

use crate::AndroidError;
use crate::shell::{self, Shell};
use crate::uidump::{self, Found, Screen};

/// How long one `uiautomator dump` may take: it waits up to 10 s for the
/// screen to hold still, and starts slowly on old devices.
const DUMP: Duration = Duration::from_secs(30);
/// How long one `input` or `dumpsys` call may take.
const INPUT: Duration = Duration::from_secs(20);
/// How often a screen that keeps moving is read before giving up.
const TRIES: usize = 3;
const RETRY: Duration = Duration::from_millis(500);
/// After the tap that focuses a field, before the keys: the field takes
/// the focus and the keyboard comes up.
const FOCUS: Duration = Duration::from_millis(300);
/// Key presses in one `input keyevent` call.
const KEYS: usize = 100;
/// A swipe's duration; slower than a flick, so the screen coasts less.
const SWIPE_MS: &str = "800";

const ENTER: &str = "66";
const DELETE: &str = "67";
const FORWARD_DELETE: &str = "112";
const TAB: &str = "61";
const SPACE: &str = "62";
const BACK: &str = "4";
const ESCAPE: &str = "111";

/// One device's last snapshot, and whose turn it is to dump: two
/// `uiautomator`s at once end each other.
#[derive(Default)]
struct Slot {
    last: Mutex<Option<Arc<Screen>>>,
    dumping: tokio::sync::Mutex<()>,
}

/// The last snapshot of each device, by serial: what refs name.
#[derive(Default)]
pub struct Screens(Mutex<HashMap<String, Arc<Slot>>>);

impl Screens {
    fn slot(&self, serial: &str) -> Arc<Slot> {
        let mut slots = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(slots.entry(serial.to_owned()).or_default())
    }
}

fn choice<T>(message: impl Into<String>) -> Result<T, AndroidError> {
    Err(AndroidError::Choice(message.into()))
}

/// The shell line that dumps the screen. By way of a file: `uiautomator`
/// writes to nothing else on every version. What it says goes to stdout
/// too, since it reports its errors with exit code 0.
fn dump_line() -> String {
    let file = format!("/data/local/tmp/rig-ui-{}.xml", std::process::id());
    format!("rm -f {file}; uiautomator dump {file} 2>&1; cat {file} 2>&1; rm -f {file}")
}

/// Why a dump has no screen in it; `true` when trying again may help.
fn dump_failure(out: &str) -> (bool, String) {
    let said = out
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("ERROR") || l.contains("Exception") || l.contains("not found"))
        .or_else(|| out.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("no output");
    if out.contains("could not get idle state") {
        let why = "the screen keeps changing (uiautomator: could not get idle state): an \
                   animation or a video is playing. Wait for it to end, turn animations off in \
                   the device's Developer options, or tap a point from a screenshot";
        return (true, why.to_owned());
    }
    if out.contains("null root node") {
        let why = "no window to read yet (uiautomator: null root node): the app may be starting, \
                   or the screen is off";
        return (true, why.to_owned());
    }
    if out.contains("already registered") {
        let why = "another tool is reading this screen (uiautomator allows one at a time: \
                   Appium, a UI test or Layout Inspector); stop it and try again";
        return (true, why.to_owned());
    }
    (false, said.to_owned())
}

async fn size<S: Shell>(shell: &S, serial: &str) -> Result<Option<(f64, f64)>, AndroidError> {
    let out = shell.sh(serial, "dumpsys window displays", INPUT).await?;
    Ok(uidump::display_size(&out))
}

async fn look<S: Shell>(
    shell: &S,
    slot: &Slot,
    serial: &str,
    tries: usize,
) -> Result<Screen, AndroidError> {
    let _turn = slot.dumping.lock().await;
    let mut left = tries;
    loop {
        left -= 1;
        let out = shell.sh(serial, &dump_line(), DUMP).await?;
        if out.contains("<hierarchy") {
            let size = size(shell, serial).await?;
            return uidump::screen(&out, size).map_err(|message| AndroidError::Parse {
                tool: "uiautomator",
                message,
            });
        }
        let (again, message) = dump_failure(&out);
        if !again || left == 0 {
            return Err(AndroidError::Tool {
                tool: "uiautomator",
                message,
            });
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// The screen's elements; refs name them until the next snapshot. `patient`
/// tries again while the screen moves; a caller with a loop of its own
/// does not need it to.
pub(crate) async fn snapshot<S: Shell>(
    shell: &S,
    screens: &Screens,
    serial: &str,
    patient: bool,
) -> Result<UiTree, AndroidError> {
    let slot = screens.slot(serial);
    let screen = look(shell, &slot, serial, if patient { TRIES } else { 1 }).await?;
    let tree = screen.tree();
    *slot.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(screen));
    Ok(tree)
}

/// `button "Save"`.
fn describe(f: &Found) -> String {
    let e = &f.element;
    match [&e.label, &e.value, &e.id]
        .into_iter()
        .find(|s| !s.is_empty())
    {
        Some(name) => format!("{} \"{name}\"", e.role),
        None => e.role.clone(),
    }
}

/// Element `at` of the earlier screen `then`, on the screen as it is `now`.
/// An element that only took over its place, in a list that scrolled, is
/// another one: tapping it could delete the wrong row. So it must be the
/// only one of its kind with that label (or that id); one of several (a
/// `Delete` button in each row), one without a name, or one in a list (whose
/// only `Delete` in sight may be the next row's by now) must still have the
/// same neighbours.
fn again<'a>(then: &Screen, at: usize, now: &'a Screen) -> Option<&'a Found> {
    let old = &then.found[at];
    let alike = |screen: &Screen, labelled: bool| -> Vec<usize> {
        (0..screen.found.len())
            .filter(|i| {
                let f = &screen.found[*i];
                f.class == old.class
                    && f.full_id == old.full_id
                    && f.element.role == old.element.role
                    && (!labelled || f.element.label == old.element.label)
            })
            .collect()
    };
    let named = !old.element.label.is_empty() || !old.full_id.is_empty();
    let labelled = alike(now, true);
    if let ([one], true, 1) = (labelled.as_slice(), named, alike(then, true).len()) {
        let same = !old.recycled
            || match same_neighbours(then, at, now, *one) {
                Some(same) => same,
                // Alone in its list.
                None => now.found[*one].element.frame == old.element.frame,
            };
        return same.then(|| &now.found[*one]);
    }
    let in_place = |i: &usize| now.found[*i].element.frame == old.element.frame;
    let beside: Vec<usize> = labelled
        .iter()
        .copied()
        .filter(|i| {
            same_neighbours(then, at, now, *i)
                .unwrap_or(then.found.len() == 1 && now.found.len() == 1)
        })
        .collect();
    if let Some(i) = beside.iter().copied().find(in_place) {
        return Some(&now.found[i]);
    }
    if let [one] = beside.as_slice() {
        return Some(&now.found[*one]);
    }
    if !labelled.is_empty() && old.element.role != "textfield" {
        return None;
    }
    // Its label changed: the only one with that id, or the only field, in
    // its place.
    match (alike(then, false).len(), alike(now, false).as_slice()) {
        (1, [one])
            if (!old.full_id.is_empty()
                && (!old.recycled || same_neighbours(then, at, now, *one) == Some(true)))
                || (old.element.role == "textfield" && in_place(one)) =>
        {
            Some(&now.found[*one])
        }
        _ => None,
    }
}

/// How many elements on each side tell where an element is: enough to
/// reach the row's own text past its other buttons.
const NEIGHBOURS: usize = 3;

/// Whether the elements around `a`'s element `i` and `b`'s element `j`, in
/// the same scroll view, say the same, as far as both screens go. `None`
/// when there are none to compare.
fn same_neighbours(a: &Screen, i: usize, b: &Screen, j: usize) -> Option<bool> {
    let around = |s: &Screen, of: usize, at: Option<usize>| {
        at.and_then(|at| s.found.get(at))
            .filter(|f| f.scroller == s.found[of].scroller)
            .map(|f| f.element.label.clone())
    };
    let mut compared = false;
    for n in 1..=NEIGHBOURS {
        for (x, y) in [
            (
                around(a, i, i.checked_sub(n)),
                around(b, j, j.checked_sub(n)),
            ),
            (around(a, i, Some(i + n)), around(b, j, Some(j + n))),
        ] {
            if let (Some(x), Some(y)) = (x, y) {
                if x != y {
                    return Some(false);
                }
                compared = true;
            }
        }
    }
    compared.then_some(true)
}

fn contains(r: &UiRect, x: f64, y: f64) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

fn smallest<'a, T>(
    items: impl Iterator<Item = &'a T>,
    frame: impl Fn(&T) -> UiRect,
) -> Option<&'a T> {
    items.min_by(|a, b| {
        let area = |t: &T| frame(t).width * frame(t).height;
        area(a).total_cmp(&area(b))
    })
}

/// A name `target` gives. As on iOS an empty one is none: it would match
/// any element without a label or an id.
fn given(name: &Option<String>) -> Option<&String> {
    name.as_ref().filter(|name| !name.is_empty())
}

/// The point `target` gives, in pixels, when it names no element.
fn point(target: &UiTarget, size: (f64, f64)) -> Option<Result<(f64, f64), AndroidError>> {
    if !is_point(target) {
        return None;
    }
    let (mut x, mut y) = (target.x?, target.y?);
    let (width, height) = size;
    if target.relative {
        // The right and bottom edges are 1, just past the last pixel.
        x = if x == 1.0 { width - 1.0 } else { x * width };
        y = if y == 1.0 { height - 1.0 } else { y * height };
    }
    Some(if x >= 0.0 && y >= 0.0 && x < width && y < height {
        Ok((x, y))
    } else {
        choice(format!(
            "{x:.0}, {y:.0} is not on the screen ({width:.0} x {height:.0} pixels)"
        ))
    })
}

/// The element `target` names on the screen `now`; `last` is the snapshot
/// its ref is from. Front-most first, as on iOS. With `fields`, text and
/// points find text fields before anything else.
fn resolve(
    now: &Screen,
    last: Option<&Screen>,
    target: &UiTarget,
    fields: bool,
) -> Result<Found, AndroidError> {
    if let Some(r) = given(&target.reference) {
        return last
            .and_then(|then| {
                let at = then.found.iter().position(|f| f.element.reference == *r)?;
                again(then, at, now)
            })
            .cloned()
            .ok_or_else(|| {
                AndroidError::Choice(format!(
                    "{r} is gone (or from an older snapshot); take a new snapshot"
                ))
            });
    }
    if let Some(id) = given(&target.id) {
        return now
            .found
            .iter()
            .rev()
            .chain(now.parts.iter().rev())
            .find(|f| f.element.id == *id || f.full_id == *id)
            .cloned()
            .ok_or_else(|| AndroidError::Choice(format!("no element with id \"{id}\"")));
    }
    let pools: &[bool] = if fields { &[true, false] } else { &[false] };
    let pool = |fields: bool| {
        now.found
            .iter()
            .rev()
            .filter(move |f| !fields || f.element.role == "textfield")
    };
    if let Some(text) = given(&target.text) {
        let want = text.to_lowercase();
        return pools
            .iter()
            .find_map(|fields| {
                pool(*fields)
                    .find(|f| {
                        f.element.label.to_lowercase() == want
                            || f.element.value.to_lowercase() == want
                    })
                    .or_else(|| pool(*fields).find(|f| f.element.shows(text)))
            })
            .cloned()
            .ok_or_else(|| AndroidError::Choice(format!("no element shows \"{text}\"")));
    }
    match point(target, (now.size.width, now.size.height)) {
        Some(at) => {
            let (x, y) = at?;
            pools
                .iter()
                .find_map(|fields| {
                    let there = pool(*fields).filter(|f| contains(&f.element.frame, x, y));
                    smallest(there, |f| f.element.frame)
                })
                .cloned()
                .ok_or_else(|| AndroidError::Choice(format!("no element at {x:.0}, {y:.0}")))
        }
        None => choice("say which element: ref, text, id or x and y"),
    }
}

/// `r` without what is off the screen.
fn on_screen(r: &UiRect, now: &Screen) -> Option<UiRect> {
    let (left, top) = (r.x.max(0.0), r.y.max(0.0));
    let right = (r.x + r.width).min(now.size.width);
    let bottom = (r.y + r.height).min(now.size.height);
    (right > left && bottom > top).then_some(UiRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

/// The middle of what shows of an element that can be used.
fn middle(f: &Found, now: &Screen) -> Result<(f64, f64), AndroidError> {
    if !f.element.enabled {
        return choice(format!("{} is disabled", describe(f)));
    }
    match on_screen(&f.element.frame, now) {
        Some(r) => Ok((r.x + r.width / 2.0, r.y + r.height / 2.0)),
        None => choice(format!("{} is off the screen; scroll to it", describe(f))),
    }
}

/// A swipe that moves content `direction` into view: the finger goes the
/// other way.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Swipe {
    from: (f64, f64),
    to: (f64, f64),
}

/// Which way the content moves, as x and y.
fn way(direction: &str) -> Result<(f64, f64), AndroidError> {
    match direction.to_lowercase().as_str() {
        "down" => Ok((0.0, 1.0)),
        "up" => Ok((0.0, -1.0)),
        "right" => Ok((1.0, 0.0)),
        "left" => Ok((-1.0, 0.0)),
        _ => choice(format!(
            "unknown direction \"{direction}\"; use up, down, left or right"
        )),
    }
}

/// Across most of `r`, about its middle.
fn swipe_in(r: &UiRect, (dx, dy): (f64, f64)) -> Swipe {
    let (x, y) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
    let (hx, hy) = (dx * r.width * 0.35, dy * r.height * 0.35);
    Swipe {
        from: (x + hx, y + hy),
        to: (x - hx, y - hy),
    }
}

/// From a point on the preview, across a third of the screen. Kept off
/// the screen's edges, where a swipe goes back or home; so it may start a
/// little before the point.
fn swipe_at((x, y): (f64, f64), (dx, dy): (f64, f64), (width, height): (f64, f64)) -> Swipe {
    let along = |at: f64, d: f64, size: f64| {
        if d == 0.0 {
            return (at, at);
        }
        let (low, high, travel) = (size * 0.08, size * 0.92, size / 3.0);
        let from = if d > 0.0 {
            at.clamp(low + travel, high)
        } else {
            at.clamp(low, high - travel)
        };
        (from, from - d * travel)
    };
    let (x0, x1) = along(x, dx, width);
    let (y0, y1) = along(y, dy, height);
    Swipe {
        from: (x0, y0),
        to: (x1, y1),
    }
}

/// Runs `input` with `args`; it prints only when something is wrong,
/// sometimes with exit code 0.
async fn input<S: Shell>(shell: &S, serial: &str, args: &[&str]) -> Result<(), AndroidError> {
    let mut words = vec!["input"];
    words.extend(args);
    let line = format!("{} 2>&1", shell::line(&words));
    let refused = |out: &str| {
        let message = if out.contains("INJECT_EVENTS") {
            "the device does not let adb tap or type: in its Developer options, turn on \"USB \
             debugging (Security settings)\" (Xiaomi and some others), then reconnect it"
                .to_owned()
        } else {
            let line = out
                .lines()
                .find(|l| l.contains("Exception") || l.contains("Error"));
            line.unwrap_or(out).trim().to_owned()
        };
        AndroidError::Tool {
            tool: "adb shell input",
            message,
        }
    };
    match shell.sh(serial, &line, INPUT).await {
        Ok(out) if out.contains("Exception") || out.contains("Error") => Err(refused(&out)),
        Ok(_) => Ok(()),
        Err(AndroidError::Tool { message, .. }) if message.contains("INJECT_EVENTS") => {
            Err(refused(&message))
        }
        Err(e) => Err(e),
    }
}

fn pixel(at: f64) -> String {
    format!("{}", at.floor())
}

async fn tap<S: Shell>(shell: &S, serial: &str, (x, y): (f64, f64)) -> Result<(), AndroidError> {
    input(shell, serial, &["tap", &pixel(x), &pixel(y)]).await
}

async fn swipe<S: Shell>(shell: &S, serial: &str, s: Swipe) -> Result<(), AndroidError> {
    let points = [s.from.0, s.from.1, s.to.0, s.to.1].map(pixel);
    let [x0, y0, x1, y1] = &points;
    input(shell, serial, &["swipe", x0, y0, x1, y1, SWIPE_MS]).await
}

async fn keys<S: Shell>(shell: &S, serial: &str, codes: &[&str]) -> Result<(), AndroidError> {
    for codes in codes.chunks(KEYS) {
        let mut args = vec!["keyevent"];
        args.extend(codes);
        input(shell, serial, &args).await?;
    }
    Ok(())
}

async fn type_calls<S: Shell>(
    shell: &S,
    serial: &str,
    calls: &[String],
) -> Result<(), AndroidError> {
    for (i, call) in calls.iter().enumerate() {
        if let Err(e) = input(shell, serial, &["text", call]).await {
            return Err(if i == 0 {
                e
            } else {
                AndroidError::Tool {
                    tool: "adb shell input",
                    message: format!("only part of the text was typed: {e}"),
                }
            });
        }
    }
    Ok(())
}

async fn press<S: Shell>(shell: &S, serial: &str, key: &str) -> Result<(), AndroidError> {
    let code = match key.to_lowercase().as_str() {
        "return" | "enter" => ENTER,
        "delete" | "backspace" => DELETE,
        "tab" => TAB,
        "space" => SPACE,
        "back" => BACK,
        // The keyboard goes away with Back; without one, Back would leave
        // the screen, so then it is the Escape key.
        "escape" | "esc" => {
            let shown = shell
                .sh(serial, "dumpsys input_method", INPUT)
                .await?
                .contains("mInputShown=true");
            if shown { BACK } else { ESCAPE }
        }
        _ => {
            return choice(format!(
                "unknown key \"{key}\"; use return, delete, tab, space, escape or back"
            ));
        }
    };
    keys(shell, serial, &[code]).await
}

/// The size to place a point on; screens that do not say are measured by
/// their elements.
async fn size_for_point<S: Shell>(
    shell: &S,
    slot: &Slot,
    serial: &str,
) -> Result<(f64, f64), AndroidError> {
    if let Some(size) = size(shell, serial).await? {
        return Ok(size);
    }
    let now = look(shell, slot, serial, TRIES).await?;
    Ok((now.size.width, now.size.height))
}

/// Whether `target` is only a point, for which the screen is not read.
fn is_point(target: &UiTarget) -> bool {
    given(&target.reference).is_none()
        && given(&target.id).is_none()
        && given(&target.text).is_none()
        && target.x.is_some()
        && target.y.is_some()
}

/// Does `action`; says what was done.
pub(crate) async fn act<S: Shell>(
    shell: &S,
    screens: &Screens,
    serial: &str,
    action: &UiAction,
) -> Result<String, AndroidError> {
    let slot = screens.slot(serial);
    let last = || slot.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match action {
        UiAction::Tap { target } if is_point(target) => {
            let size = size_for_point(shell, &slot, serial).await?;
            let at = point(target, size).expect("a point")?;
            tap(shell, serial, at).await?;
            Ok(format!("tapped {}, {}", pixel(at.0), pixel(at.1)))
        }
        UiAction::Tap { target } => {
            let last = last();
            let now = look(shell, &slot, serial, TRIES).await?;
            let found = resolve(&now, last.as_deref(), target, false)?;
            tap(shell, serial, middle(&found, &now)?).await?;
            Ok(format!("tapped {}", describe(&found)))
        }
        UiAction::Fill { target, text } => {
            // Before anything is cleared.
            let calls = shell::typed(text).map_err(AndroidError::Choice)?;
            let last = last();
            let now = look(shell, &slot, serial, TRIES).await?;
            let found = resolve(&now, last.as_deref(), target, true)?;
            if found.element.role != "textfield" {
                return choice(format!("{} is not a text field", describe(&found)));
            }
            tap(shell, serial, middle(&found, &now)?).await?;
            tokio::time::sleep(FOCUS).await;
            // The tap put the cursor somewhere in the text, so delete its
            // whole length both ways. (Select all has no key that every
            // Android version's `input` can press.)
            let mut clear = vec![DELETE; found.length];
            clear.resize(found.length * 2, FORWARD_DELETE);
            keys(shell, serial, &clear).await?;
            type_calls(shell, serial, &calls).await?;
            Ok(format!("filled {}", describe(&found)))
        }
        UiAction::Type { text } => {
            let calls = shell::typed(text).map_err(AndroidError::Choice)?;
            type_calls(shell, serial, &calls).await?;
            Ok(format!("typed {} characters", text.chars().count()))
        }
        UiAction::Press { key } => {
            press(shell, serial, key).await?;
            Ok(format!("pressed {}", key.to_lowercase()))
        }
        UiAction::Scroll { target, direction } => {
            let way = way(direction)?;
            let swiping = match target {
                Some(target) if is_point(target) => {
                    let size = size_for_point(shell, &slot, serial).await?;
                    swipe_at(point(target, size).expect("a point")?, way, size)
                }
                target => {
                    let last = last();
                    let now = look(shell, &slot, serial, TRIES).await?;
                    let area = match target {
                        Some(target) => {
                            let found = resolve(&now, last.as_deref(), target, false)?;
                            found.scroller.ok_or_else(|| {
                                AndroidError::Choice(format!(
                                    "{} is not in a scroll view",
                                    describe(&found)
                                ))
                            })?
                        }
                        None => *now
                            .scrollers
                            .iter()
                            .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
                            .ok_or_else(|| {
                                AndroidError::Choice("nothing on screen scrolls".into())
                            })?,
                    };
                    let area = on_screen(&area, &now).ok_or_else(|| {
                        AndroidError::Choice("the scroll view is off the screen".into())
                    })?;
                    swipe_in(&area, way)
                }
            };
            swipe(shell, serial, swiping).await?;
            Ok(format!("scrolled {}", direction.to_lowercase()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers each line with the next canned dump (the last one stays) and
    /// keeps the other lines.
    struct Fake {
        dumps: Mutex<Vec<String>>,
        display: &'static str,
        keyboard: bool,
        refuse: Option<&'static str>,
        sent: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(dumps: &[&str]) -> Self {
            Self {
                dumps: Mutex::new(dumps.iter().rev().map(|d| (*d).to_owned()).collect()),
                display: "Display: mDisplayId=0\n init=1080x2400 cur=1080x2400 app=1080x2274",
                keyboard: false,
                refuse: None,
                sent: Mutex::default(),
            }
        }

        fn sent(&self) -> Vec<String> {
            std::mem::take(&mut self.sent.lock().unwrap())
        }
    }

    impl Shell for Fake {
        async fn sh(&self, _: &str, line: &str, _: Duration) -> Result<String, AndroidError> {
            if line.contains("uiautomator dump") {
                let mut dumps = self.dumps.lock().unwrap();
                let dump = dumps.last().cloned().unwrap_or_default();
                if dumps.len() > 1 {
                    dumps.pop();
                }
                return Ok(dump);
            }
            match line {
                "dumpsys window displays" => Ok(self.display.to_owned()),
                "dumpsys input_method" => Ok(format!("  mInputShown={}\n", self.keyboard)),
                _ => {
                    self.sent.lock().unwrap().push(line.to_owned());
                    Ok(self.refuse.unwrap_or_default().to_owned())
                }
            }
        }
    }

    fn node(class: &str, text: &str, id: &str, bounds: &str, more: &str) -> String {
        format!(
            "<node text=\"{text}\" resource-id=\"{id}\" class=\"android.widget.{class}\" \
             package=\"a.b\" content-desc=\"\" enabled=\"true\" bounds=\"{bounds}\" {more}/>"
        )
    }

    fn screen(nodes: &[String]) -> String {
        format!(
            "UI hierchary dumped to: /x\n<?xml version='1.0'?><hierarchy rotation=\"0\">{}</hierarchy>",
            nodes.concat()
        )
    }

    const CLICK: &str = "clickable=\"true\" ";
    const IDLE: &str = "ERROR: could not get idle state.\ncat: /x: No such file or directory\n";

    async fn acted(fake: &Fake, screens: &Screens, action: UiAction) -> Result<String, String> {
        act(fake, screens, "s", &action)
            .await
            .map_err(|e| e.to_string())
    }

    fn tap_on(target: UiTarget) -> UiAction {
        UiAction::Tap { target }
    }

    fn at(x: f64, y: f64, relative: bool) -> UiTarget {
        UiTarget {
            x: Some(x),
            y: Some(y),
            relative,
            ..UiTarget::default()
        }
    }

    #[tokio::test]
    async fn refs_come_from_the_last_snapshot_and_go_stale() {
        let row = |n: u32, y: u32| {
            let bounds = format!("[0,{y}][1080,{}]", y + 100);
            node("Button", &format!("Item {n}"), "", &bounds, CLICK)
        };
        let first = screen(&[row(1, 100), row(2, 200)]);
        let scrolled = screen(&[row(2, 100), row(3, 200)]);
        let fake = Fake::new(&[&first, &first, &scrolled]);
        let screens = Screens::default();

        // No snapshot yet.
        let early = acted(&fake, &screens, tap_on(UiTarget::by_ref("e1"))).await;
        let gone = "e1 is gone (or from an older snapshot); take a new snapshot";
        assert_eq!(early.unwrap_err(), gone);
        assert!(fake.sent().is_empty());

        let tree = snapshot(&fake, &screens, "s", true).await.unwrap();
        assert_eq!(tree.elements[1].label, "Item 2");
        // The list scrolled: e2 moved and is tapped where it is now; Item 2
        // sits where e1 was, and is not taken for it.
        let moved = acted(&fake, &screens, tap_on(UiTarget::by_ref("e2"))).await;
        assert_eq!(moved.unwrap(), "tapped button \"Item 2\"");
        assert_eq!(fake.sent(), ["input tap 540 150 2>&1"]);
        let stale = acted(&fake, &screens, tap_on(UiTarget::by_ref("e1"))).await;
        assert_eq!(stale.unwrap_err(), gone);
        assert!(fake.sent().is_empty());
        // Another device's refs are its own.
        let other = act(&fake, &screens, "t", &tap_on(UiTarget::by_ref("e2"))).await;
        assert!(other.unwrap_err().to_string().contains("e2 is gone"));
    }

    #[tokio::test]
    async fn a_ref_follows_its_id_and_its_field() {
        let make = |button: &str, field: &str| {
            screen(&[
                node("Button", button, "a.b:id/count", "[0,0][100,100]", CLICK),
                node("EditText", field, "", "[0,200][100,300]", CLICK),
            ])
        };
        let fake = Fake::new(&[&make("Tapped 0", ""), &make("Tapped 1", "Ada")]);
        let screens = Screens::default();
        snapshot(&fake, &screens, "s", true).await.unwrap();
        for (r, says) in [
            ("e1", "tapped button \"Tapped 1\""),
            ("e2", "tapped textfield \"Ada\""),
        ] {
            let done = acted(&fake, &screens, tap_on(UiTarget::by_ref(r))).await;
            assert_eq!(done.unwrap(), says);
        }
    }

    #[test]
    fn one_of_several_alike_is_known_by_its_neighbours() {
        let rows = |names: &[&str]| {
            let nodes: Vec<String> = names
                .iter()
                .enumerate()
                .flat_map(|(i, name)| {
                    let (top, bottom) = (i * 100, i * 100 + 100);
                    let row = format!("[0,{top}][500,{bottom}]");
                    let end = format!("[500,{top}][600,{bottom}]");
                    [
                        node("TextView", name, "a.b:id/name", &row, ""),
                        node("Button", "Delete", "a.b:id/delete", &end, CLICK),
                        node("ImageButton", "", "", &end, CLICK),
                    ]
                })
                .collect();
            uidump::screen(&screen(&nodes), None).unwrap()
        };
        let then = rows(&["Ada", "Bob", "Cy"]);
        // Bob's Delete and unnamed button (e5, e6), by where they are now.
        let find = |r: &str, now: &Screen| {
            resolve(now, Some(&then), &UiTarget::by_ref(r), false)
                .ok()
                .map(|f| f.element.frame.y)
        };
        for r in ["e5", "e6"] {
            assert_eq!(find(r, &then), Some(100.0));
            assert_eq!(find(r, &rows(&["Bob", "Cy", "Dee"])), Some(0.0));
            // Scrolled a whole row: Cy's are where Bob's were.
            assert_eq!(find(r, &rows(&["Cy", "Cy", "Dee"])), None, "{r}");
            assert_eq!(find(r, &rows(&["Dee"])), None, "{r}");
            // Bob's row went: Ada's, before Cy's now, is not it.
            assert_eq!(find(r, &rows(&["Ada", "Cy"])), None, "{r}");
        }
    }

    /// Lists show new rows in the places of old ones, so a label or an id
    /// that is the only one on both screens can still be another row's.
    #[test]
    fn a_lists_only_button_may_be_another_rows() {
        let list = |class: &str, name: &str| {
            let nodes = [
                node("TextView", "Contacts", "", "[0,0][600,50]", ""),
                format!("<node class=\"{class}\" scrollable=\"true\" bounds=\"[0,100][600,900]\">"),
                node("TextView", name, "a.b:id/name", "[0,100][500,200]", ""),
                node("Button", "Delete", "", "[500,100][600,200]", CLICK),
                node(
                    "Button",
                    &format!("Call {name}"),
                    "a.b:id/call",
                    "[0,200][600,300]",
                    CLICK,
                ),
                "</node>".to_owned(),
            ];
            uidump::screen(&screen(&nodes), None).unwrap()
        };
        let find = |then: &Screen, r: &str, now: &Screen| {
            resolve(now, Some(then), &UiTarget::by_ref(r), false)
                .ok()
                .map(|f| f.element.label)
        };
        let pager = |name| list("androidx.recyclerview.widget.RecyclerView", name);
        for (r, label) in [("e3", "Delete"), ("e4", "Call Ada")] {
            let same = find(&pager("Ada"), r, &pager("Ada"));
            assert_eq!(same.as_deref(), Some(label));
            assert_eq!(find(&pager("Ada"), r, &pager("Bob")), None, "{r}");
        }
        // A plain scroll view keeps its content: only the text changed.
        let page = |name| list("androidx.core.widget.NestedScrollView", name);
        let kept = find(&page("Ada"), "e3", &page("Bob"));
        assert_eq!(kept.as_deref(), Some("Delete"));

        // The only element of its list has no neighbours to know it by.
        let alone = |y: u32| {
            let nodes = [
                "<node class=\"a.ListView\" scrollable=\"true\" bounds=\"[0,0][600,900]\">"
                    .to_owned(),
                node(
                    "Button",
                    "Open",
                    "",
                    &format!("[0,{y}][600,{}]", y + 50),
                    CLICK,
                ),
                "</node>".to_owned(),
            ];
            uidump::screen(&screen(&nodes), None).unwrap()
        };
        assert!(find(&alone(100), "e1", &alone(100)).is_some());
        assert_eq!(find(&alone(100), "e1", &alone(300)), None);
    }

    /// As on iOS: an empty string names nothing, rather than the first
    /// element without a label or an id.
    #[tokio::test]
    async fn empty_names_are_no_target() {
        let nodes = [
            node("Button", "Pay", "", "[0,0][100,100]", CLICK),
            node("ImageButton", "", "", "[0,200][100,300]", CLICK),
        ];
        let fake = Fake::new(&[&screen(&nodes)]);
        let screens = Screens::default();
        let empty = || Some(String::new());
        let by_id = UiTarget {
            id: empty(),
            ..UiTarget::default()
        };
        let by_ref = UiTarget::by_ref("");
        for target in [UiTarget::by_text(""), by_id, by_ref] {
            let error = acted(&fake, &screens, tap_on(target)).await.unwrap_err();
            assert!(error.contains("say which element"), "{error}");
        }
        assert!(fake.sent().is_empty());
        // Next to a point, the point counts.
        let click = UiTarget {
            text: empty(),
            ..at(5.0, 6.0, false)
        };
        let done = acted(&fake, &screens, tap_on(click)).await;
        assert_eq!(done.unwrap(), "tapped 5, 6");
    }

    #[tokio::test]
    async fn elements_by_text_id_and_point() {
        let fake = Fake::new(&[include_str!("../fixtures/uiautomator-views.xml")]);
        let screens = Screens::default();
        let tap = async |target: UiTarget| acted(&fake, &screens, tap_on(target)).await;
        let by_id = |id: &str| UiTarget {
            id: Some(id.into()),
            ..UiTarget::default()
        };
        assert_eq!(
            tap(UiTarget::by_text("tapped 0")).await.unwrap(),
            "tapped button \"Tapped 0 times\""
        );
        assert_eq!(fake.sent(), ["input tap 540 463 2>&1"]);
        assert_eq!(
            tap(by_id("dark")).await.unwrap(),
            "tapped switch \"Dark mode\""
        );
        assert_eq!(
            tap(by_id("dev.rig.hellorig:id/row_title")).await.unwrap(),
            "tapped text \"Ada Lovelace\""
        );
        fake.sent();
        for (target, says) in [
            (UiTarget::by_text("Nope"), "no element shows \"Nope\""),
            (by_id("nope"), "no element with id \"nope\""),
            (by_id("send"), "button \"Send\" is disabled"),
            (UiTarget::default(), "say which element"),
            (
                at(1080.0, 5.0, false),
                "1080, 5 is not on the screen (1080 x 2400 pixels)",
            ),
            (at(-0.1, 0.5, true), "is not on the screen"),
            (at(f64::NAN, 0.5, true), "is not on the screen"),
        ] {
            let error = tap(target).await.unwrap_err();
            assert!(error.contains(says), "{error}");
        }
        assert!(fake.sent().is_empty());
    }

    #[tokio::test]
    async fn preview_clicks_follow_the_rotation() {
        let mut fake = Fake::new(&[]);
        let screens = Screens::default();
        let click = at(0.25, 0.5, true);
        let done = acted(&fake, &screens, tap_on(click.clone())).await;
        assert_eq!(done.unwrap(), "tapped 270, 1200");
        fake.display = "Display: mDisplayId=0\n init=1080x2400 cur=2400x1080 app=2274x1080";
        let done = acted(&fake, &screens, tap_on(click)).await;
        assert_eq!(done.unwrap(), "tapped 600, 540");
        let corner = acted(&fake, &screens, tap_on(at(1.0, 1.0, true))).await;
        assert_eq!(corner.unwrap(), "tapped 2399, 1079");
        fake.sent();

        let scroll = UiAction::Scroll {
            target: Some(at(0.5, 0.9, true)),
            direction: "down".into(),
        };
        assert_eq!(
            acted(&fake, &screens, scroll).await.unwrap(),
            "scrolled down"
        );
        assert_eq!(fake.sent(), ["input swipe 1200 972 1200 612 800 2>&1"]);
    }

    #[tokio::test]
    async fn fill_clears_then_types() {
        let fake = Fake::new(&[include_str!("../fixtures/uiautomator-views.xml")]);
        let screens = Screens::default();
        let fill = |target: UiTarget, text: &str| UiAction::Fill {
            target,
            text: text.into(),
        };
        let done = acted(
            &fake,
            &screens,
            fill(UiTarget::by_text("password"), "a'b %s"),
        )
        .await;
        assert_eq!(done.unwrap(), "filled textfield \"Password\"");
        assert_eq!(
            fake.sent(),
            [
                "input tap 540 973 2>&1",
                "input keyevent 67 67 67 112 112 112 2>&1",
                r"input text 'a'\''b%s%' 2>&1",
                "input text s 2>&1",
            ]
        );
        // Refused before the field is touched.
        for (text, says) in [("José", "'é'"), ("a\nb", "line break")] {
            let error = acted(&fake, &screens, fill(UiTarget::by_text("password"), text)).await;
            assert!(error.unwrap_err().contains(says));
        }
        let error = acted(&fake, &screens, fill(UiTarget::by_text("Hello"), "x")).await;
        assert_eq!(
            error.unwrap_err(),
            "text \"Hello, rig!\" is not a text field"
        );
        assert!(fake.sent().is_empty());
    }

    #[tokio::test]
    async fn keys_and_scrolls() {
        let mut fake = Fake::new(&[include_str!("../fixtures/uiautomator-views.xml")]);
        let screens = Screens::default();
        let press = |key: &str| UiAction::Press { key: key.into() };
        acted(&fake, &screens, press("return")).await.unwrap();
        acted(&fake, &screens, press("escape")).await.unwrap();
        fake.keyboard = true;
        acted(&fake, &screens, press("escape")).await.unwrap();
        assert_eq!(
            fake.sent(),
            [
                "input keyevent 66 2>&1",
                "input keyevent 111 2>&1",
                "input keyevent 4 2>&1"
            ]
        );
        let unknown = acted(&fake, &screens, press("$(reboot)"))
            .await
            .unwrap_err();
        assert!(unknown.contains("use return, delete"), "{unknown}");

        let scroll = |target: Option<UiTarget>, direction: &str| UiAction::Scroll {
            target,
            direction: direction.into(),
        };
        acted(&fake, &screens, scroll(None, "down")).await.unwrap();
        let row = Some(UiTarget::by_text("Ada Lovelace"));
        acted(&fake, &screens, scroll(row, "up")).await.unwrap();
        assert_eq!(
            fake.sent(),
            [
                "input swipe 540 1710 540 1290 800 2>&1",
                "input swipe 540 1290 540 1710 800 2>&1"
            ]
        );
        let title = Some(UiTarget::by_text("Hello"));
        let error = acted(&fake, &screens, scroll(title, "up"))
            .await
            .unwrap_err();
        assert!(error.contains("is not in a scroll view"), "{error}");
        let error = acted(&fake, &screens, scroll(None, "in"))
            .await
            .unwrap_err();
        assert!(error.contains("unknown direction"), "{error}");
        assert!(fake.sent().is_empty());
    }

    #[tokio::test]
    async fn a_moving_screen_is_read_again_a_few_times() {
        let still = include_str!("../fixtures/uiautomator-views.xml");
        let screens = Screens::default();
        let fake = Fake::new(&[IDLE, IDLE, still]);
        assert!(snapshot(&fake, &screens, "s", true).await.is_ok());

        let fake = Fake::new(&[IDLE, IDLE, IDLE, still]);
        let error = snapshot(&fake, &screens, "s", true)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("could not get idle state"), "{error}");
        assert_eq!(fake.dumps.lock().unwrap().len(), 1, "three tries");

        let fake = Fake::new(&[IDLE, still]);
        assert!(snapshot(&fake, &screens, "s", false).await.is_err());

        // Not worth another try.
        let fake = Fake::new(&["/system/bin/sh: uiautomator: not found\n", still]);
        let error = snapshot(&fake, &screens, "s", true)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("uiautomator: not found"), "{error}");
    }

    #[tokio::test]
    async fn a_device_that_refuses_input_says_which_setting() {
        let mut fake = Fake::new(&[]);
        fake.refuse = Some(
            "java.lang.SecurityException: Injecting to another application requires \
             INJECT_EVENTS permission\n",
        );
        let screens = Screens::default();
        let error = acted(&fake, &screens, tap_on(at(5.0, 5.0, false)))
            .await
            .unwrap_err();
        assert!(error.contains("Security settings"), "{error}");
        fake.refuse = Some("Error: Invalid arguments for command: tap\n");
        let error = acted(&fake, &screens, tap_on(at(5.0, 5.0, false)))
            .await
            .unwrap_err();
        assert!(error.contains("Invalid arguments"), "{error}");
    }

    #[test]
    fn swipes_stay_off_the_edges() {
        for x in [0.0, 540.0, 1079.0] {
            for d in [(0.0, 1.0), (0.0, -1.0), (1.0, 0.0), (-1.0, 0.0)] {
                for y in [0.0, 1200.0, 2399.0] {
                    let s = swipe_at((x, y), d, (1080.0, 2400.0));
                    if d.0 == 0.0 {
                        assert_eq!((s.from.0, s.to.0), (x, x));
                        assert!(s.from.1.min(s.to.1) >= 191.9 && s.from.1.max(s.to.1) <= 2208.1);
                        assert!((s.from.1 - s.to.1 - d.1 * 800.0).abs() < 0.1);
                    } else {
                        assert!(s.from.0.min(s.to.0) >= 86.3 && s.from.0.max(s.to.0) <= 993.7);
                    }
                }
            }
        }
    }
}
