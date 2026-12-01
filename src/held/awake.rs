// SPDX-License-Identifier: MIT OR Apache-2.0
//! `[queue.windows.NAME] keep_awake`: the machine kept from sleeping while a held run goes, by
//! the platform's own keeper. The keeper watches the run's starter (the `lt run --held-run`
//! process, which lives exactly as long as the run goes), so it ends by itself however the run
//! ends, and lt never has to remember to stop it: macOS's `caffeinate -i -w PID`, and Linux's
//! `systemd-inhibit --what=idle --mode=block` around a shell that waits while that pid lives.
//! Found by name on `PATH`; on another platform, or where it is not found, there is none, and
//! the run goes on.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::config::Config;
use crate::doctor::Finding;

/// This platform's keeper, by name ("" where there is none).
#[cfg(target_os = "macos")]
pub const KEEPER: &str = "caffeinate";
#[cfg(target_os = "linux")]
pub const KEEPER: &str = "systemd-inhibit";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const KEEPER: &str = "";

/// The keeper's program, the first on `PATH`; or why there is none here.
pub fn find() -> std::result::Result<PathBuf, String> {
    if KEEPER.is_empty() {
        return Err("lt knows no keeper on this platform".to_string());
    }
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.join(KEEPER))
        .find(|f| runnable(f))
        .ok_or_else(|| format!("{KEEPER} is not on PATH"))
}

fn runnable(f: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(f).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The window's name, where it keeps the machine awake while its held runs go.
pub fn wanted(c: &Config, window: &str) -> Option<String> {
    c.queue
        .windows
        .get(window)
        .is_some_and(|w| w.keep_awake)
        .then(|| window.to_string())
}

/// Doctor's warning for each window that keeps the machine awake where no keeper is to be had.
pub fn doctor(id: &'static str, c: &Config) -> Vec<Finding> {
    let Err(why) = find() else { return vec![] };
    c.queue
        .windows
        .values()
        .filter(|w| w.keep_awake)
        .map(|w| {
            Finding::warn(
                id,
                format!(
                    "the window {} has keep_awake set, and no keeper is to be had here ({why})",
                    w.name
                ),
                "the machine may sleep while its held runs go",
            )
            .fix("put the keeper on PATH (on Linux, systemd's systemd-inhibit), or set keep_awake = false")
        })
        .collect()
}

/// The keeper started for the held run `n` of the window named (none where none is), watching
/// this process (its starter), and said on standard error; or, where there is none to be had,
/// that said. Never waited on.
pub fn keep(n: u64, window: Option<&str>) {
    let Some(window) = window else { return };
    let me = std::process::id().to_string();
    let started = find().and_then(|at| {
        let mut c = Command::new(&at);
        if cfg!(target_os = "macos") {
            c.args(["-i", "-w", &me]);
        } else {
            c.args([
                "--what=idle",
                "--mode=block",
                "--who=lt",
                &format!("--why=a held run (#{n})"),
                "sh",
                "-c",
                "while kill -0 \"$0\" 2>/dev/null; do sleep 15; done",
                &me,
            ]);
        }
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|k| k.id())
            .map_err(|e| format!("{} could not be started: {e}", at.display()))
    });
    match started {
        Ok(k) => eprintln!("lt: kept awake while #{n} goes ({KEEPER}, pid {k})"),
        Err(why) => eprintln!(
            "lt: #{n}: keep_awake is set for the window {window}, and no keeper is to be had here ({why}): the machine may sleep while it goes"
        ),
    }
}
