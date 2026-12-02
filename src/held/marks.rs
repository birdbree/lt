// SPDX-License-Identifier: MIT OR Apache-2.0
//! Handing a held run over: the watcher's report of a run that is over, the asker's
//! acknowledgement, and what is read from them (`lt queue report`, `mine`, `ack`, `summary`).
//!
//! **Marks, not events.** A report and an acknowledgement are kept beside the run, never in its
//! history: `held/N/marks.jsonl` (one line a mark, appended as the history is: `mark`, `t`,
//! `by`, `attempt`, and a report's `sha`) and `held/N/report.md` (the latest report, whole, the
//! user's alone, replaced by rename). The run's state is read from its events alone, so an lt
//! that does not know a mark reads the run as it is; a mark this lt does not know, or a line it
//! cannot read, is passed over.
//!
//! **Each mark is of an attempt** (the run's current one; none where it never started), so a
//! retry makes a run unseen again once its new attempt is over. What `mine` and `summary` say
//! is read from the held runs' own files alone: the estimate a start was made with is on its
//! `running` line.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Entry, State};
use crate::bail;
use crate::clock::Clock;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::fsutil;

const REPORTED: &str = "reported";
const ACKNOWLEDGED: &str = "acknowledged";
/// The lines of a report `mine` shows; the rest is printed by `lt queue report N` alone.
const SHOWN: usize = 3;

/// One line of `marks.jsonl`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mark {
    pub mark: String,
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// A report's SHA-256, as it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

/// Who asks, from `LINEAR_TIME_ASKER` (empty is unset): `--asker` wins where given.
pub fn asker_var() -> Option<String> {
    crate::own_var("LINEAR_TIME_ASKER")
}

/// Whether a run is over, as a report and an acknowledgement need: ended (lost too), stopped,
/// left for good, cancelled or set aside. Held (left and held again too), going, or a later
/// lt's are not.
pub fn over(s: &State) -> bool {
    matches!(
        s,
        State::Ended | State::Stopped | State::Left | State::Cancelled | State::SetAside
    )
}

fn dir_of(state: &Path, id: u64) -> Result<PathBuf> {
    super::run_dir(&super::dir_in(state), id)
}

