// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue.held] on_end`: a program run once after each attempt of a held run ends, by whatever
//! writes that end: the run's starter (`ended`, or `stopped` where a `cancel --running` came
//! first), a drain that ends a run whose starter is gone (`lost`), a starter that finds the run's
//! directory gone or leading outside (`left`), and a `cancel --running` that stopped the run's
//! group itself, its starter gone (`stopped`). Never for a `left` that keeps the run held: nothing
//! is over for its asker.
//!
//! **Words, never a shell:** its program and arguments as given, each placeholder filled as text
//! (`queue::on_end`), none read again, and none able to begin an argument with `-`. It runs in
//! the checkout's root, with the environment the held run got and `LINEAR_TIME_DEPTH=1`, in a
//! session of its own, its input empty; whoever starts it waits for it at most a minute, then
//! stops its group as a run is stopped. **Nothing of the run changes by it:** its words go to
//! `hook.log` in the run's directory, its exit to a mark (`marks.jsonl`, `"mark": "hook"`), and
//! a failure is said. **No hook from a hook:** one is run at depth 1, and nothing at a depth
//! above 0 runs one, so a held run started from inside a hook, or from a held run's command,
//! runs none.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::Entry;
use crate::config::Config;
use crate::fsutil;

/// How long a hook is waited for before it is stopped.
const LIMIT: Duration = Duration::from_secs(60);
/// The hook's words, in the run's directory.
pub const LOG: &str = "hook.log";

/// How an attempt ended, as the hook is told: its state's word and its exit, where it has one.
pub struct End<'a> {
    pub state: &'a str,
    pub exit: Option<i64>,
}

static NESTED: OnceLock<bool> = OnceLock::new();

/// Whether this lt runs inside a timed run or a hook (`LINEAR_TIME_DEPTH` above 0), as it was
/// started: then it runs no hook. Read once, before a starter takes its run's own variables.
pub fn nested() -> bool {
    *NESTED.get_or_init(|| {
        crate::own_var("LINEAR_TIME_DEPTH")
            .and_then(|d| d.parse::<u32>().ok())
            .unwrap_or(0)
            > 0
    })
}

/// The file not allowed whose `on_end` waits for `lt allow`, where one does.
pub fn held_back(c: &Config) -> Option<&Path> {
    c.levels
        .held
        .iter()
        .find(|h| h.key == "queue.held.on_end")
        .map(|h| h.path.as_path())
}

/// What is said of a held-back `on_end`.
pub fn held_back_words(file: &Path) -> String {
    format!(
        "[queue.held] on_end in {} waits for `lt allow`: no held run's end runs it until then",
        file.display()
    )
}

/// `on_end` run for the attempt `k` of `e`, which ended as `end`, where it is set and this lt
/// is not nested; its exit kept on a mark, a failure said. Never fails: nothing of the run
/// changes by it.
pub fn on_end(c: &Config, state: &Path, e: &Entry, k: Option<u64>, end: &End) {
    if nested() {
        return;
    }
    if let Some(f) = held_back(c) {
        eprintln!("lt: {}", held_back_words(f));
    }
    let Some(words) = &c.queue.held_on_end else {
        return;
    };
    let Ok(dir) = super::run_dir(&super::dir_in(state), e.run.id) else {
        return;
    };
    let report = dir.join("report.md");
    let values = [
        ("id", e.run.id.to_string()),
        ("asker", e.run.asker.clone().unwrap_or_default()),
        ("exit", end.exit.map(|x| x.to_string()).unwrap_or_default()),
        ("state", end.state.to_string()),
        (
            "report",
            if report.is_file() {
                report.display().to_string()
            } else {
                String::new()
            },
        ),
    ];
    let t = c.clock().map_or(0.0, |clock| clock.epoch());
    let mut mark = json!({"mark": "hook", "t": t, "attempt": k, "hook": "on_end",
        "exit": Value::Null, "stopped": false});
    match crate::queue::on_end::filled(words, &values) {
        Err(why) => mark["error"] = json!(why),
        Ok(argv) => match run(c, state, e, &dir, &argv) {
            Ok((exit, stopped)) => {
                mark["exit"] = json!(exit);
                mark["stopped"] = json!(stopped);
            }
            Err(why) => mark["error"] = json!(why),
        },
    }
    let _ = super::marks::append_value(state, e.run.id, &mark);
    if let Some(w) = failure(&mark) {
        eprintln!("lt: {}'s {w}", e.tag());
    }
}

