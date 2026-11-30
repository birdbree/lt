// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs held for later (`lt queue hold`, `held`, `show`, `cancel`) and their windows: the plan's
//! times and warnings on the stood-still clock (2031-03-04 10:00 UTC, a Tuesday), the
//! configuration's refusals, `{{queue start #N}}`, and a build without the feature.

mod common;

use common::{MadeUp, Project};

const NIGHT: &str = "[time]\nzone = \"UTC\"\n[queue.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\nend_by = \"09:00\"\n";

fn project(windows: &str) -> Project {
    let p = Project::new(Some(windows));
    for _ in 0..5 {
        p.made_up(MadeUp::kind("ci", 30.0));
        p.made_up(MadeUp::kind("bench", 60.0));
    }
    p
}

/// The configuration is read in every build, and refuses a window it cannot open.
#[test]
fn a_window_it_cannot_open_is_refused_by_name() {
    for (text, says) in [
        ("from = \"00:05\"\n", "from and until are both needed"),
        (
            "from = \"0:05\"\nuntil = \"08:30\"\n",
            "a time of day, two digits each",
        ),
        (
            "from = \"08:30\"\nuntil = \"08:30\"\n",
            "a window must last",
        ),
        (
            "from = \"22:00\"\nuntil = \"06:00\"\nend_by = \"05:00\"\n",
            "end_by comes before until",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\ndays = [\"tues\"]\n",
            "\"tues\" is none of mon",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\ndays = []\n",
            "opens never",
        ),
        (
            "from = \"00:05\"\nuntil = \"08:30\"\nat_once = 0\n",
            "at least 1",
        ),
    ] {
        let p = Project::new(Some(&format!("[queue.windows.night]\n{text}")));
        let e = p.fails(&["now"]);
        assert!(
            e.contains("[queue.windows.night]") && e.contains(says),
            "{text}: {e}"
        );
    }
    let p = Project::new(Some(
        "[queues.other.windows.night]\nfrom = \"00:05\"\nuntil = \"08:30\"\n",
    ));
    assert!(
        p.fails(&["now"])
            .contains("windows and held runs are [queue]'s")
    );
}

#[cfg(feature = "held")]
mod held {
    use super::*;

    #[test]
    fn a_held_run_is_given_its_number_and_its_place_in_the_plan() {
        let p = project(NIGHT);
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "main's full ci",
            "--asker",
            "ana",
            "ci",
            "--",
            "make",
            "ci",
        ]);
        assert!(
            o.starts_with("held #1 for the window night (ci, about 30 min"),
            "{o}"
        );
        assert!(o.contains("opens 2031-03-05 00:05, starts nothing after 2031-03-05 08:30, should be done by 2031-03-05 09:00"), "{o}");
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "the benchmarks",
            "bench",
            "--",
            "make",
            "bench",
        ]);
        assert!(o.starts_with("held #2 for the window night"), "{o}");
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#1 ci for \"main's full ci\", asked by ana: about 30 min"),
            "{o}"
        );
        assert!(o.contains("2031-03-05 00:05 to 2031-03-05 00:35"), "{o}");
        assert!(
            o.contains("#2 bench for \"the benchmarks\": about 1 h 00 min"),
            "{o}"
        );
        assert!(o.contains("2031-03-05 00:35 to 2031-03-05 01:35"), "{o}");
        assert!(!o.contains("warning"), "{o}");
        let show = p.ok(&["queue", "show", "#1"]);
        for want in [
            "#1 ci: held",
            "for: main's full ci",
            "asked by: ana",
            "runs: make ci",
            "in: .",
            "held by ana",
        ] {
            assert!(show.contains(want), "{want}: {show}");
        }
        let v: serde_json::Value =
            serde_json::from_str(p.ok(&["queue", "held", "--json"]).trim()).unwrap();
        assert_eq!(v["plans"][0]["rows"][1]["id"], 2, "{v}");
    }

    #[test]
    fn two_at_once_go_side_by_side() {
        let p = project(&format!("{NIGHT}at_once = 2\n"));
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "c", "ci", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains("#1 bench for \"a\"") && o.contains("00:05 to 2031-03-05 01:05"),
            "{o}"
        );
        // #3 takes the lane #2 frees at 00:35, not the one #1 holds till 01:05.
        let three = o.lines().find(|l| l.contains("#3")).unwrap();
        assert!(
            three.ends_with("2031-03-05 00:35 to 2031-03-05 01:05"),
            "{three}"
        );
    }

    #[test]
    fn the_plan_says_what_will_not_fit() {
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.short]\nfrom = \"00:05\"\nuntil = \"01:00\"\nend_by = \"01:30\"\n",
        );
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "c", "never-run", "--", "true"]);
        let o = p.ok(&["queue", "held"]);
        assert!(
            o.contains(
                "warning: #3 would start about 2031-03-05 02:05, after until (2031-03-05 01:00)"
            ),
            "{o}"
        );
        assert!(o.contains("warning: its runs would end about 2031-03-05 02:05, after end_by (2031-03-05 01:30)"), "{o}");
        let three = o.lines().find(|l| l.contains("#3 never-run")).unwrap();
        // No run of its own: never shown as if it were its own.
        assert!(
            three.contains("no estimate") || three.contains("not this kind's own"),
            "{three}"
        );
        assert!(
            o.contains("#3 has no estimate") || o.contains("#3 has only a borrowed estimate"),
            "{o}"
        );
    }

    #[test]
    fn a_window_across_midnight_open_now_plans_from_now_and_keeps_its_days() {
        // 10:00 on a Tuesday: a window from 22:00 to 11:00 opened on Monday and is going.
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.long]\nfrom = \"22:00\"\nuntil = \"11:00\"\ndays = [\"mon\"]\n",
        );
        let o = p.ok(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(
            o.contains("opens 2031-03-03 22:00, starts nothing after 11:00"),
            "{o}"
        );
        assert!(o.contains("10:00 to 10:30"), "{o}");
        // Only Monday's: past 11:00 it is next Monday's.
        let p = project(
            "[time]\nzone = \"UTC\"\n[queue.windows.long]\nfrom = \"22:00\"\nuntil = \"09:00\"\ndays = [\"mon\"]\n",
        );
        let o = p.ok(&["queue", "hold", "--for", "x", "ci", "--", "true"]);
        assert!(o.contains("opens 2031-03-10 22:00"), "{o}");
    }

    #[test]
    fn a_cancelled_run_leaves_the_plan_and_cannot_be_cancelled_twice() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        assert!(
            p.ok(&["queue", "cancel", "1", "--by", "ana"])
                .contains("#1 cancelled")
        );
        let o = p.ok(&["queue", "held"]);
        assert!(
            !o.contains("#1 ")
                && o.contains("#2 ci for \"b\": about 30 min (")
                && o.contains("00:05 to 2031-03-05 00:35"),
            "{o}"
        );
        assert!(
            p.fails(&["queue", "cancel", "#1"])
                .contains("#1 is cancelled, not held")
        );
        assert!(p.ok(&["queue", "show", "1"]).contains("cancelled by ana"));
        assert!(
            p.fails(&["queue", "show", "7"])
                .contains("no held run #7 here")
        );
        assert!(
            p.fails(&["queue", "show", "x7"])
                .contains("is no held run's id")
        );
    }

    #[test]
    fn a_stamp_reads_a_held_runs_start_and_end() {
        let p = project(NIGHT);
        p.ok(&["queue", "hold", "--for", "a", "bench", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "b", "ci", "--", "true"]);
        let o = p.run(
            &["stamp", "-"],
            Some("{{queue start #2}} {{queue end #2}} {{queue end #1|iso}}"),
        );
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert_eq!(
            o.stdout,
            "2031-03-05 01:05 2031-03-05 01:35 2031-03-05T01:05:00+00:00"
        );
        p.ok(&["queue", "hold", "--for", "c", "never-run", "--", "true"]);
        p.ok(&["queue", "hold", "--for", "d", "ci", "--", "true"]);
        let o = p.run(&["stamp", "-"], Some("{{queue start #4}}"));
        assert_ne!(o.code, 0);
        assert!(
            o.stderr
                .contains("#3 before #4 in its window has no estimate"),
            "{}",
            o.stderr
        );
        p.ok(&["queue", "cancel", "2"]);
        let o = p.run(&["stamp", "-"], Some("{{queue start #2}}"));
        assert!(
            o.stderr.contains("#2 is cancelled: it will not start"),
            "{}",
            o.stderr
        );
    }

    #[test]
    fn hold_asks_for_a_window_it_can_use() {
        let p = project("[time]\nzone = \"UTC\"\n");
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("no window to hold a run for")
        );
        let p = project(&format!(
            "{NIGHT}[queue.windows.noon]\nfrom = \"12:00\"\nuntil = \"13:00\"\n"
        ));
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("name the window (--window): there are night, noon")
        );
        assert!(
            p.fails(&[
                "queue", "hold", "--window", "nigt", "--for", "a", "ci", "--", "true"
            ])
            .contains("did you mean \"night\"")
        );
        assert!(
            p.fails(&[
                "queue", "hold", "--window", "night", "--for", " ", "ci", "--", "true"
            ])
            .contains("--for says what the run is for")
        );
        let p = project(&format!("{NIGHT}[queue.held]\nenabled = false\n"));
        assert!(
            p.fails(&["queue", "hold", "--for", "a", "ci", "--", "true"])
                .contains("[queue.held] enabled = false")
        );
        assert!(
            p.fails(&["queue", "held"])
                .contains("[queue.held] enabled = false")
        );
    }

    /// What a held run will run with is kept as it was: the named variables, set or unset, `PATH`,
    /// the configuration's variable; on disk for the user alone; shown by name, never by value.
    #[test]
    fn a_held_run_keeps_its_environment_for_the_user_alone() {
        use std::os::unix::fs::PermissionsExt;
        let p = project(&format!(
            "{NIGHT}[queue.held]\nenv = [\"LT_HELD_SET\", \"LT_HELD_UNSET\"]\n"
        ));
        let hold = || {
            let mut c = p.command(&["queue", "hold", "--for", "a", "ci", "--", "true"]);
            c.env("LT_HELD_SET", "kept value")
                .env_remove("LT_HELD_UNSET");
            let o = c.output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        let read = |n: &str| -> serde_json::Value {
            let f = p.state_dir().join("held").join(n).join("run.json");
            serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap()
        };
        // A project's file names variables to write to disk only once it is allowed.
        hold();
        assert_eq!(read("1")["env"], serde_json::json!({}), "{}", read("1"));
        p.ok(&["allow", "--yes"]);
        hold();
        let dir = p.state_dir().join("held").join("2");
        let run = read("2");
        assert_eq!(run["form"], 1, "{run}");
        assert_eq!(run["env"]["LT_HELD_SET"], "kept value", "{run}");
        assert!(
            run["env"]["LT_HELD_UNSET"].is_null() && run["env"].get("LT_HELD_UNSET").is_some(),
            "{run}"
        );
        assert!(run["path"].is_string(), "{run}");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("run.json")), 0o600);
        let show = p.ok(&["queue", "show", "2"]);
        assert!(
        show.contains("environment kept: PATH (as held, the shims first), LT_HELD_SET, LT_HELD_UNSET (unset)"),
        "{show}"
    );
        assert!(!show.contains("kept value"), "{show}");
    }

    #[test]
    fn lts_own_variables_and_path_are_not_named_in_env() {
        for name in [
            "PATH",
            "LINEAR_TIME_GROUP",
            "LINEAR_TIME_DEPTH",
            "LINEAR_TIME_CONFIG",
        ] {
            let p = Project::new(Some(&format!("[queue.held]\nenv = [\"{name}\"]\n")));
            // A project's `env` waits for `lt allow`; once allowed, it is read, and refused.
            p.ok(&["allow", "--yes"]);
            let e = p.fails(&["now"]);
            assert!(e.contains(&format!("{name} is kept by lt itself")), "{e}");
        }
        let p = Project::new(Some("[queue.held]\nenv = [\"A-B\"]\n"));
        p.ok(&["allow", "--yes"]);
        assert!(p.fails(&["now"]).contains("is no variable's name"));
        // lt's own are `LINEAR_TIME_*`: a name that only begins alike is the user's.
        Project::new(Some("[queue.held]\nenv = [\"LINEAR_TIMES\"]\n")).ok(&["now"]);
    }

    /// A kept variable's value, PATH's and the configuration's never leave the file: not in
    /// `show`, `show --json`, `held --json` or `hold --json`.
    #[test]
    fn no_kept_value_is_printed_in_any_form() {
        let p = project(&format!("{NIGHT}[queue.held]\nenv = [\"LT_MARK\"]\n"));
        p.ok(&["allow", "--yes"]);
        let mut c = p.command(&["queue", "hold", "--json", "--for", "a", "ci", "--", "true"]);
        c.env("LT_MARK", "marker-6f1e");
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let run: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            run["env"]["LT_MARK"], "marker-6f1e",
            "kept whole on disk: {run}"
        );
        let path = run["path"].as_str().unwrap().to_string();
        let outs = [
            String::from_utf8_lossy(&o.stdout).into_owned(),
            p.ok(&["queue", "show", "1"]),
            p.ok(&["queue", "show", "1", "--json"]),
            p.ok(&["queue", "held", "--json"]),
        ];
        for out in &outs {
            assert!(!out.contains("marker-6f1e"), "{out}");
            assert!(!out.contains(&path), "PATH's value printed: {out}");
        }
        let v: serde_json::Value = serde_json::from_str(outs[2].trim()).unwrap();
        assert_eq!(v["env"]["LT_MARK"], "kept", "{v}");
        assert_eq!(v["path"], "kept", "{v}");
    }

    /// What lt prints of a held run's command and its words is redacted as the record's is;
    /// on disk it is whole, or the run could not be started.
    #[test]
    fn a_held_runs_command_is_printed_redacted_and_kept_whole() {
        let p = project(NIGHT);
        let o = p.ok(&[
            "queue",
            "hold",
            "--for",
            "deploy with --password hunter2",
            "--asker",
            "ana",
            "ci",
            "--",
            "deploy",
            "--password",
            "hunter2",
        ]);
        let outs = [
            o,
            p.ok(&["queue", "show", "1"]),
            p.ok(&["queue", "show", "1", "--json"]),
            p.ok(&["queue", "held"]),
            p.ok(&["queue", "held", "--json"]),
        ];
        for out in &outs {
            assert!(!out.contains("hunter2"), "{out}");
        }
        let run = std::fs::read_to_string(p.state_dir().join("held/1/run.json")).unwrap();
        assert!(run.contains("hunter2"), "{run}");
    }

    #[test]
    fn a_named_queue_refuses_every_held_key() {
        let p = Project::new(Some("[queues.other.held]\nenv = [\"X\"]\n"));
        assert!(
            p.fails(&["now"])
                .contains("windows and held runs are [queue]'s")
        );
    }

    /// Two writers holding at once get a number each, never one between them.
    #[test]
    fn two_holders_at_once_take_two_numbers() {
        let p = project(NIGHT);
        let kids: Vec<_> = (0..6)
            .map(|i| {
                let mut c = p.command(&[
                    "queue",
                    "hold",
                    "--for",
                    &format!("w{i}"),
                    "ci",
                    "--",
                    "true",
                ]);
                c.stdout(std::process::Stdio::piped());
                c.spawn().unwrap()
            })
            .collect();
        let mut ids: Vec<String> = kids
            .into_iter()
            .map(|k| {
                let o = k.wait_with_output().unwrap();
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_string()
            })
            .collect();
        ids.sort();
        assert_eq!(ids, ["#1", "#2", "#3", "#4", "#5", "#6"]);
    }
}

/// A build without the feature reads the windows and says what it lacks.
#[cfg(not(feature = "held"))]
#[test]
fn a_build_without_held_runs_says_so() {
    let p = project(NIGHT);
    p.ok(&["now"]);
    assert!(
        p.fails(&["queue", "held"])
            .contains("built without the `held` feature")
    );
    let o = p.run(&["stamp", "-"], Some("{{queue start #1}}"));
    assert!(
        o.stderr.contains("built without the `held` feature"),
        "{}",
        o.stderr
    );
}
