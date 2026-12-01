// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starting held runs: `lt run --held-run N`, one run started by whoever claims it first, and
//! `lt queue drain`, a window's runs started in their order, `at_once` at a time, each as
//! `lt run --held-run N`.
//!
//! **One starter a run, by its claim.** Whoever starts a held run first makes its claim,
//! `held/N/claim.json` (its process, when that process started, its host, when, and who: the
//! drain of a window, or a person by hand), as a file linked into place without replacing, so
//! the system gives it to one caller alone. The one refused starts nothing. The claim stays:
//! it is what tells a later reader the run was started, and a drain that finds one whose
//! process is gone with no `ended` ends the run as lost, once, and never starts it again. A
//! claim made on another host (the state on a shared home) is never judged by a process of
//! this one: such a run is left alone, and said so.
//!
//! **The child `lt run` writes the run's events** (`running`, then `ended` with its exit), so
//! a run started by hand is recorded as one a drain started. It runs with the environment the
//! run was held with (`env_for`), in its directory, and through the queue as any `lt run
//! --queue` does; its start and run lines keep the held run's number, window, the minutes it
//! was held and what it is for.
//!
//! **What a drain trusts.** It reads from the project what any use reads, its configuration
//! and its shims' definitions under the allow rule, and nothing else: the command, its
//! directory and its environment are what was held, from the user's own state. A project file
//! that was allowed and has changed since is no agreement: the drain refuses, naming it, and
//! the runs stay held. A drain under another `LINEAR_TIME_CONFIG` than the runs were held
//! under is refused too.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Entry, State};
use crate::bail;
use crate::clock::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::queue::window::{Opening, Window};

const CLAIM: &str = "claim.json";
const LOG: &str = "log";

/// `held/N/claim.json`: who started the run, made once.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    pub pid: u32,
    #[serde(default)]
    pub pid_start: Option<u64>,
    pub host: String,
    pub t: f64,
    pub by: String,
}

impl Claim {
    /// Whether its process still lives, as recorded (a pid used again is not it).
    fn lives(&self) -> bool {
        match self.pid_start {
            Some(was) => fsutil::process_started(self.pid) == Some(was),
            None => fsutil::pid_alive(i64::from(self.pid)),
        }
    }
}

fn run_dir(state: &Path, id: u64) -> Result<PathBuf> {
    super::run_dir(&super::dir_in(state), id)
}