/// The hook started and waited for: its exit (None where a signal ended it) and whether it was
/// stopped at its limit.
fn run(
    c: &Config,
    state: &Path,
    e: &Entry,
    dir: &Path,
    argv: &[String],
) -> std::result::Result<(Option<i64>, bool), String> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let log = dir.join(LOG);
    let _ = fsutil::cut_to_tail(&log, super::wait::LOG_MAX, super::wait::LOG_MAX / 4);
    let _ = fsutil::append_line(
        &log,
        &format!(
            "--- on_end, attempt {}, {}",
            super::marks::outcome_attempt(&e.events)
                .map_or_else(|| "none".into(), |k| k.to_string()),
            c.clock()
                .map(|k| k.show(k.epoch(), None))
                .unwrap_or_default()
        ),
    );
    let out = fsutil::open_append(&log).map_err(|x| x.to_string())?;
    let err = out.try_clone().map_err(|x| x.to_string())?;
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(&c.root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    for (k, v) in super::env_for(&e.run, Some(&state.join("shims"))) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    cmd.env("LINEAR_TIME_DEPTH", "1");
    // SAFETY: setsid is safe between fork and exec, and touches the child alone.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|x| format!("{} could not be started: {x}", argv[0]))?;
    let limit = crate::test_var("LT_TEST_HOOK_LIMIT")
        .and_then(|v| v.to_str().and_then(|s| s.parse::<u64>().ok()))
        .map_or(LIMIT, Duration::from_secs);
    let status = |s: std::process::ExitStatus| {
        Some(i64::from(
            s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        ))
    };
    if let Some(s) = wait_for(&mut child, limit) {
        return Ok((status(s), false));
    }
    // Past its limit: its group stopped as a run's is, TERM and then KILL.
    let group = libc::pid_t::try_from(child.id()).unwrap_or(0);
    if group > 1 {
        // SAFETY: killpg signals the hook's own group alone: it leads it (setsid), and is not
        // yet reaped, so the id is still its.
        unsafe { libc::killpg(group, libc::SIGTERM) };
    }
    let grace = Duration::from_secs_f64(c.stop_grace.max(0.0));
    if wait_for(&mut child, grace).is_none() && group > 1 {
        // SAFETY: as above.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    let _ = child.wait();
    Ok((None, true))
}

/// The child's end, waited for `limit` at most.
fn wait_for(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        if let Ok(Some(s)) = child.try_wait() {
            return Some(s);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// What is said of a hook's mark that did not go well: not run, stopped, or a failing exit.
fn failure(mark: &Value) -> Option<String> {
    if let Some(why) = mark["error"].as_str() {
        return Some(format!("on_end was not run: {why}"));
    }
    if mark["stopped"] == true {
        return Some(format!(
            "on_end ran past its limit and was stopped (its words in {LOG})"
        ));
    }
    mark["exit"]
        .as_i64()
        .filter(|x| *x != 0)
        .map(|x| format!("on_end exited {x} (its words in {LOG})"))
}

/// The latest hook mark of `e` that `of` takes.
fn latest(state: &Path, e: &Entry, of: impl Fn(&Value) -> bool) -> Option<Value> {
    super::marks::raw(state, e.run.id)
        .into_iter()
        .rev()
        .find(|m| m["mark"] == "hook" && of(m))
}

/// What a drain says of the hook of the attempt that just ended, where it did not go well (its
/// starter's words went to the run's log).
pub fn said_after(state: &Path, e: &Entry) -> Option<String> {
    let k = super::marks::outcome_attempt(&e.events);
    latest(state, e, |m| m["attempt"].as_u64() == k)
        .as_ref()
        .and_then(failure)
        .map(|w| format!("{}'s {w}", e.tag()))
}

/// What `show` says of the latest hook: `on_end: exit 0`, or how it failed.
pub fn show_line(state: &Path, e: &Entry) -> Option<String> {
    let m = latest(state, e, |_| true)?;
    Some(if let Some(why) = m["error"].as_str() {
        format!("on_end: not run: {why}")
    } else if m["stopped"] == true {
        format!("on_end: stopped past its limit ({LOG})")
    } else {
        match m["exit"].as_i64() {
            Some(0) => "on_end: exit 0".to_string(),
            Some(x) => format!("on_end: exit {x} ({LOG})"),
            None => format!("on_end: no exit ({LOG})"),
        }
    })
}

/// `lt doctor`'s word on `on_end`: a program it cannot find (an absolute path that is no
/// runnable file, or a bare name in no absolute `PATH` directory, past lt's shims). A path
/// relative to the root is not looked at here.
pub fn doctor(id: &'static str, c: &Config) -> Vec<crate::doctor::Finding> {
    use std::os::unix::fs::PermissionsExt;
    let Some(program) = c.queue.held_on_end.as_ref().and_then(|w| w.first()) else {
        return vec![];
    };
    let runnable = |m: std::io::Result<std::fs::Metadata>| {
        m.is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let found = if program.starts_with('/') {
        runnable(std::fs::metadata(program))
    } else if program.contains('/') {
        true
    } else {
        let lt = crate::shims::lt_exe().unwrap_or_default();
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.is_absolute())
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(|entries| entries.flatten())
            .filter(|f| f.file_name().to_str() == Some(program.as_str()))
            .any(|f| {
                runnable(std::fs::metadata(f.path())) && !crate::shims::is_shim(&f.path(), &lt)
            })
    };
    if found {
        return vec![];
    }
    vec![
        crate::doctor::Finding::warn(
            id,
            format!("[queue.held] on_end's program {program:?} is not found here"),
            "each held run's end tries to run it, and says it could not be started",
        )
        .fix("put the program on PATH, or name it by its absolute path"),
    ]
}
