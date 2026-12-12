//! Spawns and manages one long-lived, full-duplex `claude` CLI child process for an entire
//! conversation (v2).
//! Unlike v1 (one process per turn, prompt as a CLI arg, no piped stdin, session continuity via
//! `--resume`), this spawns exactly once per conversation with piped stdin/stdout/stderr, writes
//! NDJSON turns/control-requests to stdin as the conversation progresses, and relies on a
//! per-conversation Unix-socket listener thread to receive real `PreToolUse` permission requests
//! relayed by the `agent-hook` companion binary and write decisions back. Session
//! continuity is now just "the process is still alive" -- there is no session-id/`--resume`
//! concept left in this module at all.
//!
//! Shutdown discipline mirrors this project's already-proven `nvim --embed` lifecycle (graceful
//! attempt, escalate to SIGTERM, escalate to SIGKILL, block until confirmed gone, idempotent,
//! `Drop` fallback) -- see `neovide-editor`'s `NeovideEditorPane::shutdown`/`LiveHarness::shutdown`
//! in the sibling `neovide` checkout for the pattern this follows. New here vs v1: `shutdown()`'s
//! first action is to genuinely close stdin (drop the write end, sending real EOF to the child) --
//! both official Claude Code SDKs converge on this exact ordering as the real, intended way to ask
//! a long-lived `claude --print --input-format stream-json` process to wrap up.
//!
//! **Only in a build with the `legacy-backend` feature**, except `CONSERVATIVE_DISALLOWED_TOOLS`,
//! `disallowed_tools`, `PermissionMode` and the
//! CLI-mode classification (`CliModeReport`, `classify_cli_mode`), which the sidecar path shares:
//! they are compiled in every build, and each legacy item around them carries its own `cfg`, in
//! place, so this file's history and any branch editing it stay mergeable.

#[cfg(feature = "legacy-backend")]
use crate::event::{AgentEvent, PermissionSource};
#[cfg(feature = "legacy-backend")]
use crate::hook_protocol::parse_pretooluse_input;
#[cfg(feature = "legacy-backend")]
use crate::setting_sources::ProjectTrust;
#[cfg(feature = "legacy-backend")]
use std::io::{BufRead, BufReader, Write};
#[cfg(feature = "legacy-backend")]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(feature = "legacy-backend")]
use std::path::Path;
#[cfg(feature = "legacy-backend")]
use std::process::{Child, ChildStdin, Command, Stdio};
#[cfg(feature = "legacy-backend")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "legacy-backend")]
use std::sync::mpsc::{Receiver, TryRecvError};
#[cfg(feature = "legacy-backend")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "legacy-backend")]
use std::thread::JoinHandle;
#[cfg(feature = "legacy-backend")]
use std::time::{Duration, Instant};
#[cfg(feature = "legacy-backend")]
use uuid::Uuid;

/// How long `shutdown()` waits after sending SIGTERM before escalating to SIGKILL.
#[cfg(feature = "legacy-backend")]
const GRACE_PERIOD: Duration = Duration::from_millis(300);
/// How long `shutdown()` waits for the child to exit naturally after stdin is closed (real EOF)
/// before escalating to a signal at all.
#[cfg(feature = "legacy-backend")]
const NATURAL_EXIT_GRACE_PERIOD: Duration = Duration::from_millis(500);
#[cfg(feature = "legacy-backend")]
const NATURAL_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How often the hook-listener thread's non-blocking `accept()` poll loop checks both for an
/// incoming connection and for `hook_listener_stop` -- bounds how long `shutdown()` can be kept
/// waiting on that thread when nothing is connecting to the hook socket (the common case for any
/// turn that never triggers a real tool call).
#[cfg(feature = "legacy-backend")]
const HOOK_LISTENER_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How long the hook-listener thread waits for an accepted connection to finish writing its one
/// line before giving up on it. On Linux, `accept()` being non-blocking does NOT make the accepted
/// `UnixStream` non-blocking too (confirmed real: an accepted socket on Linux does not inherit
/// `O_NONBLOCK` from a non-blocking listener). **macOS is the opposite** -- XNU copies the flag --
/// so the listener sets every accepted stream blocking explicitly before relying on this timeout
/// (see `spawn_hook_listener`; 2026-09-17). Either way, without this, a connection that starts but never
/// completes its line (a real `agent-hook` process killed/orphaned mid-write) would leave
/// `read_line` blocked forever, with the same practical effect as the accept()-side deadlock this
/// module already fixed once. A few hundred ms is generous: under normal operation `agent-hook`
/// writes its one already-fully-read-from-its-own-stdin line immediately after connecting.
#[cfg(feature = "legacy-backend")]
const HOOK_CONNECTION_READ_TIMEOUT: Duration = Duration::from_millis(500);

/// How many of the child's most recent stderr lines are retained (newest evicting oldest) so a
/// later `ProcessExited { success: false, .. }` can carry the real reason instead of a generic
/// one. A handful is enough for a startup refusal (typically one line) without this becoming an
/// unbounded log of a long conversation's entire stderr.
#[cfg(feature = "legacy-backend")]
const STDERR_TAIL_CAPACITY: usize = 20;

/// A conservative, documented starting point for `disallowed_tools` -- best-effort, not a
/// guarantee, since no single permission flag reliably blocks all tool use. Callers may pass their own list
/// instead; this is a suggested default, not hardcoded into `spawn`.
pub const CONSERVATIVE_DISALLOWED_TOOLS: &[&str] = &["Bash", "Write", "Edit", "NotebookEdit"];

/// The deny list every session gets, on both backends: empty. One list, because since 2026-09-27
/// there is one CLI permission mode -- `default`, under the `PreToolUse` gate -- and the
/// host's auto/bypass choice (`PermissionMode`) never reaches the CLI at all.
///
/// Everything below is this function's history from when it was `disallowed_tools_for(mode)` and
/// the two modes were two different CLI postures. It is kept verbatim because it is the argument,
/// both ways, that the 2026-09-27 change settled.
///
/// The deny list for a session in `mode`, and the difference between the two is a security
/// decision, not a convenience.
///
/// **Why they differ.** The real gate is the `PreToolUse` hook, and `Bypass` installs none -- see
/// `spawn_with_binary`, which passes no `--settings` at all in that mode, and Verdandi's own proto
/// comment saying the same of `BYPASS`. So in `Auto` an `Edit` is a permission card the user
/// answers, and in `Bypass` it is a file rewritten under a live buffer with no diff, no decision
/// and nothing in the transcript that had to be read. Those are not the same risk, so they do not
/// get the same list.
///
/// `Auto` therefore drops the three editing tools -- the gate covers them -- and keeps `Bash`,
/// whose blast radius is not a file but a machine. Un-denying `Bash` is a separate decision with
/// its own evidence, not a rounding error in this one.
///
/// **`Bypass` kept all four until 2026-09-20**, which was a narrower answer than removing the mode:
/// the mode stayed available and honest, running tools without asking, and the tools it could run
/// were the ones whose worst case is bounded by what the model can already do through `Read`/`Grep`.
///
/// **Changed 2026-09-20: `Bypass` now denies nothing.** A mode named bypass is expected to hold every
/// permission, and the paragraph above is the answer to why it did not, kept because
/// its reasoning is unchanged and will be the argument against this when the permission design is
/// revisited. What the paragraph got wrong is not the risk, it is the NAME: a mode labelled "bypass
/// all permissions" that is the only mode which cannot edit a file is not a narrow answer, it is a
/// mode whose label is false. `Auto` allows the three editing tools and gates them with a card;
/// `Bypass` allowed none of them. The weaker-sounding mode was strictly the more capable one.
///
/// **This was a debugging-phase decision with a stated expiry: until the permission design shipped.**
/// What it restores is exactly the risk the paragraph above names, and nothing has changed about
/// that risk: with no hook installed, an `Edit` rewrites a file under a live buffer with no diff, no
/// decision, and nothing in the transcript that had to be read. Before this ships to anyone else,
/// there is a better answer than either version of this function -- stop using
/// `bypassPermissions` at all, run `Auto` with the host auto-answering every request, and keep the
/// tool calls and their diffs in the transcript. That is the shape the other editor integrations
/// use: ACP's `PermissionOptionKind` makes "stop asking me" an ANSWER (`AllowAlways`), never a
/// capability the agent loses.
///
/// **Changed again, 2026-09-25, for `Auto`: it denies nothing either**, so Auto does what Claude
/// itself does -- Auto gets `Bash`, as Claude Code's own `default` mode does.
/// The paragraph above that kept it ("whose blast radius is not a file but a machine") is answered
/// by the gate rather than by the list: every `Bash` call reaches the `PreToolUse` hook (matcher
/// `*`, both backends), `crate::permission_policy` auto-answers only a read-only command inside the
/// project, and everything else -- a write, a redirect, compound syntax, an option naming a path
/// outside the tree -- is a card a human answers. Removing `Bash` also removed the thing phase 3's
/// prefix rules (`crate::permission_rules`) and the card's "always allow" exist to answer, which the
/// phase-3 sandbox pass found. So both lists are empty now and what separates the modes is only
/// the gate: `Auto` installs it, `Bypass` does not. This list stays empty; the sidecar path adds
/// only the CLI's `Artifact` tools to its own request (`crate::claude_entrypoint::SIDECAR_DENIED_TOOLS`),
/// which Eitri has no view for. Verdandi's `CONSERVATIVE_BYPASS_DENY` floor applies only under `bypass`
/// with an empty list, and its hook is installed for every other mode, so `Auto` keeps its gate (checked
/// in Verdandi's source, `usesDefaultBypassDeny` and `createSession`).
///
/// This is best-effort in both modes and was documented as such from the start -- no single
/// permission flag reliably blocks all tool use. It is the second line; the hook is the first.
///
/// **Resolved 2026-09-27: the stated expiry is this design — the CLI never runs in
/// `bypassPermissions`; bypass is Eitri answering every request `allow`, and still denies
/// nothing.**
pub fn disallowed_tools() -> &'static [&'static str] {
    // Empty, not `CONSERVATIVE_DISALLOWED_TOOLS`. The hook gates every tool (matcher `*`), so an edit
    // or a shell command reaches the policy, and through it the user as a card when it needs one
    // (so Auto matches Claude Code's own default) -- or, in bypass, Eitri's own `allow`. The sidecar path
    // sends this list plus the `Artifact` tools (see `providers::claude_sidecar::build_create_request`).
    // The constant itself is untouched: it is still the floor Verdandi injects for a caller that says
    // nothing, and it is still hand-copied there as `CONSERVATIVE_BYPASS_DENY`.
    &[]
}

/// The host's answer mode — whether Eitri answers every permission request `allow` itself. Never
/// sent to the CLI.
///
/// It used to be the CLI's own posture: `Auto` spawned `--permission-mode auto` under the hook and
/// `Bypass` spawned `bypassPermissions` with no hook at all. Since 2026-09-27 every session on
/// both backends runs gated -- `--permission-mode default` plus the `PreToolUse` hook on legacy,
/// `INTERACTIVE` on the sidecar -- and this is only what `eitri-core` passes to the one point that
/// answers requests. No session request carries it: a parameter the wire ignored would
/// break "a requested permission mode must never silently become a different one", and one the wire
/// honoured would be a way back to `bypassPermissions`.
///
/// `Serialize`: carried on `AgentDomainEvent::PermissionModeChanged`, which the panel's snapshot
/// serializes as JSON. `rename_all = "snake_case"` matches this crate's existing convention for
/// wire-facing enums (see `AgentDomainEvent`'s own `#[serde(...)]`).
///
/// `Manual` is the strictest of the three: Eitri's own policy answers every request, never the
/// CLI's classifier, and every file write or edit is a card ([`crate::classify_in_manual`]). It is
/// never more permissive than `Auto` on any request. Nothing that reads a CLI's report produces it:
/// a report is about the CLI's posture, and this is only the host's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Manual,
    Auto,
    Bypass,
}

/// What a permission mode the CLI reports about itself means for a gated session.
///
/// Eitri asks for `default` on both backends. A project's own `.claude/settings.json` can set
/// `permissions.defaultMode`, but an explicit `--permission-mode default` outranks it: measured on
/// CLI 2.1.283 (2026-09-28), `acceptEdits` there reports `default` and a `Write` is denied, and
/// `bypassPermissions` there is ignored even with no flag. Legacy passes the flag and the sidecar
/// states `default` explicitly, so this is a backstop for a CLI whose rule
/// changes or a sidecar that stops stating the mode, not a path a project setting reaches today.
/// The fall-through that matters
/// is a hook that gives no answer (the 600 s hook timeout, a relay failure that escapes
/// `write_fail_closed_deny`): under `default` that is a denial (bar a project `permissions.allow`
/// rule matching the call, which this tripwire does not see -- `spawn_hook_listener`'s doc), under a
/// less restrictive mode the tool runs. So the report is checked wherever the CLI makes one, and
/// anything not known to be at least as strict as `default` stops the session.
///
/// **A session that asked for the CLI's own auto mode** ([`RequestedCliMode::Auto`], a sidecar
/// offering `cli_auto_mode` and `permission_defer`) is judged against what it asked for instead:
/// `auto` is expected, `default` is the CLI's documented fallback when auto is unavailable to it,
/// and everything else -- stricter modes and an empty report included, since a sidecar that offers
/// auto always reports the mode -- stops the session. A session that did not ask for auto is
/// judged as before, so `auto` there still stops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliModeReport {
    /// `default`: what Eitri asked for.
    Default,
    /// `auto` on a session that asked for it: the PreToolUse gate still sees every call, and a call
    /// it defers is decided by the CLI's classifier, which only Eitri's own deferral reaches.
    Auto,
    /// `default` on a session that asked for `auto`: the CLI could not run auto (an unsupported
    /// model or account, or Anthropic turned it off). Gated as any `default` session is; noted once,
    /// the session continues, and Eitri answers its requests with its own policy, deferring none.
    AutoUnavailable,
    /// `plan` or `dontAsk`: stricter than `default` -- a non-answer still denies. Noted once, the
    /// session continues.
    Stricter,
    /// Empty: a producer older than the field. Neither a downgrade nor an all-clear; noted once.
    Unreported,
    /// Anything else -- `bypassPermissions`, `acceptEdits`, `auto` on a session that did not ask for
    /// it, or a value this build does not know. The session is closed: an unknown value
    /// resolves toward stopping.
    Ungated,
    /// `plan` on a session created with plan mode offered ([`CliExpectation::plan_offered`]): a
    /// report of its own, which the projection judges against the plan phase it expects
    /// (`AgentSessionProjection::planning`). Never returned for any other session, where `plan` is
    /// `Stricter` on a `default` session and `Ungated` on an auto one, as before.
    Plan,
}

