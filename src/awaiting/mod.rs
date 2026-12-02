// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await`: sleep on a run in place of polling it or guessing a sleep, and say why it woke.

use crate::cli::AwaitUntil;
use crate::error::Result;

/// What `lt await` was asked.
#[derive(Clone, Debug)]
pub struct Ask {
    pub runs: Vec<String>,
    pub until: AwaitUntil,
    pub max: Option<String>,
    pub past: Option<String>,
    pub all: bool,
    pub status: bool,
    pub json: bool,
}

/// `lt await`: its exit status.
pub fn cmd_await(ask: &Ask) -> Result<i32> {
    let _ = ask;
    eprintln!("lt await: not built yet");
    Ok(2)
}
