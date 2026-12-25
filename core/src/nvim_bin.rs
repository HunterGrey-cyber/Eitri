//! Which `nvim` binary the (forked) Neovide runtime spawns:
//! `EITRI_NVIM` above everything, then an inherited `NEOVIM_BIN` the fork already reads for
//! itself, then the user's own `PATH` nvim whenever it is new enough, then the newest eitri-
//! private copy the installer or `eitri setup` left under
//! `$XDG_DATA_HOME/eitri/nvim`, and only then plain `nvim` again -- letting the fork report its
//! own version error rather than this module guessing at one.
//!
//! [`resolve`] is the one impure caller `shell`'s `main()` needs; [`decide`] is the pure decision
//! with every filesystem/exec/env read passed in, which is what every test in this file drives.
//!
//! **A private copy is never put on `PATH`, never linked into `~/.local/bin`, and this module never
//! creates, replaces or removes anything named `nvim`/`vim`/`vi`**, so the user's own editor stays untouched --
//! everything here only ever *reads*.
//!
//! **How the choice reaches the fork.** `main()` does not route this through
//! `NeovideEditorPaneOptions::child_env` the way every other per-child variable in this codebase is
//! (see `shell::pane_switch`'s own module doc for that general rule, and why it exists). It cannot:
//! the pinned fork's `CmdLineSettings` has `#[arg(long = "neovim-bin", env = "NEOVIM_BIN")]`
//! (`cmd_line.rs:229` at the pinned rev), and `LiveHarness::with_options` builds that settings value
//! -- via `CmdLineSettings::default()` or `parse_from(argv)`, `live_harness.rs` around 413-419 at the
//! same rev -- by having *clap* read `NEOVIM_BIN` out of **this process's own environment** at parse
//! time, before any child-env map reaches a `Command` at all. Extra argv cannot carry it either:
//! every extra nvim argument `shell` passes goes after `--`, which is nvim's own arguments, not the
//! fork's. So `main()` must call `unsafe { std::env::set_var(NEOVIM_BIN_ENV, ..) }` on itself, once,
//! before any other thread exists to race it. Unlike `TMUX`/`TMUX_PANE` (`pane_switch`'s own reason
//! for never doing this), leaking `NEOVIM_BIN` into every other child of `shell` -- nvim's own
//! `:terminal` jobs, the sidecar, `claude` and its Bash tool -- is harmless, because only Neovide
//! and [`resolve`] ever read it. Two children must not see it: the bottom terminal's shell, which
//! removes it itself (`eitri_terminal::pty::REMOVED_ENV`), and a window started for another
//! project, whose own [`resolve`] would take the value for the user's, so the start drops a private
//! copy's path ([`is_private_copy`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Above everything: an absolute path to the exact binary to run. A value that is not absolute, or
/// not a file, is a hard startup failure naming this variable.
pub const NVIM_OVERRIDE_ENV: &str = "EITRI_NVIM";

/// The pinned fork's own setting (`CmdLineSettings`'s `#[arg(long = "neovim-bin", env =
/// "NEOVIM_BIN")]`, in the pinned fork's `cmd_line.rs`) -- read here only so [`Choice`] can say what
/// it will use; never Eitri's to set when it is already present.
/// `main()` writes this same variable on the two branches that need it -- see this module's own doc
/// above for why that write cannot go through `child_env` instead.
pub const NEOVIM_BIN_ENV: &str = "NEOVIM_BIN";

/// The oldest nvim Eitri runs. The editor pane hands the same floor to the fork
/// (`neovide_editor::NVIM_FLOOR`, held equal by `shell/tests/nvim_floor_agrees.rs`), whose own
/// requirement, 0.12, is Neovide's. LazyVim wants more (0.11.2), but that is LazyVim's to say.
pub const MINIMUM_VERSION: (u64, u64, u64) = (0, 11, 0);

/// The oldest nvim release Eitri does not fully support yet: it starts and edits, but some of Eitri's parts (file
/// reload among them) behave differently on it. Compared by version because this is about what has been made to
/// work, not about a feature nvim has or lacks.
pub const FIRST_NOT_FULLY_SUPPORTED: (u64, u64) = (0, 13);

/// The one line a window shows when the nvim it runs is [`FIRST_NOT_FULLY_SUPPORTED`] or newer; `None` for an older
/// one, which is supported.
pub fn support_note(version: (u64, u64, u64)) -> Option<String> {
    let (major, minor, _) = version;
    ((major, minor) >= FIRST_NOT_FULLY_SUPPORTED).then(|| {
        format!(
            "Neovim {major}.{minor} is not fully supported yet; file reload and a few other features may misbehave. \
             Use 0.12 or set {NVIM_OVERRIDE_ENV} to a 0.12 build."
        )
    })
}

/// `$XDG_DATA_HOME/eitri/<this>`: where the installer's `tar --strip-components=1`
/// lands a version, and where [`resolve`] looks for one. The exact path a match is built from is
/// `<root>/<X.Y.Z>/bin/nvim` -- the layout contract this module shares with the installer.
pub const PRIVATE_NVIM_SUBDIR: &str = "eitri/nvim";

/// How long [`resolve`]'s own `<path> --version` probe waits before giving up. A `PATH` `nvim` can
/// be anything -- a wrapper script, a stuck mount -- and startup must never hang on it.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// What [`resolve`] settled on, and everything `main()` needs to act on it (set `NEOVIM_BIN`, or
/// not) and print its one startup line saying what was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// `EITRI_NVIM` named this file explicitly.
    Explicit(PathBuf),
    /// `NEOVIM_BIN` was already set on this process before it decided anything -- the user's or a
    /// launcher's own choice, never Eitri's to overwrite.
    Inherited(PathBuf),
    /// The user's own `PATH` nvim is new enough, or nothing usable was found anywhere -- either way
    /// the fork's own lookup of plain `"nvim"`, on the `PATH` of [`editor_path`], is right, and it reports its own
    /// version error when there is one to report.
    Path,
    /// The newest Eitri-private copy: the `PATH` nvim was too old or absent, and at least one
    /// private copy exists.
    Private {
        /// `<private root>/<X.Y.Z>/bin/nvim`.
        path: PathBuf,
        /// That copy's own version, parsed from its directory name (never probed -- an official
        /// release tarball's own name already says what it is).
        version: (u64, u64, u64),
        /// What `PATH` had, for [`Choice::describe`]'s line (see [`PathNvim`]).
        on_path: PathNvim,
    },
}

/// What [`decide`] found on `PATH` when a private copy won, so the startup line says the true reason.
///
/// Three values distinguish an absent `nvim` from a present one whose version probe failed or
/// timed out; `Option<Version>` would report both as absent and give a misleading startup line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathNvim {
    /// Nothing named `nvim` on `PATH` (the probe never ran).
    Absent,
    /// An `nvim` whose `--version` did not answer with a parseable first line within the probe's
    /// timeout -- a wrapper script, a stuck mount, a crash.
    Unreadable,
    /// An `nvim` of this version, older than [`MINIMUM_VERSION`] (a new enough one wins outright).
    Version((u64, u64, u64)),
}

