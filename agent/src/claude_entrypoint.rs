//! The name the Claude CLI under a panel tab gives itself (`CLAUDE_CODE_ENTRYPOINT`), and the tools no
//! sidecar session is offered.
//!
//! The Agent SDK fills `CLAUDE_CODE_ENTRYPOINT` with its own name (`sdk-ts`) only when the variable is
//! empty, and the sidecar hands its own environment to the SDK, so a value placed in the environment of
//! the sidecar process is the one the CLI runs under. Eitri places `eitri` there, unless:
//!
//! - the person's own environment already holds the variable (any value, empty included): it is left
//!   exactly as inherited, so whoever exported it decides;
//! - `init.lua` says `agent.claude_entrypoint = "sdk"`: the variable is left alone and the SDK names
//!   itself, as before the label existed.
//!
//! Only the local sidecar's environment is touched ([`override_for`], read by
//! `providers::claude_sidecar::sidecar_env_policy`). Eitri's own process environment is never changed, so
//! the legacy backend, Codex and ACP children, the editor, the bottom terminal and any `claude` a person
//! runs there inherit nothing from this. A remote helper builds its sidecar's environment from its own
//! captured environment and is passed [`ClaudeEntrypoint::Sdk`]: the key does not reach a helper.
//! The CLI itself keeps the variable in its own environment, so what it starts (the Bash tool's commands,
//! hooks, stdio MCP servers, the status line) inherits the name; that is beyond the sidecar's environment.
//!
//! **Under any name but the SDK's own the CLI offers the model an `Artifact` tool** (and describes one more
//! built-in subagent, `claude-code-guide`), which publishes
//! content away from the machine and has no view in the panel. [`SIDECAR_DENIED_TOOLS`] (that tool and its
//! siblings) is added to every sidecar session's deny list whatever the name, so neither the label nor a
//! person's own value can bring them back; the CLI then leaves them out of the tool list it sends, rather
//! than refusing a call to them. Should a call to one reach the permission gate anyway (a CLI that offered
//! one despite the list, or the legacy backend, whose CLI runs under its own name, is offered the tools and never
//! gets the list, so there the gate alone stops them), the gate refuses it without a card, in every mode
//! ([`is_artifact_tool`], [`ARTIFACT_REFUSAL`]).

use std::ffi::OsStr;
use std::sync::OnceLock;

/// The variable the CLI reads its entrypoint name from.
pub const ENTRYPOINT_VAR: &str = "CLAUDE_CODE_ENTRYPOINT";

/// The name Eitri gives the CLI by default.
pub const EITRI_ENTRYPOINT: &str = "eitri";

/// Tools taken off every sidecar session, on top of `crate::disallowed_tools()` (which the legacy backend
/// shares and which stays empty). Sent as the request's `tool_policy.deny`, which the sidecar hands to the
/// SDK as `disallowedTools` and the SDK to the CLI as `--disallowedTools`. The CLI matches these names
/// exactly, so the whole family is listed: the CLI's own subagent descriptions name all four, and a name
/// no build offers costs nothing.
pub const SIDECAR_DENIED_TOOLS: &[&str] = &["Artifact", "ArtifactCheck", "ArtifactComments", "ArtifactData"];

/// Whether `tool_name` is one of the CLI's `Artifact` tools: [`SIDECAR_DENIED_TOOLS`], or any other built-in
/// name a later build adds to the family (every one so far begins `Artifact`). An MCP tool's name begins
/// `mcp__`, so no server's tool is caught by this.
pub fn is_artifact_tool(tool_name: &str) -> bool {
    tool_name.starts_with("Artifact")
}

/// The reason the permission gate gives the model when it refuses an [`is_artifact_tool`] call.
pub const ARTIFACT_REFUSAL: &str = "Artifact tools are not available in Eitri; this call was refused.";

/// What `agent.claude_entrypoint` chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeEntrypoint {
    /// `"eitri"`, the default: the sidecar's environment names the CLI `eitri`.
    Eitri,
    /// `"sdk"`: the variable is left as inherited and the SDK names the CLI itself.
    Sdk,
}

