//! The permission mode an empty session tab starts in, remembered per project:
//! `$XDG_STATE_HOME/eitri/agent/<16 hex>.json`, named like the layout file
//! (`state_paths::file_name`) and written the same way -- a `.tmp` beside it, then renamed.
//! Never inside the project. A file that cannot be used is set aside as `.json.unusable` and read as
//! nothing, as the layout file is.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::agent_bridge::SessionModeChoice;
use crate::state_paths::{file_name, state_subdir, temporary};

/// The settled-turn budget shared by live tabs and ACP replay.
pub const HISTORY_TURNS_KEY: &str = "agent.history_turns";

pub fn parse_history_turns(raw: Option<&str>) -> Result<usize, String> {
    let Some(raw) = raw else {
        return Ok(agent::providers::acp::history::HISTORY_TURN_LIMIT);
    };
    raw.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| (10..=2000).contains(n))
        .ok_or_else(|| format!("{HISTORY_TURNS_KEY}: expected a whole number in 10..=2000, got {raw:?}"))
}

#[cfg(test)]
mod history_turns_tests {
    use super::*;
    #[test]
    fn history_turns_has_bounded_whole_numbers_and_a_default() {
        for (raw, want) in [(None, 200), (Some("10"), 10), (Some("2000"), 2000)] {
            assert_eq!(parse_history_turns(raw).unwrap(), want);
        }
        for raw in ["9", "2001", "x", "0", "off", "10.5", "-10"] {
            let err = parse_history_turns(Some(raw)).unwrap_err();
            assert!(err.contains(HISTORY_TURNS_KEY));
            assert!(err.contains("10..=2000"));
        }
    }
}

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct PrefsFile {
    version: u32,
    project_root: String,
    permission_mode: SessionModeChoice,
}

/// `<state home>/eitri/agent`.
pub fn state_dir(xdg_state_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    state_subdir(xdg_state_home, home, "agent")
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoadedMode {
    Remembered(SessionModeChoice),
    Missing,
    Unusable(String),
}

pub fn load_mode(dir: &Path, project_root: &Path) -> LoadedMode {
    let path = dir.join(file_name(project_root));
    let text = match agent::private_fs::read_private_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadedMode::Missing,
        Err(e) => return LoadedMode::Unusable(format!("{}: {e}", path.display())),
    };
    let file: PrefsFile = match serde_json::from_str(&text) {
        Ok(file) => file,
        Err(e) => return LoadedMode::Unusable(format!("{}: not an agent prefs file ({e})", path.display())),
    };
    if file.version != VERSION {
        return LoadedMode::Unusable(format!(
            "{}: version {} (this build reads {VERSION})",
            path.display(),
            file.version
        ));
    }
    let root = project_root.to_string_lossy();
    if file.project_root != root {
        return LoadedMode::Unusable(format!(
            "{}: written for {}, not {root}",
            path.display(),
            file.project_root
        ));
    }
    LoadedMode::Remembered(file.permission_mode)
}

/// Bypass is never written to disk, so no launch starts in it. Refused with an `InvalidInput`
/// error in every build; a debug-only assertion would leave release builds unprotected.
/// Callers log a failed save and carry on.
pub fn save_mode(dir: &Path, project_root: &Path, mode: SessionModeChoice) -> std::io::Result<PathBuf> {
    if mode == SessionModeChoice::Bypass {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bypass is never written to disk",
        ));
    }
    crate::state_paths::create_state_dir(dir)?;
    let path = dir.join(file_name(project_root));
    let tmp = temporary(&path);
    let file = PrefsFile {
        version: VERSION,
        project_root: project_root.to_string_lossy().into_owned(),
        permission_mode: mode,
    };
    let text = serde_json::to_string_pretty(&file).expect("prefs always serialize");
    agent::private_fs::replace_private(&tmp, &path, text.as_bytes(), agent::private_fs::Flush::Nothing)?;
    Ok(path)
}

pub fn set_aside(dir: &Path, project_root: &Path) -> std::io::Result<PathBuf> {
    let path = dir.join(file_name(project_root));
    let aside = path.with_extension("json.unusable");
    std::fs::rename(&path, &aside)?;
    Ok(aside)
}

/// The `init.lua` key: `eitri.config.set("agent.default_mode", "manual" | "auto" | "bypass")`.
pub const DEFAULT_MODE_KEY: &str = "agent.default_mode";

/// The value of [`DEFAULT_MODE_KEY`] as `init.lua` left it: `None` for unset (new tabs start in
/// auto, as ever), else the mode named. Anything but the three words is an error naming the key, as
/// every other configuration key here is.
pub fn parse_default_mode(value: Option<&str>) -> Result<Option<SessionModeChoice>, String> {
    let Some(raw) = value else { return Ok(None) };
    SessionModeChoice::parse(raw.trim()).map(Some).ok_or_else(|| {
        format!("eitri.config.set(\"{DEFAULT_MODE_KEY}\", {raw:?}): must be \"manual\", \"auto\" or \"bypass\"")
    })
}