impl Choice {
    /// The path `main()` should write into [`NEOVIM_BIN_ENV`] on this process, or `None` on the two
    /// branches that must leave it alone: [`Choice::Inherited`] (never overwritten) and
    /// [`Choice::Path`] (the fork's own default lookup already does the right thing).
    pub fn neovim_bin_to_set(&self) -> Option<&Path> {
        match self {
            Choice::Explicit(path) | Choice::Private { path, .. } => Some(path),
            Choice::Inherited(_) | Choice::Path => None,
        }
    }

    /// The version of the nvim this choice runs: a private copy's from its directory name, any other from its
    /// `--version` (the plain `nvim` looked up on `path_var`, as the fork's own spawn finds it); `None` when it cannot
    /// be read. It may spawn that nvim and wait up to two seconds: never call it on the GTK thread.
    pub fn running_version(&self, path_var: Option<&OsStr>) -> Option<(u64, u64, u64)> {
        match self {
            Choice::Private { version, .. } => Some(*version),
            Choice::Explicit(path) | Choice::Inherited(path) => version_of_binary(path),
            Choice::Path => which_nvim(path_var).and_then(|path| version_of_binary(&path)),
        }
    }

    /// The line `main()` prints at startup: what was chosen, and why.
    pub fn describe(&self) -> String {
        match self {
            Choice::Explicit(path) => format!("nvim: {} ({NVIM_OVERRIDE_ENV})", path.display()),
            Choice::Inherited(path) => {
                format!(
                    "nvim: {} ({NEOVIM_BIN_ENV}, inherited -- not Eitri's own choice)",
                    path.display()
                )
            }
            Choice::Path => "nvim: nvim (on PATH)".to_string(),
            Choice::Private { path, on_path, .. } => {
                let on_path = match on_path {
                    PathNvim::Absent => "none".to_string(),
                    PathNvim::Unreadable => "an nvim that did not report its version".to_string(),
                    PathNvim::Version((a, b, c)) => format!("{a}.{b}.{c}"),
                };
                format!("nvim: {} (Eitri's own copy; your PATH has {on_path})", path.display())
            }
        }
    }
}

/// The pure decision, the module doc's order in five steps: every filesystem, exec and environment
/// read passed in, so
/// this is driven entirely by this file's own tests with no real process, nvim or filesystem.
///
/// - `nvim_override`: [`NVIM_OVERRIDE_ENV`]'s raw value, if set.
/// - `inherited_neovim_bin`: [`NEOVIM_BIN_ENV`]'s raw value, if the caller's own environment already
///   had it set before anything here decided something -- never what this module itself would go on
///   to write, which only happens in `main()`, after `resolve` has already returned.
/// - `is_file`: validates steps 1 and 2's path. A closure, rather than calling `Path::is_file`
///   directly, so "not a file" can be asserted with no real filesystem.
/// - `path_nvim`: the result of a `PATH` walk for an executable literally named `nvim`, or `None`
///   when nothing on `PATH` matches.
/// - `private_candidates`: every directory entry [`resolve`] found directly under
///   `$XDG_DATA_HOME/eitri/nvim`, each paired with the `bin/nvim` path inside it. **Unfiltered**
///   -- this function applies the `^[0-9]+\.[0-9]+\.[0-9]+$` pattern and the version sort, so a
///   `nvim-linux-x86_64/`-named sibling (the official tarball's own top directory, never searched)
///   is excluded here rather than by a caller having to agree about which names count.
/// - `version_of`: runs `<path> --version`, parses its first line, and is called **at most once** --
///   and only when `private_candidates` is non-empty *and* `path_nvim` is `Some`. A host with no
///   private copy at all never pays for this probe, because the answer is [`Choice::Path`] either
///   way.
///
/// Returns `Err` only for steps 1 and 2's own validation failure, naming the variable: the value is
/// not an absolute path, or not a file. **Absolute, for both**, because of the fork's spawn, which sets
/// the child's working directory to the project, so a relative value would be checked here against
/// `shell`'s own cwd and then run from a different directory -- two files, one name. (A bare command
/// name in an inherited `NEOVIM_BIN`, which the fork would look up on `PATH`, is refused by the same
/// rule.)
pub fn decide(
    nvim_override: Option<&OsStr>,
    inherited_neovim_bin: Option<&OsStr>,
    is_file: impl Fn(&Path) -> bool,
    path_nvim: Option<&Path>,
    private_candidates: &[(String, PathBuf)],
    version_of: impl FnOnce(&Path) -> Option<(u64, u64, u64)>,
) -> Result<Choice, String> {
    if let Some(raw) = nvim_override {
        let path = PathBuf::from(raw);
        return if !path.is_absolute() {
            Err(format!(
                "{NVIM_OVERRIDE_ENV}={} is not an absolute path (nvim runs from the project directory, \
                 so a relative one would name a different file)",
                path.display()
            ))
        } else if is_file(&path) {
            Ok(Choice::Explicit(path))
        } else {
            Err(format!("{NVIM_OVERRIDE_ENV}={} is not a file", path.display()))
        };
    }
    if let Some(raw) = inherited_neovim_bin {
        let path = PathBuf::from(raw);
        return if !path.is_absolute() {
            Err(format!(
                "{NEOVIM_BIN_ENV}={} (inherited from your own environment) is not an absolute path \
                 (nvim runs from the project directory, so a relative one would name a different file); \
                 set it to an absolute path or unset it",
                path.display()
            ))
        } else if is_file(&path) {
            Ok(Choice::Inherited(path))
        } else {
            Err(format!(
                "{NEOVIM_BIN_ENV}={} (inherited from your own environment) is not a file",
                path.display()
            ))
        };
    }

    let Some((version, private_path)) = newest_private_candidate(private_candidates) else {
        return Ok(Choice::Path);
    };

    let on_path = match path_nvim {
        None => PathNvim::Absent,
        Some(path) => match version_of(path) {
            Some(version) if version >= MINIMUM_VERSION => return Ok(Choice::Path),
            Some(version) => PathNvim::Version(version),
            None => PathNvim::Unreadable,
        },
    };

    Ok(Choice::Private {
        path: private_path,
        version,
        on_path,
    })
}

/// The newest entry matching `^[0-9]+\.[0-9]+\.[0-9]+$`, compared as `(major, minor, patch)` rather
/// than as text -- so `0.11.10` outranks `0.11.9`. `None` when the
/// listing is empty or nothing in it matches.
fn newest_private_candidate(candidates: &[(String, PathBuf)]) -> Option<((u64, u64, u64), PathBuf)> {
    candidates
        .iter()
        .filter_map(|(name, path)| parse_version_dirname(name).map(|v| (v, path.clone())))
        .max_by_key(|(v, _)| *v)
}