/// The permission mode a session asked the CLI to run in under the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestedCliMode {
    /// `default`: every legacy session, and every sidecar session that cannot defer to auto.
    #[default]
    Default,
    /// The CLI's own `auto` (Verdandi `CLI_PERMISSION_MODE_AUTO`).
    Auto,
}

/// What a session's CLI reports are judged against: the mode it was created in, and whether it was
/// created with plan mode offered (Verdandi's `client_interactions.plan_mode`). Only a session whose
/// `CreateSession` stated the opt-in has `plan_offered`; every other session is judged exactly as one
/// with `requested` alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct CliExpectation {
    pub requested: RequestedCliMode,
    pub plan_offered: bool,
}

/// A session with no plan mode offered, judged by `requested` alone.
impl From<RequestedCliMode> for CliExpectation {
    fn from(requested: RequestedCliMode) -> Self {
        CliExpectation {
            requested,
            plan_offered: false,
        }
    }
}

/// Classifies one CLI-reported permission mode on a session that asked for `default`. See
/// [`CliModeReport`].
pub fn classify_cli_mode(reported: &str) -> CliModeReport {
    classify_reported_cli_mode(reported, RequestedCliMode::Default)
}

/// Classifies one CLI-reported permission mode against what the session asked for. See
/// [`CliModeReport`].
pub fn classify_reported_cli_mode(reported: &str, requested: RequestedCliMode) -> CliModeReport {
    match (requested, reported) {
        (RequestedCliMode::Default, "default") => CliModeReport::Default,
        (RequestedCliMode::Default, "plan" | "dontAsk") => CliModeReport::Stricter,
        (RequestedCliMode::Default, "") => CliModeReport::Unreported,
        (RequestedCliMode::Auto, "auto") => CliModeReport::Auto,
        (RequestedCliMode::Auto, "default") => CliModeReport::AutoUnavailable,
        _ => CliModeReport::Ungated,
    }
}

/// [`classify_reported_cli_mode`] on a session that may have plan mode offered: `plan` there is
/// [`CliModeReport::Plan`], a report the projection judges against the plan phase it expects. Every
/// other report, and every report on a session without the offer, is classified as before.
pub fn classify_reported_cli_mode_planning(
    reported: &str,
    requested: RequestedCliMode,
    plan_offered: bool,
) -> CliModeReport {
    if plan_offered && reported == "plan" {
        CliModeReport::Plan
    } else {
        classify_reported_cli_mode(reported, requested)
    }
}

/// The one `[permission]` line a stricter or unreported hook-call mode earns per conversation, or
/// `None` once `noted` says it was already printed.
#[cfg(feature = "legacy-backend")]
fn note_hook_cli_mode(noted: &AtomicBool, reported: &str) -> Option<String> {
    if noted.swap(true, Ordering::Relaxed) {
        return None;
    }
    Some(format!(
        "[permission] the CLI reports permission mode '{reported}' in a hook call, not 'default'"
    ))
}

/// Tracks one pending `HookRelay` permission request so `respond_permission` knows which live
/// `agent-hook` socket connection to write the decision back to. Removed once answered.
#[cfg(feature = "legacy-backend")]
struct PendingHookConnection {
    stream: UnixStream,
}

/// A live (or just-exited) `claude` CLI child process for one whole conversation, with its stdout
/// being translated into `AgentEvent`s on a background thread and buffered for non-blocking
/// pickup via [`poll_events`](Self::poll_events).
#[cfg(feature = "legacy-backend")]
pub struct AgentProcess {
    child: Child,
    /// `None` after `shutdown()` has taken it (closing the write end, sending EOF to the child)
    /// -- see `shutdown()`'s doc for why this is the chosen mechanism over raw-fd juggling.
    stdin: Option<ChildStdin>,
    events_rx: Receiver<AgentEvent>,
    reader_handle: Option<JoinHandle<()>>,
    /// Background thread draining the child's stderr line-by-line into the same channel as
    /// stdout (see `spawn`). Reading this is what stops the child from ever blocking on a full
    /// stderr pipe buffer -- kept separate from `reader_handle` only because it's a second,
    /// independent thread that `shutdown()` must also join.
    stderr_handle: Option<JoinHandle<()>>,
    /// Background thread accepting `agent-hook` connections on the per-conversation Unix socket.
    /// Runs a non-blocking poll loop (see `spawn`'s doc on why) so `shutdown()` can ask it to
    /// stop via `hook_listener_stop` and have it actually notice within one poll interval --
    /// unlike a blocking `for incoming in listener.incoming()` loop, which would never wake up on
    /// its own (confirmed real: removing the socket's filesystem path does NOT unblock a thread
    /// already parked inside `accept()` on Linux -- the listening fd stays valid and blocked
    /// regardless of whether its path still exists on disk; a real run of this exact pattern
    /// hung for hours before this was caught).
    hook_listener_handle: Option<JoinHandle<()>>,
    /// Set by `shutdown()` to ask the hook-listener thread to stop; polled by that thread at
    /// `HOOK_LISTENER_POLL_INTERVAL` granularity. See `hook_listener_handle`'s doc.
    hook_listener_stop: Arc<AtomicBool>,
    /// Live `agent-hook` socket connections awaiting a decision, keyed by `tool_use_id` --
    /// written to by the hook-listener thread, read/removed by `respond_permission`.
    pending_hook_connections: Arc<Mutex<std::collections::HashMap<String, PendingHookConnection>>>,
    /// Whether a hook call's stricter or unreported `permission_mode` has already been noted on
    /// stderr: once per conversation, not once per tool call. Shared with the listener.
    #[allow(dead_code)] // held so the listener's flag lives exactly as long as this conversation
    cli_mode_noted: Arc<AtomicBool>,
    socket_path: std::path::PathBuf,
    /// The child's own last few stderr lines, verbatim, newest last -- shared with the stderr
    /// thread so `poll_events` can stamp them onto `AgentEvent::ProcessExited` when the child dies.
    /// Before this existed, a child that died before opening (the exact shape of the 2026-09-18
    /// launcher-collision bug) surfaced only as the generic "provider process exited
    /// unexpectedly", even though the real reason was sitting in `AgentEvent::ProcessStderr`
    /// events this same process had already emitted and only `eprintln!`'d -- never reaching the
    /// panel, which has no way to correlate a past stderr line with a later exit.
    stderr_tail: Arc<Mutex<std::collections::VecDeque<String>>>,
    /// Set once this process's exit has been observed via `try_wait()` and a corresponding
    /// `AgentEvent::ProcessExited` has been pushed -- makes that push fire exactly once, no
    /// matter how many more times `poll_events()` is called afterward.
    exit_reported: bool,
    /// Set once `shutdown()` has run to completion -- makes `shutdown()` idempotent (a second
    /// call is a harmless no-op) and lets `Drop` tell whether it still has work to do.
    shut_down: bool,
}

/// Spawns the hook-relay listener thread: accepts one connection per `PreToolUse` firing, reads
/// the real stdin JSON `agent-hook` forwarded, parses it, stashes the live connection in
/// `pending` so `respond_permission` can write the answer back later, and emits a
/// `PermissionRequest` event over `tx`. Runs a non-blocking `accept()` poll loop with a stop flag
/// (rather than a blocking `for incoming in listener.incoming()` loop) so the returned stop flag
/// can make this thread return in bounded time even when nothing ever connects -- a blocking loop
/// here is a real, confirmed deadlock hazard, not a hypothetical one: removing a Unix socket's
/// filesystem path does NOT unblock a thread already parked inside `accept()` on Linux (the
/// listening fd stays valid and blocked regardless of whether its path still exists on disk), so
/// a real run of the earlier blocking-loop version hung for hours in `shutdown()`'s `join()` the
/// first time a real test exercised a turn that never triggered a tool call (the common case).
///
/// Also bounds the per-connection read via `HOOK_CONNECTION_READ_TIMEOUT`: on Linux a non-blocking
/// listener's accepted streams do NOT themselves come back non-blocking, and on macOS they do, so
/// each one is set blocking explicitly right after `accept()` (confirmed real on both, same
/// class of deadlock as the accept()-side one above, just triggered by "a connection starts but
/// never completes its line" instead of "nothing ever connects") -- without this, a real
/// `agent-hook` process killed/orphaned mid-write would park this thread in `read_line` forever.
///
/// **Fail-closed security posture (non-negotiable):** every way this loop can fail to relay a
/// request -- a read error or read timeout, an empty/EOF line, or a payload that doesn't parse --
/// writes an explicit `deny` decision back on that connection before dropping it. Silently
/// dropping the connection instead (what this loop originally did) is a real, confirmed *allow*:
/// `agent-hook` then exits 0 with empty stdout, its documented "no data" behavior, which the CLI
/// treats as "the hook expressed no `permissionDecision`" -- under `--permission-mode auto` the
/// tool call then proceeds on the CLI's own judgment, i.e. exactly the leak this whole hook
/// mechanism exists to close. A parent crash, a malformed payload, and a transient socket hiccup
/// must never be indistinguishable from a human's real approval. The deny write is best-effort
/// (errors ignored): in the "peer already gone" case there is nothing to tell, and attempting it
/// is harmless. **Since 2026-09-27 the flag is `--permission-mode default`**, under which a hook with
/// no answer falls to the CLI's own permission flow rather than the classifier's call: a denial,
/// headless -- **unless a project or local `permissions.allow` rule matches the call**, which that
/// flow honours without prompting (`--setting-sources` loads them on purpose, and the user tier's
/// `permissions.allow` counts too unless `agent.user_settings` is false). Not
/// probed on a real CLI; it was as true under `auto`.
/// The explicit deny stays anyway, because a project's own settings can outrank the flag (the
/// tripwire below).
///
/// Split out from `spawn` as its own function (rather than inlined there) specifically so this
/// exact logic -- the fast-stop guarantee, the stalled-connection guarantee, the fail-closed deny
/// on every error branch, and the real PreToolUse-parsing happy path -- can be unit-tested
/// directly against a plain `UnixListener`, without spawning a real `claude` child process at all.
///
/// **The CLI-mode tripwire.** Every payload's own `permission_mode` is classified
/// (`classify_cli_mode`) before the connection is filed. A mode less restrictive than `default`
/// means something outranked the `--permission-mode default` this crate passes, and under it a hook
/// that gives no answer lets the tool run -- so that call is denied here, explicitly, and the
/// conversation is told to close (`AgentEvent::UngatedCliMode`) instead of being shown a card. A
/// stricter or unreported mode is noted once per conversation (`cli_mode_noted`) and filed as usual.
#[cfg(feature = "legacy-backend")]
fn spawn_hook_listener(
    listener: UnixListener,
    tx: std::sync::mpsc::Sender<AgentEvent>,
    pending: Arc<Mutex<std::collections::HashMap<String, PendingHookConnection>>>,
    cli_mode_noted: Arc<AtomicBool>,
) -> std::io::Result<(JoinHandle<()>, Arc<AtomicBool>)> {
    listener.set_nonblocking(true)?;
    #[cfg(test)]
    tests::LISTENERS_STARTED.with(|count| count.set(count.get() + 1));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let handle = std::thread::spawn(move || loop {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        #[cfg(test)]
        tests::listener_checkpoint(&listener, "accept");
        let stream = match listener.accept() {
            Ok((stream, _addr)) => stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(HOOK_LISTENER_POLL_INTERVAL);
                continue;
            }
            Err(_) => break, // listener itself is gone/broken -- nothing more to do
        };
        // Blocking first, explicitly. Linux clears `O_NONBLOCK` on an accepted fd; macOS copies
        // it from this non-blocking listener (rust-lang/rust#67027), and a non-blocking stream's
        // `read_line` returns `WouldBlock` whenever `agent-hook` has not finished writing yet --
        // which the branch below turns into a deny of a tool call nobody refused. A stream whose
        // mode cannot be set is denied here instead, for the same fail-closed reason.
        if let Err(e) = stream.set_nonblocking(false) {
            write_fail_closed_deny(&stream, &format!("could not make the relay connection blocking ({e})"));
            continue;
        }
        // See `HOOK_CONNECTION_READ_TIMEOUT`'s doc: without this, a connection that starts but
        // never completes its line would block this thread forever, never re-checking `stop`.
        let _ = stream.set_read_timeout(Some(HOOK_CONNECTION_READ_TIMEOUT));
        #[cfg(test)]
        tests::listener_checkpoint(&listener, "read");
        let read_stream = stream.try_clone().expect("clone hook stream");
        #[cfg(test)]
        let read_stream = tests::RelayRead {
            stream: read_stream,
            path: listener.local_addr().unwrap(),
            first: true,
        };
        let mut reader = BufReader::new(read_stream);
        let mut line = String::new();
        // Every failure branch below denies explicitly rather than dropping the connection -- see
        // this function's own doc on why a dropped connection is a real allow, not a no-op.
        if let Err(e) = reader.read_line(&mut line) {
            write_fail_closed_deny(&stream, &format!("could not read the relayed request ({e})"));
            continue;
        }
        if line.trim().is_empty() {
            write_fail_closed_deny(&stream, "relayed request was empty (peer closed before sending it)");
            continue;
        }
        let Ok(parsed) = parse_pretooluse_input(line.trim()) else {
            write_fail_closed_deny(&stream, "relayed request could not be parsed as PreToolUse JSON");
            continue;
        };
        // Before anything is filed: a call the CLI would run on a non-answer is never offered
        // to anyone to answer. An absent field reads as unreported, never as `default`.
        let reported = parsed.permission_mode.clone().unwrap_or_default();
        match classify_cli_mode(&reported) {
            CliModeReport::Default => {}
            CliModeReport::Stricter | CliModeReport::Unreported => {
                if let Some(line) = note_hook_cli_mode(&cli_mode_noted, &reported) {
                    eprintln!("{line}");
                }
            }
            // The two auto readings only come from a session that asked for auto, and `Plan` only from
            // one that offered plan mode, which a legacy session never does; were one to appear here it
            // is treated as the trip it would be.
            CliModeReport::Ungated | CliModeReport::Auto | CliModeReport::AutoUnavailable | CliModeReport::Plan => {
                write_fail_closed_deny(
                    &stream,
                    &format!(
                        "the CLI reports permission mode '{reported}' -- Eitri runs only sessions \
                         it gates itself; this call is denied and the session is being closed"
                    ),
                );
                if tx.send(AgentEvent::UngatedCliMode { reported }).is_err() {
                    break;
                }
                continue;
            }
        }
        let request_id = parsed.tool_use_id.clone();
        pending
            .lock()
            .unwrap()
            .insert(request_id.clone(), PendingHookConnection { stream });
        let event = AgentEvent::PermissionRequest {
            request_id,
            // The same string as `request_id` above, filled in separately and on purpose. This
            // one is the identity of the gated call, taken straight from the `PreToolUse`
            // payload; `request_id` is the key this connection was just filed under, which
            // `respond_permission` answers by. They coincide because filing under the tool-use id
            // is what makes an answer routable.
            //
            // Being separate fields buys exactly one thing: neither can be silently redefined into
            // the other. It does NOT make the two decoupled -- `respond_permission` and
            // `write_hook_decision` both look this connection up by that same string, and nothing
            // in this crate pins that they agree. Changing the keying scheme is a change to all
            // three sites at once; it is not absorbed here.
            tool_use_id: Some(parsed.tool_use_id),
            tool_name: parsed.tool_name,
            input: parsed.tool_input,
            source: PermissionSource::HookRelay,
        };
        if tx.send(event).is_err() {
            break;
        }
    });
    Ok((handle, stop))
}