/// The marks of the run `id` this lt knows, in order.
pub fn read(state: &Path, id: u64) -> Vec<Mark> {
    let Ok(dir) = dir_of(state, id) else {
        return vec![];
    };
    std::fs::read_to_string(dir.join("marks.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Mark>(l).ok())
        .filter(|m| m.mark == REPORTED || m.mark == ACKNOWLEDGED)
        .collect()
}

fn append(state: &Path, id: u64, m: &Mark) -> Result<()> {
    let line = serde_json::to_string(m).map_err(|e| Error(e.to_string()))?;
    fsutil::append_line(&dir_of(state, id)?.join("marks.jsonl"), &line)
}

/// The report kept with a run, where there is one: its text, and the mark that wrote it (None:
/// no mark's `sha` is the text's, so it was changed since).
pub struct Report {
    pub text: String,
    pub mark: Option<Mark>,
    /// The latest `reported` mark, whatever the text: who and which attempt, where it changed.
    pub latest: Option<Mark>,
}

impl Report {
    /// Who wrote it and of which attempt, in words: `by watch, of attempt 1`.
    fn whose(&self) -> Vec<String> {
        let m = self.mark.as_ref().or(self.latest.as_ref());
        let mut out = vec![];
        if let Some(b) = m.and_then(|m| m.by.as_deref()) {
            out.push(format!("by {b}"));
        }
        if let Some(k) = m.and_then(|m| m.attempt) {
            out.push(format!("of attempt {k}"));
        }
        if self.mark.is_none() {
            out.push("changed since it was reported".into());
        }
        out
    }
}

/// The report kept with the run `id`, where it has one.
pub fn report_of(state: &Path, id: u64, marks: &[Mark]) -> Result<Option<Report>> {
    let at = dir_of(state, id)?.join("report.md");
    let text = match std::fs::read_to_string(&at) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(crate::error::io(&at, &e)),
    };
    let sha = fsutil::sha256_hex(text.as_bytes());
    let reported = || marks.iter().rev().filter(|m| m.mark == REPORTED);
    Ok(Some(Report {
        mark: reported()
            .find(|m| m.sha.as_deref() == Some(sha.as_str()))
            .cloned(),
        latest: reported().next().cloned(),
        text,
    }))
}

/// Why a run that is not over is refused: its state, and what was asked.
fn not_over(e: &Entry, what: &str) -> Error {
    let state = if e.state.left_alone() {
        e.state.alone_words()
    } else {
        e.state.word()
    };
    Error(format!(
        "{} is {state}: it is not over, so there is nothing to {what} yet",
        e.tag()
    ))
}

/// `lt queue report N FILE`: the account kept, replacing any before; `lt queue report N`: the
/// one kept, printed whole.
pub fn cmd_report(c: &Config, id: &str, file: Option<&Path>, by: Option<&str>) -> Result<()> {
    let Some(file) = file else {
        let e = super::commands::entry(c, id)?;
        let marks = read(&c.state_dir, e.run.id);
        let Some(r) = report_of(&c.state_dir, e.run.id, &marks)? else {
            bail!(
                "{} has no report (`lt queue report {} FILE` keeps one)",
                e.tag(),
                e.run.id
            );
        };
        if r.mark.is_none() {
            eprintln!(
                "lt: {}'s report has changed since it was reported (it is not what its mark records)",
                e.tag()
            );
        }
        print!("{}", r.text);
        return Ok(());
    };
    let text = super::notes::read_text(file, "a report")
        .map_err(|e| Error(format!("{}: nothing was kept", e.0)))?;
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    // Under the held runs' lock: a retry never comes between the state read and the mark.
    let _lock = super::lock(&state)?;
    let e = super::commands::entry(c, id)?;
    if !over(&e.state) {
        return Err(not_over(&e, "report"));
    }
    let dir = dir_of(&state, e.run.id)?;
    // The text first, so a mark is never without the report it names.
    fsutil::write_by_rename_mode(&dir.join("report.md"), text.as_bytes(), 0o600)?;
    append(
        &state,
        e.run.id,
        &Mark {
            mark: REPORTED.into(),
            t: clock.epoch(),
            by: by.map(String::from),
            attempt: super::current_attempt(&e.events),
            sha: Some(fsutil::sha256_hex(text.as_bytes())),
        },
    )?;
    println!("{}'s report kept ({} lines)", e.tag(), text.lines().count());
    Ok(())
}

/// `lt queue ack N`: the run's current attempt marked read; a second writes nothing.
pub fn cmd_ack(c: &Config, id: &str, by: Option<&str>) -> Result<()> {
    let clock = c.clock()?;
    let state = crate::state::ensure(&c.root)?;
    let _lock = super::lock(&state)?;
    let e = super::commands::entry(c, id)?;
    if !over(&e.state) {
        return Err(not_over(&e, "acknowledge"));
    }
    let k = super::current_attempt(&e.events);
    let marks = read(&state, e.run.id);
    if let Some(m) = acked(&marks, k) {
        println!(
            "{} was already acknowledged {} at {}: nothing written",
            e.tag(),
            m.by.as_deref().map_or_else(
                || "by no one named".to_string(),
                |b| format!("by {}", words(c, b))
            ),
            clock.show(m.t, None)
        );
        return Ok(());
    }
    append(
        &state,
        e.run.id,
        &Mark {
            mark: ACKNOWLEDGED.into(),
            t: clock.epoch(),
            by: by.map(String::from),
            attempt: k,
            sha: None,
        },
    )?;
    println!("{} acknowledged", e.tag());
    Ok(())
}

/// The acknowledgement of the attempt `k`, where there is one.
fn acked(marks: &[Mark], k: Option<u64>) -> Option<&Mark> {
    marks
        .iter()
        .find(|m| m.mark == ACKNOWLEDGED && m.attempt == k)
}

fn words(c: &Config, text: &str) -> String {
    crate::timer::log::redact_words(text, &c.log.redact)
}

/// What an attempt's lines say: when it started and ended, its estimate, how long, its exit,
/// whether it was lost, who stopped it, why it left.
#[derive(Default)]
struct Attempt {
    started: Option<f64>,
    estimated: Option<f64>,
    ended: Option<f64>,
    minutes: Option<f64>,
    exit: Option<Value>,
    lost: bool,
    stopped_by: Option<Option<String>>,
    left: Option<String>,
}

fn attempt_of(events: &[super::Event], k: Option<u64>) -> Attempt {
    let mut a = Attempt::default();
    for ev in super::attempt_lines(events, k) {
        let num = |key: &str| ev.more.get(key).and_then(Value::as_f64);
        match ev.event.as_str() {
            "running" => {
                a.started = Some(ev.t);
                a.estimated = num("estimated");
            }
            "ended" => {
                a.ended = Some(ev.t);
                a.minutes = num("minutes");
                a.exit = ev.more.get("exit").cloned();
                a.lost = ev.more.get("lost") == Some(&Value::Bool(true));
            }
            "stopped" => a.stopped_by = Some(ev.by.clone()),
            "left" => {
                a.left = ev.more.get("why").and_then(Value::as_str).map(String::from);
            }
            _ => {}
        }
    }
    a
}

/// How long it took against its estimate, in words.
fn took(a: &Attempt) -> Option<String> {
    let m = a.minutes?;
    Some(match a.estimated {
        Some(e) => format!(
            "took {} against about {}",
            crate::clock::duration(m, false),
            crate::clock::duration(e, false)
        ),
        None => format!(
            "took {} (no estimate kept)",
            crate::clock::duration(m, false)
        ),
    })
}

/// A run as `mine` lists it.
struct Mine {
    entry: Entry,
    attempt: Option<u64>,
    lines: Attempt,
    unseen: bool,
    acked: Option<Mark>,
    report: Option<Report>,
}

/// `lt queue mine`: the runs `--asker` (or `LINEAR_TIME_ASKER`) asked for.
pub fn cmd_mine(c: &Config, asker: Option<&str>, unseen: bool, json: bool) -> Result<()> {
    let Some(who) = asker.map(String::from).or_else(asker_var) else {
        bail!(
            "whose runs? give --asker NAME, or set LINEAR_TIME_ASKER: lt does not guess who asks"
        );
    };
    let clock = c.clock()?;
    let mut rows = vec![];
    for e in super::list(&c.state_dir)? {
        if e.run.asker.as_deref() != Some(who.as_str()) {
            continue;
        }
        let k = super::current_attempt(&e.events);
        let marks = read(&c.state_dir, e.run.id);
        let acked = acked(&marks, k).cloned();
        let row = Mine {
            attempt: k,
            lines: attempt_of(&e.events, k),
            unseen: over(&e.state) && acked.is_none(),
            acked,
            report: report_of(&c.state_dir, e.run.id, &marks)?,
            entry: e,
        };
        if !unseen || row.unseen {
            rows.push(row);
        }
    }
    if json {
        let runs: Vec<Value> = rows.iter().map(|r| mine_json(c, r)).collect();
        println!("{}", json!({"asker": words(c, &who), "runs": runs}));
        return Ok(());
    }
    if rows.is_empty() {
        if unseen {
            println!("nothing of {}'s is over and unseen", words(c, &who));
        } else {
            println!("nothing asked by {}", words(c, &who));
        }
    }
    for r in &rows {
        mine_lines(c, &clock, r);
    }
    Ok(())
}

/// A report's first lines as `mine` shows them, redacted, and how many it has.
fn shown_lines(c: &Config, r: &Report) -> (Vec<String>, usize) {
    (
        r.text.lines().take(SHOWN).map(|l| words(c, l)).collect(),
        r.text.lines().count(),
    )
}

fn mine_json(c: &Config, r: &Mine) -> Value {
    let e = &r.entry;
    let a = &r.lines;
    json!({
        "id": e.run.id,
        "kind": e.run.kind,
        "for": words(c, &e.run.for_),
        "window": e.run.window,
        "state": e.state,
        "attempt": r.attempt,
        "started": a.started,
        "ended": a.ended,
        "minutes": a.minutes,
        "estimated": a.estimated,
        "exit": a.exit,
        "lost": a.lost,
        "by": by_of(e, a).map(|b| words(c, &b)),
        "why": a.left.clone().or_else(|| left_why(e)),
        "unseen": r.unseen,
        "acknowledged": r.acked.as_ref().map(|m| json!({
            "by": m.by.as_deref().map(|b| words(c, b)), "t": m.t,
        })),
        "report": r.report.as_ref().map(|rep| {
            let (lines, length) = shown_lines(c, rep);
            let m = rep.mark.as_ref().or(rep.latest.as_ref());
            json!({
                "by": m.and_then(|m| m.by.as_deref()).map(|b| words(c, b)),
                "t": m.map(|m| m.t),
                "attempt": m.and_then(|m| m.attempt),
                "lines": lines,
                "length": length,
                "changed": rep.mark.is_none(),
            })
        }),
    })
}

/// Who stopped or cancelled it, where someone did.
fn by_of(e: &Entry, a: &Attempt) -> Option<String> {
    match e.state {
        State::Stopped => a.stopped_by.clone().flatten(),
        State::Cancelled => e
            .events
            .iter()
            .rev()
            .find(|ev| ev.event == "cancelled")
            .and_then(|ev| ev.by.clone()),
        _ => None,
    }
}

/// Why a run left for good: its last `left`'s reason.
fn left_why(e: &Entry) -> Option<String> {
    (e.state == State::Left)
        .then(|| e.events.iter().rev().find(|ev| ev.event == "left"))
        .flatten()
        .and_then(|ev| ev.more.get("why").and_then(Value::as_str).map(String::from))
}

/// How a run stands, in words, for `mine`.
fn standing(c: &Config, clock: &Clock, r: &Mine) -> String {
    let (e, a) = (&r.entry, &r.lines);
    let by = || {
        by_of(e, a)
            .map(|b| format!(" by {}", words(c, &b)))
            .unwrap_or_default()
    };
    match &e.state {
        State::Held => format!("held for the window {}", e.run.window),
        State::Running => a.started.map_or_else(
            || "running".to_string(),
            |t| format!("running since {}", clock.show(t, None)),
        ),
        State::Ended if a.lost => "ended as lost (its starter was gone)".to_string(),
        State::Ended => {
            let mut out = vec![match &a.exit {
                Some(Value::Null) | None => "ended, no exit".to_string(),
                Some(x) => format!("ended, exit {x}"),
            }];
            out.extend(took(a));
            out.extend(a.ended.map(|t| clock.show(t, None)));
            out.join(", ")
        }
        State::Stopped => {
            let mut out = vec![format!("stopped{}", by())];
            out.extend(took(a));
            out.join(", ")
        }
        State::Left => format!("left ({})", left_why(e).unwrap_or_default()),
        State::Cancelled => format!("cancelled{}", by()),
        State::SetAside => "set aside".to_string(),
        alone => alone.alone_words(),
    }
}

fn mine_lines(c: &Config, clock: &Clock, r: &Mine) {
    let e = &r.entry;
    println!(
        "{} {} for \"{}\": {}{}",
        e.tag(),
        e.run.kind_words(),
        words(c, &e.run.for_),
        standing(c, clock, r),
        if r.unseen { "; unseen" } else { "" }
    );
    if let Some(rep) = &r.report {
        let whose = rep.whose();
        println!("  report {}:", whose.join(", "));
        let (lines, n) = shown_lines(c, rep);
        for l in lines {
            println!("  | {l}");
        }
        if n > SHOWN {
            println!("  {n} lines in all (lt queue report {})", e.run.id);
        }
    }
}

/// What `show` says of a run's report: its length, who and which attempt, and never its text.
pub fn show_line(c: &Config, id: u64) -> Result<Option<String>> {
    let marks = read(&c.state_dir, id);
    Ok(report_of(&c.state_dir, id, &marks)?.map(|r| {
        let mut parts = vec![format!("{} lines", r.text.lines().count())];
        parts.extend(r.whose().into_iter().map(|w| words(c, &w)));
        format!("report: {} (lt queue report {id})", parts.join(", "))
    }))
}

/// The opening of `w` that opens on `date` (in the project's zone), where it has one.
fn opening_on(
    w: &crate::queue::window::Window,
    clock: &Clock,
    date: jiff::civil::Date,
) -> Option<crate::queue::window::Opening> {
    let mut t = clock.local(date, 0)?;
    for _ in 0..3 {
        let o = w.opening(clock, t)?;
        let day = clock.date_at(o.open);
        if day == date {
            return Some(o);
        }
        if day > date {
            return None;
        }
        t = o.until + 1.0;
    }
    None
}

/// `lt queue summary`: one opening's account.
pub fn cmd_summary(c: &Config, window: Option<&str>, on: Option<&str>, json: bool) -> Result<()> {
    let w = super::commands::window_named(c, window)?;
    let clock = c.clock()?;
    let now = clock.epoch();
    let o = match on {
        Some(d) => {
            let date: jiff::civil::Date = d.trim().parse().map_err(|_| {
                Error(format!("--on {d:?}: a date is YYYY-MM-DD, in the project's zone"))
            })?;
            let Some(o) = opening_on(w, &clock, date) else {
                bail!("the window {} has no opening on {date}", w.name);
            };
            if o.open > now {
                bail!("the window {}'s opening of {date} has not opened yet", w.name);
            }
            o
        }
        None => super::drain::passed(w, &clock, now).ok_or_else(|| {
            Error(format!(
                "the window {} has had no opening in the last week whose until has passed: name one with --on DATE",
                w.name
            ))
        })?,
    };
    let all: Vec<Entry> = super::list(&c.state_dir)?
        .into_iter()
        .filter(|e| e.run.window == w.name)
        .collect();
    let inside = |t: f64| o.open <= t && t <= o.until;
    let mut runs: Vec<(f64, u64, Value)> = vec![];
    let mut left: Vec<Value> = vec![];
    for e in &all {
        let marks = read(&c.state_dir, e.run.id);
        for ev in e
            .events
            .iter()
            .filter(|ev| ev.event == "running" && inside(ev.t))
        {
            let k = super::attempt_of(ev);
            let a = attempt_of(&e.events, k);
            let (state, by) = match (&a.stopped_by, a.ended, a.lost, &a.left) {
                (Some(b), _, _, _) => ("stopped", b.clone()),
                (None, Some(_), true, _) => ("lost", None),
                (None, Some(_), false, _) => ("ended", None),
                (None, None, _, Some(_)) => ("left", None),
                _ => ("going", None),
            };
            runs.push((
                ev.t,
                e.run.id,
                json!({
                    "id": e.run.id,
                    "attempt": k,
                    "kind": e.run.kind,
                    "for": words(c, &e.run.for_),
                    "asker": e.run.asker.as_deref().map(|x| words(c, x)),
                    "started": ev.t,
                    "ended": a.ended,
                    "minutes": a.minutes,
                    "estimated": a.estimated,
                    "exit": a.exit,
                    "state": state,
                    "by": by.as_deref().map(|b| words(c, b)),
                    "reported": marks.iter().any(|m| m.mark == REPORTED && m.attempt == k),
                }),
            ));
        }
        let opening = json!(o.open);
        for ev in e.events.iter().filter(|ev| {
            ev.event == "left"
                && match ev.more.get("opening") {
                    Some(at) => *at == opening,
                    None => inside(ev.t),
                }
        }) {
            left.push(json!({
                "id": e.run.id,
                "kind": e.run.kind,
                "for": words(c, &e.run.for_),
                "asker": e.run.asker.as_deref().map(|x| words(c, x)),
                "why": ev.more.get("why"),
                "t": ev.t,
            }));
        }
    }
    runs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let held: Vec<Value> = all
        .iter()
        .filter(|e| e.state == State::Held)
        .map(|e| {
            json!({
                "id": e.run.id,
                "kind": e.run.kind,
                "for": words(c, &e.run.for_),
                "asker": e.run.asker.as_deref().map(|x| words(c, x)),
                "since": e.held_since(),
            })
        })
        .collect();
    let runs: Vec<Value> = runs.into_iter().map(|r| r.2).collect();
    if json {
        println!(
            "{}",
            json!({"window": w.name, "open": o.open, "until": o.until, "end_by": o.end_by,
                   "runs": runs, "left": left, "held": held})
        );
        return Ok(());
    }
    summary_lines(&clock, &w.name, o, &runs, &left, &held);
    Ok(())
}

/// `#3 ci for "the suite", asked by ana` from a summary's row.
fn named(v: &Value) -> String {
    let mut out = format!(
        "#{} {} for \"{}\"",
        v["id"],
        v["kind"].as_str().unwrap_or("no kind"),
        v["for"].as_str().unwrap_or_default()
    );
    if let Some(a) = v["asker"].as_str() {
        out.push_str(&format!(", asked by {a}"));
    }
    out
}

fn summary_lines(
    clock: &Clock,
    window: &str,
    o: crate::queue::window::Opening,
    runs: &[Value],
    left: &[Value],
    held: &[Value],
) {
    let at = |v: &Value| v.as_f64().map(|t| clock.show(t, None));
    println!(
        "the window {window}, opened {}, started nothing after {}",
        clock.show(o.open, Some(crate::clock::Form::Datetime)),
        clock.show(o.until, Some(crate::clock::Form::Datetime))
    );
    if runs.is_empty() {
        println!("  no run started in it");
    }
    for r in runs {
        let mut parts = vec![match (at(&r["started"]), at(&r["ended"])) {
            (Some(s), Some(e)) => format!("{s} to {e}"),
            (Some(s), None) => format!("from {s}"),
            _ => String::new(),
        }];
        if let Some(m) = r["minutes"].as_f64() {
            parts.push(match r["estimated"].as_f64() {
                Some(e) => format!(
                    "took {} against about {}",
                    crate::clock::duration(m, false),
                    crate::clock::duration(e, false)
                ),
                None => format!(
                    "took {} (no estimate kept)",
                    crate::clock::duration(m, false)
                ),
            });
        }
        parts.push(match r["state"].as_str().unwrap_or_default() {
            "stopped" => r["by"]
                .as_str()
                .map_or_else(|| "stopped".to_string(), |b| format!("stopped by {b}")),
            "ended" => format!("exit {}", r["exit"]),
            "lost" => "lost (its starter was gone)".to_string(),
            "left" => "left before its command".to_string(),
            _ => "still going".to_string(),
        });
        parts.push(format!("attempt {}", r["attempt"]));
        parts.push(if r["reported"] == true {
            "reported".to_string()
        } else {
            "not reported".to_string()
        });
        println!("  {}: {}", named(r), parts.join(", "));
    }
    println!("left:");
    if left.is_empty() {
        println!("  none");
    }
    for l in left {
        println!(
            "  {}: left unrun ({}), {}",
            named(l),
            l["why"].as_str().unwrap_or_default(),
            at(&l["t"]).unwrap_or_default()
        );
    }
    println!("still held:");
    if held.is_empty() {
        println!("  none");
    }
    for h in held {
        println!(
            "  {}, held since {}",
            named(h),
            at(&h["since"]).unwrap_or_default()
        );
    }
}