/// `name` is exactly `<digits>.<digits>.<digits>` -- no leading `v`, no suffix, no extra component.
fn parse_version_dirname(name: &str) -> Option<(u64, u64, u64)> {
    let mut parts = name.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some((parse_digits(major)?, parse_digits(minor)?, parse_digits(patch)?))
}

fn parse_digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Parses `nvim --version`'s first line: `NVIM v0.11.4`, or a dev build's
/// `NVIM v0.12.0-dev-1234+g<sha>`. Only the `PATH` nvim is ever probed with this -- the private
/// copies [`decide`] picks are official release tarballs already named by their own `<X.Y.Z>` (see
/// that function's own doc on when `version_of` even runs).
pub fn parse_nvim_version_line(first_line: &str) -> Option<(u64, u64, u64)> {
    let rest = first_line.trim().strip_prefix("NVIM v")?;
    let core = rest.split(|c: char| c != '.' && !c.is_ascii_digit()).next()?;
    parse_version_dirname(core)
}

/// `$XDG_DATA_HOME/eitri/nvim`, or `<home>/.local/share/eitri/nvim` when `XDG_DATA_HOME` is
/// unset, empty or not absolute -- the same three-case rule `core::state_paths::state_subdir`
/// uses for `XDG_STATE_HOME`, and `agent::providers::claude_sidecar::user_sidecar_path` uses for its
/// own directory under this same `XDG_DATA_HOME` (that function's own doc: `core` depends on
/// `agent`, never the reverse, so the rule is reproduced here rather than shared). `None` when
/// neither gives a usable absolute directory.
pub fn private_nvim_root(xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    match xdg_data_home {
        Some(dir) if Path::new(dir).is_absolute() => Some(PathBuf::from(dir).join(PRIVATE_NVIM_SUBDIR)),
        _ => match home {
            Some(home) if Path::new(home).is_absolute() => {
                Some(PathBuf::from(home).join(".local/share").join(PRIVATE_NVIM_SUBDIR))
            }
            _ => None,
        },
    }
}

/// `neovim_bin` is `<private root>/<X.Y.Z>/bin/nvim`, the one kind of path a window chooses for itself and leaves in
/// [`NEOVIM_BIN_ENV`]. Its chat and page windows inherit that, so which process wrote the value cannot tell; a path of
/// this shape can, and a person who exported one gets the order this module would choose anyway.
pub fn is_private_copy(neovim_bin: &OsStr, xdg_data_home: Option<&OsStr>, home: Option<&OsStr>) -> bool {
    let root = private_nvim_root(xdg_data_home, home);
    let Some(rest) = root
        .as_deref()
        .and_then(|root| Path::new(neovim_bin).strip_prefix(root).ok())
    else {
        return false;
    };
    let mut parts = rest.components();
    let version = parts.next().and_then(|part| part.as_os_str().to_str());
    version.and_then(parse_version_dirname).is_some() && parts.as_path() == Path::new("bin/nvim")
}

/// Every directory directly under `root`, paired with the `bin/nvim` path inside it -- [`decide`]
/// applies the version filter and sort; this only lists, once, with no subprocess. A `root` that
/// does not exist yet (`eitri setup`/the installer never ran, the ordinary case) is silently
/// empty, not an error -- absence is the normal state here, not a fault.
fn list_private_candidates(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let path = entry.path().join("bin").join("nvim");
            Some((name, path))
        })
        .collect()
}

/// The `PATH` the editor's nvim child must be given last, when the one it would have (the last in `env`, what the window
/// sets on it, else `inherited`, this process's) has an empty or relative entry: the fork looks a bare `nvim` up on it
/// from the project. The rule is `agent::jsonrpc_link::child_path`'s, but an entry that is not UTF-8 goes too, because
/// the fork takes text only. `None` when every entry is absolute: the child's stays as it is.
pub fn editor_path(env: &[(String, String)], inherited: Option<&OsStr>) -> Option<String> {
    let own = env.iter().rev().find(|(name, _)| name == "PATH");
    let path = own.map(|(_, value)| OsStr::new(value)).or(inherited);
    let kept = agent::jsonrpc_link::child_path(path)?;
    let text = std::env::join_paths(std::env::split_paths(&kept).filter(|dir| dir.to_str().is_some())).ok()?;
    let text = agent::jsonrpc_link::child_path(Some(&text)).unwrap_or(text);
    text.into_string().ok()
}

/// A `which`-style walk of the `PATH` the editor's nvim gets ([`editor_path`]) for an executable literally named
/// `nvim`, so the file asked for its version is the one the fork's own lookup starts: the first entry
/// holding a file at `<dir>/nvim` this process can execute. No `$PATHEXT` handling -- this crate
/// does not compile off unix (this crate's own top-level doc).
///
/// **A relative (or empty, PATH's own "means `.`" convention) entry is skipped, never joined**:
/// this function's caller resolves it against *this* process's own cwd, but the pinned
/// fork's own `NEOVIM_BIN` spawn resolves a relative value against the *project* directory instead
/// (`current_dir(project)`, fork `src/bridge/command.rs:79-89`) -- so a relative match here could
/// name a different file from the one that actually runs.
fn which_nvim(path_var: Option<&OsStr>) -> Option<PathBuf> {
    let searched = editor_path(&[], path_var).map(OsString::from);
    std::env::split_paths(searched.as_deref().or(path_var)?)
        .map(|dir| dir.join("nvim"))
        .find(|candidate| is_executable_file(candidate))
}

/// Whether `path` is a regular file this process may execute: the lookup of a bare name passes over one whose execute
/// bits are another user's.
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    path.is_file()
        && std::ffi::CString::new(path.as_os_str().as_bytes())
            // SAFETY: the name is NUL-terminated, and `access` only checks this process's permission.
            .is_ok_and(|name| unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0)
}

/// Above this many bytes of `<path> --version`'s stdout, [`version_of_binary`] stops reading:
/// a real `nvim`'s first line -- the only line [`parse_nvim_version_line`] ever looks at -- is a
/// few dozen bytes, and its whole `--version` dump is a few hundred more.
const VERSION_PROBE_MAX_OUTPUT_BYTES: u64 = 4096;