/// A run's claim, where one has been made.
pub fn claim_of(state: &Path, id: u64) -> Option<Claim> {
    let text = std::fs::read_to_string(run_dir(state, id).ok()?.join(CLAIM)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Who a run's `by` names, as a person reads it: `hand`, or `drain night` for `drain:night`.
fn by_words(by: &str) -> String {
    by.replacen(':', " ", 1)
}

/// A test's point in a start (debug builds alone, as the record's own kill points are):
/// `LT_TEST_HELD_STOP=<point>` stops the starter dead there, as a kill would;
/// `LT_TEST_HELD_PAUSE=<point>:<file>` makes `<file>.ready` and waits there (a minute at most)
/// until `<file>` is made, so a test can change the world between two steps.
fn test_point(point: &str) {
    if crate::test_var("LT_TEST_HELD_STOP").is_some_and(|v| v == point) {
        std::process::exit(9);
    }
    let Some(v) = crate::test_var("LT_TEST_HELD_PAUSE") else {
        return;
    };
    let v = v.to_string_lossy().into_owned();
    let Some((at, file)) = v.split_once(':') else {
        return;
    };
    if at != point {
        return;
    }
    // write: a test's own file, named by the test, in a debug build alone
    let _ = std::fs::write(format!("{file}.ready"), "");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !std::fs::exists(file).unwrap_or(false) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `lt run --held-run N [--held-by drain:W]`: the held run started, by its claim; its exit.
pub fn cmd_held_run(id: &str, by: Option<&str>, ask: crate::queue::Ask) -> Result<i32> {
    let c = crate::config::load(true)?;
    let n = super::id_of(id)?;
    let Some(e) = super::read(&c.state_dir, n)? else {
        bail!("no held run #{n} here (`lt queue held` lists them)");
    };
    if e.state.left_alone() {
        bail!("{} is {}", e.tag(), e.state.alone_words());
    }
    let clock = c.clock()?;
    let claimed = |o: Option<Claim>| {
        format!(
            "{} is claimed{}: one starter a run",
            e.tag(),
            o.map_or_else(String::new, |o| format!(
                " by pid {} on {}, started by {} at {}",
                o.pid,
                o.host,
                by_words(&o.by),
                clock.show(o.t, None)
            ))
        )
    };
    // Going, or claimed and not yet going: another starter has it.
    if e.state == State::Running || (e.state == State::Held && claim_of(&c.state_dir, n).is_some())
    {
        bail!("{}", claimed(claim_of(&c.state_dir, n)));
    }
    if e.state != State::Held {
        bail!(
            "{} is {}: a held run is started once (`lt queue show {n}`)",
            e.tag(),
            e.state.word()
        );
    }
    let state = crate::state::ensure(&c.root)?;
    let by = by.unwrap_or("hand").to_string();
    let me = std::process::id();
    let claim = Claim {
        pid: me,
        pid_start: fsutil::process_started(me),
        host: fsutil::hostname(),
        t: clock.epoch(),
        by: by.clone(),
    };
    let text = serde_json::to_vec(&claim).map_err(|e| Error(e.to_string()))?;
    test_point("claim");
    if !fsutil::write_new(&run_dir(&state, n)?.join(CLAIM), &text)? {
        bail!("{}", claimed(claim_of(&state, n)));
    }
    test_point("claimed");
    let run = &e.run;
    let dir = match where_to_run(&c, &state, &e)? {
        Ok(d) => d,
        Err(why) => bail!("{why}: not run"),
    };
    test_point("enter");
    // The environment it was held with, over this one; then its directory.
    let shims = state.join("shims");
    for (k, v) in super::env_for(run, Some(&shims)) {
        // SAFETY: no thread of lt's runs yet (none is started before a run's command), so
        // nothing reads the environment while it is changed.
        unsafe {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
    }
    // The checkout's own configuration, read from its root under the configuration the run was
    // held with: never one found from the run's directory.
    std::env::set_current_dir(&c.root).map_err(|x| crate::error::io(&c.root, &x))?;
    let mut t = crate::timer::Timer::new(crate::config::load(true)?)?;
    std::env::set_current_dir(&dir).map_err(|x| crate::error::io(&dir, &x))?;
    t.queue_ask = ask;
    let now = t.clock.epoch();
    let mut held = Map::new();
    held.insert("held".into(), json!(n));
    held.insert("window".into(), json!(run.window));
    held.insert(
        "held_minutes".into(),
        json!(((now - run.added) / 60.0 * 10.0).round() / 10.0),
    );
    held.insert(
        "for".into(),
        json!(crate::timer::log::redact_words(&run.for_, &c.log.redact)),
    );
    t.held = held;
    let mut more = Map::new();
    more.insert("pid".into(), json!(me));
    super::event_with(&state, n, "running", now, Some(&by_words(&by)), more)?;
    let began = Instant::now();
    let code = t.run(
        Some(&run.kind),
        &run.argv,
        None,
        None,
        crate::timer::Speech::Stdout,
    );
    let mut more = Map::new();
    more.insert("exit".into(), json!(code));
    more.insert(
        "minutes".into(),
        json!((began.elapsed().as_secs_f64() / 60.0 * 1000.0).round() / 1000.0),
    );
    super::event_with(&state, n, "ended", clock.epoch(), None, more)?;
    test_point("ended");
    Ok(code)
}

/// Where a held run would run now, or why it will not: a directory that leads out of the
/// checkout, or is gone, ends the run (`left`, why `outside` or `gone`), so it is not tried at
/// every opening; a person holds it again from where it should run.
fn where_to_run(
    c: &Config,
    state: &Path,
    e: &Entry,
) -> Result<std::result::Result<PathBuf, String>> {
    let (why, words) = match super::run_dir_of(&c.root, &e.run)? {
        super::RunDir::At(d) => return Ok(Ok(d)),
        super::RunDir::Outside => ("outside", "now leads outside the project"),
        super::RunDir::Gone => ("gone", "is gone"),
    };
    let clock = c.clock()?;
    let now = clock.epoch();
    let mut more = Map::new();
    more.insert("why".into(), json!(why));
    super::event_with(state, e.run.id, "left", now, None, more)?;
    let line = json!({"event": "left", "kind": e.run.kind, "class": Value::Null, "group": e.run.group,
        "why": why, "waited_minutes": ((now - e.run.added) / 60.0 * 100.0).round() / 100.0,
        "t": (now * 10.0).round() / 10.0, "held": e.run.id, "window": e.run.window});
    crate::timer::Timer::new(c.clone())?.append(&line, "starts")?;
    Ok(Err(format!(
        "{} left: its directory {} {words}; hold it again from where it should run",
        e.tag(),
        e.run.dir
    )))
}

/// `lt queue log N`: a held run's output, as its drain kept it.
pub fn cmd_log(c: &Config, id: &str) -> Result<()> {
    let n = super::id_of(id)?;
    let path = run_dir(&c.state_dir, n)?.join(LOG);
    match std::fs::read(&path) {
        Ok(b) => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(&b);
            Ok(())
        }
        Err(_) => bail!(
            "#{n} has no output kept: a drain keeps a run's output; one started by hand writes it where it was started"
        ),
    }
}

/// A project file allowed and changed since: no agreement to drain under.
fn changed_since_allowed(c: &Config) -> Result<()> {
    if let Some(f) = c.levels.files.iter().find(|f| f.changed_since_allowed) {
        bail!(
            "{} has changed since it was allowed, so its runs are not drained under it: read it, then `lt allow` (they stay held meanwhile)",
            f.path.display()
        );
    }
    Ok(())
}

/// `lt queue drain [--window W]`: each window's held runs (or the one named), started in
/// their order inside it; 1 where a run failed.
pub fn cmd_drain(c: &Config, only: Option<&str>) -> Result<i32> {
    if c.queue.held_off {
        bail!("runs are not held here: [queue.held] enabled = false, so none is drained");
    }
    let state = crate::state::ensure(&c.root)?;
    super::drain_under(&state, super::config_here().as_deref())?;
    changed_since_allowed(c)?;
    let clock = c.clock()?;
    let ws: Vec<&Window> = match only {
        Some(_) => vec![super::commands::window(c, only)?],
        None => c.queue.windows.values().collect(),
    };
    let mut failed = false;
    for w in ws {
        failed |= drain_window(c, &state, w, &clock)?;
    }
    Ok(i32::from(failed))
}

/// The latest opening of `w` that has ended (its `until` passed) by `now`, within the week.
fn passed(w: &Window, clock: &Clock, now: f64) -> Option<Opening> {
    (1..=8)
        .filter_map(|d| w.opening(clock, now - f64::from(d) * 86_400.0))
        .filter(|o| o.until <= now)
        .max_by(|a, b| a.until.total_cmp(&b.until))
}

/// One window drained under its lock; whether a run failed.
fn drain_window(c: &Config, state: &Path, w: &Window, clock: &Clock) -> Result<bool> {
    let drains = super::dir_in(state).join("drain");
    fsutil::make_dir(&drains)?;
    let name = crate::name::Name::<crate::name::of::Window>::checked(&w.name)?;
    let lock_at = name.file_in(&drains, ".lock");
    let pid_at = name.file_in(&drains, ".pid");
    let Some(_lock) = fsutil::Lock::take(&lock_at, Duration::ZERO)? else {
        let pid = std::fs::read_to_string(&pid_at).unwrap_or_default();
        bail!(
            "the window {} is being drained by pid {}: one drain a window",
            w.name,
            pid.trim()
        );
    };
    fsutil::write_by_rename(&pid_at, std::process::id().to_string().as_bytes())?;
    let now = clock.epoch();
    let mine = |e: &Entry| e.run.window == w.name;
    let mut alone = vec![];
    // Runs started and not ended: going, lost, or another host's.
    for e in super::list(state)?.iter().filter(|e| mine(e)) {
        if e.state.left_alone() {
            alone.push(format!("left alone: {} ({})", e.tag(), e.state.word()));
            continue;
        }
        if !matches!(e.state, State::Held | State::Running) {
            continue;
        }
        let Some(cl) = claim_of(state, e.run.id) else {
            continue;
        };
        if cl.host != fsutil::hostname() {
            alone.push(format!(
                "{} is claimed on {}: left alone here",
                e.tag(),
                cl.host
            ));
        } else if !cl.lives() {
            let mut more = Map::new();
            more.insert("exit".into(), Value::Null);
            more.insert("lost".into(), json!(true));
            super::event_with(state, e.run.id, "ended", now, None, more)?;
            println!(
                "{} ended as lost: its starter (pid {}) is gone; it is not started again",
                e.tag(),
                cl.pid
            );
        }
    }
    let startable = |state: &Path| -> Result<Vec<Entry>> {
        Ok(super::list(state)?
            .into_iter()
            .filter(|e| mine(e) && e.state == State::Held && claim_of(state, e.run.id).is_none())
            .collect())
    };
    let going_now = w.opening(clock, now).filter(|o| o.open <= now);
    let mut failed = false;
    match going_now {
        None => {
            if let Some(prev) = passed(w, clock, now) {
                for e in startable(state)?
                    .iter()
                    .filter(|e| e.run.added < prev.until)
                {
                    left_until(c, state, e, prev, now)?;
                }
            }
            if let Some(next) = w.opening(clock, now) {
                println!(
                    "the window {} opens {}: nothing started",
                    w.name,
                    clock.show(next.open, None)
                );
            }
        }
        Some(o) => failed = run_window(c, state, w, clock, o)?,
    }
    for l in alone {
        println!("{l}");
    }
    Ok(failed)
}

/// The window's runs started in their order, `at_once` at a time, until none is left or
/// `until` passes; whether one failed.
fn run_window(
    conf: &Config,
    state: &Path,
    w: &Window,
    clock: &Clock,
    open: Opening,
) -> Result<bool> {
    let lanes = usize::try_from(w.at_once.max(1)).unwrap_or(1);
    let exe = std::env::current_exe().map_err(|e| Error(format!("this lt's own path: {e}")))?;
    let mut going: Vec<(Entry, Child, Instant)> = vec![];
    let mut failed = false;
    let mut started: Vec<u64> = vec![];
    loop {
        // Those ended, said.
        let mut i = 0;
        while i < going.len() {
            if let Ok(Some(st)) = going[i].1.try_wait() {
                let (e, _, began) = going.remove(i);
                let code = st.code().unwrap_or_else(|| {
                    use std::os::unix::process::ExitStatusExt;
                    128 + st.signal().unwrap_or(0)
                });
                failed |= code != 0;
                println!(
                    "{} ended {}: exit {code}, took {}",
                    e.tag(),
                    clock.show(clock.epoch(), None),
                    crate::clock::duration(began.elapsed().as_secs_f64() / 60.0, false)
                );
            } else {
                i += 1;
            }
        }
        let now = clock.epoch();
        if going.len() < lanes && now <= open.until {
            // Read again before each start: a run held or cancelled meanwhile is seen.
            let next = super::list(state)?.into_iter().find(|e| {
                e.run.window == w.name
                    && e.state == State::Held
                    && !started.contains(&e.run.id)
                    && claim_of(state, e.run.id).is_none()
            });
            if let Some(e) = next {
                if let Err(why) = where_to_run(conf, state, &e)? {
                    println!("{why}");
                    started.push(e.run.id);
                    continue;
                }
                let log = fsutil::open_append(&run_dir(state, e.run.id)?.join(LOG))?;
                let err = log.try_clone().map_err(|x| Error(x.to_string()))?;
                let child = Command::new(&exe)
                    .args([
                        "run",
                        "--queue",
                        "--held-run",
                        &e.run.id.to_string(),
                        "--held-by",
                        &format!("drain:{}", w.name),
                    ])
                    .current_dir(&conf.root)
                    .stdin(Stdio::null())
                    .stdout(log)
                    .stderr(err)
                    .spawn()
                    .map_err(|x| Error(format!("{} not started: {x}", e.tag())))?;
                println!(
                    "{} {} started {}",
                    e.tag(),
                    e.run.kind,
                    clock.show(now, None)
                );
                started.push(e.run.id);
                going.push((e, child, Instant::now()));
                continue;
            }
        }
        if going.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Past `until` with runs left: said, and kept for the next opening.
    let now = clock.epoch();
    if now > open.until {
        for e in super::list(state)?
            .iter()
            .filter(|e| e.run.window == w.name && e.state == State::Held)
        {
            println!("left for the next opening: {} (until passed)", e.tag());
        }
    }
    Ok(failed)
}

/// A run its window's `until` passed while it was held: said, and one `left` line (and event)
/// for that opening, however often it is said.
fn left_until(c: &Config, state: &Path, e: &Entry, prev: Opening, now: f64) -> Result<()> {
    println!("left for the next opening: {} (until passed)", e.tag());
    let opening = json!(prev.open);
    if e.events.iter().any(|ev| {
        ev.event == "left"
            && ev.more.get("why").and_then(Value::as_str) == Some("until")
            && ev.more.get("opening") == Some(&opening)
    }) {
        return Ok(());
    }
    let mut more = Map::new();
    more.insert("why".into(), json!("until"));
    more.insert("opening".into(), opening);
    super::event_with(state, e.run.id, "left", now, None, more)?;
    let line = json!({"event": "left", "kind": e.run.kind, "class": Value::Null, "group": e.run.group,
        "why": "until", "waited_minutes": ((now - e.run.added) / 60.0 * 100.0).round() / 100.0,
        "t": (now * 10.0).round() / 10.0, "held": e.run.id, "window": e.run.window});
    crate::timer::Timer::new(c.clone())?.append(&line, "starts")
}
