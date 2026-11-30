// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs held for later: a run nothing waits on (a long suite, a build from nothing) handed over
//! with what it is for and who asked, to be started inside a window (`[queue.windows.NAME]`).
//!
//! **A held run is a directory,** in the user's state for the checkout (`state.rs`), never in
//! the project: `held/<N>/` with `run.json` (what to run and why, written once, by rename) and
//! `events.jsonl` (each change of its state with its time and who made it, appended without a
//! lock as the record is). Its state is the fold of its events, so a writer stopped between
//! two lines leaves a state the next reader reads whole. A directory whose `run.json` is not
//! there yet (being written) is passed over.
//!
//! **Its number is taken without a lock:** the next after the highest there, by making its
//! directory, which the system makes for one caller alone; the one refused tries the next.
//! A held run of another checkout is never seen: the state is this checkout's, its identity
//! checked as the configuration is read.
//!
//! **What it runs with** is what was kept when it was held, since whatever starts it later (a
//! login item's process, a person's shell) has an environment of its own: `PATH` as it was,
//! `LINEAR_TIME_CONFIG` where it was set, the group, and the variables `[queue.held] env`
//! names, each as it was or as unset ([`env_for`]). Their values are on disk as they were, so
//! each run's directory and `run.json` are the user's alone (0700, 0600).

pub mod commands;
pub mod plan;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil;
use crate::name::{Name, of};

/// The form of `run.json` this lt writes: a later one adds to it under a higher number.
pub const FORM: u32 = 1;

/// What to run, and why: `run.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Held {
    /// Its form ([`FORM`]).
    pub form: u32,
    pub id: u64,
    pub kind: String,
    pub argv: Vec<String>,
    /// Where it runs, relative to the project's root (`.`: the root).
    pub dir: String,
    pub window: String,
    #[serde(rename = "for")]
    pub for_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// When it was held (seconds since the epoch).
    pub added: f64,
    pub host: String,
    /// `PATH` when it was held (None: it was unset).
    #[serde(default)]
    pub path: Option<String>,
    /// `LINEAR_TIME_CONFIG` when it was held, where it was set: which configuration it reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// Each variable `[queue.held] env` named, as it was (None: unset).
    #[serde(default)]
    pub env: BTreeMap<String, Option<String>>,
}

/// The environment a held run runs with, over the one that starts it: each name with its value,
/// or None to unset it. `PATH` as it was held with the checkout's shims directory first (once,
/// whether or not it was there); the group and the configuration as held, unset where they were
/// not; `LINEAR_TIME_DEPTH` never carried (a held run is no run's child); each named variable as
/// it was, unset where it was unset, whatever the starter's environment has.
pub fn env_for(run: &Held, shims: Option<&Path>) -> Vec<(String, Option<String>)> {
    let mut out = vec![];
    let mut path: Vec<String> = vec![];
    if let Some(s) = shims {
        path.push(s.display().to_string());
    }
    for d in run.path.as_deref().unwrap_or("").split(':') {
        if !d.is_empty() && !path.iter().any(|p| p == d) {
            path.push(d.to_string());
        }
    }
    out.push(("PATH".to_string(), Some(path.join(":"))));
    out.push(("LINEAR_TIME_GROUP".to_string(), run.group.clone()));
    out.push(("LINEAR_TIME_CONFIG".to_string(), run.config.clone()));
    out.push(("LINEAR_TIME_DEPTH".to_string(), None));
    for (k, v) in &run.env {
        out.push((k.clone(), v.clone()));
    }
    out
}

/// One change of a held run's state: `events.jsonl`'s line.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub event: String,
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// Where a held run stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Waiting for its window.
    Held,
    /// Taken out before it ran.
    Cancelled,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Held => "held",
            State::Cancelled => "cancelled",
        }
    }
}

/// A held run as read: what it is and what has happened to it. Not serialisable, so it is
/// never printed whole: what is printed of it is redacted, and of the environment it keeps
/// the names alone (`commands::shown_json`).
#[derive(Clone, Debug)]
pub struct Entry {
    pub run: Held,
    pub state: State,
    pub events: Vec<Event>,
}

impl Entry {
    /// `#N`, as it is written wherever a kind could stand.
    pub fn tag(&self) -> String {
        format!("#{}", self.run.id)
    }
}