/// Runs the resolved binary once with the EXACT `--settings` value the real spawn is about to
/// pass, plus `--version` as a terminating flag, and requires exit 0 -- see `spawn_with_binary`'s
/// call site for why this exists and what it caught. Deliberately synchronous (`Command::output`)
/// rather than going through the same piped-stdio/background-thread machinery as the real spawn:
/// this process is expected to exit in well under a second and produce no interleaved-stream
/// hazard worth guarding against.
///
/// Returns the resolved-binary's own stderr (falling back to stdout, then to the bare exit
/// status) in the error, verbatim, un-summarized -- that text is the whole point: a generic
/// "preflight failed" would reproduce exactly the diagnostic gap this function exists to close.
///
/// **What this does NOT prove, and the claim must not be widened.** `--version` terminates before
/// the CLI reads the settings content, so a pass means only that the resolved binary ACCEPTS the
/// flag -- never that a `PreToolUse` hook sourced from it will actually run. That distinction is
/// not hypothetical: on 2026-09-18, `--managed-settings` and `CLAUDE_CODE_MANAGED_SETTINGS_PATH`
/// were both measured to exit 0, run a normal session, and fire no hook at all. If anything ever
/// answers `--settings` with exit 0 while routing it to a tier that does not execute hooks, this
/// preflight goes green and the session runs with no gate -- worse than the crash it replaces.
/// Only a real turn that observes a hook firing can close that gap; this closes the cheaper one.
///
/// A binary that cannot be spawned at all (does not exist, not executable) is passed through as
/// the underlying `io::Error` unchanged -- `spawn_with_binary`'s real `cmd.spawn()` a few lines
/// down would fail on it identically, so this just surfaces the same failure slightly earlier and
/// before anything else (a socket, a listener thread) has been created.
#[cfg(feature = "legacy-backend")]
fn preflight_gate_flag_is_accepted(binary: &str, settings_json: &str, project_dir: &Path) -> std::io::Result<()> {
    let output = Command::new(binary)
        // The same working directory the real spawn sets, and this is load-bearing rather than
        // tidiness: a wrapper standing in for `claude` may decide whether to run FROM THE CWD --
        // this host's multi-account launcher derives a per-repository key from `pwd -P` and
        // refuses a directory name it cannot use. Measured 2026-09-18: identical argv exits 0
        // from one directory and 64 from another. Probing this process's own cwd while the real
        // spawn uses the project directory reproduces exactly the failure the preflight exists to
        // prevent -- green here, dead there -- and the inverse refuses a spawn that would work.
        .current_dir(project_dir)
        .arg("--settings")
        .arg(settings_json)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!(
            "exited with {:?} and produced no output on stdout or stderr",
            output.status
        )
    };
    Err(std::io::Error::other(format!(
        "the resolved `{binary}` binary refused the --settings flag this permission gate needs \
         (probed harmlessly with --version, before starting a real session or spending any \
         tokens): {detail}"
    )))
}

/// Resolves `binary` (as `Command::spawn` itself would via `execvp`) to the absolute path it
/// actually names, for the one-line diagnostic `spawn_with_binary` logs on every spawn attempt.
/// Nothing in this crate recorded this before 2026-09-18 -- when this host's `PATH` turned out to
/// point `claude` at a multi-account launcher rather than the real CLI, working that out took
/// four separate investigations because nothing anywhere said which absolute path had actually
/// been exec'd.
///
/// Best-effort and never fatal: `None` (rendered as a placeholder by the caller) means only that
/// this diagnostic could not resolve a path, never that the real spawn is expected to fail --
/// `cmd.spawn()` does its own, authoritative resolution independently of this.
#[cfg(feature = "legacy-backend")]
fn resolve_binary_absolute_path(binary: &str) -> Option<std::path::PathBuf> {
    if binary.contains('/') {
        return Path::new(binary).canonicalize().ok();
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let Ok(meta) = candidate.metadata() else { continue };
            if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                return Some(candidate.canonicalize().unwrap_or(candidate));
            }
        }
        #[cfg(not(unix))]
        {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Writes an explicit `deny` back over a hook connection whose relay failed, so a broken relay can
/// never be mistaken for an approval -- see `spawn_hook_listener`'s fail-closed doc. Deliberately
/// best-effort and infallible from the caller's point of view: if the peer has already gone away
/// there is no one left to tell, and the connection is being dropped either way.
#[cfg(feature = "legacy-backend")]
fn write_fail_closed_deny(stream: &UnixStream, reason: &str) {
    let decision = crate::hook_protocol::format_decision(false, Some(&format!("agent-hook relay failed: {reason}")));
    let mut sink = stream;
    let _ = writeln!(sink, "{decision}");
}

/// Releases every live `agent-hook` connection still awaiting a decision: writes a fail-closed
/// `deny` on each (see `write_fail_closed_deny`), then drops it. Dropping a stored `UnixStream`
/// closes that socket, which the blocked `agent-hook` process on the other end observes as an
/// immediate EOF -- letting it exit instead of sitting there for the full 600s hook timeout
/// waiting for an answer that is never coming.
///
/// Called by `shutdown()`, which is exactly when "never coming" becomes true: the whole public API
/// for answering a request lives on the object being shut down, and the `claude` process that
/// spawned those hooks is about to be (or already has been) killed, so every pending request is
/// permanently unanswerable and its helper process would otherwise be orphaned onto init, still
/// blocked. The explicit deny (rather than only closing the socket) matters for the narrow window
/// where `claude` is still alive during shutdown's own grace period: a bare EOF makes `agent-hook`
/// print nothing, which the CLI reads as "no decision" and may act on -- the same silent-allow
/// hazard `spawn_hook_listener`'s doc describes. Split out as a free function taking `pending`
/// directly so this behavior can be tested against a real, genuinely-blocked peer without a live
/// `AgentProcess`.
#[cfg(feature = "legacy-backend")]
fn release_pending_hook_connections(pending: &Arc<Mutex<std::collections::HashMap<String, PendingHookConnection>>>) {
    let mut pending = pending.lock().unwrap();
    for (_request_id, conn) in pending.drain() {
        write_fail_closed_deny(&conn.stream, "the conversation shut down before this was answered");
    }
}

/// Writes a permission decision back over a pending `HookRelay` connection's live socket, keyed
/// by `request_id`, and removes it from `pending` -- the real logic behind
/// `AgentProcess::respond_permission`'s `HookRelay` branch. Split out as a free function (taking
/// `pending` directly rather than `&mut self`) so it can be unit-tested against a hand-built
/// `pending` map and a real `UnixStream::pair()`, without needing a live `AgentProcess`/child
/// process. A request id with no matching pending connection (already answered, or never a real
/// `HookRelay` request) is a harmless no-op, not an error -- mirrors the same reasoning as
/// `AgentSessionProjection::apply`'s `ToolResult`-for-unknown-id case elsewhere in this crate.
#[cfg(feature = "legacy-backend")]
fn write_hook_decision(
    pending: &Arc<Mutex<std::collections::HashMap<String, PendingHookConnection>>>,
    request_id: &str,
    allow: bool,
    reason: Option<&str>,
) -> std::io::Result<()> {
    let mut pending = pending.lock().unwrap();
    // Write BEFORE removing: a `writeln!` failure must leave the entry in place so a retried
    // `respond_permission` call can genuinely try again, rather than silently no-op'ing against
    // an already-vanished entry (the "unknown id" branch below returns `Ok(())`, which would
    // otherwise make a failed delivery look identical to a successful one to the caller).
    if let Some(conn) = pending.get_mut(request_id) {
        let decision = crate::hook_protocol::format_decision(allow, reason);
        writeln!(conn.stream, "{decision}")?;
    } else {
        return Ok(());
    }
    pending.remove(request_id);
    Ok(())
}

/// Builds the full `control_response` JSON payload `AgentProcess::respond_permission`'s
/// `CanUseTool` branch writes to the CLI's stdin. Split out as a pure function (no `self`, no
/// I/O) so its exact shape can be unit-tested directly, independent of `respond_permission`'s
/// stdin-writing side (which needs a live `ChildStdin` and is otherwise already covered by
/// `send_turn`/`interrupt`'s identical write-then-flush pattern).
#[cfg(feature = "legacy-backend")]
fn build_can_use_tool_response_payload(request_id: &str, allow: bool, reason: Option<&str>) -> serde_json::Value {
    let behavior = if allow { "allow" } else { "deny" };
    let mut response = serde_json::json!({ "behavior": behavior });
    if !allow {
        if let Some(r) = reason {
            response["message"] = serde_json::json!(r);
        }
    }
    serde_json::json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response },
    })
}

#[cfg(feature = "legacy-backend")]
impl AgentProcess {
    /// Spawns exactly one long-lived process for the whole conversation. `project_dir` is both
    /// the CLI's cwd (so `--setting-sources` resolves the project's own real
    /// settings there) and the root this conversation operates on. This crate writes nothing into
    /// it: the hook configuration goes in argv and the per-conversation socket in the temp dir.
    ///
    /// There is no mode parameter: every conversation runs the CLI in `default` under the
    /// `PreToolUse` gate, and whether Eitri answers `allow` on its own is decided above this
    /// crate's session API, never by the CLI.
    ///
    /// `project` decides whether the project's own settings tiers load
    /// (`crate::setting_sources::for_session`); the caller states it.
    pub fn spawn(project_dir: &Path, disallowed_tools: &[&str], project: ProjectTrust) -> std::io::Result<Self> {
        Self::spawn_with_binary(project_dir, disallowed_tools, "claude", project)
    }

    /// The real body of [`spawn`](Self::spawn), parameterized only by which binary to exec.
    /// `spawn` always passes `"claude"`; the parameter exists so this module's own tests can make
    /// the real `cmd.spawn()` call genuinely fail (by naming a binary that does not exist) and
    /// assert on this function's real partial-failure cleanup, rather than only reasoning about it.
    ///
    /// **Ordering here is load-bearing, not incidental** (getting it wrong once leaked a thread):
    /// the hook-listener *thread* is spawned only AFTER `cmd.spawn()` has succeeded. It used to be
    /// spawned before, which meant a failed `cmd.spawn()` (e.g. `claude` not on `PATH`) returned
    /// `Err` while leaving behind a thread whose stop flag no one could ever set again -- it spun
    /// its poll-plus-sleep loop for the rest of the host process's life, with the socket file
    /// left on disk too. The listener is still *bound* early (cheap, and the socket must be ready
    /// before the CLI could possibly invoke a hook), but every fallible step after it now cleans
    /// up what came before.
    ///
    /// The hook configuration itself is an argv value (`--settings`), not a file, so there is no
    /// longer anything on disk to generate first or to restore afterwards -- see
    /// `crate::settings` for the real-CLI spike that forced that change.
    fn spawn_with_binary(
        project_dir: &Path,
        disallowed_tools: &[&str],
        binary: &str,
        project: ProjectTrust,
    ) -> std::io::Result<Self> {
        Self::spawn_with_binary_loading(
            project_dir,
            disallowed_tools,
            binary,
            crate::setting_sources::loads_user_settings(),
            project,
        )
    }

