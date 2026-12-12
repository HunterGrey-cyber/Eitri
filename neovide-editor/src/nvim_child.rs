//! The embedded nvim's own process, and how Eitri ends it.
//!
//! **Ending nvim, never `:qa!`.** `:qa!` discards
//! unsaved buffers AND deletes their swap files; the pinned fork's own shutdown used to send it.
//! Now ending an editor is only: nvim's own `:confirm qall` (it asks the user, `shell`'s
//! `editor_quit`); closing its stdin (the fork's `LiveHarness::hang_up`), on which nvim exits
//! keeping its swap files; and, where that did not end it, [`end`]'s escalation by the pid held
//! here -- SIGTERM, which nvim answers the same way and which ends a dialog EOF does not, then
//! SIGKILL once [`SCHEDULE`]'s patience is spent. Where nvim may be in a prompt, SIGTERM comes
//! before the hang-up, not after it ([`SCHEDULE_IN_A_PROMPT`], the quit follow-up: after EOF, the
//! before the hang-up, not after it ([`SCHEDULE_IN_A_PROMPT`]: after EOF, the
//! no_force_quit.rs` holds the rule.
//!
//! **Which process is nvim.** Two sources, the better one first ([`NvimProcess`]):
//!
//! 1. **nvim's own answer.** Once the session is up the pane asks nvim `getpid()` over RPC, on a
//!    thread of its own ([`NvimProcess::learn`]). What answers on the fork's own pipe is nvim,
//!    whatever started it. Before the pane asked, it took
//!    the fork's direct child for nvim, and a `nvim` on `PATH` that is a shell script running nvim
//!    without `exec` -- or a `NEOVIM_BIN` launcher -- IS that child, `--embed` in its argv and all.
//!    A forced end then reached the launcher and left the hung nvim running
//!    (`a_launcher_that_does_not_exec_nvim_is_not_what_an_end_reaches`).
//! 2. **Until nvim answers** (it hung in its config before its loop ever ran): the process the fork
//!    started -- found by listing this process's direct children just before
//!    `LiveHarness::with_options` and again just after it, the one new child whose argv carries
//!    `--embed` ([`NvimChild::find_new`]) -- and only if it is nvim, its `/proc/<pid>/exe` a file
//!    named `nvim`. Otherwise the one `--embed` child of that process that is (a launcher's nvim),
//!    held from the launch on, since a launcher that exits leaves nvim re-parented and no longer
//!    under it. Neither: the pid is not known, nothing is signalled ([`Ended::Unknown`]), and only
//!    the fork's own report says whether nvim ended.
//!
//! A pidfd is taken on whatever is held, which pins that exact process: a later signal cannot reach
//! another process that reused the pid, and one sent to a process that already exited is a no-op
//! (`ESRCH`). Without a pidfd (a kernel before 5.3) a signal checks again, just before it is sent,
//! that the pid still carries `--embed` and, for the fork's own child, is still ours.
//!
//! Only Linux is implemented: elsewhere nothing is ever held, so nothing is signalled and only the
//! hang-up ends nvim.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The pids of this process's direct children, now. Empty where it cannot be read.
pub(crate) fn direct_children() -> Vec<u32> {
    imp::children_of(std::process::id())
}

/// One process held as nvim (or as the process the fork started, [`NvimChild::find_new`]).
#[derive(Debug)]
pub(crate) struct NvimChild {
    pid: u32,
    /// The fork's own direct child. Checked again by a kill that has no pidfd; a pid nvim reported,
    /// or one found under a launcher, is not ours to reap or to check for parentage.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    direct: bool,
    #[cfg(target_os = "linux")]
    pidfd: Option<std::os::fd::OwnedFd>,
}

impl NvimChild {
    /// The one direct child of this process that was not in `before` and whose argv carries
    /// `--embed`: the process the fork started, nvim or a launcher of it. `None` when there is no
    /// such child, or more than one: a kill must never guess.
    pub(crate) fn find_new(before: &[u32]) -> Option<NvimChild> {
        let mut found = direct_children()
            .into_iter()
            .filter(|pid| !before.contains(pid) && imp::argv_has_embed(*pid));
        let pid = found.next()?;
        if found.next().is_some() {
            return None;
        }
        Some(imp::hold(pid, true))
    }

