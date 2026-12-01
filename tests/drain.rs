// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draining a window by hand (`lt queue drain`), and starting one held run (`lt run --held-run
//! N`): the order and the lanes, `until`, the claim that lets one starter alone start a run,
//! the lost run after a starter died, the drain's lock, the environment a held run gets, a
//! later lt's runs left alone, the configuration they were held under, a project file changed
//! since it was allowed, and the state's counts of held runs. Each test says the rule it pins.
//!
//! Every lt here runs on the stood-still clock, moved by the test between calls (`at`); a
//! held run's command is a shell line, run in the project's root, that writes what it did to
//! a file there (`trace`) and, where the test must hold it going, waits for a file (`gate`).

#![cfg(feature = "held")]

mod common;

use common::{MadeUp, Out, Project};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// The window every test drains: from 00:05 to 08:30 each day, in UTC.
const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";
/// Inside the night after the stood-still clock's day (it is 2031-03-04 10:00 when runs are
/// held): 850 minutes after they were held.
const IN_NIGHT: &str = "2031-03-05T00:10:00Z";
/// Past that night's `until`.
const PAST_UNTIL: &str = "2031-03-05T09:00:00Z";
/// Inside the next night.
const NEXT_NIGHT: &str = "2031-03-06T00:10:00Z";

fn project(config: &str) -> Project {
    let p = Project::new(Some(config));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 1.0));
    }
    p
}

/// `lt` with these arguments at the moment `now` (the faked clock), waited on.
fn at(p: &Project, now: &str, args: &[&str]) -> Out {
    out(&p
        .command(args)
        .env("LINEAR_TIME_TEST_NOW", now)
        .output()
        .unwrap())
}

