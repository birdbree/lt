// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await` on runs held for later: a held run (`#N`) waited on through its window in every
//! mode, a window (`--window W`) to its opening and to its runs' end, and a run deferred by its
//! class, which named by its id, its kind or as the last will not run now (77) and says its
//! number. The clock is the tests' own, read from a file, so a drain and the waits read one time.

#![cfg(feature = "held")]

mod common;

use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::{MadeUp, Out, Project};

/// The window: from 00:05 to 08:30 each day, in UTC.
const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";
/// A class of `ci` that defers its runs to the night.
const DEFER: &str =
    "[queue]\nenabled = true\n[queue.classes.heavy]\nkinds = [\"ci\"]\ndefer = \"night\"\n";
/// Before the window (the day the runs are held).
const BEFORE: &str = "2031-03-04T10:00:00Z";
/// Inside the night after.
const IN_NIGHT: &str = "2031-03-05T00:10:00Z";

/// A project with the night window, its file allowed, five runs of `ci` of a minute in its
/// record, and the clock read from a file set to `BEFORE`.
fn project(extra: &str) -> Project {
    let mut p = Project::new(Some(&format!("{NIGHT}{extra}")));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p.ok(&["allow", "--yes"]);
    set_clock(&p, BEFORE);
    let v = format!("@{}", p.path().join("clock").display());
    for (k, val) in &mut p.env {
        if k == "LINEAR_TIME_TEST_NOW" {
            *val = v.clone();
        }
    }
    p
}

fn set_clock(p: &Project, at: &str) {
    std::fs::write(p.path().join("clock.new"), at).unwrap();
    std::fs::rename(p.path().join("clock.new"), p.path().join("clock")).unwrap();
}

/// `lt await ARGS` started and not waited on.
fn awaiting(p: &Project, args: &[&str]) -> Child {
    let mut all = vec!["await"];
    all.extend_from_slice(args);
    p.command(&all)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// A started `lt await`, waited on a minute at most.
fn finish(mut c: Child) -> Out {
    let t = Instant::now();
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > Duration::from_secs(60) {
            let _ = c.kill();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let o = c.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn awaited(p: &Project, args: &[&str]) -> Out {
    finish(awaiting(p, args))
}

/// A run of `ci` held for the night, its command a short sleep.
fn hold(p: &Project) {
    p.ok(&["queue", "hold", "--for", "a test", "ci", "--", "sleep", "1"]);
}

/// A held run is waited on through its window: before it opens, any wait ends at `--max`
/// saying it is held for the window; once drained, `--until started` wakes at its start and a
/// wait on it says it ended.
#[test]
fn a_held_run_is_waited_on_through_its_window() {
    let p = project("");
    hold(&p);
    let mut wrong = vec![];
    for until in ["estimate", "ended", "started"] {
        let out = awaited(&p, &["--until", until, "--max", "2s", "#1"]);
        if out.code != 124
            || !out
                .stdout
                .starts_with("the wait's maximum passed: #1 ci held for the window night")
        {
            wrong.push(format!(
                "{until} before: {} {}{}",
                out.code, out.stdout, out.stderr
            ));
        }
    }
    set_clock(&p, IN_NIGHT);
    let started = awaiting(&p, &["--until", "started", "#1"]);
    std::thread::sleep(Duration::from_secs(1));
    let drain = p.run(&["queue", "drain"], None);
    if drain.code != 0 {
        wrong.push(format!("drain: {} {}", drain.code, drain.stderr));
    }
    let out = finish(started);
    if out.code != 0 || !out.stdout.starts_with("started: #1 ci") {
        wrong.push(format!(
            "started: {} {}{}",
            out.code, out.stdout, out.stderr
        ));
    }
    let out = awaited(&p, &["#1"]);
    if out.code != 0 || !out.stdout.starts_with("ended: #1 ci") || !out.stdout.contains("exit 0") {
        wrong.push(format!("ended: {} {}{}", out.code, out.stdout, out.stderr));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A held run cancelled will not run: 77, said so. A number that is no held run is not found.
#[test]
fn a_cancelled_held_run_will_not_run() {
    let p = project("");
    hold(&p);
    p.ok(&["queue", "cancel", "1"]);
    let out = awaited(&p, &["#1"]);
    assert_eq!(out.code, 77, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.starts_with("never ran: #1 ci was cancelled"),
        "{}",
        out.stdout
    );
    let out = awaited(&p, &["#9"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
}

/// A run its class deferred, named by its id, its kind or as the last, will not run now: 77,
/// its line naming its number and window, whatever `--until` asks. Only `#N` waits through
/// the window.
#[test]
fn a_deferred_run_is_77_naming_its_number() {
    let p = project(DEFER);
    let out = p.run(&["run", "ci", "--", "true"], None);
    assert_eq!(out.code, 77, "{}{}", out.stdout, out.stderr);
    let run: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
    )
    .unwrap();
    let id = run["deferred"]["run"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(id.len(), 12, "the deferral keeps its run's id: {run}");
    let mut wrong = vec![];
    for args in [
        vec![id.as_str()],
        vec!["ci"],
        vec![],
        vec!["--until", "started", id.as_str()],
    ] {
        let out = awaited(&p, &args);
        if out.code != 77
            || !out.stdout.contains("deferred to the window night as #1")
            || !out.stdout.contains(&id)
        {
            wrong.push(format!(
                "{args:?}: {} {}{}",
                out.code, out.stdout, out.stderr
            ));
        }
    }
    let out = awaited(&p, &["--max", "2s", "#1"]);
    if out.code != 124 {
        wrong.push(format!("#1: {} {}", out.code, out.stdout));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A window: `--until started` wakes at its opening; `--until ended` when its runs are over;
/// one not set is not found; before it opens, `--max` ends the wait.
#[test]
fn a_window_to_its_opening_and_its_runs_end() {
    let p = project("");
    hold(&p);
    let mut wrong = vec![];
    let out = awaited(
        &p,
        &["--window", "night", "--until", "started", "--max", "2s"],
    );
    if out.code != 124 || !out.stdout.contains("the window night") {
        wrong.push(format!("before: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let opened = awaiting(&p, &["--window", "night", "--until", "started"]);
    std::thread::sleep(Duration::from_secs(1));
    set_clock(&p, IN_NIGHT);
    let out = finish(opened);
    if out.code != 0 || !out.stdout.starts_with("opened: the window night") {
        wrong.push(format!("opened: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let over = awaiting(&p, &["--window", "night", "--until", "ended"]);
    std::thread::sleep(Duration::from_secs(1));
    let _ = p.run(&["queue", "drain"], None);
    let out = finish(over);
    if out.code != 0 || !out.stdout.starts_with("over: the window night") {
        wrong.push(format!("over: {} {}{}", out.code, out.stdout, out.stderr));
    }
    let out = awaited(&p, &["--window", "day"]);
    if out.code != 2 {
        wrong.push(format!(
            "no window: {} {}{}",
            out.code, out.stdout, out.stderr
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
