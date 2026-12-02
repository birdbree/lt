// SPDX-License-Identifier: MIT OR Apache-2.0
//! A level's file checked for its shape: what each key's value says by itself, whatever any
//! other key or level says (a word of its set, a number in its range, a duration's, a size's or
//! a time of day's form, a pattern, a name's form, a path's form), by the same checks the levels
//! combined are built with. It is run wherever a file is read, before trust holds anything back,
//! so a key that waits for `lt allow` is said malformed at once and never allowed so. What only
//! the levels combined can judge (a name another key must match, a window's `from` and `until`
//! together, a tracker's `kind` with its `repo` or `dir`, where a path leads) is judged once they
//! are combined, and by `lt allow` as they would stand once it allows.

use std::path::{Path, PathBuf};

use super::FileT;
use crate::error::{Error, Result};

/// What is done on meeting a malformed value that lt 1.0 judged only once it applied: a key
/// held back from a file not yet allowed (or under a tracker held off until then), a baseline
/// `[issues.requests]` or `[issues.archive]` key with no tracker, a shim's `max_wait` before
/// that shim is called. `lt allow` refuses every one, whichever is chosen here.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Latent {
    /// Refused where the file is read, as any other malformed key.
    Refuse,
    /// Said on standard error where the file is read, and the command goes on.
    #[allow(dead_code)] // the other choice, kept beside the one made
    Say,
}

/// The choice made for 1.1.
pub const ON_LATENT: Latent = Latent::Refuse;

/// A latent malformed value met (`Latent`): refused, or said.
pub fn met(found: Result<()>) -> Result<()> {
    match (ON_LATENT, found) {
        (Latent::Say, Err(e)) => {
            eprintln!(
                "lt: {} (said, not yet refused: it applies once the file is allowed, or the key is used)",
                e.0
            );
            Ok(())
        }
        (_, found) => found,
    }
}

/// Every key of one level's file as it says itself (`at` names the file in what is said).
pub(super) fn check(f: &FileT, at: &str) -> Result<()> {
    // Paths are only resolved here, never judged: any root serves.
    let root = Path::new("/");
    super::time_keys(f, at)?;
    super::log_of(&f.timer.log, at, root)?;
    super::model_of(&f.timer.model, at)?;
    crate::awaiting::Conf::of(f.await_.max.as_deref(), f.await_.past.as_deref())
        .map_err(|e| Error(format!("{at}: [await] {e}")))?;
    super::issues::alone(&f.issues, &f.trackers, at)?;
    super::queues_of(&f.queue, &f.queues, at, root, false)?;
    Ok(())
}

/// Whether allowing `files` leaves a configuration every command reads: each file's every key
/// (latent or not), the shims' file beside each, and the levels as they would stand once
/// allowed (`whole`, read trusting them), built as every command builds them, with the shims
/// combined and each shim's queue keys read as its call reads them.
pub fn allowable(files: &[PathBuf], whole: crate::levels::Merged) -> Result<()> {
    for f in files {
        let text = std::fs::read_to_string(f).map_err(|e| crate::error::io(f, &e))?;
        let at = f.display().to_string();
        let file: FileT = toml::from_str(&text)
            .map_err(|e| Error(format!("{at}: {}", e.to_string().trim_end())))?;
        check(&file, &at)?;
        if let Some(s) = f
            .parent()
            .map(|d| d.join(crate::levels::SHIMS_NAME))
            .filter(|s| s.is_file())
        {
            crate::shims::check_file_whole(&s)?;
        }
    }
    let c = super::built(whole)?;
    let shims = crate::shims::Effective::load(c)?;
    for d in shims.defs.values() {
        d.queue_ask()?;
    }
    Ok(())
}