/// The `init.lua` key: `eitri.config.set("agent.user_settings", true | false)`.
pub const USER_SETTINGS_KEY: &str = "agent.user_settings";

/// The value of [`USER_SETTINGS_KEY`] as `init.lua` left it: unset or `true` means sessions load the
/// user's own Claude Code configuration (`~/.claude`), as the CLI does in a terminal; `false` leaves
/// that tier out and keeps project and local. The store holds text, so a Lua boolean arrives as
/// `"true"` / `"false"`; `"on"` / `"off"` are also accepted. Anything else is an error naming the key.
pub fn parse_user_settings(value: Option<&str>) -> Result<bool, String> {
    crate::config_switch::parse_switch(USER_SETTINGS_KEY, value, true)
}

/// The `init.lua` key: `eitri.config.set("agent.claude_entrypoint", "eitri" | "sdk")`.
pub const CLAUDE_ENTRYPOINT_KEY: &str = "agent.claude_entrypoint";

/// The value of [`CLAUDE_ENTRYPOINT_KEY`] as `init.lua` left it: unset or `"eitri"` names the Claude CLI
/// under a panel tab `eitri`; `"sdk"` leaves the SDK's own name. A name the launching environment already
/// gives the CLI wins over both (`agent::claude_entrypoint`). Anything else is an error naming the key.
pub fn parse_claude_entrypoint(value: Option<&str>) -> Result<agent::claude_entrypoint::ClaudeEntrypoint, String> {
    use agent::claude_entrypoint::ClaudeEntrypoint;
    let Some(raw) = value else {
        return Ok(ClaudeEntrypoint::Eitri);
    };
    ClaudeEntrypoint::parse(raw)
        .ok_or_else(|| format!("eitri.config.set(\"{CLAUDE_ENTRYPOINT_KEY}\", {raw:?}): must be \"eitri\" or \"sdk\""))
}

/// The `init.lua` key: `eitri.config.set("agent.editor.follow", true | false)`.
pub const EDITOR_FOLLOW_KEY: &str = "agent.editor.follow";

/// Whether new tabs show the agent's edits in the editor. Unset keeps following off.
pub fn parse_editor_follow(value: Option<&str>) -> Result<bool, String> {
    crate::config_switch::parse_switch(EDITOR_FOLLOW_KEY, value, false)
}

/// Whether the shared agent summaries are enabled for this process.
pub const AGENTS_ENABLED_KEY: &str = "agents.enabled";
pub const AGENTS_ENABLED_DEFAULT: bool = true;

pub fn parse_agents_enabled(value: Option<&str>) -> Result<bool, String> {
    crate::config_switch::parse_switch(AGENTS_ENABLED_KEY, value, AGENTS_ENABLED_DEFAULT)
}

/// The `init.lua` key: `eitri.config.set("review.enabled", true | false)`.
pub const REVIEW_ENABLED_KEY: &str = "review.enabled";

/// The `init.lua` key: `eitri.config.set("review.hint", true | false | "key")`.
pub const REVIEW_HINT_KEY: &str = "review.hint";

/// Whether completed agent edits are drawn in buffers shown in the editor.
pub const REVIEW_LIVE_KEY: &str = "review.live";
pub const REVIEW_LIVE_DEFAULT: bool = false;

pub fn parse_review_live(value: Option<&str>) -> Result<bool, String> {
    crate::config_switch::parse_switch(REVIEW_LIVE_KEY, value, REVIEW_LIVE_DEFAULT)
}

/// [`REVIEW_ENABLED_KEY`]: whether turn review runs at all. Unset means it does.
pub fn parse_review_enabled(value: Option<&str>) -> Result<bool, String> {
    crate::config_switch::parse_switch(REVIEW_ENABLED_KEY, value, true)
}

/// How turn review offers its key and change counts in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewHintLevel {
    Off,
    Key,
    Full,
}

/// Unset, the band says nothing after a turn; `"key"` and `true` are asked for in `init.lua`.
pub const REVIEW_HINT_DEFAULT: ReviewHintLevel = ReviewHintLevel::Off;

impl ReviewHintLevel {
    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Key => "key",
            Self::Full => "full",
        }
    }
}

/// [`REVIEW_HINT_KEY`]: the finished turn's status-band hint and running turn's change line.
/// Unset hides both, as false does; "key" offers only `c to review`; true includes counts and the running change line.
pub fn parse_review_hint(value: Option<&str>) -> Result<ReviewHintLevel, String> {
    match value.map(str::trim) {
        None => Ok(REVIEW_HINT_DEFAULT),
        Some("key") => Ok(ReviewHintLevel::Key),
        Some("true" | "on") => Ok(ReviewHintLevel::Full),
        Some("false" | "off") => Ok(ReviewHintLevel::Off),
        Some(_) => Err(format!(
            "eitri.config.set(\"{REVIEW_HINT_KEY}\", {:?}): must be true, false or \"key\"",
            value.unwrap_or_default()
        )),
    }
}