/// Runs `<path> --version`, parses its first line, gives up after [`VERSION_PROBE_TIMEOUT`].
///
/// **Bounded two ways, because `path` is a `PATH` entry this process does not control**: stdout is
/// piped and read through
/// [`VERSION_PROBE_MAX_OUTPUT_BYTES`]-capped [`std::io::Read::take`] rather than
/// `Command::output()`'s unbounded buffer, so a binary that never stops printing cannot grow this
/// process's memory without bound; and the child is always `kill()`ed before `wait()`, on every
/// path out of this function that has not already seen it exit, so an unkilled child still writing
/// into a pipe nobody is draining can never block `wait()` forever. stdin is null and stderr is
/// discarded; neither is read.
///
/// **The child's exit, not the end of its stdout, ends the probe.** The first line is all
/// [`parse_nvim_version_line`] reads, so the reader hands it over as soon as it has a newline (or
/// the cap, or end-of-file) and goes on draining the rest, so a real `nvim` printing its remaining
/// lines never meets a closed pipe. Then the child's exit status is awaited, within the same
/// deadline, and must be a success. End-of-file alone would say nothing about the child: any
/// process that holds a copy of the pipe's write end keeps it open after the child has exited --
/// a background process the binary started, or an unrelated child that another thread of this
/// process spawned in the instant between `pipe()` and setting close-on-exec, which is two calls
/// on macOS, where the standard library has no `pipe2`.
///
/// The reader thread is **not joined**: it ends at end-of-file or the cap, which may be after this
/// function returns when such a copy is held, and it owns nothing but the pipe's read end. This
/// reads this process's environment only before the spawn, on the caller's thread and through the
/// standard library, which locks it against its own `set_var` -- which is
/// what makes `main()`'s later `unsafe { std::env::set_var(NEOVIM_BIN_ENV, ..) }` (documented at
/// that call site) safe even if a probe's reader from an earlier `resolve()` call is still
/// outstanding: that thread never touches the environment.
fn version_of_binary(path: &Path) -> Option<(u64, u64, u64)> {
    version_of_binary_within(path, VERSION_PROBE_TIMEOUT)
}

/// [`version_of_binary`] with its whole budget, from the spawn to the child's exit, given.
fn version_of_binary_within(path: &Path, budget: Duration) -> Option<(u64, u64, u64)> {
    let deadline = std::time::Instant::now() + budget;
    version_of_binary_with_wait(path, deadline, |rx, _child| {
        rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    })
}