    /// [`spawn_with_binary`](Self::spawn_with_binary) with the user tier named instead of read
    /// from the process-wide choice, so this module's tests can spawn every selection in one
    /// process.
    fn spawn_with_binary_loading(
        project_dir: &Path,
        disallowed_tools: &[&str],
        binary: &str,
        user_settings: bool,
        project: ProjectTrust,
    ) -> std::io::Result<Self> {
        let conversation_id = Uuid::new_v4();
        // A configured account (`init.lua`'s `agent.account`) governs the SIDECAR child and where
        // this crate reads transcripts -- not this spawn. The `claude` on `PATH` here is, on the
        // host this was written for, a launcher that accepts only a complete, exactly-matching
        // four-variable tuple AND requires an approved `tmux` server for every non-test role; a
        // GTK window started from a desktop entry has neither, so writing the tuple on here would
        // turn a working spawn into `claude-wrapper: an approved tmux server is required`. So this
        // child keeps inheriting the environment the window was launched from -- and says so,
        // because the alternative is two halves of one product quietly spending two accounts.
        if let Some(account) = crate::account::configured() {
            eprintln!(
                "[account] the legacy backend spawns '{binary}' with this window's own environment,                  NOT the configured account '{}' -- transcripts are read from {} while this child                  writes wherever its inherited CLAUDE_CONFIG_DIR points",
                account.name(),
                account.config_dir().display()
            );
        }
        let socket_path = crate::socket_path::hook_socket(&std::env::temp_dir(), conversation_id)?;
        let _ = std::fs::remove_file(&socket_path); // stale leftover from a prior crash, if any

        // Always the gate: it travels in this one process's argv, where no other conversation
        // can reach it. There used to be a bypass mode that installed none; there is no such mode.
        let hook_settings = crate::settings::hook_settings_arg(&socket_path)?;

        // Preflight: every spawn installs a gate, so confirm the resolved binary actually
        // accepts `--settings` before doing anything else -- binding the socket, spawning the
        // real long-lived process, any of it. This is the fix for a real, reproduced failure
        // (2026-09-18, work, production binary): a multi-account launcher on this host's
        // `PATH` refuses `--settings` outright (`claude-wrapper: production launcher owns
        // --settings for autoMemoryDirectory`, exit 64) because ITS OWN wrapper needs that flag
        // for something else and treats a caller's use of it as a collision, not an override.
        // The real spawn then died before ever emitting `system`/`init`, and the panel had
        // nothing more specific to show than "the provider process exited unexpectedly" --
        // which is exactly the generic text this whole check exists to avoid reaching.
        //
        // `--version` was chosen, and verified live against that exact launcher, specifically
        // because it is the cheapest terminating flag known to open no session and spend no
        // tokens: the CLI prints its version and exits before doing anything else, so this is
        // safe to run unconditionally rather than only when something looks wrong.
        preflight_gate_flag_is_accepted(binary, &hook_settings, project_dir)?;

        // Undoes everything `spawn` has created so far, for use on the error path of every
        // fallible step below -- no thread has been started at any point where this is called, so
        // there is never anything to stop, and now only one file to remove.
        let cleanup_partial_spawn = || {
            let _ = std::fs::remove_file(&socket_path);
        };

        let pending_hook_connections = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (tx, rx) = std::sync::mpsc::channel();

        let listener = match UnixListener::bind(&socket_path) {
            Ok(listener) => listener,
            Err(e) => {
                cleanup_partial_spawn();
                return Err(e);
            }
        };

        let mut cmd = Command::new(binary);
        cmd.current_dir(project_dir)
            .arg("--print")
            .arg("--input-format")
            .arg("stream-json")
            .arg("--output-format")
            .arg("stream-json")
            .arg("--verbose")
            // Always passed, the empty selection too (an argument of its own that is the empty
            // string): without the flag the CLI would load every tier, the project's included.
            .arg("--setting-sources")
            .arg(crate::setting_sources::cli_argument_for(
                crate::setting_sources::for_session(user_settings, project),
            ))
            // `default`, never `auto`: under
            // `default` a hook that gives no answer -- the 600 s hook timeout on an unanswered card,
            // or any failure that escapes `write_fail_closed_deny` -- is a CLI denial (unless a
            // project/local `permissions.allow` rule matches the call: the CLI's own flow grants it
            // then, `spawn_hook_listener`'s doc; not probed), whereas under
            // `auto` it fell to the model classifier, which was measured allowing `rm -rf` outside
            // the tree (`spawn_hook_listener`'s fail-closed paragraph calls that exactly the leak
            // this hook exists to close). It is also the sidecar's mode underneath, so one real-CLI
            // probe describes both backends. And never the ungated mode: bypass is
            // Eitri answering `allow`, not a CLI flag.
            .arg("--permission-mode")
            .arg("default")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if !disallowed_tools.is_empty() {
            cmd.arg("--disallowedTools").arg(disallowed_tools.join(","));
        }

        cmd.arg("--settings").arg(&hook_settings);

        // Logged once per spawn attempt, unconditionally -- see `resolve_binary_absolute_path`'s
        // doc for why nothing recorded this before 2026-09-18. Deliberately placed after every
        // `cmd.arg(...)` call above and before `cmd.spawn()`, so it shows exactly the argv the
        // real spawn is about to attempt (including `--settings`'s value), not a reconstruction of
        // it -- and BEFORE the outcome is known, so a spawn that then hangs or dies is not the only
        // way this line reaches stderr.
        let resolved_path = resolve_binary_absolute_path(binary)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("<could not resolve {binary:?} on PATH>"));
        eprintln!(
            "[agent] spawning resolved binary {resolved_path} with {} arguments",
            cmd.get_args().len()
        );

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                // No listener thread exists yet (see this function's ordering doc), so the bound
                // listener just drops here -- only the two files it created need removing.
                drop(listener);
                cleanup_partial_spawn();
                return Err(e);
            }
        };

        // Only now that a real child exists is the hook-listener thread started: from here on
        // there is genuinely something that can stop it again (`shutdown()`, via the stop flag on
        // the returned `Self`).
        let cli_mode_noted = Arc::new(AtomicBool::new(false));
        let (hook_listener_handle, hook_listener_stop) = match spawn_hook_listener(
            listener,
            tx.clone(),
            pending_hook_connections.clone(),
            cli_mode_noted.clone(),
        ) {
            Ok(started) => started,
            Err(e) => {
                // The child is already running and nothing owns it yet -- kill and reap it
                // here rather than returning an Err that orphans it.
                let _ = child.kill();
                let _ = child.wait();
                cleanup_partial_spawn();
                return Err(e);
            }
        };

        let stdin = child.stdin.take().expect("piped stdin must be present");
        let stdout = child.stdout.take().expect("piped stdout must be present");
        let stderr = child.stderr.take().expect("piped stderr must be present");

        let reader_tx = tx.clone();
        let reader_handle = std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                for event in crate::wire::translate_line(&line) {
                    if reader_tx.send(event).is_err() {
                        return;
                    }
                }
            }
        });

        let stderr_tx = tx;
        let stderr_tail = Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(
            STDERR_TAIL_CAPACITY,
        )));
        let stderr_tail_writer = stderr_tail.clone();
        let stderr_handle = std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                {
                    let mut tail = stderr_tail_writer.lock().unwrap();
                    if tail.len() == STDERR_TAIL_CAPACITY {
                        tail.pop_front();
                    }
                    tail.push_back(line.clone());
                }
                if stderr_tx.send(AgentEvent::ProcessStderr { line }).is_err() {
                    return;
                }
            }
        });

        Ok(Self {
            child,
            stdin: Some(stdin),
            events_rx: rx,
            reader_handle: Some(reader_handle),
            stderr_handle: Some(stderr_handle),
            hook_listener_handle: Some(hook_listener_handle),
            hook_listener_stop,
            pending_hook_connections,
            cli_mode_noted,
            socket_path,
            stderr_tail,
            exit_reported: false,
            shut_down: false,
        })
    }

    /// Non-blocking drain of whatever events have arrived since the last call -- mirrors
    /// `LiveHarness::pump(Duration::ZERO)`'s established shape in this codebase, so a future GTK
    /// tick callback (in `agent-ui`) can call this every frame with no redesign needed.
    pub fn poll_events(&mut self) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        loop {
            match self.events_rx.try_recv() {
                Ok(event) => events.push(event),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        if !self.exit_reported {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_reported = true;
                // Snapshotted here, at the moment the exit is observed, rather than read later
                // out of a stale reference -- by the time a caller reacts to this event, the
                // stderr thread may have already exited too (having hit EOF right alongside the
                // child), so the tail must travel with the event itself.
                let stderr_tail: Vec<String> = self.stderr_tail.lock().unwrap().iter().cloned().collect();
                events.push(AgentEvent::ProcessExited {
                    success: status.success(),
                    stderr_tail,
                });
            }
        }
        events
    }

    /// Writes one user turn to stdin. Caller's responsibility to only call this once the prior
    /// turn's `result` has arrived (or before the first turn) -- mid-turn stdin queuing is not
    /// relied upon: across CLI versions a line written mid-turn has been folded in or silently dropped.
    pub fn send_turn(&mut self, text: &str) -> std::io::Result<()> {
        let payload = serde_json::json!({
            "type": "user",
            "message": { "role": "user", "content": text },
            "parent_tool_use_id": serde_json::Value::Null,
        });
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "stdin already closed (process shut down)",
            )
        })?;
        writeln!(stdin, "{payload}")?;
        stdin.flush()
    }

    /// Sends an interrupt `control_request` and returns its generated `request_id`.
    /// The caller matches the corresponding `AgentEvent::ControlResponse`; this layer does not
    /// correlate requests and responses internally. Also releases every pending hook connection
    /// through `release_pending_hook_connections`, even if writing to stdin fails.
    /// A CLI waiting in a synchronous `PreToolUse` hook cannot read a buffered interrupt from stdin.
    /// Releasing the pending request prevents a stall lasting the full 600 s hook timeout.
    /// Once the caller asks to stop, the interrupted turn's permission requests no longer need
    /// an answer, so this releases them just as `shutdown()` does.
    pub fn interrupt(&mut self) -> std::io::Result<Uuid> {
        let request_id = Uuid::new_v4();
        let payload = serde_json::json!({
            "type": "control_request",
            "request_id": request_id.to_string(),
            "request": { "subtype": "interrupt", "cancel_queued": true },
        });
        let write_result = (|| -> std::io::Result<()> {
            let stdin = self.stdin.as_mut().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "stdin already closed (process shut down)",
                )
            })?;
            writeln!(stdin, "{payload}")?;
            stdin.flush()
        })();

        // Release pending hook connections even if writing the interrupt failed.
        // The interrupted turn's permission requests no longer need an answer after a stop request.
        // Leaving `agent-hook` blocked in `read_line` can stall the CLI for its full 600 s hook timeout.
        // Release them here for the same reason as in `shutdown()`.
        release_pending_hook_connections(&self.pending_hook_connections);

        write_result.map(|()| request_id)
    }

    /// Answers a pending `PermissionRequest`, routing based on `source`. For `HookRelay`, writes
    /// the decision back over that request's live `agent-hook` socket connection (removing it
    /// from `pending_hook_connections`) -- this is the confirmed-real, primary mechanism. For
    /// `CanUseTool`, writes a `control_response` to the CLI's own stdin instead.
    pub fn respond_permission(
        &mut self,
        request_id: &str,
        source: PermissionSource,
        allow: bool,
        reason: Option<&str>,
    ) -> std::io::Result<()> {
        match source {
            PermissionSource::HookRelay => {
                write_hook_decision(&self.pending_hook_connections, request_id, allow, reason)
            }
            PermissionSource::CanUseTool => {
                let payload = build_can_use_tool_response_payload(request_id, allow, reason);
                let stdin = self.stdin.as_mut().ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "stdin already closed (process shut down)",
                    )
                })?;
                writeln!(stdin, "{payload}")?;
                stdin.flush()
            }
        }
    }

    pub fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// The child process's OS pid. Exists to support orphan-safety verification (confirming no
    /// process remains alive after `shutdown()`) -- not otherwise used by this crate's own logic.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Graceful-then-escalating shutdown. New first step vs v1: close stdin for real (drop the
    /// `ChildStdin`, which closes the write end and sends EOF to the child) before anything else
    /// -- both official Claude Code SDKs converge on this exact ordering to ask a long-lived
    /// `claude --print --input-format stream-json` process to wrap up on its own. Also signals
    /// the hook-listener thread to stop right away (see `hook_listener_handle`'s doc for why this
    /// must be a signal it can notice on its own, not a blocking-`accept()` hope) -- this happens
    /// up front, in parallel with the grace-period waits below, so that thread has the most
    /// possible time to actually notice and exit before this function ever blocks on joining it.
    /// Also releases every `agent-hook` connection still awaiting a decision (see
    /// `release_pending_hook_connections`): those requests can never be answered once this object
    /// is shutting down, so their helper processes are handed a fail-closed deny and an EOF to
    /// exit on, instead of being left blocked, orphaned onto init, for the CLI's full 600s hook
    /// timeout.
    ///
    /// Everything else is v1's already-proven chain, unchanged: wait for natural exit, escalate
    /// to SIGTERM, escalate to SIGKILL, block until confirmed reaped, join reader threads, join
    /// the (by now already-signaled) hook-listener thread. There is no settings file to restore
    /// any more -- the gate lives in the spawned process's argv and dies with it.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;

        // Dropping the ChildStdin here (not just letting it drop implicitly at end-of-struct-life)
        // closes the write end and sends real EOF to the child right now, before the grace-period
        // wait below -- this is the actual mechanism both SDKs rely on for a graceful stop.
        self.stdin.take();

        // Ask the hook-listener thread to stop now (it'll notice within one
        // `HOOK_LISTENER_POLL_INTERVAL`) and remove the socket file so no new `agent-hook`
        // connection can arrive during shutdown. Neither of these depends on the child process,
        // so doing this before the grace-period waits below lets the thread wind down
        // concurrently with them instead of adding its own separate wait afterward.
        self.hook_listener_stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.socket_path);

        // Release every `agent-hook` process still blocked waiting for a decision. Their requests
        // are permanently unanswerable from this point (the whole public API for answering one
        // lives on this object, which is shutting down, and the `claude` process that spawned them
        // is about to die), so leaving them connected would strand each helper process -- blocked
        // in `read_line`, reparented to init, for the full 600s hook timeout. Each gets an
        // explicit fail-closed deny and then an EOF to exit on.
        release_pending_hook_connections(&self.pending_hook_connections);

        let natural_deadline = Instant::now() + NATURAL_EXIT_GRACE_PERIOD;
        while Instant::now() < natural_deadline && !self.has_exited() {
            std::thread::sleep(NATURAL_EXIT_POLL_INTERVAL);
        }

        if !self.has_exited() {
            let _ = self.send_signal(SIGTERM);
            let deadline = Instant::now() + GRACE_PERIOD;
            while Instant::now() < deadline && !self.has_exited() {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !self.has_exited() {
                let _ = self.child.kill();
            }
        }
        let _ = self.child.wait();

        if let Some(handle) = self.reader_handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_handle.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.hook_listener_handle.take() {
            let _ = handle.join();
        }
        // Once more, now that the listener thread is provably finished: it could have accepted and
        // stashed one final connection in the narrow window between the drain above and its own
        // next stop-flag check, and that peer deserves the same EOF rather than a 600s wait.
        release_pending_hook_connections(&self.pending_hook_connections);
    }

    fn send_signal(&self, sig: i32) -> std::io::Result<()> {
        let pid = self.child.id() as i32;
        // SAFETY: kill takes integer arguments and no pointers; this is the owned child's pid.
        let ret = unsafe { libc_kill(pid, sig) };
        if ret == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}