/// The `init.lua` key: `eitri.config.set("agent.thinking", "collapsed" | "preview" | "expanded" | "hidden")`.
pub const THINKING_KEY: &str = "agent.thinking";

/// How the agent panel shows the agent's thinking ([`THINKING_KEY`]). The detailed view shows every
/// block in full whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingDisplay {
    /// One muted row per block, its text behind the row's fold. The default: something the user did
    /// not ask for stays quiet until they do.
    #[default]
    Collapsed,
    /// While a block is written, its last lines in a box of fixed height; then the collapsed row.
    Preview,
    /// Every block's whole text, always.
    Expanded,
    /// No thinking rows at all.
    Hidden,
}

impl ThinkingDisplay {
    /// The word `init.lua` uses and the panel reads.
    pub fn as_str(self) -> &'static str {
        match self {
            ThinkingDisplay::Collapsed => "collapsed",
            ThinkingDisplay::Preview => "preview",
            ThinkingDisplay::Expanded => "expanded",
            ThinkingDisplay::Hidden => "hidden",
        }
    }
}

/// The value of [`THINKING_KEY`] as `init.lua` left it: unset is [`ThinkingDisplay::Collapsed`], else one
/// of the four words. Anything else is an error naming the key, as every other configuration key here is.
pub fn parse_thinking_display(value: Option<&str>) -> Result<ThinkingDisplay, String> {
    match value.map(str::trim) {
        None | Some("collapsed") => Ok(ThinkingDisplay::Collapsed),
        Some("preview") => Ok(ThinkingDisplay::Preview),
        Some("expanded") => Ok(ThinkingDisplay::Expanded),
        Some("hidden") => Ok(ThinkingDisplay::Hidden),
        Some(_) => Err(format!(
            "eitri.config.set(\"{THINKING_KEY}\", {:?}): must be \"collapsed\", \"preview\", \"expanded\" or \"hidden\"",
            value.unwrap_or_default()
        )),
    }
}

/// The `init.lua` key: `eitri.config.set("agent.default", "claude" | "codex" | "<registered name>")`.
pub const AGENT_DEFAULT_KEY: &str = "agent.default";

/// The `init.lua` key: `eitri.config.set("agent.codex.command", "<path or command name>")`.
pub const CODEX_COMMAND_KEY: &str = "agent.codex.command";

/// The agent a new tab runs when the user names none (the new-tab key, an empty window's first tab).
/// Unset is Claude, as ever. `registered` are the names `eitri.agent.register` accepted; the host reads
/// this key after `init.lua` has run, so a registration below the `set` in the file counts. Anything but
/// `claude`, `codex` or a registered name is an error naming the key, like every other configuration key
/// here.
pub fn parse_agent_default(value: Option<&str>, registered: &[&str]) -> Result<crate::agent_backend::AgentId, String> {
    use crate::agent_backend::AgentId;
    match value.map(str::trim) {
        None | Some("claude") => Ok(AgentId::Claude),
        Some("codex") => Ok(AgentId::Codex),
        Some(name) if registered.contains(&name) => Ok(AgentId::Acp(name.to_string())),
        Some(_) => Err(format!(
            "eitri.config.set(\"{AGENT_DEFAULT_KEY}\", {:?}): must be {}",
            value.unwrap_or_default(),
            accepted_agents(registered)
        )),
    }
}

/// The agent a word typed at the panel's `:tabnew` names, or `None` for a word that names none.
pub fn agent_named(word: &str, registered: &[&str]) -> Option<crate::agent_backend::AgentId> {
    parse_agent_default(Some(word), registered).ok()
}

/// The words that name an agent, as a refusal says them: `"claude" or "codex"`, or with the registered
/// names, `"claude", "codex" or a name registered with eitri.agent.register (...)`.
fn accepted_agents(registered: &[&str]) -> String {
    if registered.is_empty() {
        "\"claude\" or \"codex\"".to_string()
    } else {
        format!(
            "\"claude\", \"codex\" or a name registered with eitri.agent.register ({})",
            registered.join(", ")
        )
    }
}

/// [`CODEX_COMMAND_KEY`]: the `codex` to run, as an absolute path or a bare command name looked up on
/// `PATH`. Unset or empty says nothing (the binary is found on `PATH`). A relative path with a
/// directory part is refused: Codex runs from the project directory, where it would name a file
/// the project supplied. That the file exists is not checked here; a missing binary fails the Codex
/// tab's start, never the window.
pub fn parse_codex_command(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let path = Path::new(raw);
    let mut parts = path.components();
    let bare = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    if path.is_absolute() || bare {
        Ok(Some(raw.to_string()))
    } else {
        Err(format!(
            "eitri.config.set(\"{CODEX_COMMAND_KEY}\", {raw:?}): must be an absolute path or a bare command name"
        ))
    }
}