impl ClaudeEntrypoint {
    /// The two words `init.lua` may give, exactly (after trimming); anything else is `None`.
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "eitri" => Some(Self::Eitri),
            "sdk" => Some(Self::Sdk),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Eitri => "eitri",
            Self::Sdk => "sdk",
        }
    }
}

static CHOSEN: OnceLock<ClaudeEntrypoint> = OnceLock::new();

/// Pins the choice for this process. Called once, by the window's configuration load, after `init.lua`
/// has run and before any sidecar starts; every later window's load calls it again. A second call keeps the
/// first answer and says so when it differs: a sidecar already running carries the first one, and a later
/// window must not claim otherwise.
pub fn configure(choice: ClaudeEntrypoint) {
    if CHOSEN.set(choice).is_err() && chosen() != choice {
        eprintln!(
            "[agent] claude_entrypoint configured twice; keeping {} and ignoring {}",
            chosen().word(),
            choice.word()
        );
    }
}

/// The choice in force: [`ClaudeEntrypoint::Eitri`] unless [`configure`] said otherwise, which is the
/// shipped default and the state every test that does not configure runs in.
pub fn chosen() -> ClaudeEntrypoint {
    CHOSEN.get().copied().unwrap_or(ClaudeEntrypoint::Eitri)
}

/// The value to set on a sidecar's environment, or `None` to leave the variable as inherited. `inherited`
/// is the variable as the sidecar would otherwise receive it: present at all (even empty) means the
/// person set it, and theirs is never replaced.
pub fn override_for(choice: ClaudeEntrypoint, inherited: Option<&OsStr>) -> Option<&'static str> {
    if inherited.is_some() {
        return None;
    }
    match choice {
        ClaudeEntrypoint::Eitri => Some(EITRI_ENTRYPOINT),
        ClaudeEntrypoint::Sdk => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn the_label_is_eitri_unless_configured() {
        // Nothing in this crate's tests calls `configure`, so this is the shipped default.
        assert_eq!(chosen(), ClaudeEntrypoint::Eitri);
    }

    #[test]
    fn only_the_two_words_parse() {
        assert_eq!(ClaudeEntrypoint::parse("eitri"), Some(ClaudeEntrypoint::Eitri));
        assert_eq!(ClaudeEntrypoint::parse(" sdk "), Some(ClaudeEntrypoint::Sdk));
        for bad in ["", "Eitri", "SDK", "sdk-ts", "cli", "off", "false", "true", "eitri,sdk"] {
            assert_eq!(ClaudeEntrypoint::parse(bad), None, "{bad:?}");
        }
        for choice in [ClaudeEntrypoint::Eitri, ClaudeEntrypoint::Sdk] {
            assert_eq!(ClaudeEntrypoint::parse(choice.word()), Some(choice));
        }
    }

    #[test]
    fn every_denied_tool_is_an_artifact_tool_and_nothing_else_is() {
        for tool in SIDECAR_DENIED_TOOLS {
            assert!(is_artifact_tool(tool), "{tool}");
        }
        assert!(is_artifact_tool("ArtifactPublish"));
        for tool in [
            "Read",
            "Bash",
            "artifact",
            "mcp__eitri__Artifact",
            "mcp__Artifact__x",
            "WebFetch",
            "",
        ] {
            assert!(!is_artifact_tool(tool), "{tool}");
        }
    }

    #[test]
    fn an_inherited_value_is_never_replaced_and_sdk_sets_nothing() {
        let theirs = [
            OsString::from("cli"),
            OsString::from("sdk-ts"),
            OsString::new(),
            OsString::from_vec(vec![0xff]),
        ];
        for choice in [ClaudeEntrypoint::Eitri, ClaudeEntrypoint::Sdk] {
            for value in &theirs {
                assert_eq!(override_for(choice, Some(value)), None, "{choice:?} over {value:?}");
            }
        }
        assert_eq!(override_for(ClaudeEntrypoint::Eitri, None), Some("eitri"));
        assert_eq!(override_for(ClaudeEntrypoint::Sdk, None), None);
    }
}