#[cfg(feature = "legacy-backend")]
const SIGTERM: i32 = 15;

#[cfg(feature = "legacy-backend")]
// The C ABI's pid_t and int are signed 32-bit integers on the supported Unix hosts.
unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

#[cfg(feature = "legacy-backend")]
impl Drop for AgentProcess {
    /// Defense in depth: if a caller drops an `AgentProcess` without calling `shutdown()`
    /// explicitly, this must not leak an orphaned `claude` subprocess -- same non-negotiable this
    /// project already holds `nvim --embed` to (mirrors `LiveHarness`'s own `Drop` -- "harmless/
    /// redundant on the already-shut-down happy path, best-effort otherwise").
    fn drop(&mut self) {
        if !self.shut_down {
            self.shutdown();
        }
    }
}

/// The deny lists' and the CLI-mode classification's tests: what the sidecar shares, so they run in
/// every build. The legacy spawn's own tests are `mod tests` below, which keeps the names the records
/// cite (`process::tests::...`).
#[cfg(test)]
mod deny_list_tests {

    /// Every session uses one CLI mode and one empty deny list. Tools such as `Edit` and `Bash`
    /// must reach the `PreToolUse` gate so Auto can allow read-only commands or ask for a decision,
    /// and so approved edits can reach a live buffer. Denying tools before the gate would make
    /// those permission cards unreachable.
    ///
    /// An ungated bypass with an empty deny list could rewrite files without any decision; using
    /// a narrower list instead would make bypass less capable than Auto. Bypass therefore answers
    /// `allow` under the same gate rather than starting a CLI without one. Since both modes share
    /// the gated CLI posture, `disallowed_tools()` supplies the same empty list for every session.
    /// Saved prefix rules and the card's always-allow answer also need `Bash` to reach the gate.
    #[test]
    fn every_session_offers_every_tool_because_the_gate_covers_them_and_bypass_denies_nothing() {
        let list = disallowed_tools();
        for tool in ["Bash", "Edit", "Write", "NotebookEdit"] {
            assert!(
                !list.contains(&tool),
                "{tool} must be offered: the PreToolUse hook gates every call, \
                 and bypass, Eitri's own allow, denies nothing"
            );
        }
        // Empty, and that is the whole list: an empty list is what makes the legacy spawn omit
        // `--disallowedTools`. The sidecar request adds only the `Artifact` tools to it, and Verdandi's
        // own floor stays off because every session is INTERACTIVE, never `bypass`.
        assert!(
            list.is_empty(),
            "every session denies nothing; the gate is the boundary"
        );
    }

    /// Classify every reported CLI mode: `default` is requested, `plan` and `dontAsk` still deny
    /// an unanswered call, an empty value is unreported, and everything else stops the session,
    /// including values this build has never seen.
    #[test]
    fn a_reported_cli_mode_is_classified_toward_stopping() {
        assert_eq!(classify_cli_mode("default"), CliModeReport::Default);
        assert_eq!(classify_cli_mode("plan"), CliModeReport::Stricter);
        assert_eq!(classify_cli_mode("dontAsk"), CliModeReport::Stricter);
        assert_eq!(classify_cli_mode(""), CliModeReport::Unreported);
        for ungated in ["bypassPermissions", "acceptEdits", "auto", "Default", "weird"] {
            assert_eq!(classify_cli_mode(ungated), CliModeReport::Ungated, "{ungated:?}");
        }
    }

    /// A session requesting CLI auto accepts `auto` and its `default` fallback. Everything else
    /// stops it, including `plan`, `dontAsk` and an empty report, which a default session tolerates.
    /// Only an explicit auto request makes `auto` acceptable: the default classifier above still
    /// trips on it.
    #[test]
    fn a_session_that_asked_for_auto_accepts_only_auto_or_the_default_fallback() {
        let auto = RequestedCliMode::Auto;
        assert_eq!(classify_reported_cli_mode("auto", auto), CliModeReport::Auto);
        assert_eq!(
            classify_reported_cli_mode("default", auto),
            CliModeReport::AutoUnavailable
        );
        for tripping in [
            "bypassPermissions",
            "acceptEdits",
            "plan",
            "dontAsk",
            "",
            "Auto",
            "auto ",
            "weird",
        ] {
            assert_eq!(
                classify_reported_cli_mode(tripping, auto),
                CliModeReport::Ungated,
                "{tripping:?}"
            );
        }
        for reported in ["default", "plan", "dontAsk", "", "auto", "bypassPermissions"] {
            assert_eq!(
                classify_reported_cli_mode(reported, RequestedCliMode::Default),
                classify_cli_mode(reported),
                "{reported:?}: the default request is classify_cli_mode exactly"
            );
        }
    }

    /// `plan` is a report of its own only on a session that offered plan mode, and only `plan` is: every
    /// other report there, and every report on a session without the offer, is classified as before.
    #[test]
    fn plan_is_its_own_report_only_on_a_plan_offered_session() {
        for requested in [RequestedCliMode::Default, RequestedCliMode::Auto] {
            assert_eq!(
                classify_reported_cli_mode_planning("plan", requested, true),
                CliModeReport::Plan
            );
            for reported in [
                "default",
                "auto",
                "dontAsk",
                "",
                "bypassPermissions",
                "acceptEdits",
                "Plan",
                "plan ",
            ] {
                assert_eq!(
                    classify_reported_cli_mode_planning(reported, requested, true),
                    classify_reported_cli_mode(reported, requested),
                    "{reported:?} on {requested:?}"
                );
            }
            for reported in ["plan", "default", "auto", "dontAsk", ""] {
                assert_eq!(
                    classify_reported_cli_mode_planning(reported, requested, false),
                    classify_reported_cli_mode(reported, requested),
                    "{reported:?} on {requested:?} without the offer"
                );
            }
        }
        assert_eq!(
            classify_reported_cli_mode_planning("plan", RequestedCliMode::Auto, false),
            CliModeReport::Ungated
        );
        assert_eq!(
            CliExpectation::from(RequestedCliMode::Auto),
            CliExpectation {
                requested: RequestedCliMode::Auto,
                plan_offered: false
            }
        );
    }

    /// Pins the exact contents of `CONSERVATIVE_DISALLOWED_TOOLS`, because a typo in it is silent
    /// on BOTH sides of a repository boundary.
    ///
    /// Verdandi's sidecar applies a conservative deny floor of its own when a session states no
    /// tool policy — but **any** stated restriction takes that floor off, including one that names
    /// no real tool. The sidecar cannot distinguish `deny: ["bash"]` (a typo) from a deliberate
    /// statement: it owns no tool namespace, and a hardcoded list of real tool names on its side
    /// would rot. So it is named as a known hole in its own proto comment rather than fixed there.
    ///
    /// This list is the statement Eitri sends. Lowercasing one entry here would disarm the floor
    /// over there, install no hook, and emit no notice — nothing anywhere would say so. This repo
    /// owns this list, so this is the one place the hole can be closed: an edit has to be
    /// deliberate enough to update an assertion that spells the consequence out.
    ///
    /// If you are legitimately changing the list, change it here too and say why in the commit.
    #[test]
    fn the_conservative_tool_denylist_is_pinned_exactly_because_a_typo_is_silent_everywhere() {
        assert_eq!(
            CONSERVATIVE_DISALLOWED_TOOLS,
            &["Bash", "Write", "Edit", "NotebookEdit"],
            "changing this list changes what the sidecar's own conservative floor is replaced by"
        );
        for name in CONSERVATIVE_DISALLOWED_TOOLS {
            let mut chars = name.chars();
            let first = chars.next().expect("a tool name is never empty");
            assert!(
                first.is_ascii_uppercase() && chars.all(|c| c.is_ascii_alphanumeric()),
                "{name:?} is not shaped like a built-in tool name -- built-ins are CamelCase ASCII, \
                 and a name the provider does not recognize is accepted verbatim, restricting \
                 nothing while disarming the default floor"
            );
        }
    }
    use super::*;
}

/// The legacy spawn's own tests: all of them need `AgentProcess` and the hook relay, which only a
/// build with the `legacy-backend` feature has.
///
/// Two attributes rather than `#[cfg(all(test, feature = "legacy-backend"))]`, which is the same
/// condition: `wire_guard` recognises test code by a literal `#[cfg(test)]` (further attributes on the
/// item allowed), and would otherwise scan these tests' own `"bypassPermissions"` fixtures as
/// production source.
#[cfg(test)]
#[cfg(feature = "legacy-backend")]
mod tests {
    use super::*;