/// `EITRI_CODEX`, checked when the window starts: a value that is set must be an absolute path to a
/// file, else the window fails naming the variable, as a bad `init.lua` key does. Unset or empty
/// says nothing; a `codex` missing from `PATH` (or from `agent.codex.command`) fails only a Codex
/// tab's start. The rule is the one the tab's start applies (`decide_codex`), asked of the variable
/// alone.
pub fn check_codex_env(value: Option<&OsStr>, is_file: impl Fn(&Path) -> bool) -> Result<(), String> {
    use agent::providers::codex::{decide_codex, LocateError};
    match decide_codex(value, None, None, is_file) {
        Err(error @ (LocateError::EnvNotAbsolute(_) | LocateError::EnvNotAFile(_))) => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// Whether this project has a remembered choice of mode that the configured default must not
/// override: a readable file that says `manual` or `auto` (what [`save_mode`] writes when Shift+Tab
/// moves an empty tab out of a mode). A file from before v1 that says bypass is not a choice anyone
/// is still making, and a missing or unusable one says nothing.
pub fn remembers_a_choice(dir: Option<&Path>, project_root: &Path) -> bool {
    dir.is_some_and(|dir| {
        matches!(
            load_mode(dir, project_root),
            LoadedMode::Remembered(SessionModeChoice::Manual | SessionModeChoice::Auto)
        )
    })
}

/// The mode new tabs take at launch when nothing is remembered and `init.lua` names none: Auto.
/// Deliberately not the first of `CLIENT_IMPLEMENTED_PERMISSION_MODES`, which lists the modes in
/// `Shift+Tab`'s order and begins with manual.
pub const STARTUP_DEFAULT: SessionModeChoice = SessionModeChoice::Auto;

/// The mode new tabs take at launch, and what to log. `dir` is `None` when there is no state
/// directory at all. With nothing usable remembered it is [`STARTUP_DEFAULT`].
pub fn startup_mode(dir: Option<&Path>, project_root: &Path) -> (SessionModeChoice, Vec<String>) {
    let default = STARTUP_DEFAULT;
    let Some(dir) = dir else {
        return (
            default,
            vec!["[agent] no state directory: new tabs start in auto".to_string()],
        );
    };
    match load_mode(dir, project_root) {
        // A launch never starts in bypass, even from a file written before bypass stopped being
        // saved. The file is deliberately left alone -- `save_mode` refuses bypass, and nothing
        // here rewrites it to `auto` either (the next auto that is saved does), and the note says
        // why the user's
        // old setting is not honoured, rather than silently starting in a different mode than
        // before.
        LoadedMode::Remembered(SessionModeChoice::Bypass) => (
            SessionModeChoice::Auto,
            vec![
                "[agent] this project remembered bypass; every launch starts in auto since v1 \
                 (R07/S2) -- Shift+Tab switches, and asks first"
                    .to_string(),
            ],
        ),
        LoadedMode::Remembered(mode) => (mode, Vec::new()),
        LoadedMode::Missing => (default, Vec::new()),
        LoadedMode::Unusable(why) => {
            let mut notes = vec![format!(
                "[agent] the remembered mode is unusable ({why}); starting in auto"
            )];
            match set_aside(dir, project_root) {
                Ok(aside) => notes.push(format!("[agent] set aside as {}", aside.display())),
                Err(e) => notes.push(format!("[agent] could not set the unusable file aside: {e}")),
            }
            (default, notes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_bridge::SessionModeChoice;
    use crate::test_scratch_dir::ScratchDir;
    use std::ffi::OsStr;
    use std::path::PathBuf;

    fn scratch(label: &str) -> ScratchDir {
        ScratchDir::new("nv-agent-prefs", label)
    }

    fn root() -> PathBuf {
        PathBuf::from("/home/user/project")
    }

    #[test]
    fn follow_is_off_by_default() {
        assert_eq!(parse_editor_follow(None), Ok(false));
        for (value, on) in [("true", true), ("on", true), ("false", false), ("off", false)] {
            assert_eq!(parse_editor_follow(Some(value)), Ok(on));
        }
    }

    #[test]
    fn a_bad_value_fails_naming_the_key() {
        for bad in ["", "maybe", "1", "{}"] {
            let why = parse_editor_follow(Some(bad)).unwrap_err();
            assert!(why.contains("agent.editor.follow"), "{why}");
        }
    }

    #[test]
    fn thinking_display_reads_the_four_words_and_refuses_others_naming_the_key() {
        assert_eq!(parse_thinking_display(None), Ok(ThinkingDisplay::Collapsed));
        for display in [
            ThinkingDisplay::Collapsed,
            ThinkingDisplay::Preview,
            ThinkingDisplay::Expanded,
            ThinkingDisplay::Hidden,
        ] {
            assert_eq!(parse_thinking_display(Some(display.as_str())), Ok(display));
            assert_eq!(
                parse_thinking_display(Some(&format!(" {} ", display.as_str()))),
                Ok(display)
            );
        }
        for bad in ["", "Collapsed", "off", "true", "show", "collapsed preview"] {
            let err = parse_thinking_display(Some(bad)).unwrap_err();
            assert!(err.starts_with("eitri.config.set(\"agent.thinking\", "), "{bad}: {err}");
            assert!(err.contains(&format!("{bad:?}")), "{bad}: {err}");
        }
    }

    #[test]
    fn agent_default_accepts_claude_codex_and_refuses_others_naming_the_key() {
        use crate::agent_backend::AgentId;
        assert_eq!(parse_agent_default(None, &[]), Ok(AgentId::Claude));
        assert_eq!(parse_agent_default(Some("claude"), &[]), Ok(AgentId::Claude));
        assert_eq!(parse_agent_default(Some(" codex "), &[]), Ok(AgentId::Codex));
        for bad in ["", "Codex", "gemini", "acp:x", "claude codex"] {
            let err = parse_agent_default(Some(bad), &[]).unwrap_err();
            assert!(err.contains("agent.default"), "{bad}: {err}");
            assert!(err.contains(&format!("{bad:?}")), "{bad}: {err}");
        }
        assert_eq!(agent_named("codex", &[]), Some(AgentId::Codex));
        assert_eq!(agent_named("claude", &[]), Some(AgentId::Claude));
        assert_eq!(agent_named("", &[]), None);
        assert_eq!(agent_named("gemini", &[]), None);
    }

    #[test]
    fn agent_default_accepts_a_registered_acp_name_and_refuses_an_unregistered_one() {
        use crate::agent_backend::AgentId;
        let registered = ["gemini", "goose"];
        assert_eq!(
            parse_agent_default(Some("gemini"), &registered),
            Ok(AgentId::Acp("gemini".into()))
        );
        assert_eq!(
            parse_agent_default(Some(" goose "), &registered),
            Ok(AgentId::Acp("goose".into()))
        );
        assert_eq!(parse_agent_default(Some("codex"), &registered), Ok(AgentId::Codex));
        for bad in ["Gemini", "acp:gemini", "other"] {
            let err = parse_agent_default(Some(bad), &registered).unwrap_err();
            assert!(err.contains("agent.default"), "{bad}: {err}");
            assert!(err.contains("gemini, goose"), "{bad}: {err}");
        }
        assert_eq!(agent_named("gemini", &registered), Some(AgentId::Acp("gemini".into())));
        assert_eq!(agent_named("gemini", &[]), None);
    }

    #[test]
    fn codex_command_absolute_or_bare_name() {
        assert_eq!(parse_codex_command(None), Ok(None));
        assert_eq!(parse_codex_command(Some("  ")), Ok(None));
        assert_eq!(parse_codex_command(Some("codex")), Ok(Some("codex".into())));
        assert_eq!(
            parse_codex_command(Some("/opt/codex/bin/codex")),
            Ok(Some("/opt/codex/bin/codex".into()))
        );
        for bad in ["bin/codex", "./codex", "../codex", "..", "."] {
            let err = parse_codex_command(Some(bad)).unwrap_err();
            assert!(err.contains("agent.codex.command"), "{bad}: {err}");
            assert!(err.contains(&format!("{bad:?}")), "{bad}: {err}");
        }
    }

    /// `EITRI_CODEX` set to anything but an absolute path to a file is a startup failure naming the
    /// variable; unset or empty says nothing, and whether a `codex` is on `PATH` is not asked here.
    #[test]
    fn a_bad_eitri_codex_is_a_startup_failure_naming_it() {
        let files = |p: &Path| p == Path::new("/opt/codex");
        assert_eq!(check_codex_env(None, files), Ok(()));
        assert_eq!(check_codex_env(Some(OsStr::new("")), files), Ok(()));
        assert_eq!(check_codex_env(Some(OsStr::new("/opt/codex")), files), Ok(()));
        for bad in ["codex", "bin/codex", "/opt/missing", "/opt"] {
            let err = check_codex_env(Some(OsStr::new(bad)), files).unwrap_err();
            assert!(err.contains("EITRI_CODEX"), "{bad}: {err}");
            assert!(err.contains(bad), "{bad}: {err}");
        }
    }

    #[test]
    fn it_lives_beside_the_layout_directory() {
        assert_eq!(
            state_dir(Some(OsStr::new("/s")), Some(OsStr::new("/h"))),
            Some(PathBuf::from("/s/eitri/agent"))
        );
        assert_eq!(
            state_dir(None, Some(OsStr::new("/h"))),
            Some(PathBuf::from("/h/.local/state/eitri/agent"))
        );
        assert_eq!(state_dir(Some(OsStr::new("relative")), None), None);
    }

    /// `save_mode` refuses bypass (`bypass_is_never_written_in_any_build`), so this roundtrip
    /// covers Auto, the only mode it writes.
    #[test]
    fn a_saved_mode_is_read_back_and_nothing_else_is_written() {
        let dir = scratch("roundtrip");
        assert_eq!(load_mode(&dir, &root()), LoadedMode::Missing);
        let path = save_mode(&dir, &root(), SessionModeChoice::Auto).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            crate::state_paths::file_name(&root())
        );
        assert_eq!(
            load_mode(&dir, &root()),
            LoadedMode::Remembered(SessionModeChoice::Auto)
        );
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no .tmp left behind: {names:?}");
    }

    /// Refusing to save bypass must work in release builds too: nothing is written, and an existing
    /// `auto` file is left unchanged.
    #[test]
    fn bypass_is_never_written_in_any_build() {
        let dir = scratch("never-bypass");
        let error = save_mode(&dir, &root(), SessionModeChoice::Bypass).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(load_mode(&dir, &root()), LoadedMode::Missing, "nothing written");
        save_mode(&dir, &root(), SessionModeChoice::Auto).unwrap();
        assert!(save_mode(&dir, &root(), SessionModeChoice::Bypass).is_err());
        assert_eq!(
            load_mode(&dir, &root()),
            LoadedMode::Remembered(SessionModeChoice::Auto),
            "the auto on disk is untouched"
        );
    }

    /// An older file remembering bypass loads as auto with an explanation. The original file stays
    /// untouched: no rewrite and no `.unusable` rename.
    #[test]
    fn a_remembered_bypass_starts_in_auto_with_a_note_and_the_file_is_untouched() {
        let dir = scratch("remembered-bypass");
        // Written directly, the way `another_projects_file_or_a_broken_one_is_unusable...` writes a
        // "foreign" file: `save_mode` itself refuses to write `Bypass`.
        let path = dir.join(crate::state_paths::file_name(&root()));
        let raw = format!(
            "{{\"version\":1,\"project_root\":{:?},\"permission_mode\":\"bypass\"}}",
            root().to_string_lossy()
        );
        crate::test_scratch_dir::write_private(&path, &raw).unwrap();
        assert_eq!(
            load_mode(&dir, &root()),
            LoadedMode::Remembered(SessionModeChoice::Bypass),
            "the premise: the file really does say bypass"
        );

        let before = std::fs::read(&path).unwrap();
        let (mode, notes) = startup_mode(Some(&dir), &root());
        assert_eq!(mode, SessionModeChoice::Auto);
        assert_eq!(
            notes,
            vec![
                "[agent] this project remembered bypass; every launch starts in auto since v1 \
                 (R07/S2) -- Shift+Tab switches, and asks first"
                    .to_string()
            ]
        );
        let after = std::fs::read(&path).unwrap();
        assert_eq!(before, after, "the file is left exactly as it was");
        assert!(
            !dir.join(format!("{}.unusable", crate::state_paths::file_name(&root())))
                .exists(),
            "a remembered bypass is not unusable -- nothing is set aside"
        );
    }

    #[test]
    fn another_projects_file_or_a_broken_one_is_unusable_and_set_aside_at_startup() {
        let dir = scratch("unusable");
        crate::test_scratch_dir::write_private(dir.join(crate::state_paths::file_name(&root())), "{ not json").unwrap();
        assert!(matches!(load_mode(&dir, &root()), LoadedMode::Unusable(_)));
        let (mode, notes) = startup_mode(Some(&dir), &root());
        assert_eq!(mode, SessionModeChoice::Auto, "read as nothing: the startup default");
        assert!(notes.iter().any(|n| n.contains("unusable")), "{notes:?}");
        assert!(dir
            .join(format!("{}.unusable", crate::state_paths::file_name(&root())))
            .exists());
        assert_eq!(
            load_mode(&dir, &root()),
            LoadedMode::Missing,
            "set aside, not left in the way"
        );

        let foreign = "{\"version\":1,\"project_root\":\"/home/user/elsewhere\",\"permission_mode\":\"bypass\"}";
        crate::test_scratch_dir::write_private(dir.join(crate::state_paths::file_name(&root())), foreign).unwrap();
        assert!(
            matches!(load_mode(&dir, &root()), LoadedMode::Unusable(why) if why.contains("written for")),
            "a file under this project's name but written for another root is not this project's"
        );
    }

    #[test]
    fn with_no_state_directory_new_tabs_start_in_auto() {
        assert_eq!(startup_mode(None, &root()).0, SessionModeChoice::Auto);
    }

    /// Manual is listed first for `Shift+Tab`'s order, and must not become the startup default by
    /// being first.
    #[test]
    fn manual_first_in_the_offer_does_not_make_it_the_startup_default() {
        assert_eq!(
            crate::agent_backend::CLIENT_IMPLEMENTED_PERMISSION_MODES.first(),
            Some(&"manual")
        );
        assert_eq!(STARTUP_DEFAULT, SessionModeChoice::Auto);
        assert_eq!(startup_mode(None, &root()).0, SessionModeChoice::Auto);
        let dir = scratch("nothing-remembered");
        assert_eq!(startup_mode(Some(&dir), &root()).0, SessionModeChoice::Auto);
    }

    /// A remembered manual is a choice the configured default does not override, and the launch
    /// starts in it.
    #[test]
    fn a_remembered_manual_is_kept() {
        let dir = scratch("remembered-manual");
        save_mode(&dir, &root(), SessionModeChoice::Manual).unwrap();
        assert_eq!(
            load_mode(&dir, &root()),
            LoadedMode::Remembered(SessionModeChoice::Manual)
        );
        assert!(remembers_a_choice(Some(&dir), &root()));
        assert_eq!(
            startup_mode(Some(&dir), &root()),
            (SessionModeChoice::Manual, Vec::new())
        );
    }

    #[test]
    fn the_mode_cycles_through_what_the_client_offers_and_wraps() {
        let offered = crate::agent_backend::CLIENT_IMPLEMENTED_PERMISSION_MODES;
        assert_eq!(SessionModeChoice::Manual.cycled(offered), SessionModeChoice::Auto);
        assert_eq!(SessionModeChoice::Auto.cycled(offered), SessionModeChoice::Bypass);
        assert_eq!(SessionModeChoice::Bypass.cycled(offered), SessionModeChoice::Manual);
        assert_eq!(
            SessionModeChoice::Bypass.cycled(&["auto"]),
            SessionModeChoice::Auto,
            "a mode not offered goes to the first"
        );
        assert_eq!(SessionModeChoice::parse("bypass"), Some(SessionModeChoice::Bypass));
        assert_eq!(SessionModeChoice::parse("verdandi_rules"), None);
        assert_eq!(SessionModeChoice::Auto.as_str(), "auto");
        assert_eq!(SessionModeChoice::parse("manual"), Some(SessionModeChoice::Manual));
        assert_eq!(SessionModeChoice::Manual.as_str(), "manual");
    }

    #[test]
    fn the_default_mode_key_reads_its_three_words_and_nothing_else() {
        assert_eq!(parse_default_mode(None), Ok(None));
        assert_eq!(parse_default_mode(Some("auto")), Ok(Some(SessionModeChoice::Auto)));
        assert_eq!(parse_default_mode(Some("manual")), Ok(Some(SessionModeChoice::Manual)));
        assert_eq!(
            parse_default_mode(Some(" bypass ")),
            Ok(Some(SessionModeChoice::Bypass))
        );
        for bad in ["", "Bypass", "Manual", "default", "yes", "plan", "bypassPermissions"] {
            let err = parse_default_mode(Some(bad)).unwrap_err();
            assert!(
                err.contains("agent.default_mode") && err.contains(&format!("{bad:?}")),
                "{err}"
            );
        }
    }

    #[test]
    fn the_claude_entrypoint_key_reads_two_words_and_refuses_others() {
        use agent::claude_entrypoint::ClaudeEntrypoint;
        assert_eq!(parse_claude_entrypoint(None), Ok(ClaudeEntrypoint::Eitri));
        assert_eq!(parse_claude_entrypoint(Some("eitri")), Ok(ClaudeEntrypoint::Eitri));
        assert_eq!(parse_claude_entrypoint(Some(" sdk ")), Ok(ClaudeEntrypoint::Sdk));
        for bad in ["", "off", "false", "true", "sdk-ts", "cli", "Eitri", "my-name"] {
            let err = parse_claude_entrypoint(Some(bad)).unwrap_err();
            assert!(
                err.contains(CLAUDE_ENTRYPOINT_KEY) && err.contains(&format!("{bad:?}")),
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn the_user_settings_key_reads_switch_spellings_and_refuses_other_values() {
        assert_eq!(parse_user_settings(None), Ok(true));
        assert_eq!(parse_user_settings(Some("true")), Ok(true));
        assert_eq!(parse_user_settings(Some(" false ")), Ok(false));
        for bad in ["", "False", "TRUE", "yes", "0", "1", "nil"] {
            let err = parse_user_settings(Some(bad)).unwrap_err();
            assert!(
                err.contains("agent.user_settings") && err.contains(&format!("{bad:?}")),
                "{err}"
            );
        }
    }

    #[test]
    fn user_settings_and_review_accept_off_and_on() {
        for (value, expected) in [("off", false), ("on", true)] {
            assert_eq!(parse_user_settings(Some(value)), Ok(expected));
            assert_eq!(parse_review_enabled(Some(value)), Ok(expected));
        }
    }

    #[test]
    fn agents_enabled_defaults_to_the_constant_and_parses_a_switch() {
        assert_eq!(parse_agents_enabled(None), Ok(AGENTS_ENABLED_DEFAULT));
        for (value, expected) in [("true", true), ("on", true), ("false", false), (" off ", false)] {
            assert_eq!(parse_agents_enabled(Some(value)), Ok(expected));
        }
        for bad in ["", "yes", "1", "TRUE"] {
            let why = parse_agents_enabled(Some(bad)).unwrap_err();
            assert!(
                why.contains(AGENTS_ENABLED_KEY) && why.contains(&format!("{bad:?}")),
                "{why}"
            );
        }
    }

    #[test]
    fn review_live_defaults_to_the_constant_and_parses_a_switch() {
        assert_eq!(parse_review_live(None), Ok(REVIEW_LIVE_DEFAULT));
        for (value, expected) in [("true", true), ("on", true), ("false", false), (" off ", false)] {
            assert_eq!(parse_review_live(Some(value)), Ok(expected));
        }
        for bad in ["", "yes", "1", "TRUE"] {
            let why = parse_review_live(Some(bad)).unwrap_err();
            assert!(
                why.contains(REVIEW_LIVE_KEY) && why.contains(&format!("{bad:?}")),
                "{why}"
            );
        }
    }

    #[test]
    fn review_enabled_parses_like_user_settings() {
        assert_eq!(parse_review_enabled(None), Ok(true));
        for (text, want) in [("true", true), ("false", false), (" false ", false)] {
            assert_eq!(parse_review_enabled(Some(text)), Ok(want), "{text:?}");
        }
        for bad in ["yes", "1", ""] {
            let err = parse_review_enabled(Some(bad)).unwrap_err();
            assert!(
                err.contains("review.enabled") && err.contains(&format!("{bad:?}")),
                "{err}"
            );
        }
    }

    #[test]
    fn review_hint_defaults_to_off_and_accepts_key_and_switch_spellings() {
        assert_eq!(parse_review_hint(None), Ok(ReviewHintLevel::Off));
        assert_eq!(parse_review_hint(None), Ok(REVIEW_HINT_DEFAULT));
        for (text, want) in [
            ("key", ReviewHintLevel::Key),
            (" key ", ReviewHintLevel::Key),
            ("true", ReviewHintLevel::Full),
            ("on", ReviewHintLevel::Full),
            (" true ", ReviewHintLevel::Full),
            ("false", ReviewHintLevel::Off),
            ("off", ReviewHintLevel::Off),
            (" false ", ReviewHintLevel::Off),
        ] {
            assert_eq!(parse_review_hint(Some(text)), Ok(want), "{text:?}");
        }
        for bad in ["yes", "1", "", "full", "Key", " yes "] {
            let err = parse_review_hint(Some(bad)).unwrap_err();
            assert_eq!(
                err,
                format!("eitri.config.set(\"review.hint\", {bad:?}): must be true, false or \"key\"")
            );
        }
    }

    /// The configured default yields to a mode Shift+Tab remembered, and only to that.
    #[test]
    fn only_an_auto_the_user_left_bypass_for_counts_as_a_remembered_choice() {
        let dir = scratch("remembers");
        assert!(!remembers_a_choice(None, &root()));
        assert!(!remembers_a_choice(Some(&dir), &root()), "nothing written yet");
        save_mode(&dir, &root(), SessionModeChoice::Auto).unwrap();
        assert!(remembers_a_choice(Some(&dir), &root()));

        let path = dir.join(crate::state_paths::file_name(&root()));
        let raw = format!(
            "{{\"version\":1,\"project_root\":{:?},\"permission_mode\":\"bypass\"}}",
            root().to_string_lossy()
        );
        crate::test_scratch_dir::write_private(&path, raw).unwrap();
        assert!(
            !remembers_a_choice(Some(&dir), &root()),
            "a pre-v1 bypass is not a choice"
        );
        crate::test_scratch_dir::write_private(&path, "{ not json").unwrap();
        assert!(!remembers_a_choice(Some(&dir), &root()));
        assert!(path.exists(), "asking never moves the file");
    }
}

/// Drawing closed Mermaid fences in replies; hosts without a renderer still show source.
pub const DIAGRAMS_KEY: &str = "agent.diagrams";
pub fn parse_diagrams(value: Option<&str>) -> Result<bool, String> {
    match value.map(str::trim) {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(_) => Err(format!("{DIAGRAMS_KEY}: must be \"on\" or \"off\"")),
    }
}
