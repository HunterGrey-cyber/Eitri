//! The window's editor runs in the project, and the `nvim` it starts is the one on an absolute `PATH` entry, the same
//! file whose version the window reads; an `nvim` the project holds is never run, nor what a wrapper calls by name, and with no other the editor says what
//! it says on a machine without one.
//!
//! A plain `main` (`harness = false`): `own_display_scan` requires a test that starts the product binary to isolate its
//! display in `main`. Opt-in with `-- --ignored`: it opens a whole window (`Xvfb`, WebKitGTK). Both `nvim`s are
//! stand-ins that note their arguments and exit, so no real one is needed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "support/own_x_server.rs"]
mod own_x_server;
mod script_fixture {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/executable.rs"));
}

/// A hang guard, not a speed bound: the wait ends as soon as an editor child has been tried.
const HANG: Duration = Duration::from_secs(90);

/// A program that notes its arguments, then calls `editor-itself` by name as a wrapper does, and fails.
fn stand_in(path: &Path, notes: &Path) {
    let call = if path.ends_with("nvim") {
        "editor-itself 2>/dev/null\n"
    } else {
        ""
    };
    let body = format!("#!/bin/sh\necho \"$*\" >> '{}'\n{call}exit 1\n", notes.display());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    script_fixture::write_executable_script(path, body, 0o755).unwrap();
}

/// Opens a window on a project that holds an `nvim`, with `entry` first on `PATH`, and returns what the project's `nvim`
/// and the one on an absolute entry, if `elsewhere`, were started with, and why the editor failed.
fn started(name: &str, entry: &str, elsewhere: bool) -> (String, String, String) {
    let scratch = std::env::temp_dir().join(format!("ep-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let project = scratch.join("project");
    let (in_project, on_path) = (scratch.join("in-project"), scratch.join("on-path"));
    stand_in(&project.join("nvim"), &in_project);
    stand_in(&project.join("bin/nvim"), &in_project);
    stand_in(&project.join("editor-itself"), &in_project);
    stand_in(&project.join("bin/editor-itself"), &in_project);
    if elsewhere {
        stand_in(&scratch.join("tools/nvim"), &on_path);
    }
    // The window's own programs, without any `nvim` this machine has.
    let programs = scratch.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    for program in ["sh", "git", "env"] {
        let found = ["/usr/bin", "/bin"].map(|dir| PathBuf::from(dir).join(program));
        let found = found.iter().find(|path| path.exists()).expect("a system program");
        std::os::unix::fs::symlink(found, programs.join(program)).unwrap();
    }
    let runtime = scratch.join("run");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let path = format!("{entry}:{}:{}", scratch.join("tools").display(), programs.display());
    let log = std::fs::File::create(scratch.join("log")).unwrap();
    let mut window = Command::new(env!("CARGO_BIN_EXE_shell"))
        .arg(&project)
        .current_dir(&project)
        .env("PATH", path)
        .env("HOME", scratch.join("home"))
        .env("XDG_CONFIG_HOME", scratch.join("config"))
        .env("XDG_DATA_HOME", scratch.join("data"))
        .env("XDG_STATE_HOME", scratch.join("state"))
        .env("XDG_CACHE_HOME", scratch.join("cache"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("VERDANDI_CLAUDE_CLI_PATH", "/bin/false")
        .env("EITRI_FIRST_START", "off")
        .env_remove("EITRI_NVIM")
        .env_remove("NEOVIM_BIN")
        .env_remove("NVIM")
        .env_remove("EITRI_CONFIG_DIR")
        .env_remove("EITRI_LAUNCHED_FROM")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .expect("the window starts");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    let until = Instant::now() + HANG;
    // No stand-in is an editor, so every start ends in this line.
    let why = || {
        let log = read(&scratch.join("log"));
        let (_, failed) = log.split_once("LiveHarness::with_options failed after ")?;
        let (_, why) = failed.split_once('\n')?.0.split_once(": ")?;
        Some(why.to_owned())
    };
    while why().is_none() {
        assert!(window.try_wait().unwrap().is_none(), "{}", read(&scratch.join("log")));
        assert!(Instant::now() < until, "no editor: {}", read(&scratch.join("log")));
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = window.kill();
    let _ = window.wait();
    let result = (read(&in_project), read(&on_path), why().unwrap());
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn main() {
    if !std::env::args().any(|a| a == "--ignored" || a == "--include-ignored") {
        println!("editor_nvim_in_project: ignored (opens a window); run with `-- --ignored`");
        return;
    }
    let _server = own_x_server::isolate("editor_nvim_in_project", "1024x768x24");
    let (_, _, missing) = started("missing", "/does/not/exist", false);
    let mut wrong = Vec::new();
    for (name, entry, elsewhere) in [("empty", "", true), ("relative", "bin", true), ("nowhere", "", false)] {
        let (in_project, on_path, why) = started(name, entry, elsewhere);
        println!("{name}: the project's nvim: {in_project:?}; the one on PATH: {on_path:?}; {why}");
        if !in_project.is_empty() || on_path.contains("--embed") != elsewhere || (why == missing) == elsewhere {
            wrong.push(name);
        }
    }
    assert!(
        wrong.is_empty(),
        "an nvim of the project ran, or the one on PATH did not: {wrong:?}"
    );
}