    thread_local! { pub(super) static LISTENERS_STARTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    type ListenerHook = Arc<dyn Fn() + Send + Sync>;
    static LISTENER_HOOKS: Mutex<Vec<(std::path::PathBuf, &'static str, ListenerHook)>> = Mutex::new(Vec::new());

    pub(super) fn listener_checkpoint(listener: &UnixListener, stage: &str) {
        let path = listener.local_addr().unwrap();
        let hook = LISTENER_HOOKS
            .lock()
            .unwrap()
            .iter()
            .find(|(p, s, _)| Some(p.as_path()) == path.as_pathname() && *s == stage)
            .map(|(_, _, hook)| hook.clone());
        if let Some(hook) = hook {
            hook();
        }
    }

    pub(super) struct RelayRead {
        pub stream: UnixStream,
        pub path: std::os::unix::net::SocketAddr,
        pub first: bool,
    }

    impl std::io::Read for RelayRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if std::mem::take(&mut self.first) {
                let hook = LISTENER_HOOKS
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(path, stage, _)| Some(path.as_path()) == self.path.as_pathname() && *stage == "empty-read")
                    .map(|(_, _, hook)| hook.clone());
                if let Some(hook) = hook {
                    use std::os::fd::AsRawFd;
                    let fd = self.stream.as_raw_fd();
                    // The first read_line has entered its Read call before the writer is released.
                    // SAFETY: fcntl reads descriptor flags; recv peeks into a live one-byte buffer.
                    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                    assert!(
                        flags >= 0 && flags & libc::O_NONBLOCK == 0,
                        "the accepted relay must read in blocking mode"
                    );
                    let mut byte = 0u8;
                    let n = unsafe {
                        libc::recv(
                            fd,
                            (&mut byte as *mut u8).cast(),
                            1,
                            libc::MSG_PEEK | libc::MSG_DONTWAIT,
                        )
                    };
                    assert_eq!(n, -1, "read_line must begin with no payload available");
                    assert_eq!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::WouldBlock);
                    hook();
                }
            }
            std::io::Read::read(&mut self.stream, buf)
        }
    }

    struct ListenerProbe {
        path: std::path::PathBuf,
        parked: std::sync::mpsc::Receiver<()>,
        go: Option<std::sync::mpsc::Sender<()>>,
    }

    impl ListenerProbe {
        fn new(path: &std::path::Path, stage: &'static str) -> Self {
            let (tx, parked) = std::sync::mpsc::channel();
            let (go, rx) = std::sync::mpsc::channel();
            let rx = Mutex::new(rx);
            LISTENER_HOOKS.lock().unwrap().push((
                path.into(),
                stage,
                Arc::new(move || {
                    let _ = tx.send(());
                    let _ = rx.lock().unwrap().recv();
                }),
            ));
            Self {
                path: path.into(),
                parked,
                go: Some(go),
            }
        }
        fn parked(&self) {
            self.parked
                .recv_timeout(Duration::from_secs(60))
                .expect("listener never reached checkpoint");
        }
    }

    impl Drop for ListenerProbe {
        fn drop(&mut self) {
            LISTENER_HOOKS.lock().unwrap().retain(|(path, _, _)| path != &self.path);
            self.go.take();
        }
    }

    /// Once per conversation: the flag is what `AgentProcess` shares with its listener.
    #[test]
    fn a_stricter_hook_mode_is_noted_once() {
        let noted = AtomicBool::new(false);
        let line = note_hook_cli_mode(&noted, "plan").expect("the first report is noted");
        assert_eq!(
            line,
            "[permission] the CLI reports permission mode 'plan' in a hook call, not 'default'"
        );
        assert_eq!(note_hook_cli_mode(&noted, "plan"), None);
        assert_eq!(note_hook_cli_mode(&noted, ""), None);
    }

    /// Real end-to-end: spawns one long-lived process, sends two separate turns over the same
    /// process (no `--resume`, no respawn), and confirms the second turn's answer genuinely
    /// recalls the first -- proving context continuity comes from the process staying alive, not
    /// from any session-id/resume mechanism (which no longer exists on `AgentProcess` at all).
    #[test]
    #[ignore]
    fn real_two_turns_in_one_process_no_resume() {
        let dir = std::env::temp_dir().join(format!("agent-process-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Trusted: these measure the real CLI with the project tiers loaded, as they always have.
        let mut process = AgentProcess::spawn(&dir, CONSERVATIVE_DISALLOWED_TOOLS, ProjectTrust::Trusted).unwrap();

        process.send_turn("reply with exactly the word: pong").unwrap();
        let result1 = drain_until_turn_finished(&mut process);
        assert!(result1.to_lowercase().contains("pong"));

        process.send_turn("what word did you just say?").unwrap();
        let result2 = drain_until_turn_finished(&mut process);
        assert!(
            result2.to_lowercase().contains("pong"),
            "same process must recall turn 1 with no --resume: {result2}"
        );

        // Neither turn above ever triggers a real tool call (CONSERVATIVE_DISALLOWED_TOOLS blocks
        // the tool-using tools, and both prompts are plain text anyway), so the hook socket never
        // received a single connection. The result wait guards shutdown against a stuck listener.
        crate::test_tmp::completed(move || process.shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real end-to-end: sends a turn deliberately designed to run long, interrupts it mid-flight,
    /// then shuts down and confirms via `/proc/<pid>` (not just this crate's own bookkeeping) that
    /// no orphaned `claude` process is left behind. Exercises the interrupt control_request path
    /// and the shutdown-while-still-alive path together, since that combination is exactly the
    /// real-world case (a user cancels a long-running turn, then closes the session).
    #[test]
    #[ignore]
    fn shutdown_after_interrupt_leaves_no_orphan() {
        let dir = std::env::temp_dir().join(format!("agent-process-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Trusted: these measure the real CLI with the project tiers loaded, as they always have.
        let mut process = AgentProcess::spawn(&dir, CONSERVATIVE_DISALLOWED_TOOLS, ProjectTrust::Trusted).unwrap();
        let pid = process.pid();

        process
            .send_turn("write a very long story, at least 2000 words, about a journey")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while process.poll_events().is_empty() {
            assert!(Instant::now() < deadline, "the turn never produced an event");
            std::thread::yield_now();
        }
        process.interrupt().unwrap();

        crate::test_tmp::completed(move || process.shutdown());
        assert!(
            !crate::process_probe::pid_is_alive(pid),
            "pid {pid} outlived shutdown()"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn drain_until_turn_finished(process: &mut AgentProcess) -> String {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            for event in process.poll_events() {
                if let AgentEvent::TurnFinished { result_text, .. } = event {
                    return result_text;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no TurnFinished within 60s");
    }

    /// A fresh once-per-conversation flag, as `AgentProcess` gives its listener.
    fn not_noted() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    /// The captured fixture's own payload with its `permission_mode` replaced (`None` removes the
    /// field) and a `tool_use_id` of the test's choosing.
    fn hook_payload_in(mode: Option<&str>, tool_use_id: &str) -> String {
        let fixture = std::fs::read_to_string(format!(
            "{}/tests/fixtures/v2_hook_pretooluse_stdin.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let mut payload: serde_json::Value = serde_json::from_str(fixture.trim()).unwrap();
        match mode {
            Some(mode) => payload["permission_mode"] = serde_json::Value::String(mode.to_string()),
            None => {
                payload.as_object_mut().unwrap().remove("permission_mode");
            }
        }
        payload["tool_use_id"] = serde_json::Value::String(tool_use_id.to_string());
        serde_json::to_string(&payload).unwrap()
    }

    fn temp_socket_path() -> std::path::PathBuf {
        crate::socket_path::in_dir(
            &std::env::temp_dir(),
            &format!("nv-listener-{}.sock", uuid::Uuid::new_v4().simple()),
        )
        .expect("the listener tests' socket path must fit the macOS limit")
    }

    /// The regression test for the real deadlock this task found: no real `claude` process
    /// involved at all -- binds a plain `UnixListener` nothing will ever connect to (exactly the
    /// common case: a turn that never triggers a real tool call), spawns the hook-listener thread
    /// on it directly via `spawn_hook_listener`, then confirms setting the stop flag makes the
    /// thread actually finish within a bounded, short time. Before the fix (a blocking `for
    /// incoming in listener.incoming()` loop "unblocked" by removing the socket file, which does
    /// NOT work on Linux), this exact scenario is what hung a real `#[ignore]`d test for hours.
    #[test]
    fn hook_listener_stops_quickly_when_nothing_ever_connects() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let checkpoint = ListenerProbe::new(&socket_path, "accept");
        let (tx, _rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending, not_noted()).unwrap();

        checkpoint.parked();
        stop.store(true, Ordering::Relaxed);
        drop(checkpoint);

        crate::test_tmp::completed(move || handle.join().unwrap());

        let _ = std::fs::remove_file(&socket_path);
    }

    /// An accepted connection must not prevent the listener from stopping:
    /// `listener.set_nonblocking(true)` only affects the *listening* socket, not sockets it accepts
    /// -- an accepted `UnixStream` comes back blocking by default (confirmed real via a standalone
    /// `fcntl(fd, F_GETFL)` check), so without `HOOK_CONNECTION_READ_TIMEOUT`, a connection that
    /// starts but never completes its line (a real `agent-hook` process killed/orphaned mid-write)
    /// would park this thread in `read_line` forever, never re-checking `stop` -- functionally the
    /// same class of hang as the accept()-side one above, just triggered by "a connection starts
    /// but never finishes" instead of "nothing connects." Connects a real client, writes a partial
    /// line with no trailing newline, then never sends anything else (holding the connection open,
    /// simulating exactly that failure mode), and confirms the listener thread still stops promptly
    /// once asked to.
    #[test]
    fn hook_listener_does_not_hang_when_a_connection_stalls_without_completing_its_line() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let checkpoint = ListenerProbe::new(&socket_path, "read");
        let (tx, _rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending, not_noted()).unwrap();

        // Connect, write a partial line (no trailing newline) and never send more -- the
        // connection is kept alive (not dropped) for the rest of the test so the listener thread
        // genuinely has to give up on the read via its timeout, not just see a clean EOF.
        let mut stalled_client = UnixStream::connect(&socket_path).unwrap();
        write!(stalled_client, "{{\"incomplete").unwrap();

        checkpoint.parked();
        stop.store(true, Ordering::Relaxed);
        drop(checkpoint);

        crate::test_tmp::completed(move || handle.join().unwrap());

        drop(stalled_client);
        let _ = std::fs::remove_file(&socket_path);
    }

    /// Checks that accepted streams use blocking reads on macOS. Linux clears `O_NONBLOCK` on the
    /// accepted fd, while macOS inherits it from the non-blocking listener. Without resetting it,
    /// `read_line` can return `WouldBlock` before the payload arrives and wrongly trigger a denial.
    ///
    /// The other relay tests write immediately after connecting. This one parks inside the first
    /// `read_line` with an empty socket, checks that the accepted descriptor is blocking, then
    /// releases the read and writes a payload larger than 16 KiB, so the line cannot arrive in one
    /// read either (macOS's AF_UNIX stream buffer is 8 KiB). It must come out as a
    /// `PermissionRequest`, not a denial.
    #[test]
    fn a_relayed_request_written_after_a_poll_interval_and_larger_than_16_kib_is_not_denied() {
        let fixture = std::fs::read_to_string(format!(
            "{}/tests/fixtures/v2_hook_pretooluse_stdin.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let mut payload: serde_json::Value = serde_json::from_str(fixture.trim()).unwrap();
        payload["tool_input"]["command"] = serde_json::Value::String(format!("echo {}", "x".repeat(32 * 1024)));
        let line = serde_json::to_string(&payload).unwrap();
        assert!(line.len() > 16 * 1024);

        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let checkpoint = ListenerProbe::new(&socket_path, "empty-read");
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), not_noted()).unwrap();

        let client = UnixStream::connect(&socket_path).unwrap();
        checkpoint.parked();
        // From another thread: 32 KiB does not fit the socket buffer, so this write blocks until
        // the listener reads, and a listener that has already given up would leave it blocked.
        let mut writer = client.try_clone().unwrap();
        drop(checkpoint);
        let write = std::thread::spawn(move || writeln!(writer, "{line}"));

        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(AgentEvent::PermissionRequest { request_id, source, .. }) => {
                assert_eq!(request_id, "toolu_01CtdezhmhUCrBaswxW5HYmC");
                assert_eq!(source, PermissionSource::HookRelay);
            }
            Ok(other) => panic!("expected PermissionRequest, got {other:?}"),
            Err(_) => {
                // Best-effort: macOS refuses setsockopt with EINVAL once the peer has shut down.
                let _ = client.set_read_timeout(Some(Duration::from_millis(200)));
                let mut reply = String::new();
                let _ = BufReader::new(&client).read_line(&mut reply);
                panic!("no PermissionRequest within 2s; the listener answered {reply:?}");
            }
        }
        write
            .join()
            .unwrap()
            .expect("the whole payload should have been written");
        assert!(pending.lock().unwrap().contains_key("toolu_01CtdezhmhUCrBaswxW5HYmC"));

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        let _ = std::fs::remove_file(&socket_path);
    }

    /// The listener's happy path, exercised without a real `claude` process: a real client
    /// connects over a real `UnixStream` and writes the exact real captured `PreToolUse` stdin
    /// JSON from the captured fixture that `agent-hook` would relay verbatim -- confirms the thread
    /// parses it and emits a matching `AgentEvent::PermissionRequest` with `PermissionSource::
    /// HookRelay`, that the connection is stashed in `pending` under the real `tool_use_id`
    /// (which `respond_permission`/`write_hook_decision` depend on to find it again), and that
    /// the event carries that same real id in its own `tool_use_id` field -- the link a
    /// permission card needs to name the exact call it gates, which this backend used to drop.
    ///
    /// `request_id` and `tool_use_id` are asserted separately although they hold the same string
    /// today: the first is the key this connection was filed under, the second is the identity of
    /// the gated call, and a future change to either must not be able to silently redefine the
    /// other.
    ///
    /// The test then keeps going, one layer past this module, through
    /// `session::translate_wire_event` -- the whole point being that this is the ONE test in the
    /// crate where the id is never typed out by the test itself between the fixture and the
    /// domain event. It comes off disk, crosses a real `UnixStream`, is parsed, translated, and
    /// only then compared. Every earlier version of this coverage stopped at `AgentEvent` and the
    /// translation step was hand-fed on the other side, which is how a hardcoded `None` in that
    /// step survived a green workspace.
    #[test]
    fn hook_listener_relays_a_real_pretooluse_connection_into_a_permission_request_event() {
        let fixture = std::fs::read_to_string(format!(
            "{}/tests/fixtures/v2_hook_pretooluse_stdin.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();

        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), not_noted()).unwrap();

        let mut client = UnixStream::connect(&socket_path).unwrap();
        writeln!(client, "{}", fixture.trim()).unwrap();

        let event = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("no PermissionRequest event within 2s");
        match &event {
            AgentEvent::PermissionRequest {
                request_id,
                tool_use_id,
                tool_name,
                source,
                ..
            } => {
                assert_eq!(request_id, "toolu_01CtdezhmhUCrBaswxW5HYmC");
                assert_eq!(
                    tool_use_id.as_deref(),
                    Some("toolu_01CtdezhmhUCrBaswxW5HYmC"),
                    "the hook payload's own tool_use_id must reach the event -- it is the only \
                     thing that can link a permission card to the call it gates"
                );
                assert_eq!(tool_name, "Bash");
                assert_eq!(*source, PermissionSource::HookRelay);
            }
            other => panic!("expected PermissionRequest, got {other:?}"),
        }
        assert!(pending.lock().unwrap().contains_key("toolu_01CtdezhmhUCrBaswxW5HYmC"));

        // One layer on, with the event the real socket just produced -- not a reconstruction of
        // it. This is the join the two halves of this feature used to be tested either side of.
        let mut interrupt_requested = false;
        let mut sources = std::collections::HashMap::new();
        let domain =
            crate::session::translate_wire_event(event, None, &mut interrupt_requested, &mut sources, &mut None);
        assert_eq!(domain.len(), 1);
        match &domain[0] {
            crate::projection::AgentDomainEvent::PermissionRequested {
                permission_id,
                tool_use_id,
                ..
            } => {
                assert_eq!(
                    tool_use_id.as_deref(),
                    Some("toolu_01CtdezhmhUCrBaswxW5HYmC"),
                    "the id survived the socket but was dropped in translation -- the domain event \
                     is what the projection and the frontend actually see"
                );
                assert_eq!(permission_id, "toolu_01CtdezhmhUCrBaswxW5HYmC");
            }
            other => panic!("expected PermissionRequested, got {other:?}"),
        }

        stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&socket_path);
        handle.join().unwrap();
    }

    /// `respond_permission`'s `HookRelay` branch, exercised via its real underlying helper
    /// (`write_hook_decision`) against a real connected `UnixStream::pair()` -- no listener
    /// thread, no `claude` process needed. Confirms the exact decision JSON
    /// `hook_protocol::format_decision` produces is what actually lands on the wire, and that the
    /// entry is removed from `pending` afterward (so a second answer to the same `request_id`
    /// becomes a no-op rather than double-writing).
    #[test]
    fn write_hook_decision_writes_the_decision_and_removes_the_pending_entry() {
        let (agent_side, hook_side) = UnixStream::pair().unwrap();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        pending
            .lock()
            .unwrap()
            .insert("toolu_1".to_string(), PendingHookConnection { stream: agent_side });

        write_hook_decision(&pending, "toolu_1", true, None).unwrap();

        let mut reader = BufReader::new(hook_side);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), crate::hook_protocol::format_decision(true, None));
        assert!(
            !pending.lock().unwrap().contains_key("toolu_1"),
            "answered request must be removed from pending"
        );
    }

    /// Two concurrent `agent-hook` connections must be answered independently because one assistant
    /// message can contain several `tool_use` blocks and the hook matcher is `"*"`. Answer the second
    /// connection first, check that the first receives nothing yet, then send its own decision.
    #[test]
    fn two_concurrent_pending_connections_are_each_answered_on_their_own_socket() {
        let (agent_side_a, hook_side_a) = UnixStream::pair().unwrap();
        let (agent_side_b, hook_side_b) = UnixStream::pair().unwrap();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        pending
            .lock()
            .unwrap()
            .insert("toolu_a".to_string(), PendingHookConnection { stream: agent_side_a });
        pending
            .lock()
            .unwrap()
            .insert("toolu_b".to_string(), PendingHookConnection { stream: agent_side_b });

        write_hook_decision(&pending, "toolu_b", false, Some("denied b")).unwrap();
        assert!(
            pending.lock().unwrap().contains_key("toolu_a"),
            "answering b must leave a pending"
        );

        // b's peer got b's decision...
        let mut reader_b = BufReader::new(hook_side_b);
        let mut line_b = String::new();
        reader_b.read_line(&mut line_b).unwrap();
        assert_eq!(
            line_b.trim(),
            crate::hook_protocol::format_decision(false, Some("denied b"))
        );

        // ...and a's peer, still unanswered, gets its own (different) decision when answered.
        write_hook_decision(&pending, "toolu_a", true, None).unwrap();
        let mut reader_a = BufReader::new(hook_side_a);
        let mut line_a = String::new();
        reader_a.read_line(&mut line_a).unwrap();
        assert_eq!(line_a.trim(), crate::hook_protocol::format_decision(true, None));
        assert!(pending.lock().unwrap().is_empty());
    }

    /// `shutdown()` must drain `pending_hook_connections`: otherwise an `agent-hook` process blocked
    /// on a stashed connection stays blocked once `claude` is killed (reparented to init, waiting out
    /// the full 600s hook timeout for a decision that could never come -- nothing in the public
    /// API can answer a request after shutdown). Uses the REAL listener path (a real
    /// `spawn_hook_listener`, a real client connection relaying the real captured `PreToolUse`
    /// fixture) so the stranded connection in the map is a genuinely accepted one, then confirms
    /// the peer -- genuinely blocked, verified before the drain -- is released once `shutdown()`'s
    /// drain runs: it receives an explicit fail-closed `deny` (so the still-alive-for-now CLI can
    /// never read the release as a silent allow) immediately followed by a real EOF (`read_line`
    /// returning `Ok(0)`, exactly what `agent-hook` itself would then see and exit on).
    #[test]
    fn releasing_pending_hook_connections_denies_and_then_eofs_a_blocked_peer() {
        let fixture = std::fs::read_to_string(format!(
            "{}/tests/fixtures/v2_hook_pretooluse_stdin.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();

        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), not_noted()).unwrap();

        // A real client playing `agent-hook`: relay the request, then block waiting for a decision.
        let mut client = UnixStream::connect(&socket_path).unwrap();
        writeln!(client, "{}", fixture.trim()).unwrap();
        rx.recv_timeout(Duration::from_secs(2))
            .expect("no PermissionRequest event within 2s");
        assert!(pending.lock().unwrap().contains_key("toolu_01CtdezhmhUCrBaswxW5HYmC"));

        let peer = std::thread::spawn(move || {
            let mut reader = BufReader::new(client);
            let mut decision = String::new();
            reader.read_line(&mut decision).unwrap();
            // Whatever comes next must be the socket closing, not another wait.
            let mut after = String::new();
            let bytes_after = reader.read_line(&mut after).unwrap();
            (decision, bytes_after)
        });

        // The pending map owns the only response stream until it is drained.
        assert!(pending.lock().unwrap().contains_key("toolu_01CtdezhmhUCrBaswxW5HYmC"));

        // Exactly what `shutdown()` now does.
        release_pending_hook_connections(&pending);

        let deadline = Instant::now() + Duration::from_secs(60);
        while !peer.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            peer.is_finished(),
            "the stranded peer was not released by draining pending_hook_connections"
        );
        let (decision, bytes_after) = peer.join().unwrap();
        let decision: serde_json::Value =
            serde_json::from_str(decision.trim()).expect("the released peer must receive a real decision");
        assert_eq!(
            decision["hookSpecificOutput"]["permissionDecision"], "deny",
            "a request released by shutdown must fail closed, not be answered with silence"
        );
        assert_eq!(
            bytes_after, 0,
            "the connection must then close, giving agent-hook a real EOF to exit on"
        );
        assert!(pending.lock().unwrap().is_empty());

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        let _ = std::fs::remove_file(&socket_path);
    }

    /// Checks that an unparseable relay payload receives an explicit `deny` before disconnect.
    /// A silent disconnect makes `agent-hook` exit successfully with empty stdout. Under
    /// `--permission-mode auto`, that leaves the CLI free to allow the tool, turning a parse failure
    /// into permission to run it.
    #[test]
    fn a_malformed_relay_payload_is_denied_explicitly_rather_than_silently_allowed() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), not_noted()).unwrap();

        let mut client = UnixStream::connect(&socket_path).unwrap();
        writeln!(client, "{{\"this\": \"is not a PreToolUse payload\"}}").unwrap();

        let mut reader = BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let decision: serde_json::Value = serde_json::from_str(line.trim()).expect("a decision must come back at all");
        assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny");
        let reason = decision["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(
            reason.contains("agent-hook relay failed"),
            "the deny must say why: {reason}"
        );
        assert!(
            pending.lock().unwrap().is_empty(),
            "an unparseable request is never left pending"
        );

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        let _ = std::fs::remove_file(&socket_path);
    }

    /// The same fail-closed guarantee for the other error branch: a peer that connects and closes
    /// its write side without ever sending a request (a crashed/killed `agent-hook`, or a socket
    /// hiccup) still gets an explicit deny, not silence, as long as it's still listening.
    #[test]
    fn an_empty_relay_payload_is_denied_explicitly_rather_than_silently_allowed() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let (handle, stop) = spawn_hook_listener(listener, tx, pending, not_noted()).unwrap();

        let client = UnixStream::connect(&socket_path).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();

        let mut reader = BufReader::new(client);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let decision: serde_json::Value =
            serde_json::from_str(line.trim()).expect("a decision must come back even for an empty request");
        assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny");

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        let _ = std::fs::remove_file(&socket_path);
    }

    /// A legacy hook payload reporting a CLI mode less restrictive than `default` means project
    /// settings may have outranked `--permission-mode default`. Deny that connection, name the mode
    /// and emit `UngatedCliMode` so the host closes the session. Never file a permission request:
    /// in such a mode an unanswered request could run without a card anyone approved.
    #[test]
    fn a_hook_call_reporting_an_ungated_mode_is_denied_and_asks_for_the_session_to_close() {
        for mode in ["bypassPermissions", "acceptEdits"] {
            let socket_path = temp_socket_path();
            let listener = UnixListener::bind(&socket_path).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
            let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), not_noted()).unwrap();

            let mut client = UnixStream::connect(&socket_path).unwrap();
            writeln!(client, "{}", hook_payload_in(Some(mode), "toolu_ungated")).unwrap();
            let mut reader = BufReader::new(client);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let decision: serde_json::Value = serde_json::from_str(line.trim()).expect("a decision comes back");
            assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny", "{mode}");
            let reason = decision["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap();
            assert!(
                reason.contains(&format!("'{mode}'")),
                "the deny names the mode: {reason}"
            );

            stop.store(true, Ordering::Relaxed);
            handle.join().unwrap();
            let event = rx.recv_timeout(Duration::from_secs(2)).expect("an event within 2s");
            assert_eq!(event, AgentEvent::UngatedCliMode { reported: mode.into() });
            assert!(rx.try_recv().is_err(), "{mode}: no PermissionRequest follows the trip");
            assert!(
                pending.lock().unwrap().is_empty(),
                "{mode}: nothing is filed to approve"
            );

            // One layer on, with the event the socket produced: what the host is handed.
            let domain = crate::session::translate_wire_event(
                event,
                None,
                &mut false,
                &mut std::collections::HashMap::new(),
                &mut None,
            );
            assert_eq!(
                domain,
                vec![crate::projection::AgentDomainEvent::UngatedCliMode {
                    reported: mode.into(),
                    detail: "a PreToolUse hook call".into(),
                }]
            );

            let _ = std::fs::remove_file(&socket_path);
        }
    }

    /// `default` is what Eitri asked for: an ordinary request, filed, and nothing noted.
    #[test]
    fn a_hook_call_in_default_is_an_ordinary_request() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let noted = not_noted();
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), noted.clone()).unwrap();

        let mut client = UnixStream::connect(&socket_path).unwrap();
        writeln!(client, "{}", hook_payload_in(Some("default"), "toolu_default")).unwrap();
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(AgentEvent::PermissionRequest { request_id, .. }) => assert_eq!(request_id, "toolu_default"),
            other => panic!("expected a PermissionRequest, got {other:?}"),
        }
        assert!(pending.lock().unwrap().contains_key("toolu_default"));
        assert!(!noted.load(Ordering::Relaxed), "nothing to note about `default`");

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        let _ = std::fs::remove_file(&socket_path);
    }

    /// A stricter mode (`plan`) still denies on a non-answer, so its calls are filed as usual -- and
    /// the line saying so is printed once per conversation, not once per call. An absent field is
    /// unreported: filed as usual too, never read as `default`.
    #[test]
    fn a_stricter_or_unreported_hook_mode_is_filed_as_usual_and_noted_once() {
        let socket_path = temp_socket_path();
        let listener = UnixListener::bind(&socket_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let noted = not_noted();
        let (handle, stop) = spawn_hook_listener(listener, tx, pending.clone(), noted.clone()).unwrap();

        let mut clients = Vec::new();
        for (mode, id) in [
            (Some("plan"), "toolu_plan_1"),
            (Some("plan"), "toolu_plan_2"),
            (None, "toolu_none"),
        ] {
            let mut client = UnixStream::connect(&socket_path).unwrap();
            writeln!(client, "{}", hook_payload_in(mode, id)).unwrap();
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(AgentEvent::PermissionRequest { request_id, .. }) => assert_eq!(request_id, id),
                other => panic!("{mode:?}: expected a PermissionRequest, got {other:?}"),
            }
            clients.push(client);
        }
        assert_eq!(pending.lock().unwrap().len(), 3, "all three are filed");
        assert!(noted.load(Ordering::Relaxed), "the first `plan` was noted");
        assert_eq!(
            note_hook_cli_mode(&noted, "plan"),
            None,
            "and the flag the listener shares says no further line is due"
        );

        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();
        drop(clients);
        let _ = std::fs::remove_file(&socket_path);
    }

    /// Exercises the production spawn failure path through `spawn_with_binary`, using a missing
    /// binary so `cmd.spawn()` fails after hook-settings construction and `UnixListener::bind` succeed.
    /// Checks that no listener thread or socket file is left behind. Repeats the failure five times
    /// to make thread leaks visible despite other tests' threads.
    ///
    /// Hook settings are passed in argv, so no generated settings file should exist. The test still
    /// checks that no `.claude/` directory appears to guard against writing configuration into the project.
    #[test]
    fn a_failed_spawn_leaks_no_thread_no_socket_and_no_settings_file() {
        let _socket_guard = hook_socket_guard();
        let dir = std::env::temp_dir().join(format!("agent-failed-spawn-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Precondition: building the hook configuration (which happens BEFORE `cmd.spawn()` and
        // can itself fail with the same `NotFound` kind if the `agent-hook` binary isn't built)
        // must genuinely succeed here -- otherwise the assertions below would pass for the wrong
        // reason.
        crate::settings::hook_settings_arg(&dir.join("probe.sock"))
            .expect("agent-hook must be built for this test to exercise the cmd.spawn() failure path");

        let sockets_before = temp_hook_socket_names();
        let listeners_before = LISTENERS_STARTED.with(|count| count.get());
        for _ in 0..5 {
            let outcome = AgentProcess::spawn_with_binary(
                &dir,
                &[],
                "/nonexistent/definitely-not-a-real-claude-binary",
                ProjectTrust::Untrusted,
            );
            match outcome {
                Ok(_) => panic!("spawning a nonexistent binary must fail"),
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
            }
        }

        // Nothing may have been written into the project directory at all. This is no longer a
        // cleanup assertion but an absence-by-construction one: a regression that reintroduced a
        // file-based hook config would land here first.
        assert!(
            !dir.join(".claude").exists(),
            "spawning must not create anything under the project's .claude/ -- the hook config is argv"
        );

        // No leftover socket file from any of the five attempts (compared as a set difference
        // against a before-snapshot, so unrelated leftovers from other runs can't mask or fake
        // this).
        let new_sockets: Vec<_> = temp_hook_socket_names()
            .into_iter()
            .filter(|name| !sockets_before.contains(name))
            .collect();
        assert!(
            new_sockets.is_empty(),
            "a failed spawn must not leave its socket file behind: {new_sockets:?}"
        );

        assert_eq!(
            LISTENERS_STARTED.with(|count| count.get()),
            listeners_before,
            "failed process spawns start no listener thread"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every per-conversation hook socket currently sitting in the temp dir, by name.
    /// Held by every test here that binds a hook socket in the temp dir or asserts on the set of
    /// them: two such tests running in parallel would each see the other's socket as its own leak.
    static HOOK_SOCKET_TESTS: Mutex<()> = Mutex::new(());

    fn hook_socket_guard() -> std::sync::MutexGuard<'static, ()> {
        HOOK_SOCKET_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn temp_hook_socket_names() -> std::collections::HashSet<String> {
        std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(crate::socket_path::HOOK_SOCKET_PREFIX))
            .collect()
    }

    #[test]
    fn write_hook_decision_for_unknown_request_id_is_a_harmless_no_op() {
        let pending = Arc::new(Mutex::new(std::collections::HashMap::new()));
        write_hook_decision(&pending, "no-such-request", false, Some("nope")).unwrap();
        // No panic, no error -- there was nothing to write to.
    }

    /// `respond_permission`'s `CanUseTool` branch builds this exact payload before writing it to
    /// stdin (see `send_turn`/`interrupt` elsewhere in this file for the identical
    /// write-then-flush pattern, already exercised against a real child in the `#[ignore]`d
    /// tests) -- this test covers the payload-shape half directly, without needing a live
    /// `ChildStdin`.
    #[test]
    fn build_can_use_tool_response_payload_allow_has_no_message_field() {
        let payload = build_can_use_tool_response_payload("req-1", true, None);
        assert_eq!(payload["type"], "control_response");
        assert_eq!(payload["response"]["subtype"], "success");
        assert_eq!(payload["response"]["request_id"], "req-1");
        assert_eq!(payload["response"]["response"]["behavior"], "allow");
        assert!(payload["response"]["response"].get("message").is_none());
    }

    #[test]
    fn build_can_use_tool_response_payload_deny_with_reason_includes_message() {
        let payload = build_can_use_tool_response_payload("req-2", false, Some("blocked by policy"));
        assert_eq!(payload["response"]["response"]["behavior"], "deny");
        assert_eq!(payload["response"]["response"]["message"], "blocked by policy");
    }

    #[test]
    fn build_can_use_tool_response_payload_deny_without_reason_has_no_message_field() {
        let payload = build_can_use_tool_response_payload("req-3", false, None);
        assert_eq!(payload["response"]["response"]["behavior"], "deny");
        assert!(payload["response"]["response"].get("message").is_none());
    }

    /// Owns a fake-`claude`-binary script file created by [`fake_binary_script`] and removes it on
    /// drop, so a test that panics on an assertion before reaching its own cleanup line (as every
    /// call site below used to write by hand) still leaves nothing behind in `/tmp`. Derefs to
    /// `Path` so callers can keep passing it wherever a `&Path`/`.to_str()` was expected.
    struct FakeBinaryScript(std::path::PathBuf);

    impl std::ops::Deref for FakeBinaryScript {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for FakeBinaryScript {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// Writes a small shell script to a fresh temp file, makes it executable, and returns a guard
    /// owning its path -- a fake `claude` binary standing in for the real one, so the preflight
    /// tests below can drive both its accept and refuse paths deterministically, with no real
    /// CLI, no network, and no tokens.
    ///
    /// A child writes it, never this process. A write fd held here would be copied into any child
    /// another test thread forks in the meantime, and until that child `exec`s, running the script
    /// fails with `ETXTBSY` -- which these tests did, a few runs in a hundred on a loaded machine.
    fn fake_binary_script(body: &str) -> FakeBinaryScript {
        let path = std::env::temp_dir().join(format!("agent-process-fake-binary-{}.sh", uuid::Uuid::new_v4()));
        let status = Command::new("sh")
            .arg("-c")
            .arg(r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#)
            .arg("sh")
            .arg(format!("#!/bin/sh\n{body}\n"))
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success(), "writing the fake binary failed: {status}");
        FakeBinaryScript(path)
    }

    /// The preflight must probe the PROJECT directory, not this process's own cwd.
    ///
    /// Not a hypothetical: on 2026-09-18 this host's `claude` was a multi-account launcher that
    /// derives a per-repository key from `pwd -P` and refuses a directory name it cannot use, and
    /// identical argv was measured exiting 0 from one directory and 64 from another. A preflight
    /// probing the wrong directory is worse than none -- it goes green and the real spawn then
    /// dies, reproducing exactly the unexplained failure the preflight was added to prevent, and
    /// the inverse refuses a spawn that would have worked.
    ///
    /// The fake binary here stands in for that launcher: it accepts from `allowed` and refuses
    /// from anywhere else. If `preflight_gate_flag_is_accepted` ever drops its `current_dir`, this
    /// goes red instead of the next GUI session going unexplained.
    #[test]
    fn the_preflight_probes_the_project_directory_not_the_hosts_own_cwd() {
        let root = std::env::temp_dir().join(format!("agent-preflight-cwd-{}", uuid::Uuid::new_v4()));
        let allowed = root.join("allowed");
        let refused = root.join("refused");
        std::fs::create_dir_all(&allowed).unwrap();
        std::fs::create_dir_all(&refused).unwrap();
        let script = fake_binary_script(
            "case \"$(basename \"$PWD\")\" in allowed) exit 0 ;; *) echo 'unsafe repository name' >&2; exit 64 ;; esac",
        );

        let from_allowed = preflight_gate_flag_is_accepted(script.to_str().unwrap(), "{}", &allowed);
        assert!(
            from_allowed.is_ok(),
            "the project directory is the one probed: {from_allowed:?}"
        );

        let from_refused = preflight_gate_flag_is_accepted(script.to_str().unwrap(), "{}", &refused);
        let err = from_refused.expect_err("a project directory the binary refuses must fail the preflight");
        assert!(
            err.to_string().contains("unsafe repository name"),
            "the refusal must carry the binary's own stderr, got: {err}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The happy path: a binary that accepts `--settings` unconditionally (as the real CLI does
    /// when it is not sitting behind a launcher that owns that flag) must pass the preflight.
    #[test]
    fn preflight_gate_flag_is_accepted_passes_when_the_binary_accepts_settings() {
        let script = fake_binary_script("exit 0");
        let result = preflight_gate_flag_is_accepted(script.to_str().unwrap(), "{}", &std::env::temp_dir());
        assert!(result.is_ok(), "expected the preflight to pass, got {result:?}");
    }

    /// The regression test for the real 2026-09-18 bug: a fake `claude-wrapper`-shaped launcher
    /// that refuses any invocation carrying `--settings`, with the exact stderr message the real
    /// launcher printed on this host. The preflight must fail, and -- this is the point of the
    /// whole feature -- its error must carry that message verbatim rather than a generic
    /// "preflight failed", since the message is the one thing this task exists to surface.
    #[test]
    fn preflight_gate_flag_is_accepted_surfaces_the_binarys_own_stderr_when_it_refuses() {
        let script = fake_binary_script(
            r#"for arg in "$@"; do
  if [ "$arg" = "--settings" ]; then
    echo "claude-wrapper: production launcher owns --settings for autoMemoryDirectory" >&2
    exit 64
  fi
done
exit 0"#,
        );
        let result = preflight_gate_flag_is_accepted(script.to_str().unwrap(), "{}", &std::env::temp_dir());
        let err = result.expect_err("a binary that refuses --settings must fail the preflight");
        assert!(
            err.to_string()
                .contains("claude-wrapper: production launcher owns --settings for autoMemoryDirectory"),
            "the real launcher's own refusal message must reach the caller verbatim, got: {err}"
        );
    }

    /// Exercise the fake launcher through `spawn_with_binary`, which always installs a gate,
    /// rather than invoking preflight alone. Preflight must run before the socket is bound so a
    /// doomed spawn leaves nothing behind to clean up.
    #[test]
    fn spawn_with_binary_fails_fast_via_preflight_and_binds_no_socket_when_the_resolved_binary_refuses_settings() {
        let _socket_guard = hook_socket_guard();
        let dir = std::env::temp_dir().join(format!("agent-process-preflight-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::settings::hook_settings_arg(&dir.join("probe.sock"))
            .expect("agent-hook must be built for this test to exercise the real preflight path");

        let script = fake_binary_script(
            r#"for arg in "$@"; do
  if [ "$arg" = "--settings" ]; then
    echo "claude-wrapper: production launcher owns --settings for autoMemoryDirectory" >&2
    exit 64
  fi
done
exit 0"#,
        );

        let sockets_before = temp_hook_socket_names();
        let outcome = AgentProcess::spawn_with_binary(&dir, &[], script.to_str().unwrap(), ProjectTrust::Untrusted);
        let err = outcome
            .err()
            .expect("spawn must fail when the resolved binary refuses the gate flag");
        assert!(
            err.to_string()
                .contains("claude-wrapper: production launcher owns --settings for autoMemoryDirectory"),
            "spawn_with_binary's error must carry the launcher's own refusal, got: {err}"
        );

        let new_sockets: Vec<_> = temp_hook_socket_names()
            .into_iter()
            .filter(|name| !sockets_before.contains(name))
            .collect();
        assert!(
            new_sockets.is_empty(),
            "a preflight failure must happen before the hook socket is ever bound, found: {new_sockets:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Read the actual spawn argv so a correct deny-list helper cannot hide an incorrectly wired
    /// launcher: the child gets the `PreToolUse` gate (`--settings`) and no `--disallowedTools`.
    /// `Bash` is offered and every call reaches the hook.
    ///
    /// The CLI runs in `default`, whose unanswered requests stay denied, rather than a mode whose
    /// non-answer falls to a model classifier or skips the gate. None of the flags selecting an
    /// ungated mode may appear.
    #[test]
    fn every_spawn_runs_default_under_the_gate_and_passes_no_deny_list() {
        let _socket_guard = hook_socket_guard();
        let dir = std::env::temp_dir().join(format!("agent-process-auto-argv-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::settings::hook_settings_arg(&dir.join("probe.sock"))
            .expect("agent-hook must be built for this test to exercise the real gate path");
        let record = dir.join("argv.txt");
        // Records every invocation's argv (the preflight's `--version` one included), one per line,
        // then waits on stdin like a real stream-json session until `shutdown` closes it.
        let script = fake_binary_script(&format!(
            "printf '%s\\n' \"$*\" >> '{}'\nfor arg in \"$@\"; do [ \"$arg\" = --version ] && exit 0; done\nexec cat >/dev/null",
            record.display()
        ));

        let mut process = AgentProcess::spawn_with_binary(
            &dir,
            disallowed_tools(),
            script.to_str().unwrap(),
            ProjectTrust::Untrusted,
        )
        .expect("the fake binary accepts --settings, so the spawn succeeds");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let session_argv = loop {
            let text = std::fs::read_to_string(&record).unwrap_or_default();
            if let Some(line) = text.lines().find(|l| l.contains("--input-format")) {
                break line.to_string();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the session spawn never recorded its argv"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        process.shutdown();

        assert!(
            session_argv.contains("--permission-mode default"),
            "the CLI runs in `default`: {session_argv}"
        );
        for ungated in [
            "bypassPermissions",
            "--dangerously-skip-permissions",
            "--allow-dangerously-skip-permissions",
        ] {
            assert!(
                !session_argv.contains(ungated),
                "an ungated session: {ungated} in {session_argv}"
            );
        }
        assert!(
            session_argv.contains("--settings"),
            "every spawn installs the PreToolUse gate, which is what makes offering Bash safe: {session_argv}"
        );
        assert!(
            !session_argv.contains("--disallowedTools"),
            "every spawn must offer Bash (and every other tool) under the gate, so no deny list is \
             passed: {session_argv}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spawns the fake binary at `script` through the real spawn path with a named selection and
    /// returns the session invocation's argv, element by element. The recorder separates elements
    /// with US (0x1f) and invocations with RS (0x1e), so an empty element stays visible as one. It
    /// writes one element at a time, so only an invocation its RS closes is read: the text after the
    /// last RS is one still being written. The recorder pauses after `--input-format`, the element
    /// that names the session invocation, so a reader that took a partial record would always see one.
    fn recorded_session_argv(user_settings: bool, project: ProjectTrust) -> Vec<String> {
        let _socket_guard = hook_socket_guard();
        let dir = std::env::temp_dir().join(format!("agent-process-tiers-argv-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::settings::hook_settings_arg(&dir.join("probe.sock"))
            .expect("agent-hook must be built for this test to exercise the real gate path");
        let record = dir.join("argv.bin");
        let script = fake_binary_script(&format!(
            "for arg in \"$@\"; do printf '%s\\037' \"$arg\" >> '{rec}'; [ \"$arg\" = --input-format ] && sleep 0.3; done\n\
             printf '\\036' >> '{rec}'\n\
             for arg in \"$@\"; do [ \"$arg\" = --version ] && exit 0; done\nexec cat >/dev/null",
            rec = record.display()
        ));

        let mut process =
            AgentProcess::spawn_with_binary_loading(&dir, &[], script.to_str().unwrap(), user_settings, project)
                .expect("the fake binary accepts --settings, so the spawn succeeds");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let argv = loop {
            let bytes = std::fs::read(&record).unwrap_or_default();
            let text = String::from_utf8(bytes).expect("the argv is UTF-8");
            let mut invocations: Vec<&str> = text.split('\u{1e}').collect();
            // The last piece has no closing RS yet: empty, or an invocation still being written.
            invocations.pop();
            let session = invocations
                .into_iter()
                .map(|invocation| {
                    let mut elements: Vec<String> = invocation.split('\u{1f}').map(str::to_string).collect();
                    // Every element ends with US, so the split leaves one empty tail.
                    elements.pop();
                    elements
                })
                .find(|elements| elements.iter().any(|e| e == "--input-format"));
            if let Some(argv) = session {
                break argv;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the session spawn never recorded its argv"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        process.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
        argv
    }

    /// The legacy argv states the session's tiers on every spawn: the project's tiers only when the
    /// session is trusted, the user tier unless it is configured off, and the empty selection as an
    /// empty argument of its own rather than a missing flag (which would load every tier).
    #[test]
    fn the_legacy_argv_follows_the_sessions_trust() {
        for (user_settings, project, expected) in [
            (true, ProjectTrust::Trusted, "user,project,local"),
            (false, ProjectTrust::Trusted, "project,local"),
            (true, ProjectTrust::Untrusted, "user"),
            (false, ProjectTrust::Untrusted, ""),
        ] {
            let argv = recorded_session_argv(user_settings, project);
            let flags: Vec<usize> = argv
                .iter()
                .enumerate()
                .filter(|(_, e)| *e == "--setting-sources")
                .map(|(i, _)| i)
                .collect();
            let [at] = flags[..] else {
                panic!("--setting-sources must appear exactly once: {argv:?}");
            };
            assert_eq!(
                argv.get(at + 1).map(String::as_str),
                Some(expected),
                "user_settings={user_settings}, {project:?}: {argv:?}"
            );
            assert_eq!(
                argv.get(at + 2).map(String::as_str),
                Some("--permission-mode"),
                "the value is one element, followed by the next flag: {argv:?}"
            );
        }
    }

    /// `resolve_binary_absolute_path` with a name (no `/`) must find it on `PATH`, exactly as
    /// `execvp` (and therefore `Command::spawn`) would -- `sh` is used because every Unix-like
    /// environment that can run this test suite at all necessarily has one.
    #[test]
    fn resolve_binary_absolute_path_finds_a_path_relative_name() {
        let resolved = resolve_binary_absolute_path("sh");
        let resolved = resolved.expect("sh must be found on PATH in any environment that can run a shell test");
        assert!(
            resolved.is_absolute(),
            "resolved path must be absolute, got {resolved:?}"
        );
        assert!(
            resolved.is_file(),
            "resolved path must actually exist, got {resolved:?}"
        );
    }

    /// A name that exists on no `PATH` entry resolves to `None`, not a fabricated guess -- the
    /// caller renders that as an explicit placeholder rather than a wrong path.
    #[test]
    fn resolve_binary_absolute_path_returns_none_for_a_name_on_no_path_entry() {
        let resolved = resolve_binary_absolute_path("definitely-not-a-real-binary-name-2026-09-18");
        assert!(
            resolved.is_none(),
            "a nonexistent name must resolve to None, got {resolved:?}"
        );
    }
}