/// The state's events folded: the last that changes it wins. An event this lt does not know
/// (a later one's) changes nothing.
pub fn state_of(events: &[Event]) -> State {
    let mut s = State::Held;
    for e in events {
        if e.event == "cancelled" {
            s = State::Cancelled;
        }
    }
    s
}

/// The held runs' directory in the checkout's state.
pub fn dir_in(state_dir: &Path) -> PathBuf {
    state_dir.join("held")
}

/// A held run's id from what a person or a placeholder gives: `3` or `#3`.
pub fn id_of(text: &str) -> Result<u64> {
    let t = text.trim();
    let digits = t.strip_prefix('#').unwrap_or(t);
    Name::<of::Held>::checked(digits)
        .ok()
        .and_then(|n| n.as_str().parse().ok())
        .ok_or_else(|| {
            Error(format!(
                "{t:?} is no held run's id: a number, as `lt queue held` shows it (#3)"
            ))
        })
}

fn run_dir(held: &Path, id: u64) -> Result<PathBuf> {
    Ok(Name::<of::Held>::checked(&id.to_string())?.path_in(held))
}

/// Hold a run: its number taken, its `run.json` written, its first event appended. The
/// number is the run's own (`run.id` is set here).
pub fn add(state_dir: &Path, mut run: Held, by: Option<&str>) -> Result<Held> {
    let held = dir_in(state_dir);
    let mut id = numbers(&held).into_iter().max().unwrap_or(0) + 1;
    // Another writer may take the same number meanwhile: the one refused takes the next.
    while !fsutil::make_dir_new(&run_dir(&held, id)?)? {
        id += 1;
    }
    run.id = id;
    let dir = run_dir(&held, id)?;
    let text = serde_json::to_vec_pretty(&run).map_err(|e| Error(e.to_string()))?;
    // The user's alone: it may hold values of the variables it keeps.
    fsutil::write_by_rename_mode(&dir.join("run.json"), &text, 0o600)?;
    event(state_dir, id, "held", run.added, by)?;
    Ok(run)
}

/// An event appended to a held run's history.
pub fn event(state_dir: &Path, id: u64, what: &str, t: f64, by: Option<&str>) -> Result<()> {
    let e = Event {
        event: what.to_string(),
        t,
        by: by.map(String::from),
    };
    let line = serde_json::to_string(&e).map_err(|e| Error(e.to_string()))?;
    fsutil::append_line(
        &run_dir(&dir_in(state_dir), id)?.join("events.jsonl"),
        &line,
    )
}

/// The numbers of every directory there, whole or not (a number being written is taken).
fn numbers(held: &Path) -> Vec<u64> {
    let Ok(rd) = std::fs::read_dir(held) else {
        return vec![];
    };
    rd.flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter_map(|n| Name::<of::Held>::checked(&n).ok())
        .filter_map(|n| n.as_str().parse().ok())
        .collect()
}

/// One held run, read.
pub fn read(state_dir: &Path, id: u64) -> Result<Option<Entry>> {
    let dir = run_dir(&dir_in(state_dir), id)?;
    let Ok(text) = std::fs::read_to_string(dir.join("run.json")) else {
        return Ok(None);
    };
    let run: Held = serde_json::from_str(&text)
        .map_err(|e| Error(format!("{}: {e}", dir.join("run.json").display())))?;
    if run.id != id {
        return Err(Error(format!(
            "{}: it says it is #{}, in the directory of #{id}: passed over",
            dir.join("run.json").display(),
            run.id
        )));
    }
    let events: Vec<Event> = std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    Ok(Some(Entry {
        state: state_of(&events),
        run,
        events,
    }))
}

/// Every held run there is, by number; one that cannot be read is said and passed over.
pub fn list(state_dir: &Path) -> Result<Vec<Entry>> {
    let mut ids = numbers(&dir_in(state_dir));
    ids.sort_unstable();
    let mut out = vec![];
    for id in ids {
        match read(state_dir, id) {
            Ok(Some(e)) => out.push(e),
            Ok(None) => {}
            Err(e) => eprintln!("lt: {e}"),
        }
    }
    Ok(out)
}