    /// `pid` as nvim itself reported it (`getpid()`), held only if that process is alive with
    /// `--embed` in its argv once the pidfd pins it -- so a pid reused between the answer and the
    /// hold is refused, not held.
    pub(crate) fn reported(pid: u32) -> Option<NvimChild> {
        imp::hold_checked(pid)
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// Waits up to `within` for the killed process to be gone, reaping it if it is this process's
    /// own child: after the fork's own runtime is shut down (`LiveHarness::shutdown` returned)
    /// nothing else will. A launcher's nvim is reaped by the launcher. `true` once it is gone.
    pub(crate) fn reap(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        loop {
            match imp::try_reap(self) {
                Some(true) => return true,
                Some(false) | None if Instant::now() >= deadline => return false,
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

/// The embedded nvim's process, as far as it is known (the module doc's two sources).
#[derive(Debug)]
pub(crate) struct NvimProcess {
    /// What the fork started (source 2): nvim, or a launcher of it.
    launched: Option<NvimChild>,
    /// Source 2, resolved at launch -- when the fork's child is not nvim itself, the one nvim
    /// `--embed` child under it, held by a pidfd from then on. Found while the launcher still runs:
    /// once it has exited, nvim is re-parented and no longer under it,
    /// and only this hold still says whether nvim lives.
    found_below: Option<NvimChild>,
    /// Whether `launched` ran nvim itself when it was found (a process gone since has no `exe`).
    launched_is_nvim: bool,
    /// nvim's own `getpid()` answer (source 1), held once it came back.
    reported: OnceLock<NvimChild>,
}

impl NvimProcess {
    pub(crate) fn new(launched: Option<NvimChild>) -> NvimProcess {
        let launched_is_nvim = launched.as_ref().is_some_and(|child| imp::exe_is_nvim(child.pid));
        let found_below = launched
            .as_ref()
            .filter(|_| !launched_is_nvim)
            .and_then(|child| imp::nvim_child_of(child.pid));
        NvimProcess {
            launched,
            found_below,
            launched_is_nvim,
            reported: OnceLock::new(),
        }
    }

    /// The best process known to be nvim: its own answer, else the fork's child if that ran nvim,
    /// else the nvim found under it at launch.
    fn known_nvim(&self) -> Option<&NvimChild> {
        self.reported
            .get()
            .or(self.launched.as_ref().filter(|_| self.launched_is_nvim))
            .or(self.found_below.as_ref())
    }

    /// Whether nvim's own process is still alive, waiting up to `grace` for one that is exiting
    /// (an nvim whose exit the fork has just reported may take a moment to finish). `None` when no
    /// process is known to be nvim -- then only the fork's own report says anything.
    pub(crate) fn alive_within(&self, grace: Duration) -> Option<bool> {
        self.known_nvim().map(|nvim| imp::alive_within(nvim, grace))
    }

    /// A file descriptor that polls readable once nvim's process has exited: the pidfd held on the best process known
    /// to be nvim. Valid for as long as this value lives. `None` with no such process, or no pidfd (a kernel before
    /// 5.3, or not Linux).
    pub(crate) fn exit_fd(&self) -> Option<std::os::fd::RawFd> {
        self.known_nvim().and_then(imp::exit_fd)
    }

    /// Whether nvim runs behind a launcher: the process held as nvim is not the one the fork started, or, with no
    /// process known as the fork's (a launcher that exited before the pane looked), it is not this process's own child.
    pub(crate) fn behind_a_launcher(&self) -> bool {
        let Some(nvim) = self.known_nvim() else {
            return false;
        };
        if self.launched.as_ref().is_some_and(|launched| launched.pid != nvim.pid) {
            return true;
        }
        imp::parent_of(nvim.pid).is_some_and(|parent| parent != std::process::id())
    }

    /// The pid the fork started, for the log line at launch.
    pub(crate) fn launched_pid(&self) -> Option<u32> {
        self.launched.as_ref().map(NvimChild::pid)
    }

    /// nvim's own answer to `getpid()`. `false`, holding nothing, when that pid is no longer a live
    /// `--embed` process (it exited, or the number was reused before the hold).
    pub(crate) fn learn(&self, pid: u32) -> bool {
        if self.reported.get().is_some_and(|held| held.pid == pid) {
            return true;
        }
        match NvimChild::reported(pid) {
            Some(held) => self.reported.set(held).is_ok(),
            None => false,
        }
    }

    /// The pid [`end`] would watch and signal: nvim itself -- its own `getpid()` answer, else what
    /// the fork started if that is nvim, else the nvim a launcher started. Never the launcher.
    pub(crate) fn nvim_pid(&self) -> Option<u32> {
        self.with_nvim(NvimChild::pid)
    }

    fn with_nvim<R>(&self, f: impl FnOnce(&NvimChild) -> R) -> Option<R> {
        if let Some(nvim) = self.known_nvim() {
            return Some(f(nvim));
        }
        let launched = self.launched.as_ref()?;
        // Gone already (a zombie has no `exe` to read): a kill of it is a no-op, as it always was.
        if !imp::is_alive(launched) || imp::exe_is_nvim(launched.pid) {
            return Some(f(launched));
        }
        // A launcher that started nvim only after the launch was looked at.
        let below = imp::nvim_child_of(launched.pid)?;
        Some(f(&below))
    }
}

/// When [`end`] closes nvim's stdin and escalates, counted from the moment the ending starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Schedule {
    /// nvim's stdin is closed (the fork's `LiveHarness::hang_up`) then, if nvim still lives.
    pub(crate) hang_up_after: Duration,
    /// SIGTERM from then on, once per `term_every`, while nvim lives.
    pub(crate) term_after: Duration,
    pub(crate) term_every: Duration,
    /// SIGKILL, once, if nvim still lives.
    pub(crate) kill_after: Duration,
}

/// How [`end`] ended nvim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// It exited on the hang-up alone.
    Exited,
    /// It exited after SIGTERM.
    Terminated,
    /// SIGKILL: its swap files stay, without what it had not written to them yet.
    Killed,
    /// No process is known to be nvim: nothing is watched or signalled.
    Unknown,
}

/// The schedule Eitri ends nvim on ([`end`]): stdin closed at
/// once, SIGTERM from 1 s, SIGKILL at 5 s.
pub(crate) const SCHEDULE: Schedule = Schedule {
    hang_up_after: Duration::ZERO,
    term_after: Duration::from_secs(1),
    term_every: Duration::from_secs(1),
    kill_after: Duration::from_secs(5),
};

/// The schedule for an nvim that may be in a prompt (2026-09-28): SIGTERM at
/// once, while nvim's stdin -- its one channel to the UI -- is still open; stdin closed at 1 s;
/// SIGTERM again each second; SIGKILL at 5 s, still the last resort.
///
/// Why the order matters there, measured on nvim 0.12.5 under the pinned fork's own `lua/init.lua`
/// (`an_nvim_in_its_quit_dialog_exits_on_sigterm_sent_first`, and the matrix in
/// `ending_orders_in_a_quit_dialog`): EOF during `:confirm qall`'s dialog does nothing (the stdio
/// channel's exit event skips `preserve_exit` while `exiting` is set, and `:qall` sets it before
/// it asks). A SIGTERM after it runs `preserve_exit` -- the swap files get what nvim had not synced,
/// deadly signals are refused from then on -- and `getout`, whose `VimLeavePre` runs the fork's
/// `rpcrequest(neovide_channel_id, "neovide.quit", ...)` on the channel EOF already closed. That
/// error sets `did_emsg`, so `getout` calls `wait_return`, which inside the dialog's own prompt
/// (`vgetc_busy == 0`) waits for a key no UI can send; the later SIGTERMs are refused, and only the
/// SIGKILL at 5 s ends it (the GUI re-check's 2/2). Sent first, SIGTERM finds the channel open, the
/// fork answers, and nvim exits within milliseconds, the edit in the swap either way.
pub(crate) const SCHEDULE_IN_A_PROMPT: Schedule = Schedule {
    hang_up_after: Duration::from_secs(1),
    term_after: Duration::ZERO,
    term_every: Duration::from_secs(1),
    kill_after: Duration::from_secs(5),
};

/// [`SCHEDULE_IN_A_PROMPT`] when nvim may be in a prompt -- the pane knows it only for its own quit,
/// whose `:confirm qall` request has not come back -- else [`SCHEDULE`], hang-up first,
/// which idle nvim answers on the hang-up alone.
pub(crate) fn schedule(may_be_in_a_prompt: bool) -> Schedule {
    if may_be_in_a_prompt {
        SCHEDULE_IN_A_PROMPT
    } else {
        SCHEDULE
    }
}

/// Ends nvim on `schedule`, counted from `started_at`, and returns how. `hang_up` closes nvim's stdin
/// (the fork's `LiveHarness::hang_up`); it is called once, at `hang_up_after`, or sooner when nvim
/// is gone or no process is known to be nvim -- a caller that closes stdin itself passes a no-op.
///
/// Never `:qa!`, which Eitri never sends (`tests/no_force_quit.rs`): on EOF
/// idle nvim exits keeping the swap files of modified buffers, and writes what it had not synced
/// into them (measured on 0.12.5, `an_idle_nvim_exits_on_the_hang_up_keeping_its_edit`). SIGTERM
/// from `term_after`, once per `term_every`: nvim's own deadly-signal handler answers it as it
/// answers EOF (`preserve_exit`: swap files kept, edits written into them), and ends a dialog,
/// which EOF does not -- sent before the hang-up where nvim may be in a prompt
/// ([`SCHEDULE_IN_A_PROMPT`]'s doc says why). Only when nothing ended it by `kill_after` (a stopped
/// process, a Lua busy loop, a prompt `getout` waits in) SIGKILL by the pid held, which keeps the
/// swap files without what nvim had not written to them. Blocks until one of those, at most
/// `kill_after` plus a reap; `Unknown` at once, after the hang-up, when no process is known to be
/// nvim.
pub(crate) fn end(process: &NvimProcess, started_at: Instant, schedule: Schedule, hang_up: &mut dyn FnMut()) -> Ended {
    match process.with_nvim(|nvim| end_one(nvim, started_at, schedule, &mut *hang_up)) {
        Some(ended) => ended,
        None => {
            hang_up();
            Ended::Unknown
        }
    }
}

fn end_one(nvim: &NvimChild, started_at: Instant, schedule: Schedule, hang_up: &mut dyn FnMut()) -> Ended {
    end_one_with(nvim, started_at, schedule, hang_up, &mut RealWait)
}

trait EndWait {
    fn elapsed(&mut self, started_at: Instant) -> Duration;
    fn alive(&mut self, nvim: &NvimChild, within: Duration) -> bool;
}

struct RealWait;
impl EndWait for RealWait {
    fn elapsed(&mut self, started_at: Instant) -> Duration {
        started_at.elapsed()
    }
    fn alive(&mut self, nvim: &NvimChild, within: Duration) -> bool {
        imp::alive_within(nvim, within)
    }
}

fn end_one_with(
    nvim: &NvimChild,
    started_at: Instant,
    schedule: Schedule,
    hang_up: &mut dyn FnMut(),
    wait: &mut impl EndWait,
) -> Ended {
    let mut hung_up = false;
    let mut terminated = false;
    let mut next_term = schedule.term_after;
    let mut hang_up_once = |hung_up: &mut bool| {
        if !*hung_up {
            *hung_up = true;
            hang_up();
        }
    };
    loop {
        let gone = |terminated| if terminated { Ended::Terminated } else { Ended::Exited };
        if !wait.alive(nvim, Duration::ZERO) {
            hang_up_once(&mut hung_up);
            return gone(terminated);
        }
        let elapsed = wait.elapsed(started_at);
        if elapsed >= schedule.hang_up_after {
            hang_up_once(&mut hung_up);
        }
        if elapsed >= schedule.kill_after {
            let delivered = imp::signal(nvim, libc::SIGKILL);
            let reaped = nvim.reap(Duration::from_millis(500));
            println!(
                "[live] nvim (pid {}) did not exit within {:?}: SIGKILL {}, {}",
                nvim.pid(),
                schedule.kill_after,
                if delivered { "sent" } else { "not needed" },
                if reaped { "gone" } else { "not yet gone" },
            );
            return Ended::Killed;
        }
        if elapsed >= next_term && next_term < schedule.kill_after {
            if imp::signal(nvim, libc::SIGTERM) && !terminated {
                terminated = true;
                println!(
                    "[live] nvim (pid {}): SIGTERM {}",
                    nvim.pid(),
                    if hung_up {
                        "(it did not exit on its hang-up)"
                    } else {
                        "(its stdin still open: it may be in a prompt)"
                    }
                );
            }
            next_term += schedule.term_every;
        }
        let mut checkpoint = schedule.kill_after;
        if !hung_up {
            checkpoint = checkpoint.min(schedule.hang_up_after);
        }
        if next_term < schedule.kill_after {
            checkpoint = checkpoint.min(next_term);
        }
        // Waits for the next step, or for nvim to go; `alive_within` answers at once when it has.
        let remaining = checkpoint.saturating_sub(wait.elapsed(started_at));
        let _ = wait.alive(nvim, remaining);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::time::Duration;

    use super::NvimChild;

    /// `/proc/<pid>/stat`'s fourth field. The second, the command name, is in parentheses and may
    /// itself hold spaces or parentheses, so the fields are counted from the last `)`.
    pub(super) fn parent_of(pid: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let after_name = &stat[stat.rfind(')')? + 1..];
        after_name.split_whitespace().nth(1)?.parse().ok()
    }

    pub(super) fn children_of(parent: u32) -> Vec<u32> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| parent_of(*pid) == Some(parent))
            .collect()
    }

    pub(super) fn argv_has_embed(pid: u32) -> bool {
        std::fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|argv| argv.split(|b| *b == 0).any(|arg| arg == b"--embed"))
    }

    /// Whether the program `pid` runs is a file named `nvim` -- what a launcher script is not: its
    /// `exe` is its interpreter (`/usr/bin/bash`), whatever the script itself is called. A binary
    /// replaced while it runs reads `nvim (deleted)`.
    pub(super) fn exe_is_nvim(pid: u32) -> bool {
        std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| {
            exe.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name == "nvim" || name == "nvim (deleted)")
        })
    }

    pub(super) fn hold(pid: u32, direct: bool) -> NvimChild {
        // SAFETY: a plain syscall with no pointers; a non-negative return is a new fd we own.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
        let pidfd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) });
        NvimChild { pid, direct, pidfd }
    }

    /// Whether the held process is still running (not exited, not a zombie).
    pub(super) fn is_alive(child: &NvimChild) -> bool {
        match &child.pidfd {
            Some(pidfd) => !exited(pidfd, 0),
            None => std::fs::read_to_string(format!("/proc/{}/stat", child.pid))
                .ok()
                .and_then(|stat| {
                    let after = &stat[stat.rfind(')')? + 1..];
                    after.split_whitespace().next().map(|state| state != "Z")
                })
                .unwrap_or(false),
        }
    }

    /// Whether the held process is still running after waiting up to `grace` for it to exit.
    pub(super) fn alive_within(child: &NvimChild, grace: Duration) -> bool {
        match &child.pidfd {
            Some(pidfd) => !exited(pidfd, i32::try_from(grace.as_millis()).unwrap_or(i32::MAX)),
            None => {
                let deadline = std::time::Instant::now() + grace;
                while is_alive(child) {
                    if std::time::Instant::now() >= deadline {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                false
            }
        }
    }

    pub(super) fn exit_fd(child: &NvimChild) -> Option<std::os::fd::RawFd> {
        child.pidfd.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// A pidfd polls readable once its process has exited (Linux 5.3), for a child or not.
    fn exited(pidfd: &OwnedFd, timeout_ms: i32) -> bool {
        let mut poll = libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one `pollfd` that outlives the call.
        let rc = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
        rc > 0 && poll.revents & libc::POLLIN != 0
    }

    /// Held, then checked through the hold: `/proc/<pid>` is read first and the pidfd asked second,
    /// so a process alive at the second step is the one the first step read.
    pub(super) fn hold_checked(pid: u32) -> Option<NvimChild> {
        let held = hold(pid, false);
        (argv_has_embed(pid) && is_alive(&held)).then_some(held)
    }

    /// The one child of `parent` that is nvim (`--embed`, and [`exe_is_nvim`]).
    pub(super) fn nvim_child_of(parent: u32) -> Option<NvimChild> {
        let mut found = children_of(parent)
            .into_iter()
            .filter(|pid| argv_has_embed(*pid) && exe_is_nvim(*pid));
        let pid = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let held = hold(pid, false);
        (parent_of(pid) == Some(parent) && argv_has_embed(pid) && exe_is_nvim(pid) && is_alive(&held)).then_some(held)
    }

    pub(super) fn signal(child: &NvimChild, signal: libc::c_int) -> bool {
        match &child.pidfd {
            Some(pidfd) => {
                // SAFETY: `pidfd` is a live fd we own; a null siginfo is what `kill(2)` would send.
                let rc = unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        pidfd.as_raw_fd(),
                        signal,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    )
                };
                rc == 0
            }
            None => {
                // No pidfd: only a pid that still carries `--embed` (and, for the fork's child, is
                // still ours) is signalled.
                if !argv_has_embed(child.pid) || (child.direct && parent_of(child.pid) != Some(std::process::id())) {
                    return false;
                }
                // SAFETY: plain syscall.
                unsafe { libc::kill(child.pid as libc::pid_t, signal) == 0 }
            }
        }
    }

    /// `Some(true)` gone (reaped now, or exited and not ours to reap), `Some(false)` still there,
    /// `None` on another error.
    pub(super) fn try_reap(child: &NvimChild) -> Option<bool> {
        if let Some(pidfd) = &child.pidfd {
            if !exited(pidfd, 0) {
                return Some(false);
            }
            if child.direct {
                let mut status = 0;
                // SAFETY: `status` outlives the call. The pid cannot have been reused: an exited
                // child of ours that is not reaped yet keeps it.
                unsafe { libc::waitpid(child.pid as libc::pid_t, &mut status, libc::WNOHANG) };
            }
            return Some(true);
        }
        let mut status = 0;
        // SAFETY: `status` outlives the call.
        let rc = unsafe { libc::waitpid(child.pid as libc::pid_t, &mut status, libc::WNOHANG) };
        match rc {
            0 => Some(false),
            r if r == child.pid as libc::pid_t => Some(true),
            _ if std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) => Some(true),
            _ => None,
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::NvimChild;

    pub(super) fn children_of(_parent: u32) -> Vec<u32> {
        Vec::new()
    }
    pub(super) fn argv_has_embed(_pid: u32) -> bool {
        false
    }
    pub(super) fn exe_is_nvim(_pid: u32) -> bool {
        false
    }
    pub(super) fn hold(pid: u32, direct: bool) -> NvimChild {
        NvimChild { pid, direct }
    }
    pub(super) fn is_alive(_child: &NvimChild) -> bool {
        false
    }
    pub(super) fn alive_within(_child: &NvimChild, _grace: std::time::Duration) -> bool {
        false
    }
    pub(super) fn hold_checked(_pid: u32) -> Option<NvimChild> {
        None
    }
    pub(super) fn nvim_child_of(_parent: u32) -> Option<NvimChild> {
        None
    }
    pub(super) fn signal(_child: &NvimChild, _signal: i32) -> bool {
        false
    }
    pub(super) fn try_reap(_child: &NvimChild) -> Option<bool> {
        None
    }
    pub(super) fn exit_fd(_child: &NvimChild) -> Option<i32> {
        None
    }
    pub(super) fn parent_of(_pid: u32) -> Option<u32> {
        None
    }
}

/// Every test in this crate that spawns an `nvim` takes this first: [`NvimChild::find_new`] looks
/// at every child the test process has, so a concurrent spawn elsewhere (`nvim_rpc`'s real-nvim
/// test) would be "new" too.
#[cfg(test)]
pub(crate) static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, target_os = "linux"))]
mod tests {
    //! Real `nvim` processes (on `PATH`), no display: not `#[ignore]`d (only a test that needs a
    //! display is ignored). Serialised by [`SPAWNING`], because
    //! [`NvimChild::find_new`] looks at every child this test process has.
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};

    struct Scratch(PathBuf);

    impl std::ops::Deref for Scratch {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for Scratch {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(case: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("nvchild-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = Scratch(dir);
        // nvim's own `nvim.<user>` temp directory goes in here, not in the shared temp dir it would outlive.
        std::fs::create_dir_all(dir.join("t")).expect("scratch dir");
        dir
    }

    #[test]
    fn scratch_is_removed_when_a_test_panics() {
        let mut path = PathBuf::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let dir = scratch("panic-cleanup");
            path = dir.to_path_buf();
            std::fs::write(dir.join("nested"), "scratch").unwrap();
            panic!("unwind the scratch owner");
        }));
        assert!(result.is_err());
        assert!(!path.exists(), "scratch must be removed during unwinding");
    }

    /// Waits until `pid` shows the argv it was spawned with (`--embed` in it), which [`NvimChild::find_new`]
    /// reads. `spawn` can return before that: glibc's vfork-based `posix_spawn` lets the parent run on as soon
    /// as the child has its new address space, before the kernel has set its argv and `exe`, so for a moment
    /// `/proc/<pid>/cmdline` is empty and the child is no `--embed` child yet. The deadline is a hang guard.
    fn exec_seen(pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !imp::argv_has_embed(pid) {
            assert!(Instant::now() < deadline, "pid {pid} never showed its --embed argv");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// `nvim --embed`, as the fork starts it, with nothing attached: it waits on its stdin for a UI,
    /// which is as good as hung for a quit that never gets answered. Returns once its exec shows ([`exec_seen`]).
    fn spawn_embed(dir: &Path, extra: &[&str]) -> Child {
        let child = Command::new("nvim")
            .args(["--clean", "--embed", "--headless"])
            .args(extra)
            .current_dir(dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("nvim must be on PATH for this test");
        exec_seen(child.id());
        child
    }

    fn running(pid: u32) -> bool {
        // A zombie is not running: it is waiting to be reaped.
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let after = &stat[stat.rfind(')')? + 1..];
                after.split_whitespace().next().map(|state| state != "Z")
            })
            .unwrap_or(false)
    }

    #[test]
    fn the_new_embed_child_is_found_and_nothing_else() {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("find");
        let before = direct_children();
        let mut other = Command::new("sleep").arg("30").spawn().expect("sleep");
        assert_eq!(
            NvimChild::find_new(&before).map(|c| c.pid()),
            None,
            "a child without --embed is not nvim"
        );
        let mut nvim = spawn_embed(&dir, &[]);
        let found = NvimChild::find_new(&before).expect("the nvim --embed child");
        assert_eq!(found.pid(), nvim.id());
        assert!(
            NvimChild::find_new(&direct_children()).is_none(),
            "a child already there before is not new"
        );
        let _ = other.kill();
        let _ = other.wait();
        let _ = nvim.kill();
        let _ = nvim.wait();
    }

    /// The out-of-reach line names a launcher only for nvim run behind one: the fork's own nvim child is not, an nvim a
    /// launcher started and stayed in front of is, and so is one whose launcher left it and exited before anything
    /// looked (known only by its own pid answer, its parent no longer this process).
    #[test]
    fn nvim_is_behind_a_launcher_only_when_the_fork_did_not_start_it_itself() {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("behind");
        let before = direct_children();
        let mut direct = spawn_embed(&dir, &[]);
        let process = NvimProcess::new(NvimChild::find_new(&before));
        let direct_behind = process.behind_a_launcher();
        let _ = direct.kill();
        let _ = direct.wait();

        let before = direct_children();
        let wrapper = write_wrapper(&dir);
        let mut launched = Command::new(&wrapper)
            .args(["--clean", "--embed", "--headless"])
            .current_dir(&dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the wrapper");
        let below = embed_child_of(launched.id());
        let process = NvimProcess::new(NvimChild::find_new(&before));
        let wrapped_behind = process.behind_a_launcher();
        // SAFETY: a signal to the nvim this test's own wrapper started.
        unsafe { libc::kill(below as libc::pid_t, libc::SIGKILL) };
        let _ = launched.kill();
        let _ = launched.wait();

        // A launcher that backgrounds nvim, hands it its stdin and exits at once.
        let mut left = Command::new("sh")
            .args([
                "-c",
                "exec 3<&0; nvim --clean --embed --headless <&3 3<&- >/dev/null & echo $!; exit 0",
            ])
            .current_dir(&dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the launcher");
        let mut pid = String::new();
        std::io::Read::read_to_string(left.stdout.as_mut().expect("its stdout"), &mut pid).expect("nvim's pid");
        // `wait` closes the child's stdin first, which nvim holds: kept open until the end.
        let nvim_stdin = left.stdin.take();
        let _ = left.wait();
        let pid: u32 = pid.trim().parse().expect("a pid");
        let process = NvimProcess::new(None);
        // `$!` is the job's pid before it has become nvim; nvim's own `getpid()` answer, which the pane learns from, is
        // nvim already.
        let until = Instant::now() + Duration::from_secs(2);
        let mut learned = process.learn(pid);
        while !learned && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            learned = process.learn(pid);
        }
        let left_behind = process.behind_a_launcher();
        // Its stdin's end ends it; a held one is signalled through its pidfd too, never by a number that may be reused.
        drop(nvim_stdin);
        if let Some(nvim) = process.known_nvim() {
            let _ = imp::signal(nvim, libc::SIGKILL);
        }
        drop(left);
        assert!(!direct_behind, "the fork's own nvim child");
        assert!(wrapped_behind, "a launcher in front of nvim");
        assert!(learned, "the premise: nvim's own pid is held");
        assert!(left_behind, "a launcher that left nvim and exited");
    }

    /// What wakes a pane whose nvim outlived the fork's report of its exit: the fd answers nothing while nvim runs
    /// and polls readable once it has gone, reaped or not.
    #[test]
    fn the_exit_fd_polls_readable_only_once_nvim_has_gone() {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("exitfd");
        let before = direct_children();
        let mut nvim = spawn_embed(&dir, &[]);
        let process = NvimProcess::new(NvimChild::find_new(&before));
        let fd = process.exit_fd().expect("a pidfd on nvim");
        let readable = |timeout_ms: i32| {
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one `pollfd` that outlives the call, on an fd `process` holds open.
            let rc = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
            rc > 0 && poll.revents & libc::POLLIN != 0
        };
        let while_running = readable(50);
        // nvim exits on its stdin's end, as on the fork's hang-up; not reaped yet.
        drop(nvim.stdin.take());
        let after_exit = readable(5000);
        let _ = nvim.kill();
        let _ = nvim.wait();
        let after_reap = readable(0);
        assert!(!while_running, "nothing to wake while nvim runs");
        assert!(after_exit, "its exit wakes the watch");
        assert!(after_reap, "and stays readable once reaped");
    }

    /// Short enough for a test; the product's own is [`SCHEDULE`].
    const QUICK: Schedule = Schedule {
        hang_up_after: Duration::ZERO,
        term_after: Duration::from_millis(300),
        term_every: Duration::from_millis(200),
        kill_after: Duration::from_millis(1500),
    };

    /// An nvim already gone -- exited and reaped by its owner -- is signalled nothing, and `end`
    /// returns at once: the pidfd pins the process, not the number a new one may have taken.
    #[test]
    fn an_nvim_already_gone_is_signalled_nothing() {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("gone");
        let before = direct_children();
        let mut nvim = spawn_embed(&dir, &[]);
        let process = NvimProcess::new(NvimChild::find_new(&before));
        nvim.kill().expect("kill");
        nvim.wait().expect("reaped by its owner");
        struct GoneWait;
        impl EndWait for GoneWait {
            fn elapsed(&mut self, _: Instant) -> Duration {
                panic!("no clock read after exit")
            }
            fn alive(&mut self, nvim: &NvimChild, within: Duration) -> bool {
                assert_eq!(within, Duration::ZERO, "no wait for an exited process");
                imp::alive_within(nvim, within)
            }
        }
        let ended = process.with_nvim(|nvim| end_one_with(nvim, Instant::now(), QUICK, &mut || {}, &mut GoneWait));
        assert_eq!(ended, Some(Ended::Exited));
    }

    /// A `nvim` on `PATH` that is a shell script running nvim without `exec`.
    fn write_wrapper(dir: &Path) -> PathBuf {
        let bin = dir.join("wrap");
        std::fs::create_dir_all(&bin).expect("wrapper dir");
        let wrapper = bin.join("nvim");
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v nvim"])
            .output()
            .expect("sh");
        let real = String::from_utf8(real.stdout).expect("utf-8").trim().to_string();
        script_fixture::write_executable_script(&wrapper, format!("#!/bin/sh\n{real} \"$@\"\n"), 0o755).expect("chmod");
        wrapper
    }

    /// The direct children of `pid` whose argv carries `--embed`, waited for up to 5 s.
    fn embed_child_of(pid: u32) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let found: Vec<u32> = imp::children_of(pid)
                .into_iter()
                .filter(|p| imp::argv_has_embed(*p))
                .collect();
            if let [only] = found.as_slice() {
                return *only;
            }
            assert!(Instant::now() < deadline, "the wrapper never started nvim");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_gone(pid: u32, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while running(pid) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// A `nvim` that is a launcher running nvim
    /// without `exec` is the fork's direct child, with `--embed` in its argv. What `end` watches and
    /// signals must be nvim itself, not the launcher -- a killed launcher leaves the hung nvim
    /// running.
    #[test]
    fn a_launcher_that_does_not_exec_nvim_is_not_what_an_end_reaches() {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("wrapper");
        let wrapper = write_wrapper(&dir);
        let before = direct_children();
        let mut launched = Command::new(&wrapper)
            .args(["--clean", "--embed", "--headless"])
            .current_dir(&dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the wrapper");
        let nvim = embed_child_of(launched.id());
        let process = NvimProcess::new(NvimChild::find_new(&before));
        assert_eq!(
            process.launched_pid(),
            Some(launched.id()),
            "the fork's child is the launcher"
        );
        let watched = process.nvim_pid();
        // SIGSTOP, so neither the hang-up nor SIGTERM ends it and `end` must reach the pid it holds.
        // SAFETY: a signal to the nvim this test's own wrapper started.
        unsafe { libc::kill(nvim as libc::pid_t, libc::SIGSTOP) };
        let mut stdin = launched.stdin.take();
        let ended = end(&process, Instant::now(), QUICK, &mut || drop(stdin.take()));
        let nvim_gone = wait_gone(nvim, Duration::from_secs(2));
        // Cleanup first, by the pids this test started, so a failing assert leaves nothing behind.
        if !nvim_gone {
            // SAFETY: as above.
            unsafe { libc::kill(nvim as libc::pid_t, libc::SIGKILL) };
        }
        let _ = launched.kill();
        let _ = launched.wait();
        assert_eq!(watched, Some(nvim), "nvim is what is watched, not its launcher");
        assert_eq!(ended, Ended::Killed);
        assert!(nvim_gone, "nvim itself was ended");
    }

    /// The other half of C2: a new `--embed` child that is not nvim and has no nvim under it (a
    /// launcher that is still starting, or something else entirely) is never killed in nvim's place
    /// -- the pid is "not known", and the caller says so instead of guessing.
    #[test]
    fn a_direct_child_that_is_not_nvim_is_never_killed() {
        use std::os::unix::process::CommandExt;
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = direct_children();
        // Two commands, so the shell forks `sleep` instead of exec'ing it and stays itself. In a group of its own,
        // ended whole below: killing the shell alone would leave its `sleep` holding the suite's output for 30 s.
        let mut other = Command::new("sh")
            .args(["-c", "sleep 30; :", "--embed"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("sh");
        exec_seen(other.id());
        let process = NvimProcess::new(NvimChild::find_new(&before));
        let watched = process.nvim_pid();
        let ended = end(&process, Instant::now(), QUICK, &mut || {});
        let alive = running(other.id());
        // SAFETY: signals the group this test started; it is not reaped yet, so its number names nothing else.
        unsafe { libc::kill(-(other.id() as libc::pid_t), libc::SIGKILL) };
        let _ = other.wait();
        assert_eq!(watched, None, "no process is known to be nvim");
        assert_eq!(ended, Ended::Unknown, "nothing is signalled");
        assert!(alive, "and the process that is not nvim is still running");
    }

    /// C2's preferred fix: nvim's own `getpid()`, asked over RPC as the pane asks it once the session
    /// is up, names nvim under any launcher, and is what `end` reaches. The case is two launchers
    /// deep, where looking at processes finds nothing (the fork's child is a shell, and so is its
    /// `--embed` child): only nvim's own answer reaches it. A pid that is no longer a live `--embed`
    /// process is refused. The connection keeps nvim's stdin open here, as a still-running fork
    /// would, so SIGTERM is what ends it.
    #[test]
    fn nvims_own_pid_is_what_an_end_reaches() {
        use nvim_rs::rpc::handler::Dummy;
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("reported");
        let inner = write_wrapper(&dir);
        let wrapper = dir.join("outer-nvim");
        script_fixture::write_executable_script(&wrapper, format!("#!/bin/sh\n{} \"$@\"\n", inner.display()), 0o755)
            .expect("chmod");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let before = direct_children();
        let (nvim, _io, mut launched) = runtime
            .block_on(async {
                nvim_rs::create::tokio::new_child_cmd(
                    tokio::process::Command::new(&wrapper)
                        .args(["--clean", "--embed", "-n"])
                        .current_dir(&dir)
                        .env("XDG_STATE_HOME", dir.join("state"))
                        .env("TMPDIR", dir.join("t")),
                    Dummy::new(),
                )
                .await
            })
            .expect("the wrapper");
        let launcher = launched.id().expect("pid");
        exec_seen(launcher);
        let process = NvimProcess::new(NvimChild::find_new(&before));
        assert_eq!(process.launched_pid(), Some(launcher));
        let reported = crate::nvim_rpc::block_on(nvim.call_function("getpid", vec![]))
            .ok()
            .and_then(|pid| pid.as_u64())
            .expect("nvim answers getpid") as u32;
        assert_ne!(reported, launcher, "the case: nvim is not the process the fork started");
        assert_eq!(
            process.nvim_pid(),
            None,
            "the case: without nvim's answer no process is known to be nvim"
        );
        assert!(process.learn(reported), "a live --embed process is held");
        assert!(!process.learn(launcher + 1_000_000), "a pid that is no nvim is refused");
        assert_eq!(process.nvim_pid(), Some(reported));

        let ended = end(&process, Instant::now(), QUICK, &mut || {});
        let nvim_gone = wait_gone(reported, Duration::from_secs(2));
        if !nvim_gone {
            // SAFETY: a signal to the nvim this test's own wrapper started.
            unsafe { libc::kill(reported as libc::pid_t, libc::SIGKILL) };
        }
        let _ = runtime.block_on(launched.wait());
        assert_eq!(ended, Ended::Terminated);
        assert!(nvim_gone, "nvim itself is gone");
    }

    /// A launcher that does not `exec` nvim exits (here: is killed) and nvim
    /// lives on, re-parented, still holding the pipes -- which is when the fork reports nvim exited.
    /// What the pane holds says nvim is alive; after nvim is ended, that it is gone. Found both by
    /// nvim's own answer and, before it answers, by the nvim found under the launcher at launch.
    #[test]
    fn nvim_outliving_its_launcher_is_seen_alive() {
        use nvim_rs::rpc::handler::Dummy;
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch("orphan");
        let wrapper = write_wrapper(&dir);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let before = direct_children();
        let (nvim, _io, mut launched) = runtime
            .block_on(async {
                nvim_rs::create::tokio::new_child_cmd(
                    tokio::process::Command::new(&wrapper)
                        .args(["--clean", "--embed", "-n"])
                        .current_dir(&dir)
                        .env("XDG_STATE_HOME", dir.join("state"))
                        .env("TMPDIR", dir.join("t")),
                    Dummy::new(),
                )
                .await
            })
            .expect("the wrapper");
        let launcher = launched.id().expect("pid");
        let reported = crate::nvim_rpc::block_on(nvim.call_function("getpid", vec![]))
            .ok()
            .and_then(|pid| pid.as_u64())
            .expect("nvim answers getpid") as u32;
        // Found at launch, before nvim's answer: the nvim under the launcher.
        let found = NvimProcess::new(NvimChild::find_new(&before));
        // And by nvim's own answer.
        let told = NvimProcess::new(None);
        assert!(told.learn(reported));

        // SAFETY: a signal to the launcher this test spawned and still holds.
        unsafe { libc::kill(launcher as libc::pid_t, libc::SIGKILL) };
        let _ = runtime.block_on(launched.wait());
        let orphan_alive = running(reported);
        let seen_found = found.alive_within(Duration::from_millis(100));
        let seen_told = told.alive_within(Duration::from_millis(100));
        let ended = end(&found, Instant::now(), QUICK, &mut || {});
        let gone_found = found.alive_within(Duration::from_secs(2));
        let gone_told = told.alive_within(Duration::from_secs(2));
        if running(reported) {
            // SAFETY: the nvim this test's own wrapper started.
            unsafe { libc::kill(reported as libc::pid_t, libc::SIGKILL) };
        }
        assert!(orphan_alive, "the case: nvim outlives its launcher");
        assert_eq!(
            seen_found,
            Some(true),
            "the nvim found under the launcher at launch is alive"
        );
        assert_eq!(seen_told, Some(true), "nvim by its own answer is alive");
        assert_eq!(
            ended,
            Ended::Terminated,
            "SIGTERM ends it; its stdin is still open here"
        );
        assert_eq!(gone_found, Some(false));
        assert_eq!(gone_told, Some(false));
        assert_eq!(
            NvimProcess::new(None).alive_within(Duration::ZERO),
            None,
            "nothing known"
        );
    }

    /// Measures endings on the nvim on `PATH`: nvim with an unsaved, unsynced
    /// edit, its stdin closed, then [`end`]'s schedule. Idle, it exits on the hang-up alone; with a
    /// `:confirm` dialog up the hang-up does nothing (nvim 0.12.5 stays in the dialog), and SIGTERM
    /// ends it -- nvim's own deadly-signal handler keeps the swap file AND writes the edit into it,
    /// which SIGKILL does not; a stopped nvim answers neither and is killed at the patience. The file
    /// itself is never written, and the swap file always stays.
    ///
    /// **This UI is not the fork's**: it answers nothing and installs no
    /// `VimLeavePre`, so a SIGTERM after the hang-up ends the dialog here and did not under the
    /// fork. [`fork_nvim`] is the fork's UI, and the ending order is tested there.
    fn ending(case: &str, dialog: bool, stop: bool) -> (Ended, bool, bool, bool) {
        use std::io::Write;
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = scratch(case);
        let swap = dir.join("swap");
        std::fs::create_dir_all(&swap).expect("swap dir");
        let directory = format!("set directory={}//", swap.display());
        let before = direct_children();
        // A UI attaches, as the fork's does: `:confirm`'s dialog then waits for that UI's keys.
        let mut nvim = Command::new("nvim")
            // The file on the command line, as a launch gives it: its swap file is made when it loads,
            // so an edit made after that is in the buffer and not yet in the swap file.
            .args([
                "--clean",
                "--embed",
                "--cmd",
                &directory,
                "a.txt",
                "-c",
                "call setline(1, 'unsynced edit')",
            ])
            .current_dir(&dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("nvim must be on PATH for this test");
        exec_seen(nvim.id());
        let process = NvimProcess::new(NvimChild::find_new(&before));
        let mut stdout = nvim.stdout.take().expect("stdout");
        let (reports, reported) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(message) = rmpv::decode::read_value(&mut stdout) {
                if let Some(parts) = message.as_array() {
                    if parts.first().and_then(|v| v.as_u64()) == Some(1) {
                        let _ = reports.send(parts.clone());
                    }
                }
            }
        });
        let request = |id: u64, method: &str, params: Vec<nvim_rs::Value>| {
            let mut bytes = Vec::new();
            let message = nvim_rs::Value::Array(vec![0.into(), id.into(), method.into(), params.into()]);
            rmpv::encode::write_value(&mut bytes, &message).expect("encode");
            bytes
        };
        let mut stdin = nvim.stdin.take().expect("stdin");
        let options = nvim_rs::Value::Map(vec![("ext_linegrid".into(), true.into())]);
        stdin
            .write_all(&request(1, "nvim_ui_attach", vec![80.into(), 24.into(), options]))
            .unwrap();
        stdin.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::read_dir(&swap).map(Iterator::count).unwrap_or(0) == 0 {
            if Instant::now() >= deadline {
                // Not left running behind a failed test.
                let _ = nvim.kill();
                let _ = nvim.wait();
                panic!("nvim never made its swap file");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Once the file is loaded and edited, never before: a `:confirm qall` over nothing modified
        // simply quits.
        if dialog {
            let lua = "pcall(vim.cmd, 'confirm qall')";
            stdin
                .write_all(&request(
                    3,
                    "nvim_exec_lua",
                    vec![lua.into(), nvim_rs::Value::Array(vec![])],
                ))
                .unwrap();
            stdin.flush().unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut id = 10u64;
        loop {
            stdin.write_all(&request(id, "nvim_get_mode", vec![])).unwrap();
            stdin.flush().unwrap();
            let response = loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let response = reported.recv_timeout(remaining).expect("nvim mode response");
                if response.get(1).and_then(|v| v.as_u64()) == Some(id) {
                    break response;
                }
            };
            let mode = response
                .get(3)
                .and_then(|v| v.as_map())
                .and_then(|pairs| pairs.iter().find(|(k, _)| k.as_str() == Some("mode")))
                .and_then(|(_, v)| v.as_str());
            if !dialog || mode == Some(crate::test_nvim::prompt_mode()) {
                break;
            }
            assert!(Instant::now() < deadline, "nvim never entered its quit dialog");
            id += 1;
        }
        if stop {
            // SAFETY: a signal to the child this test spawned and still holds.
            unsafe { libc::kill(nvim.id() as libc::pid_t, libc::SIGSTOP) };
            let mut status = 0;
            assert_eq!(
                unsafe { libc::waitpid(nvim.id() as libc::pid_t, &mut status, libc::WUNTRACED) },
                nvim.id() as libc::pid_t
            );
            assert!(libc::WIFSTOPPED(status));
        }
        let schedule = Schedule {
            hang_up_after: Duration::ZERO,
            term_after: Duration::from_millis(500),
            term_every: Duration::from_millis(250),
            kill_after: Duration::from_millis(2000),
        };
        let mut stdin = Some(stdin);
        struct WaitForChild {
            elapsed: Duration,
            turn: usize,
            stopped: bool,
            dialog: bool,
        }
        impl EndWait for WaitForChild {
            fn elapsed(&mut self, _: Instant) -> Duration {
                self.elapsed
            }
            fn alive(&mut self, nvim: &NvimChild, within: Duration) -> bool {
                self.turn += 1;
                assert!(self.turn < 100, "ending did not make progress");
                if within.is_zero() {
                    return imp::alive_within(nvim, within);
                }
                if !self.stopped && (!self.dialog || self.elapsed > Duration::ZERO) {
                    assert!(
                        !imp::alive_within(nvim, Duration::from_secs(60)),
                        "child never exited during grace"
                    );
                    false
                } else {
                    self.elapsed += within;
                    imp::alive_within(nvim, Duration::ZERO)
                }
            }
        }
        let mut wait = WaitForChild {
            elapsed: Duration::ZERO,
            turn: 0,
            stopped: stop,
            dialog,
        };
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            process
                .with_nvim(|nvim| end_one_with(nvim, Instant::now(), schedule, &mut || drop(stdin.take()), &mut wait))
                .expect("known child")
        }));
        let gone = !running(nvim.id());
        let swap_files: Vec<PathBuf> = std::fs::read_dir(&swap)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        let edit_in_swap = swap_files
            .iter()
            .any(|f| std::fs::read(f).is_ok_and(|b| b.windows(13).any(|w| w == b"unsynced edit")));
        let written = dir.join("a.txt").exists();
        if !gone && nvim.try_wait().expect("child status").is_none() {
            let _ = nvim.kill();
        }
        let _ = nvim.wait();
        let ended = ended.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        assert!(gone, "{case}: nvim is gone after end() ({ended:?})");
        assert!(!swap_files.is_empty(), "{case}: the swap file stays ({ended:?})");
        assert!(!written, "{case}: nothing was written over the file");
        (ended, gone, !swap_files.is_empty(), edit_in_swap)
    }

    #[test]
    fn an_idle_nvim_exits_on_the_hang_up_keeping_its_edit() {
        let (ended, _, _, edit_in_swap) = ending("end-idle", false, false);
        assert_eq!(ended, Ended::Exited);
        assert!(
            edit_in_swap,
            "nvim wrote the unsynced edit into its swap file on the way out"
        );
    }

    #[test]
    fn an_nvim_in_a_dialog_is_terminated_keeping_its_edit() {
        let (ended, _, _, edit_in_swap) = ending("end-dialog", true, false);
        assert_eq!(ended, Ended::Terminated, "the hang-up alone leaves nvim in its dialog");
        assert!(edit_in_swap, "SIGTERM's own handler preserved the edit");
    }

    #[test]
    fn a_stopped_nvim_is_killed_at_the_patience() {
        let (ended, _, _, _) = ending("end-stopped", false, true);
        assert_eq!(ended, Ended::Killed);
    }

    /// The pinned fork's `lua/init.lua`, as cargo resolved the fork for this workspace
    /// (`tests/no_force_quit.rs` finds it the same way): what the fork runs in every nvim it starts.
    fn fork_init_lua() -> String {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("the workspace root");
        let output = Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--format-version",
                "1",
                "--offline",
                "--locked",
                "--manifest-path",
            ])
            .arg(workspace.join("Cargo.toml"))
            .output()
            .expect("cargo metadata runs");
        assert!(
            output.status.success(),
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).expect("metadata is JSON");
        let manifest = metadata["packages"]
            .as_array()
            .expect("packages")
            .iter()
            .find(|p| p["name"] == "neovide")
            .expect("the neovide fork is a dependency")["manifest_path"]
            .as_str()
            .expect("a manifest path")
            .to_owned();
        let init = Path::new(&manifest)
            .parent()
            .expect("its directory")
            .join("lua/init.lua");
        let lua = std::fs::read_to_string(&init).unwrap_or_else(|e| panic!("{}: {e}", init.display()));
        assert!(
            lua.contains("\"VimLeavePre\"") && lua.contains("rpcrequest(\"neovide.quit\""),
            "the case: the fork's VimLeavePre asks its UI, by request, to quit ({})",
            init.display()
        );
        lua
    }

    /// The fork's own UI answers requests: `neovide.quit`, the one its `VimLeavePre` makes, with nil
    /// (`bridge/handler.rs`). This answers every request with nil, which is all an exit asks of it.
    #[derive(Clone)]
    struct ForkUi;

    impl nvim_rs::Handler for ForkUi {
        type Writer = neovide::bridge::NeovimWriter;

        async fn handle_request(
            &self,
            _name: String,
            _args: Vec<nvim_rs::Value>,
            _neovim: nvim_rs::Neovim<Self::Writer>,
        ) -> Result<nvim_rs::Value, nvim_rs::Value> {
            Ok(nvim_rs::Value::Nil)
        }
    }

    /// An embedded nvim using the fork's init, UI and hang-up handle. The fixture controls
    /// whether its edit has already been preserved, rather than waiting for an idle swap timer.
    struct ForkNvim {
        runtime: tokio::runtime::Runtime,
        session: neovide::bridge::session::NeovimSession,
        process: NvimProcess,
        pid: u32,
        dir: Scratch,
        swap: PathBuf,
        stderr: PathBuf,
    }

    const LATE_EDIT: &[u8] = b"late edit";

    fn swap_holds(swap: &Path, text: &[u8]) -> bool {
        std::fs::read_dir(swap).is_ok_and(|dir| {
            dir.flatten().any(|entry| {
                std::fs::read(entry.path()).is_ok_and(|bytes| bytes.windows(text.len()).any(|w| w == text))
            })
        })
    }

    /// A request's answer, or a failed test naming it: nvim never hangs a test.
    fn answered<T>(what: &str, within: Result<T, tokio::time::error::Elapsed>) -> T {
        within.unwrap_or_else(|_| panic!("{what}: no answer within 5 s"))
    }

    fn fork_nvim(case: &str, initially_synced: bool, dialog: bool) -> ForkNvim {
        use nvim_rs::Value;
        let dir = scratch(case);
        let swap = dir.join("swap");
        std::fs::create_dir_all(&swap).expect("swap dir");
        std::fs::write(dir.join("a.txt"), "original\n").expect("a.txt");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let stderr = dir.join("ending-stderr");
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", "err=$1; shift; exec nvim \"$@\" 2>\"$err\"", "nvim-fixture"])
            .arg(&stderr)
            .args(["--clean", "--embed", "--cmd"])
            .arg(format!("set directory={}//", swap.display()))
            .arg("--cmd")
            .arg("set updatetime=2147483647")
            .arg("a.txt")
            .current_dir(&dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("TMPDIR", dir.join("t"));
        let session = runtime
            .block_on(neovide::bridge::session::NeovimSession::new(
                neovide::bridge::session::NeovimInstance::Embedded(command),
                ForkUi,
                None,
            ))
            .expect("nvim must be on PATH for this test");
        let nvim = session.neovim.clone();
        let init_lua = fork_init_lua();
        let pid = runtime.block_on(async {
            let deadline = Duration::from_secs(5);
            let info = answered(
                "get_api_info",
                tokio::time::timeout(deadline, nvim.get_api_info()).await,
            )
            .expect("api info");
            let args = Value::Map(vec![
                ("neovide_channel_id".into(), info[0].clone()),
                ("neovide_version".into(), "test".into()),
                ("config_path".into(), "".into()),
                ("register_clipboard".into(), false.into()),
                ("register_right_click".into(), false.into()),
                ("remote".into(), false.into()),
                ("global_variable_settings".into(), Value::Array(vec![])),
                ("option_settings".into(), Value::Array(vec![])),
            ]);
            answered(
                "init.lua",
                tokio::time::timeout(deadline, nvim.exec_lua(&init_lua, vec![args])).await,
            )
            .expect("the fork's init.lua runs");
            let mut options = nvim_rs::UiAttachOptions::new();
            options.set_linegrid_external(true);
            options.set_multigrid_external(true);
            options.set_rgb(true);
            answered(
                "ui_attach",
                tokio::time::timeout(deadline, nvim.ui_attach(80, 24, &options)).await,
            )
            .expect("ui_attach");
            answered(
                "getpid",
                tokio::time::timeout(deadline, nvim.call_function("getpid", vec![])).await,
            )
            .expect("getpid")
            .as_u64()
            .expect("a pid") as u32
        });
        let process = NvimProcess::new(None);
        assert!(process.learn(pid), "nvim is a live --embed process");

        runtime.block_on(async {
            let edit = nvim.exec_lua("vim.api.nvim_buf_set_lines(0, 0, -1, false, {'late edit'})", vec![]);
            answered("the edit", tokio::time::timeout(Duration::from_secs(5), edit).await).expect("the edit");
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::fs::read_dir(&swap).map(Iterator::count).unwrap_or(0) == 0 {
            assert!(Instant::now() < deadline, "{case}: nvim never made its swap file");
            std::thread::sleep(Duration::from_millis(20));
        }
        if initially_synced {
            runtime.block_on(nvim.command("preserve")).expect("explicit swap sync");
        }
        if dialog {
            // Sent as the pane sends its quit, an RPC request that comes back only when the dialog is
            // answered -- here, never.
            let quit = nvim.clone();
            runtime.spawn(async move {
                let _ = quit.exec_lua("pcall(vim.cmd, 'confirm qall')", vec![]).await;
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let mode = runtime
                    .block_on(async { tokio::time::timeout(Duration::from_secs(1), nvim.get_mode()).await })
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|pairs| {
                        pairs
                            .into_iter()
                            .find(|(k, _)| k.as_str() == Some("mode"))
                            .and_then(|(_, v)| v.as_str().map(str::to_owned))
                    });
                // The `:confirm qall` dialog: mode `r?` on nvim 0.12, `c` on 0.11.
                if mode.as_deref() == Some(crate::test_nvim::prompt_mode()) {
                    break;
                }
                assert!(Instant::now() < deadline, "{case}: the dialog never came up ({mode:?})");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        assert!(
            swap_holds(&swap, LATE_EDIT) == initially_synced,
            "{case}: the initial swap sync matches the fixture"
        );
        ForkNvim {
            runtime,
            session,
            process,
            pid,
            dir,
            swap,
            stderr,
        }
    }

    struct ControlledEnd {
        elapsed: Duration,
        turns: usize,
        waits: Vec<Duration>,
        exits_on_first_wait: bool,
        preserve: Option<(PathBuf, PathBuf, Duration)>,
        exited_during_grace: bool,
    }
    impl EndWait for ControlledEnd {
        fn elapsed(&mut self, _: Instant) -> Duration {
            self.elapsed
        }
        fn alive(&mut self, nvim: &NvimChild, within: Duration) -> bool {
            self.turns += 1;
            assert!(self.turns < 100, "ending never reached exit or kill");
            if within.is_zero() {
                return imp::alive_within(nvim, within);
            }
            self.waits.push(within);
            if self.exits_on_first_wait {
                assert!(
                    !imp::alive_within(nvim, Duration::from_secs(60)),
                    "nvim did not exit during its grace wait"
                );
                self.exited_during_grace = true;
                return false;
            }
            if self
                .preserve
                .as_ref()
                .is_some_and(|(_, _, after)| self.elapsed >= *after)
            {
                let (stderr, swap, _) = self.preserve.take().unwrap();
                let deadline = Instant::now() + Duration::from_secs(60);
                while !(std::fs::read_to_string(&stderr).is_ok_and(|text| text.contains("preserving files"))
                    && swap_holds(&swap, LATE_EDIT))
                {
                    assert!(Instant::now() < deadline, "SIGTERM never entered preserve_exit");
                    std::thread::yield_now();
                }
            }
            self.elapsed += within.max(Duration::from_millis(1));
            imp::alive_within(nvim, Duration::ZERO)
        }
    }

    /// What one ending of a [`fork_nvim`] did.
    #[derive(Debug)]
    struct Outcome {
        ended: Ended,
        waits: Vec<Duration>,
        exited_during_grace: bool,
        /// The edit reached the swap file.
        kept: bool,
        /// nvim's own deadly-signal handler ran `preserve_exit` (it says so on stderr).
        preserved: bool,
    }

    /// Ends a [`fork_nvim`] on `schedule`; the hang-up is the fork's own `HangUp`.
    fn end_fork_nvim(case: &str, initially_synced: bool, dialog: bool, schedule: Schedule) -> Outcome {
        let _serial = SPAWNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut fork = fork_nvim(case, initially_synced, dialog);
        let hang_up = fork.session.hang_up.clone();
        let started = Instant::now();
        let exits_on_first_wait =
            schedule.term_after == Duration::ZERO || (!dialog && schedule.hang_up_after == Duration::ZERO);
        let mut wait = ControlledEnd {
            elapsed: Duration::ZERO,
            turns: 0,
            waits: Vec::new(),
            exits_on_first_wait,
            exited_during_grace: false,
            preserve: (dialog && !exits_on_first_wait && schedule.term_after < schedule.kill_after)
                .then(|| (fork.stderr.clone(), fork.swap.clone(), schedule.term_after)),
        };
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fork.process
                .with_nvim(|nvim| end_one_with(nvim, started, schedule, &mut || hang_up.hang_up(), &mut wait))
                .expect("known nvim")
        }));
        let gone = wait_gone(fork.pid, Duration::from_secs(2));
        if !gone {
            fork.process.with_nvim(|nvim| imp::signal(nvim, libc::SIGKILL));
            assert!(wait_gone(fork.pid, Duration::from_secs(60)), "fixture cleanup");
        }
        if let Some(task) = fork.session.stderr_task.take() {
            fork.runtime
                .block_on(async { tokio::time::timeout(Duration::from_secs(60), task).await })
                .expect("stderr EOF")
                .expect("stderr reader");
        }
        let stderr = std::fs::read_to_string(&fork.stderr).expect("nvim's stderr");
        let kept = swap_holds(&fork.swap, LATE_EDIT);
        let untouched = std::fs::read_to_string(fork.dir.join("a.txt")).is_ok_and(|text| text == "original\n");
        drop(fork.session);
        fork.runtime.shutdown_timeout(Duration::from_secs(1));
        let ended = ended.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        assert!(gone, "{case}: nvim is gone after end() ({ended:?})");
        assert!(untouched, "{case}: nothing was written over the file");
        Outcome {
            ended,
            waits: wait.waits,
            exited_during_grace: wait.exited_during_grace,
            kept,
            preserved: stderr.contains("preserving files"),
        }
    }

    /// SIGTERM while stdin remains open ends the fork's quit dialog in the first grace wait,
    /// and nvim's own preservation path writes the previously unsynced edit.
    #[test]
    fn an_nvim_in_its_quit_dialog_exits_on_sigterm_sent_first() {
        let outcome = end_fork_nvim("fork-dialog", false, true, schedule(true));
        assert_eq!(outcome.ended, Ended::Terminated, "{outcome:?}");
        assert!(
            outcome.waits == vec![SCHEDULE_IN_A_PROMPT.hang_up_after.min(SCHEDULE_IN_A_PROMPT.term_every)],
            "it exited in the first grace wait: {outcome:?}"
        );
        assert!(outcome.kept && outcome.preserved, "{outcome:?}");
    }

    /// With no prompt known, stdin closes first -- idle nvim under the fork's
    /// UI exits on the hang-up alone, the edit in its swap file, no signal sent.
    #[test]
    fn an_idle_nvim_under_the_forks_ui_exits_on_the_hang_up() {
        let outcome = end_fork_nvim("fork-idle", false, false, schedule(false));
        assert_eq!(outcome.ended, Ended::Exited, "{outcome:?}");
        assert_eq!(outcome.waits, vec![SCHEDULE.term_after], "exited during EOF grace");
        assert!(outcome.kept, "{outcome:?}");
    }

    /// Exercise each ordering with both a previously synced edit and an unsynced edit. The
    /// fake schedule advances at observed wait boundaries; SIGTERM's preservation is acknowledged
    /// on stderr before advancing to a forced kill.
    #[test]
    #[ignore = "real nvim ending orders and explicit swap sync; run with --ignored"]
    fn ending_orders_in_a_quit_dialog() {
        let never = Duration::from_secs(5);
        let eof_only = Schedule {
            hang_up_after: Duration::ZERO,
            term_after: never,
            ..SCHEDULE
        };
        let sigterm_only = Schedule {
            hang_up_after: never,
            term_after: Duration::ZERO,
            ..SCHEDULE
        };
        for initially_synced in [true, false] {
            let rows = [
                ("eof-only", eof_only, true),
                ("sigterm-only", sigterm_only, true),
                ("eof-then-sigterm", SCHEDULE, true),
                ("sigterm-then-eof", SCHEDULE_IN_A_PROMPT, true),
                ("idle-eof-then-sigterm", SCHEDULE, false),
                ("idle-sigterm-then-eof", SCHEDULE_IN_A_PROMPT, false),
            ];
            for (name, schedule, dialog) in rows {
                let outcome = end_fork_nvim(
                    &format!("fork-{name}-{initially_synced}"),
                    initially_synced,
                    dialog,
                    schedule,
                );
                println!("initially synced={initially_synced} {name:22} {outcome:?}");
                let (ended, fast, kept) = match name {
                    "eof-only" => (Ended::Killed, false, initially_synced),
                    "sigterm-only" | "sigterm-then-eof" | "idle-sigterm-then-eof" => (Ended::Terminated, true, true),
                    "eof-then-sigterm" => (Ended::Killed, false, true),
                    "idle-eof-then-sigterm" => (Ended::Exited, true, true),
                    _ => unreachable!(),
                };
                assert_eq!(
                    outcome.ended, ended,
                    "{name}, initially synced={initially_synced}: {outcome:?}"
                );
                assert_eq!(
                    outcome.exited_during_grace, fast,
                    "{name}, initially synced={initially_synced}: {outcome:?}"
                );
                assert_eq!(
                    outcome.kept, kept,
                    "{name}, initially synced={initially_synced}: {outcome:?}"
                );
                if name == "eof-then-sigterm" {
                    assert!(outcome.preserved, "SIGTERM's handler ran before the wait: {outcome:?}");
                }
            }
        }
    }

    /// No process known to be nvim: nothing is signalled, and the hang-up -- all that can end it --
    /// happens at once, whatever the schedule says.
    #[test]
    fn nothing_known_is_nothing_ended() {
        let mut hung_up = 0;
        let started = Instant::now();
        let ended = end(&NvimProcess::new(None), started, SCHEDULE_IN_A_PROMPT, &mut || {
            hung_up += 1;
        });
        assert_eq!(ended, Ended::Unknown);
        assert_eq!(hung_up, 1);
        assert!(NvimProcess::new(None)
            .with_nvim(|_| panic!("unknown child reached the ending loop"))
            .is_none());
    }
}

#[cfg(test)]
mod script_fixture {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/executable.rs"));
}