/// [`version_of_binary`] with the wait for the first line given, so a test can hold or answer it;
/// the wait for the child's exit runs to `deadline`.
fn version_of_binary_with_wait(
    path: &Path,
    deadline: std::time::Instant,
    wait_first_line: impl FnOnce(
        std::sync::mpsc::Receiver<Vec<u8>>,
        &mut std::process::Child,
    ) -> Result<Vec<u8>, std::sync::mpsc::RecvTimeoutError>,
) -> Option<(u64, u64, u64)> {
    let mut command = std::process::Command::new(path);
    // A wrapper may call the real editor by name, and the editor's own start gives it this `PATH` (`editor_path`).
    agent::jsonrpc_link::keep_absolute_path(&mut command);
    let mut child = command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || read_first_line_then_drain(stdout, tx));

    let version = wait_first_line(rx, &mut child)
        .ok()
        .and_then(|bytes| parse_nvim_version_line(String::from_utf8_lossy(&bytes).lines().next()?));
    let exited = match version {
        Some(_) => crate::child_wait::wait_until(&mut child, deadline, &std::time::Instant::now)
            .ok()
            .flatten(),
        None => None,
    };
    match exited {
        Some(status) if status.success() => version,
        Some(_) => None,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Sends `stdout`'s first line (up to and including its newline, or what came before the cap or
/// end-of-file) on `tx`, then reads on to end-of-file or the cap, dropping the rest.
fn read_first_line_then_drain(stdout: std::process::ChildStdout, tx: std::sync::mpsc::Sender<Vec<u8>>) {
    use std::io::{BufRead, Read};
    let mut stdout = std::io::BufReader::new(stdout.take(VERSION_PROBE_MAX_OUTPUT_BYTES));
    let mut first = Vec::new();
    let _ = stdout.read_until(b'\n', &mut first);
    let _ = tx.send(first);
    let _ = std::io::copy(&mut stdout, &mut std::io::sink());
}

/// The one impure caller `shell`'s `main()` needs: reads [`NVIM_OVERRIDE_ENV`], [`NEOVIM_BIN_ENV`],
/// walks `PATH` for `nvim`, lists the private nvim root, and -- only when that listing is non-empty
/// -- probes the `PATH` nvim's version. See [`decide`] for the actual decision.
pub fn resolve() -> Result<Choice, String> {
    let nvim_override = std::env::var_os(NVIM_OVERRIDE_ENV);
    let inherited = std::env::var_os(NEOVIM_BIN_ENV);
    let path_nvim = which_nvim(std::env::var_os("PATH").as_deref());
    let home = std::env::var_os("HOME");
    let xdg_data_home = std::env::var_os("XDG_DATA_HOME");
    let private_candidates = private_nvim_root(xdg_data_home.as_deref(), home.as_deref())
        .map(|root| list_private_candidates(&root))
        .unwrap_or_default();
    decide(
        nvim_override.as_deref(),
        inherited.as_deref(),
        Path::is_file,
        path_nvim.as_deref(),
        &private_candidates,
        version_of_binary,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_release_not_fully_supported_gets_the_note() {
        for older in [(0, 11, 0), (0, 12, 6), (0, 12, 99)] {
            assert_eq!(support_note(older), None, "{older:?}");
        }
        assert_eq!(
            support_note((0, 13, 0)).as_deref(),
            Some(
                "Neovim 0.13 is not fully supported yet; file reload and a few other features may misbehave. \
                 Use 0.12 or set EITRI_NVIM to a 0.12 build."
            )
        );
        assert!(support_note((0, 14, 2))
            .unwrap()
            .starts_with("Neovim 0.14 is not fully supported yet;"));
        assert!(support_note((1, 0, 0))
            .unwrap()
            .starts_with("Neovim 1.0 is not fully supported yet;"));
    }

    /// The real probe on `PATH`'s nvim: 0.13 and newer get the note, 0.11 and 0.12 nothing.
    #[test]
    #[ignore = "needs a real nvim on PATH; spends no tokens and needs no display"]
    fn the_path_nvim_gets_the_note_only_when_not_fully_supported() {
        let path = std::env::var_os("PATH");
        let version = Choice::Path
            .running_version(path.as_deref())
            .expect("PATH's nvim answers --version");
        let note = support_note(version);
        eprintln!("nvim {version:?}: {note:?}");
        assert_eq!(note.is_some(), (version.0, version.1) >= (0, 13), "{version:?}");
    }

    #[test]
    fn a_private_copy_runs_the_version_its_directory_names() {
        let choice = Choice::Private {
            path: PathBuf::from("/data/eitri/nvim/0.13.0/bin/nvim"),
            version: (0, 13, 0),
            on_path: PathNvim::Absent,
        };
        assert_eq!(choice.running_version(None), Some((0, 13, 0)));
        let empty = Some(OsStr::new("/does/not/exist"));
        assert_eq!(Choice::Path.running_version(empty), None, "no nvim on PATH to ask");
    }

    use super::*;
    use std::cell::Cell;

    fn always_is_file(_: &Path) -> bool {
        true
    }

    fn never_is_file(_: &Path) -> bool {
        false
    }

    #[test]
    fn eitri_nvim_wins_when_it_is_a_file() {
        let chosen = decide(
            Some(OsStr::new("/opt/my-nvim")),
            None,
            always_is_file,
            None,
            &[],
            |_| panic!("must not probe a version when EITRI_NVIM already decided it"),
        )
        .unwrap();
        assert_eq!(chosen, Choice::Explicit(PathBuf::from("/opt/my-nvim")));
    }

    #[test]
    fn eitri_nvim_naming_a_non_file_is_an_error_naming_the_variable() {
        let err = decide(
            Some(OsStr::new("/opt/does-not-exist")),
            None,
            never_is_file,
            None,
            &[],
            |_| panic!("not reached"),
        )
        .unwrap_err();
        assert!(err.contains("EITRI_NVIM"), "{err}");
        assert!(err.contains("/opt/does-not-exist"), "{err}");
    }

    #[test]
    fn an_inherited_neovim_bin_wins_over_path_and_private_and_is_never_overwritten() {
        let chosen = decide(
            None,
            Some(OsStr::new("/opt/inherited-nvim")),
            always_is_file,
            Some(Path::new("/usr/bin/nvim")),
            &[("0.99.0".to_string(), PathBuf::from("/private/0.99.0/bin/nvim"))],
            |_| panic!("must not probe a version when NEOVIM_BIN is already inherited"),
        )
        .unwrap();
        assert_eq!(chosen, Choice::Inherited(PathBuf::from("/opt/inherited-nvim")));
        // The type `main()` actually acts on: `Inherited` must never be written back.
        assert_eq!(chosen.neovim_bin_to_set(), None);
    }

    #[test]
    fn an_inherited_neovim_bin_naming_a_non_file_is_an_error_naming_the_variable() {
        let err = decide(None, Some(OsStr::new("/opt/gone")), never_is_file, None, &[], |_| {
            panic!("not reached")
        })
        .unwrap_err();
        assert!(err.contains("NEOVIM_BIN"), "{err}");
        assert!(err.contains("/opt/gone"), "{err}");
    }

    #[test]
    fn a_new_enough_path_nvim_wins_even_over_a_private_copy() {
        let calls = Cell::new(0);
        let chosen = decide(
            None,
            None,
            always_is_file,
            Some(Path::new("/usr/bin/nvim")),
            &[("0.9.5".to_string(), PathBuf::from("/private/0.9.5/bin/nvim"))],
            |p| {
                calls.set(calls.get() + 1);
                assert_eq!(p, Path::new("/usr/bin/nvim"));
                Some((0, 11, 4))
            },
        )
        .unwrap();
        assert_eq!(chosen, Choice::Path);
        assert_eq!(calls.get(), 1, "the PATH nvim's version is probed exactly once");
        assert_eq!(chosen.neovim_bin_to_set(), None);
    }

    #[test]
    fn a_too_old_path_nvim_falls_back_to_the_newest_private_copy() {
        let chosen = decide(
            None,
            None,
            always_is_file,
            Some(Path::new("/usr/bin/nvim")),
            &[
                ("0.11.9".to_string(), PathBuf::from("/private/0.11.9/bin/nvim")),
                ("0.11.10".to_string(), PathBuf::from("/private/0.11.10/bin/nvim")),
                ("0.9.5".to_string(), PathBuf::from("/private/0.9.5/bin/nvim")),
            ],
            |_| Some((0, 9, 5)),
        )
        .unwrap();
        assert_eq!(
            chosen,
            Choice::Private {
                path: PathBuf::from("/private/0.11.10/bin/nvim"),
                version: (0, 11, 10),
                on_path: PathNvim::Version((0, 9, 5)),
            },
            "0.11.10 must outrank 0.11.9 numerically, not lexically"
        );
    }

    #[test]
    fn an_absent_path_nvim_falls_back_to_the_newest_private_copy_with_no_probe() {
        let chosen = decide(
            None,
            None,
            always_is_file,
            None,
            &[("0.11.4".to_string(), PathBuf::from("/private/0.11.4/bin/nvim"))],
            |_| panic!("nothing on PATH to probe"),
        )
        .unwrap();
        assert_eq!(
            chosen,
            Choice::Private {
                path: PathBuf::from("/private/0.11.4/bin/nvim"),
                version: (0, 11, 4),
                on_path: PathNvim::Absent
            }
        );
    }

    #[test]
    fn a_private_nvim_linux_x86_64_subdirectory_is_never_searched() {
        let chosen = decide(
            None,
            None,
            always_is_file,
            None,
            &[
                (
                    "nvim-linux-x86_64".to_string(),
                    PathBuf::from("/private/nvim-linux-x86_64/bin/nvim"),
                ),
                ("0.11.4".to_string(), PathBuf::from("/private/0.11.4/bin/nvim")),
            ],
            |_| panic!("not reached"),
        )
        .unwrap();
        assert_eq!(
            chosen,
            Choice::Private {
                path: PathBuf::from("/private/0.11.4/bin/nvim"),
                version: (0, 11, 4),
                on_path: PathNvim::Absent
            }
        );
    }

    #[test]
    fn nothing_anywhere_falls_back_to_plain_path() {
        let chosen = decide(None, None, always_is_file, None, &[], |_| {
            panic!("no private copy exists")
        })
        .unwrap();
        assert_eq!(chosen, Choice::Path);
        assert_eq!(chosen.neovim_bin_to_set(), None);
    }

    #[test]
    fn the_version_probe_is_never_called_with_no_private_copy_even_when_path_has_an_old_nvim() {
        let chosen = decide(
            None,
            None,
            always_is_file,
            Some(Path::new("/usr/bin/nvim")),
            &[],
            |_| panic!("no private copy exists; the PATH version must not be probed"),
        )
        .unwrap();
        assert_eq!(chosen, Choice::Path);
    }

    #[test]
    fn version_lines_parse() {
        assert_eq!(parse_nvim_version_line("NVIM v0.11.4"), Some((0, 11, 4)));
        assert_eq!(
            parse_nvim_version_line("NVIM v0.12.0-dev-1234+g0123456"),
            Some((0, 12, 0))
        );
    }

    #[test]
    fn private_directory_names_sort_numerically_not_lexically() {
        let candidates = vec![
            ("0.9.9".to_string(), PathBuf::from("a")),
            ("0.11.9".to_string(), PathBuf::from("b")),
            ("0.11.10".to_string(), PathBuf::from("c")),
            ("0.2.0".to_string(), PathBuf::from("d")),
        ];
        let (version, path) = newest_private_candidate(&candidates).unwrap();
        assert_eq!(version, (0, 11, 10));
        assert_eq!(path, PathBuf::from("c"));
    }

    #[test]
    fn private_dirname_pattern_rejects_anything_not_exactly_three_numeric_components() {
        for bad in ["v0.11.4", "0.11", "0.11.4.1", "0.11.4-dev", "", "nvim-linux-x86_64"] {
            assert_eq!(parse_version_dirname(bad), None, "{bad:?} must not parse");
        }
        assert_eq!(parse_version_dirname("0.11.4"), Some((0, 11, 4)));
    }

    #[test]
    fn a_private_win_is_described_as_eitris_own_copy_with_what_path_has() {
        let chosen = Choice::Private {
            path: PathBuf::from("/home/x/.local/share/eitri/nvim/0.11.4/bin/nvim"),
            version: (0, 11, 4),
            on_path: PathNvim::Version((0, 9, 5)),
        };
        assert_eq!(
            chosen.describe(),
            "nvim: /home/x/.local/share/eitri/nvim/0.11.4/bin/nvim (Eitri's own copy; your PATH has 0.9.5)"
        );
        let chosen_no_path = Choice::Private {
            path: PathBuf::from("/x/bin/nvim"),
            version: (0, 11, 4),
            on_path: PathNvim::Absent,
        };
        assert!(chosen_no_path.describe().ends_with("your PATH has none)"));
        let chosen_unreadable = Choice::Private {
            path: PathBuf::from("/x/bin/nvim"),
            version: (0, 11, 4),
            on_path: PathNvim::Unreadable,
        };
        assert!(
            chosen_unreadable
                .describe()
                .ends_with("your PATH has an nvim that did not report its version)"),
            "{}",
            chosen_unreadable.describe()
        );
    }

    /// A PATH nvim whose probe fails or times out cannot be shown new enough, so the private copy
    /// wins. The diagnostic must still acknowledge that PATH contains nvim, rather than say none exists.
    #[test]
    fn a_path_nvim_whose_probe_fails_is_unreadable_not_absent() {
        let chosen = decide(
            None,
            None,
            always_is_file,
            Some(Path::new("/usr/bin/nvim")),
            &[("0.11.4".to_string(), PathBuf::from("/private/0.11.4/bin/nvim"))],
            |_| None,
        )
        .unwrap();
        assert_eq!(
            chosen,
            Choice::Private {
                path: PathBuf::from("/private/0.11.4/bin/nvim"),
                version: (0, 11, 4),
                on_path: PathNvim::Unreadable,
            }
        );
    }

    /// `EITRI_NVIM` and inherited `NEOVIM_BIN` must be absolute. A relative path could be checked
    /// in the shell's cwd but executed from the project directory, selecting a different file.
    /// Reject it before `is_file`, even when a same-named file exists in the shell's cwd.
    #[test]
    fn a_relative_eitri_nvim_or_neovim_bin_is_an_error_naming_the_variable() {
        for relative in ["bin/nvim", "./nvim", "nvim"] {
            let err = decide(Some(OsStr::new(relative)), None, always_is_file, None, &[], |_| {
                panic!("not reached")
            })
            .unwrap_err();
            assert!(err.contains("EITRI_NVIM"), "{err}");
            assert!(err.contains("not an absolute path"), "{err}");

            let err = decide(None, Some(OsStr::new(relative)), always_is_file, None, &[], |_| {
                panic!("not reached")
            })
            .unwrap_err();
            assert!(err.contains("NEOVIM_BIN"), "{err}");
            assert!(err.contains("not an absolute path"), "{err}");
        }
    }

    #[test]
    fn private_nvim_root_follows_the_same_three_case_rule_as_the_sidecar_directory() {
        assert_eq!(
            private_nvim_root(Some(OsStr::new("/data")), Some(OsStr::new("/home/x"))),
            Some(PathBuf::from("/data/eitri/nvim"))
        );
        assert_eq!(
            private_nvim_root(None, Some(OsStr::new("/home/x"))),
            Some(PathBuf::from("/home/x/.local/share/eitri/nvim"))
        );
        assert_eq!(private_nvim_root(None, None), None);
        // A relative `XDG_DATA_HOME` is ignored, falling back to `$HOME` -- the XDG spec's own rule.
        assert_eq!(
            private_nvim_root(Some(OsStr::new("relative")), Some(OsStr::new("/home/x"))),
            Some(PathBuf::from("/home/x/.local/share/eitri/nvim"))
        );
    }

    #[test]
    fn only_a_versioned_copy_under_the_private_root_is_a_private_copy() {
        let home = Some(OsStr::new("/home/x"));
        let private = |path: &str, data: Option<&str>| is_private_copy(OsStr::new(path), data.map(OsStr::new), home);
        assert!(private("/data/eitri/nvim/0.11.4/bin/nvim", Some("/data")));
        assert!(private("/home/x/.local/share/eitri/nvim/0.11.4/bin/nvim", None));
        assert!(!private("/data/eitri/nvim/0.11.4/bin/nvim", None), "another root");
        assert!(!private("/opt/nvim/bin/nvim", Some("/data")));
        assert!(!private("nvim", Some("/data")));
        assert!(!private("/data/eitri/nvim/nvim-linux-x86_64/bin/nvim", Some("/data")));
        assert!(!private("/data/eitri/nvim/0.11.4/bin/nvim-wrapper", Some("/data")));
        assert!(!private("/data/eitri/nvim/0.11.4/nvim", Some("/data")));
        assert!(!is_private_copy(
            OsStr::new("/data/eitri/nvim/0.11.4/bin/nvim"),
            None,
            None
        ));
    }

    #[test]
    fn list_private_candidates_is_empty_for_a_root_that_does_not_exist() {
        assert_eq!(list_private_candidates(Path::new("/does/not/exist/at/all")), Vec::new());
    }

    #[test]
    fn list_private_candidates_reads_real_directories_and_builds_the_bin_nvim_path() {
        let scratch = std::env::temp_dir().join(format!("nvim-bin-test-list-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(scratch.join("0.11.4").join("bin")).unwrap();
        std::fs::create_dir_all(scratch.join("nvim-linux-x86_64").join("bin")).unwrap();
        std::fs::write(scratch.join("a-stray-file"), b"").unwrap();

        let mut found = list_private_candidates(&scratch);
        found.sort();
        assert_eq!(
            found,
            vec![
                ("0.11.4".to_string(), scratch.join("0.11.4").join("bin").join("nvim")),
                (
                    "nvim-linux-x86_64".to_string(),
                    scratch.join("nvim-linux-x86_64").join("bin").join("nvim")
                ),
            ]
        );

        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn which_nvim_finds_the_first_path_entry_with_an_executable_nvim() {
        let scratch = std::env::temp_dir().join(format!("nvim-bin-test-which-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&scratch);
        let empty_dir = scratch.join("empty");
        let real_dir = scratch.join("real");
        std::fs::create_dir_all(&empty_dir).unwrap();
        std::fs::create_dir_all(&real_dir).unwrap();
        let nvim_path = real_dir.join("nvim");
        std::fs::write(&nvim_path, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&nvim_path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // A same-named entry that is not executable must not count.
        let non_exec_dir = scratch.join("non-exec");
        std::fs::create_dir_all(&non_exec_dir).unwrap();
        std::fs::write(non_exec_dir.join("nvim"), b"").unwrap();

        let path_var = std::env::join_paths([&non_exec_dir, &empty_dir, &real_dir]).unwrap();
        assert_eq!(which_nvim(Some(&path_var)), Some(nvim_path));

        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// Removes its directory on drop, including on an `assert!` panic mid-test (unwinding still
    /// runs destructors) -- used below only for the one scratch directory this file's tests ever
    /// create *inside the real checkout* rather than under `std::env::temp_dir()`, so a failing
    /// assertion can never leave it behind for `git status` to find.
    struct RemoveDirOnDrop(PathBuf);
    impl Drop for RemoveDirOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn which_nvim_skips_a_relative_or_empty_path_entry() {
        // The fork resolves `NEOVIM_BIN` with `current_dir(project)` (this module's top-level
        // doc, and fork `src/bridge/command.rs:79-89`), a directory that has nothing to do with
        // wherever this test process's own cwd happens to be -- so a relative (or PATH's-own-
        // empty-means-"." convention) entry that resolves to a real executable here, against this
        // process's cwd, must never be joined and returned: it would name a different file from
        // the one the fork would actually run.
        let cwd = std::env::current_dir().unwrap();
        let relative_name = format!("nvim-bin-test-cwd-relative-{}-{}", std::process::id(), line!());
        let relative_dir = PathBuf::from(&relative_name);
        let absolute_dir = cwd.join(&relative_name);
        let _ = std::fs::remove_dir_all(&absolute_dir);
        std::fs::create_dir_all(&absolute_dir).unwrap();
        let _cleanup = RemoveDirOnDrop(absolute_dir.clone());
        let relative_nvim = absolute_dir.join("nvim");
        std::fs::write(&relative_nvim, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&relative_nvim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        // Also a real absolute entry after the bad ones, to prove skipping continues the walk
        // rather than aborting it.
        let scratch = std::env::temp_dir().join(format!("nvim-bin-test-which-abs-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let absolute_nvim = scratch.join("nvim");
        std::fs::write(&absolute_nvim, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&absolute_nvim, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        let path_var = std::env::join_paths([OsStr::new(""), relative_dir.as_os_str(), scratch.as_os_str()]).unwrap();
        assert_eq!(which_nvim(Some(&path_var)), Some(absolute_nvim));

        // With nothing absolute at all, the walk is the child's: the system's own directories, never a relative match.
        let relative_only = std::env::join_paths([OsStr::new(""), relative_dir.as_os_str()]).unwrap();
        let system = which_nvim(Some(OsStr::new("/usr/bin:/bin")));
        assert_eq!(which_nvim(Some(&relative_only)), system);
        assert_eq!(which_nvim(None), system);

        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The editor's child gets the last `PATH` the window sets on it, else this process's, cut to its absolute entries;
    /// one of absolute entries only is not touched, whatever its bytes.
    #[test]
    fn the_editors_path_keeps_its_absolute_entries() {
        use std::os::unix::ffi::OsStrExt;
        let set = |path: &str| {
            [
                ("PATH".to_owned(), path.to_owned()),
                ("TERM".to_owned(), "x".to_owned()),
            ]
        };
        let of = |env: &[(String, String)], inherited: &[u8]| editor_path(env, Some(OsStr::from_bytes(inherited)));
        assert_eq!(of(&set("/shim:.:/usr/bin:"), b"/a").as_deref(), Some("/shim:/usr/bin"));
        assert_eq!(of(&set("/shim:/usr/bin"), b".:/a"), None);
        assert_eq!(of(&[], b"rel::/opt/bin/").as_deref(), Some("/opt/bin/"));
        assert_eq!(of(&[], b".").as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(of(&[], b"/a\xff:/b"), None);
        assert_eq!(of(&[], b"/a\xff:.:/b").as_deref(), Some("/b"));
        assert_eq!(of(&[], b"/a\xff:.").as_deref(), Some("/usr/bin:/bin"));
    }

    /// The file whose version is read is the one a child's own lookup of the bare name starts, with a file it may not
    /// execute and one of a relative entry before it.
    #[test]
    fn the_nvim_asked_for_its_version_is_the_one_started() {
        let scratch = crate::test_scratch_dir::ScratchDir::new("nvim", "same");
        let programs = [("rel", 0o755), ("barred", 0o601), ("first", 0o755), ("second", 0o755)];
        for (dir, mode) in programs {
            std::fs::create_dir_all(scratch.join(dir)).unwrap();
            let nvim = scratch.join(dir).join("nvim");
            let made = std::process::Command::new("sh")
                .args([
                    "-c",
                    "printf '#!/bin/sh\\necho \"$0\"\\n' > \"$1\" && chmod \"$2\" \"$1\"",
                    "sh",
                ])
                .arg(&nvim)
                .arg(format!("{mode:o}"))
                .status();
            assert!(made.unwrap().success());
        }
        let at = |dir: &str| scratch.join(dir).display().to_string();
        let path = format!(":rel:{}:{}:{}", at("barred"), at("first"), at("second"));
        let started = std::process::Command::new("nvim")
            .current_dir(&*scratch)
            .env("PATH", editor_path(&[], Some(OsStr::new(&path))).unwrap())
            .output()
            .unwrap();
        let started = String::from_utf8(started.stdout).unwrap();
        assert_eq!(
            which_nvim(Some(OsStr::new(&path))),
            Some(PathBuf::from(started.trim_end()))
        );
    }

    #[test]
    fn resolve_falls_back_to_plain_path_when_the_private_root_does_not_exist() {
        // A real end-to-end smoke test of `resolve()` itself. Deliberately does NOT touch `PATH`:
        // `pane_switch`'s own tests read the real `PATH` concurrently in this same test binary
        // (`cargo test`'s default runner), and this assertion does not need it touched anyway --
        // with no private nvim root at all, `decide` returns `Choice::Path` unconditionally,
        // before it would ever look at what is on `PATH` (see `decide`'s own doc on when the
        // version probe runs). `XDG_DATA_HOME` is pointed at a directory that cannot exist so this
        // developer's own real one (if any) is never consulted.
        //
        // SAFETY: `cargo test`'s default multi-threaded runner makes any process-wide mutation a
        // little uncomfortable; every value read and restored here is captured up front rather than
        // assumed, and nothing else in this crate's test suite reads or writes these three names.
        let saved_xdg = std::env::var_os("XDG_DATA_HOME");
        let saved_nvim = std::env::var_os(NVIM_OVERRIDE_ENV);
        let saved_neovim_bin = std::env::var_os(NEOVIM_BIN_ENV);
        unsafe {
            std::env::remove_var(NVIM_OVERRIDE_ENV);
            std::env::remove_var(NEOVIM_BIN_ENV);
            std::env::set_var("XDG_DATA_HOME", "/does/not/exist/at/all/xdg-data");
        }

        let result = resolve();

        unsafe {
            match saved_xdg {
                Some(v) => std::env::set_var("XDG_DATA_HOME", v),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match saved_nvim {
                Some(v) => std::env::set_var(NVIM_OVERRIDE_ENV, v),
                None => std::env::remove_var(NVIM_OVERRIDE_ENV),
            }
            match saved_neovim_bin {
                Some(v) => std::env::set_var(NEOVIM_BIN_ENV, v),
                None => std::env::remove_var(NEOVIM_BIN_ENV),
            }
        }

        assert_eq!(result, Ok(Choice::Path));
    }

    /// Writes and chmods `path` in a short-lived `sh` child. A write fd held by this process
    /// could be inherited by a concurrent test's child; executing `path` then fails with `ETXTBSY`
    /// until that unrelated child execs and closes its copy. Under `--test-threads=4`, the
    /// observed error is `spawn err: Os { code: 26, kind: ExecutableFileBusy, .. }`.
    fn write_executable_script(path: &Path, script: &str) {
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#)
            .arg("sh")
            .arg(script)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success(), "writing the test script failed: {status}");
    }

    /// The budget of a probe whose test expects an answer. Starting a script a test has just written
    /// took 1.5 to 2 s on the Mac CI runner under the suite's load, against the product's 2 s, so
    /// only the test of the default budget itself runs with it.
    const TEST_PROBE_BUDGET: Duration = Duration::from_secs(20);

    /// Asserts that the probe's child `pid` was reaped: a reaped child has no waitable status left.
    fn assert_reaped(pid: u32) {
        let mut status = 0;
        // SAFETY: `waitpid` writes only into `status`, which outlives the call.
        assert_eq!(unsafe { libc::waitpid(pid as i32, &mut status, libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }

    #[test]
    fn version_of_binary_parses_a_normal_versions_output() {
        let scratch = std::env::temp_dir().join(format!(
            "nvim-bin-test-version-normal-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let script = scratch.join("nvim");
        write_executable_script(
            &script,
            "#!/bin/sh\necho 'NVIM v0.11.4'\necho 'more build info'\nexit 0\n",
        );

        assert_eq!(version_of_binary_within(&script, TEST_PROBE_BUDGET), Some((0, 11, 4)));

        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The version line comes, then the binary exits while a process it started still holds its
    /// stdout: the pipe stays open, and only the child's exit can end the probe in time. A copy of
    /// the write end leaked into another test's child, as on macOS, is held the same way. The
    /// holder is waited for before the test ends, so it never outlives the test holding copies of
    /// other tests' descriptors.
    #[test]
    fn version_of_binary_answers_at_the_childs_exit_while_another_process_holds_its_stdout() {
        let scratch = crate::test_scratch_dir::ScratchDir::new("nvim-version", "held-stdout");
        let script = scratch.join("nvim");
        let release = scratch.join("release");
        let gone = scratch.join("gone");
        write_executable_script(&script, &format!(
            "#!/bin/sh\necho 'NVIM v0.11.4'\n(i=0; while [ ! -e '{}' ] && [ $i -lt 3000 ]; do i=$((i+1)); sleep 0.02; done; touch '{}') &\nexit 0\n",
            release.display(), gone.display()));

        let answer = version_of_binary_within(&script, TEST_PROBE_BUDGET);
        std::fs::write(&release, b"").unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(60);
        while !gone.exists() {
            assert!(std::time::Instant::now() < until, "the stdout holder never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(answer, Some((0, 11, 4)));
    }

    #[test]
    fn version_of_binary_refuses_a_good_line_from_a_binary_that_fails() {
        let scratch = crate::test_scratch_dir::ScratchDir::new("nvim-version", "fails");
        let script = scratch.join("nvim");
        write_executable_script(&script, "#!/bin/sh\necho 'NVIM v0.11.4'\nexit 3\n");
        assert_eq!(version_of_binary_within(&script, TEST_PROBE_BUDGET), None);
    }

    #[test]
    fn version_of_binary_gives_up_and_reaps_a_binary_that_prints_its_line_and_never_exits() {
        let scratch = crate::test_scratch_dir::ScratchDir::new("nvim-version", "never-exits");
        let script = scratch.join("nvim");
        write_executable_script(
            &script,
            "#!/bin/sh\necho 'NVIM v0.11.4'\nwhile true; do sleep 1; done\n",
        );

        let mut pid = None;
        let deadline = std::time::Instant::now() + Duration::from_millis(200);
        let result = version_of_binary_with_wait(&script, deadline, |rx, child| {
            pid = Some(child.id());
            rx.recv_timeout(Duration::from_secs(60))
        });
        assert_eq!(result, None);
        assert_reaped(pid.unwrap());
    }

    /// The default probe waits its whole budget for a binary that says nothing. A deadline cannot
    /// pass early, so this holds however slowly the machine starts the script; an upper bound
    /// would not.
    #[test]
    fn the_default_probe_waits_its_whole_budget_for_a_binary_that_says_nothing() {
        let scratch = crate::test_scratch_dir::ScratchDir::new("nvim-version", "default-wait");
        let script = scratch.join("nvim");
        write_executable_script(&script, "#!/bin/sh\nexec sleep 30\n");
        let started = std::time::Instant::now();
        assert_eq!(version_of_binary(&script), None);
        assert!(started.elapsed() >= VERSION_PROBE_TIMEOUT, "{:?}", started.elapsed());
    }

    #[test]
    fn version_of_binary_caps_output_and_kills_a_binary_that_never_stops_printing() {
        // The reader must finish at the byte cap while the printer is still alive.
        let scratch = std::env::temp_dir().join(format!(
            "nvim-bin-test-version-infinite-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let script = scratch.join("nvim");
        write_executable_script(
            &script,
            "#!/bin/sh\ntrap '' PIPE\nwhile true; do printf '%01024d' 0; done\n",
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let result = version_of_binary_with_wait(&script, deadline, |rx, child| {
            let bytes = rx
                .recv_timeout(Duration::from_secs(60))
                .expect("the capped reader finishes");
            assert_eq!(bytes.len(), VERSION_PROBE_MAX_OUTPUT_BYTES as usize);
            assert!(child.try_wait().unwrap().is_none(), "the endless printer still runs");
            Ok(bytes)
        });
        assert_eq!(result, None);

        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn version_of_binary_gives_up_and_reaps_a_binary_that_hangs_with_no_output() {
        let scratch =
            std::env::temp_dir().join(format!("nvim-bin-test-version-hang-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let script = scratch.join("nvim");
        write_executable_script(&script, "#!/bin/sh\nwhile true; do sleep 1; done\n");

        let mut pid = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let result = version_of_binary_with_wait(&script, deadline, |rx, child| {
            assert!(rx.try_recv().is_err(), "no stdout was available");
            assert!(child.try_wait().unwrap().is_none());
            pid = Some(child.id());
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        });
        assert_eq!(result, None);
        assert_reaped(pid.unwrap());

        let _ = std::fs::remove_dir_all(&scratch);
    }
}