fn out(o: &std::process::Output) -> Out {
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// `lt` started at `now` and not waited on (a drain held going by a gate).
fn spawn(p: &Project, now: &str, args: &[&str]) -> Child {
    p.command(args)
        .env("LINEAR_TIME_TEST_NOW", now)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !ready() {
        assert!(Instant::now() < deadline, "waited two minutes: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Hold a run of `ci` whose command is the shell line `line`, with `--for` the given words.
fn hold(p: &Project, for_: &str, line: &str) {
    p.ok(&["queue", "hold", "--for", for_, "ci", "--", "sh", "-c", line]);
}

/// A line that writes `NAME began` and `NAME ended` to `trace`, a moment apart.
fn traced(name: &str) -> String {
    format!("echo {name} began >> trace; sleep 0.4; echo {name} ended >> trace")
}

/// A line that writes `NAME began`, waits (up to 10 s) until two runs have begun, then writes
/// `NAME ended`: two runs side by side overlap whatever the machine's speed, and a run alone
/// only waits out the bound.
fn paired(name: &str) -> String {
    format!(
        "echo {name} began >> trace; i=0; while [ $(grep -c began trace) -lt 2 ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done; echo {name} ended >> trace"
    )
}

/// A line that waits until the file `gate` is there, then writes `NAME ended` to `trace`.
fn gated(name: &str) -> String {
    format!("while [ ! -e gate ]; do sleep 0.05; done; echo {name} ended >> trace")
}

fn trace(p: &Project) -> Vec<String> {
    std::fs::read_to_string(p.path().join("trace"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn events(p: &Project, n: u32) -> Vec<serde_json::Value> {
    std::fs::read_to_string(p.state_dir().join(format!("held/{n}/events.jsonl")))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn claim(p: &Project, n: u32) -> std::path::PathBuf {
    p.state_dir().join(format!("held/{n}/claim.json"))
}

/// The start lines (the user's state) of `event` `left`.
fn left_lines(p: &Project) -> Vec<serde_json::Value> {
    p.lines("starts")
        .into_iter()
        .filter(|l| l["event"] == "left")
        .collect()
}

/// Inside the window, `drain` runs the held runs in
/// their order, one at a time (`at_once = 1`), each as `lt run` runs one, with the held run's
/// number, window, minutes held and purpose on its start line and its run line; each run's
/// output is in `held/N/log` (`lt queue log N`); `show` says it ended, its exit and how long.
#[test]
fn drain_runs_the_held_runs_in_order_and_records_them_as_held() {
    let p = project(NIGHT);
    hold(&p, "first", &traced("one"));
    hold(&p, "second", &format!("{}; echo to-the-log", traced("two")));
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("#1 ci started"), "{}", o.stdout);
    assert!(
        o.stdout.contains("#1 ended") && o.stdout.contains("exit 0"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("#2 ci started"), "{}", o.stdout);
    assert_eq!(
        trace(&p),
        ["one began", "one ended", "two began", "two ended"],
        "in order, one at a time"
    );
    for lines in [p.lines("starts"), p.lines("runs")] {
        let one = lines
            .iter()
            .find(|l| l["held"] == 1 && l["event"] != "left")
            .unwrap_or_else(|| panic!("no line of #1: {lines:?}"));
        assert_eq!(one["window"], "night", "{one}");
        assert_eq!(one["for"], "first", "{one}");
        assert_eq!(one["held_minutes"].as_f64(), Some(850.0), "{one}");
        assert_eq!(one["kind"], "ci", "{one}");
    }
    let log = p.ok(&["queue", "log", "2"]);
    assert!(log.contains("to-the-log"), "{log}");
    let show = p.ok(&["queue", "show", "1"]);
    assert!(show.contains("#1 ci: ended"), "{show}");
    assert!(show.contains("exit 0"), "{show}");
    assert!(show.contains("by drain night"), "{show}");
    // Drained: a second drain finds nothing to start.
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(!o.stdout.contains("started"), "{}", o.stdout);
}

/// A drain whose run failed exits 1; the run's own exit is in its events.
#[test]
fn a_failed_held_run_makes_the_drain_exit_one() {
    let p = project(NIGHT);
    hold(&p, "fails", "exit 3");
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 1, "{}", o.stderr);
    let ended = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "ended")
        .unwrap();
    assert_eq!(ended["exit"], 3, "{ended}");
}

/// `at_once = 2`: two go at once, never three. (Each run still waits its turn in the queue,
/// so its class here lets four go.)
#[test]
fn at_once_two_runs_two_side_by_side_and_never_three() {
    let p = project(&format!(
        "{NIGHT}at_once = 2\n[queue.classes.light]\nkinds = [\"ci\"]\nat_once = 4\n"
    ));
    for n in ["a", "b", "c"] {
        hold(&p, n, &paired(n));
    }
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let (mut going, mut most) = (0, 0);
    for l in trace(&p) {
        if l.ends_with("began") {
            going += 1;
            most = most.max(going);
        } else {
            going -= 1;
        }
    }
    assert_eq!(most, 2, "{:?}", trace(&p));
}

/// Past `until` nothing starts, and a run left keeps one `left` line (`why: "until"`) and
/// stays held: the run left is said, gets one `left` line
/// whatever the number of drains, stays held, and the next opening starts it.
#[test]
fn past_until_nothing_starts_and_the_next_opening_takes_it() {
    let p = project(NIGHT);
    hold(&p, "late", &traced("late"));
    for _ in 0..2 {
        let o = at(&p, PAST_UNTIL, &["queue", "drain"]);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(
            o.stdout
                .contains("left for the next opening: #1 (until passed)"),
            "{}",
            o.stdout
        );
    }
    assert_eq!(trace(&p), Vec::<String>::new());
    let left = left_lines(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "until");
    assert_eq!(left[0]["held"], 1);
    assert_eq!(left[0]["window"], "night");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: held"));
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(trace(&p), ["late began", "late ended"]);
}

/// Outside the window, `drain` says when it opens and starts nothing.
#[test]
fn outside_the_window_drain_says_when_it_opens() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let o = at(&p, "2031-03-04T12:00:00Z", &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("opens 2031-03-05 00:05"), "{}", o.stdout);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// One starter a run, by an exclusive claim (`held/N/claim.json`): `lt run --held-run N` typed by hand
/// runs at once, window or not, its events saying so; a second starter while the first holds
/// the claim starts nothing, exits 2 and names the holder.
#[test]
fn one_starter_a_run_and_by_hand_it_says_so() {
    let p = project(NIGHT);
    hold(&p, "by hand", &gated("hand"));
    // 12:00: outside the window. By hand it runs all the same.
    let first = spawn(&p, "2031-03-04T12:00:00Z", &["run", "--held-run", "1"]);
    until("the first starter's claim", || claim(&p, 1).is_file());
    let o = at(&p, "2031-03-04T12:00:00Z", &["run", "--held-run", "1"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(
        o.stderr.contains("#1 is claimed by pid") && o.stderr.contains("by hand"),
        "{}",
        o.stderr
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(!o.stdout.contains("#1 ci started"), "{}", o.stdout);
    std::fs::write(p.path().join("gate"), "").unwrap();
    let o = out(&first.wait_with_output().unwrap());
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert_eq!(trace(&p), ["hand ended"], "run once");
    let running = events(&p, 1)
        .into_iter()
        .find(|e| e["event"] == "running")
        .unwrap();
    assert_eq!(running["by"], "hand", "{running}");
    // Ended: never started again, by hand or by a drain.
    let o = at(&p, IN_NIGHT, &["run", "--held-run", "1"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("#1 is ended"), "{}", o.stderr);
}

/// A starter that died: a claim whose process is gone and no `ended` is
/// ended as lost by the next drain, once, and never run again; a claim made on another host
/// is never judged by a pid of this one: left alone, with a line.
#[test]
fn a_run_whose_starter_died_is_lost_and_another_hosts_is_left_alone() {
    let p = project(NIGHT);
    hold(&p, "lost", &traced("lost"));
    hold(&p, "elsewhere", &traced("elsewhere"));
    // A process that has ended: its pid names nothing now.
    let mut gone = p.program("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    let here = linear_time::fsutil::hostname();
    for (n, host, pid) in [(1, here.as_str(), pid), (2, "another-host", 1)] {
        std::fs::write(
            claim(&p, n),
            serde_json::json!({"pid": pid, "pid_start": null, "host": host, "t": 1_930_384_900.0, "by": "drain night"}).to_string(),
        )
        .unwrap();
    }
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    assert!(
        o.stdout
            .contains("#2 is claimed on another-host: left alone here"),
        "{}",
        o.stdout
    );
    let ended: Vec<_> = events(&p, 1)
        .into_iter()
        .filter(|e| e["event"] == "ended")
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(
        ended[0]["exit"].is_null() && ended[0]["lost"] == true,
        "{ended:?}"
    );
    assert!(events(&p, 2).iter().all(|e| e["event"] != "ended"));
    at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(
        events(&p, 1)
            .iter()
            .filter(|e| e["event"] == "ended")
            .count(),
        1,
        "ended as lost once"
    );
    assert!(p.ok(&["queue", "show", "1"]).contains("lost"));
}

/// The drain's lock, one a window a checkout: a second drain of the window refuses,
/// naming the first; a drain of another window goes.
#[test]
fn a_second_drain_of_a_window_refuses_and_another_window_goes() {
    // Each run still waits its turn in the queue: its class here lets both go.
    let p = project(&format!(
        "{NIGHT}[queue.windows.early]\nfrom = \"00:00\"\nuntil = \"06:00\"\n[queue.classes.light]\nkinds = [\"ci\"]\nat_once = 4\n"
    ));
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "night",
        "--for",
        "held open",
        "ci",
        "--",
        "sh",
        "-c",
        &gated("night"),
    ]);
    p.ok(&[
        "queue",
        "hold",
        "--window",
        "early",
        "--for",
        "beside",
        "ci",
        "--",
        "sh",
        "-c",
        &traced("early"),
    ]);
    let first = spawn(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    until("the night's run claimed", || claim(&p, 1).is_file());
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "night"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr
            .contains("the window night is being drained by pid"),
        "{}",
        o.stderr
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain", "--window", "early"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).contains(&"early ended".to_string()));
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(out(&first.wait_with_output().unwrap()).code, 0);
}

/// A held run sees a named variable as held, one held unset as
/// unset though the drain's environment has it, and the checkout's shims first on `PATH`.
#[test]
fn a_held_run_runs_with_the_environment_it_was_held_with() {
    let p = project(&format!(
        "{NIGHT}[queue.held]\nenv = [\"LT_KEPT\", \"LT_UNSET\"]\n"
    ));
    p.ok(&["allow", "--yes"]);
    let mut c = p.command(&[
        "queue",
        "hold",
        "--for",
        "env",
        "ci",
        "--",
        "sh",
        "-c",
        "echo kept=${LT_KEPT-none} unset=${LT_UNSET-none} path=$PATH >> trace",
    ]);
    c.env("LT_KEPT", "as-held").env_remove("LT_UNSET");
    assert!(c.status().unwrap().success());
    let o = out(&p
        .command(&["queue", "drain"])
        .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
        .env("LT_KEPT", "the-drains")
        .env("LT_UNSET", "the-drains")
        .output()
        .unwrap());
    assert_eq!(o.code, 0, "{}", o.stderr);
    let line = trace(&p).join("\n");
    assert!(line.contains("kept=as-held"), "{line}");
    assert!(line.contains("unset=none"), "{line}");
    let shims = p.shims_dir().display().to_string();
    assert!(line.contains(&format!("path={shims}:")), "{line}");
}

/// A later lt's runs are left alone: a run of a later version, and one whose last
/// event this lt does not know, are never started; the drain's closing lines name them.
#[test]
fn a_later_form_or_an_unknown_state_is_never_started() {
    let p = project(NIGHT);
    hold(&p, "later", &traced("later"));
    hold(&p, "unknown", &traced("unknown"));
    let held = p.state_dir().join("held");
    let run = held.join("1/run.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&run).unwrap()).unwrap();
    v["version"] = 2.into();
    std::fs::write(&run, v.to_string()).unwrap();
    let ev = held.join("2/events.jsonl");
    let mut text = std::fs::read_to_string(&ev).unwrap();
    text.push_str("{\"event\":\"deferred\",\"t\":1930384900.0}\n");
    std::fs::write(&ev, text).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).is_empty(), "{:?}", trace(&p));
    assert!(
        o.stdout
            .contains("left alone: #1 (held by a later lt (version 2))"),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("left alone: #2 (deferred"),
        "{}",
        o.stdout
    );
    for n in ["1", "2"] {
        assert_eq!(at(&p, IN_NIGHT, &["run", "--held-run", n]).code, 2);
    }
}

/// A run going still counts as held: while a run held under one configuration is
/// running, a hold under another is refused; once it has ended, the record is rewritten.
#[test]
fn a_run_going_keeps_its_configuration_until_it_ends() {
    let p = project(NIGHT);
    hold(&p, "going", &gated("going"));
    let drain = spawn(&p, IN_NIGHT, &["queue", "drain"]);
    until("#1 running", || {
        events(&p, 1).iter().any(|e| e["event"] == "running")
    });
    let file = p.path().join("linear-time.toml").display().to_string();
    let under = |p: &Project| {
        out(&p
            .command(&["queue", "hold", "--for", "b", "ci", "--", "true"])
            .env("LINEAR_TIME_CONFIG", &file)
            .output()
            .unwrap())
    };
    let o = under(&p);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("were held under"), "{}", o.stderr);
    std::fs::write(p.path().join("gate"), "").unwrap();
    assert_eq!(out(&drain.wait_with_output().unwrap()).code, 0);
    let o = under(&p);
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// The runs are drained under the configuration they were
/// held under (`held/config.json`), and a drain under another is refused, naming both.
#[test]
fn a_drain_under_another_configuration_is_refused() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    let file = p.path().join("linear-time.toml").display().to_string();
    let o = out(&p
        .command(&["queue", "drain"])
        .env("LINEAR_TIME_TEST_NOW", IN_NIGHT)
        .env("LINEAR_TIME_CONFIG", &file)
        .output()
        .unwrap());
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains("LINEAR_TIME_CONFIG unset") && o.stderr.contains(&file),
        "{}",
        o.stderr
    );
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// What the drain trusts: a project file allowed and changed since is no
/// agreement to drain under: `drain` refuses, naming it and `lt allow`, and starts nothing;
/// once allowed again, it drains. A file never allowed is read as at any use.
#[test]
fn a_file_changed_since_it_was_allowed_stops_the_drain() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    // Never allowed: drained, as at any use.
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    hold(&p, "y", &traced("y"));
    p.ok(&["allow", "--yes"]);
    let file = p.path().join("linear-time.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}# changed after it was allowed\n")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0);
    assert!(
        o.stderr.contains(&file.display().to_string()) && o.stderr.contains("lt allow"),
        "{}",
        o.stderr
    );
    assert!(!trace(&p).contains(&"y began".to_string()));
    p.ok(&["allow", "--yes"]);
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(trace(&p).contains(&"y ended".to_string()));
}

/// With `[queue.held] enabled = false`, `drain` refuses and nothing starts.
#[test]
fn turned_off_drain_refuses() {
    let p = project(NIGHT);
    hold(&p, "x", &traced("x"));
    p.write(
        "linear-time.toml",
        &format!("root = true\n{NIGHT}[queue.held]\nenabled = false\n"),
    );
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_ne!(o.code, 0);
    assert!(o.stderr.contains("enabled = false"), "{}", o.stderr);
    assert_eq!(trace(&p), Vec::<String>::new());
}

/// Held runs are counted wherever a checkout's state is left behind or taken over: a checkout moved with runs held is said at the next use, with the count; `state
/// list` counts them; `state adopt` lists them.
#[test]
fn a_moved_checkouts_held_runs_are_counted() {
    let p = Project::new(None);
    let old = p.path().join("was/proj");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(
        old.join("linear-time.toml"),
        format!("root = true\n{NIGHT}"),
    )
    .unwrap();
    let o = p.run_at(
        &old,
        &["queue", "hold", "--for", "x", "ci", "--", "true"],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    std::fs::create_dir_all(p.path().join("now")).unwrap();
    let new = p.path().join("now/proj");
    std::fs::rename(&old, &new).unwrap();
    let list = p.run_at(&new, &["state", "list"], None).stdout;
    let line = list
        .lines()
        .find(|l| l.contains("was/proj"))
        .unwrap_or_else(|| panic!("{list}"));
    assert!(line.contains("1 held"), "{line}");
    // `adopt` shows what a state holds while this checkout has none of its own.
    let dir = line.split_whitespace().next().unwrap();
    let o = p.run_at(&new, &["state", "adopt", dir], None);
    assert!(
        o.stdout.contains("1 run(s) held") && o.stdout.contains("night"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    // The next use that makes the checkout's state (a run) says it.
    let o = p.run_at(&new, &["run", "--", "true"], None);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stderr.contains("1 run(s) held") && o.stderr.contains("is gone"),
        "{}",
        o.stderr
    );
}

/// A later lt's run is counted as held (this lt cannot tell whether it is done), so it keeps a
/// hold under another configuration refused; `lt queue cancel N --force` sets it aside (one
/// `set-aside` line, nothing else touched), and then it no longer counts. `--force` is refused
/// for a run this lt reads whole.
#[test]
fn a_later_lts_run_is_set_aside_by_cancel_force() {
    let p = project(NIGHT);
    hold(&p, "later", &traced("later"));
    let ev = p.state_dir().join("held/1/events.jsonl");
    let mut text = std::fs::read_to_string(&ev).unwrap();
    text.push_str("{\"event\":\"deferred\",\"t\":1930384900.0}\n");
    std::fs::write(&ev, text).unwrap();
    let file = p.path().join("linear-time.toml").display().to_string();
    let under = |p: &Project| {
        out(&p
            .command(&["queue", "hold", "--for", "b", "ci", "--", "true"])
            .env("LINEAR_TIME_CONFIG", &file)
            .output()
            .unwrap())
    };
    assert!(under(&p).stderr.contains("were held under"));
    assert!(
        p.ok(&["queue", "held"])
            .contains("lt queue cancel 1 --force")
    );
    p.ok(&["queue", "cancel", "1", "--force", "--by", "ana"]);
    let last = events(&p, 1).pop().unwrap();
    assert_eq!(last["event"], "set-aside", "{last}");
    assert_eq!(last["by"], "ana", "{last}");
    assert!(
        p.ok(&["queue", "show", "1"])
            .contains("set aside by ana; its last event was \"deferred\"")
    );
    let o = under(&p);
    assert_eq!(o.code, 0, "{}", o.stderr);
    // A run this lt reads whole is cancelled plainly, never forced.
    assert!(
        p.fails(&["queue", "cancel", "2", "--force"])
            .contains("--force is for a run this lt cannot read whole")
    );
}

/// Hold from `sub` and return the project, with `sub` made and the run held there (its command
/// writes `marker` where it runs).
fn held_in_sub() -> Project {
    let p = project(NIGHT);
    let sub = p.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let o = p.run_at(
        &sub,
        &[
            "queue", "hold", "--for", "in sub", "ci", "--", "touch", "marker",
        ],
        None,
    );
    assert_eq!(o.code, 0, "{}", o.stderr);
    p
}

/// A held run's directory replaced by a link that leads out of the checkout (a pull can do
/// it): never run there, and not left held to be tried at every opening: it leaves, `why:
/// "outside"`, and `show` and the drain say so.
#[test]
fn a_directory_that_now_leads_outside_is_never_run() {
    let p = held_in_sub();
    let elsewhere = Project::new(None);
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), p.path().join("sub")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(
        o.stdout
            .contains("#1 left: its directory sub now leads outside the project"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    assert!(!elsewhere.path().join("marker").exists(), "ran outside");
    let left = left_lines(&p);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["why"], "outside", "{left:?}");
    assert!(p.ok(&["queue", "show", "1"]).contains("#1 ci: left"));
    // Left: not tried again.
    let o = at(&p, NEXT_NIGHT, &["queue", "drain"]);
    assert!(!o.stdout.contains("#1"), "{}", o.stdout);
    assert_eq!(at(&p, IN_NIGHT, &["run", "--held-run", "1"]).code, 2);
}

/// A held run's directory gone (or no directory): never run; it leaves, `why: "gone"`.
#[test]
fn a_directory_gone_is_never_run() {
    let p = held_in_sub();
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::fs::write(p.path().join("sub"), "a file now").unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert!(
        o.stdout.contains("#1 left: its directory sub is gone"),
        "{}{}",
        o.stdout,
        o.stderr
    );
    assert_eq!(left_lines(&p)[0]["why"], "gone");
    assert!(!p.path().join("marker").exists());
}

/// A link that stays inside the checkout is followed: the run runs in the resolved place.
#[test]
fn a_link_that_stays_inside_runs_where_it_leads() {
    let p = held_in_sub();
    std::fs::remove_dir(p.path().join("sub")).unwrap();
    std::fs::create_dir(p.path().join("real")).unwrap();
    std::os::unix::fs::symlink(p.path().join("real"), p.path().join("sub")).unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(p.path().join("real/marker").exists(), "{}", o.stdout);
}

/// The child reads the held run's checkout's configuration, never one found from its
/// working directory: a project file that has appeared in `sub` since changes nothing, and
/// the run is kept in the checkout's own record.
#[test]
fn the_child_reads_its_checkouts_configuration_not_its_directorys() {
    let p = held_in_sub();
    std::fs::write(
        p.path().join("sub/linear-time.toml"),
        "root = true\n[time]\nzone = \"UTC\"\n",
    )
    .unwrap();
    let o = at(&p, IN_NIGHT, &["queue", "drain"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert!(p.path().join("sub/marker").exists());
    assert!(
        p.lines("runs").iter().any(|l| l["held"] == 1),
        "the run kept in the checkout's own record"
    );
    assert!(!p.path().join("sub/.linear-time").exists(), "not in sub's");
}
