// SPDX-License-Identifier: MIT OR Apache-2.0
//! Handing a held run over: the watcher's report, the asker's acknowledgement, and the accounts
//! read from them (`lt queue report`, `mine`, `ack`, `summary`). Not yet built.

use std::path::Path;

use crate::config::Config;
use crate::error::Result;

/// `lt queue report N [FILE]`.
pub fn cmd_report(_c: &Config, _id: &str, _file: Option<&Path>, _by: Option<&str>) -> Result<()> {
    Ok(())
}

/// `lt queue mine`.
pub fn cmd_mine(_c: &Config, _asker: Option<&str>, _unseen: bool, _json: bool) -> Result<()> {
    Ok(())
}

/// `lt queue ack N`.
pub fn cmd_ack(_c: &Config, _id: &str, _by: Option<&str>) -> Result<()> {
    Ok(())
}

/// `lt queue summary`.
pub fn cmd_summary(
    _c: &Config,
    _window: Option<&str>,
    _on: Option<&str>,
    _json: bool,
) -> Result<()> {
    Ok(())
}
