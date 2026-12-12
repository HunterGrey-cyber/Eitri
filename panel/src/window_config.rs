//! Every `init.lua` key a window reads at startup, in one place.
//!
//! `build_ui` used to read these inline. They are a unit of their own so a window that is not the
//! full editor-plus-agent one reads exactly the same keys. A value that is not one is the key's default and a line
//! in the kernel's startup problems, said in the window (`startup_config`); the one setting with no fallback is
//! `agent.account`, whose refusal still stops the start.

use std::rc::Rc;

use crate::agent_panel::{AgentPanelHandle, ReviewConfig};
use eitri_core::lua::kernel::Kernel;

pub use crate::startup_config::settle;

/// A Lua panel as `load` needs to know it: the id `module.<id>` may name, and the key its owner
/// gave it. A host with no Lua panels passes none. (`shell` keeps the panels themselves, which hold
/// widgets, in its own registry and maps each entry to one of these.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaPanelMeta {
    pub id: String,
    pub key: Option<String>,
}

/// What `init.lua` decided for this window.
pub struct WindowConfig {
    /// `agent.font_size`, or the shipped default when it is unset.
    pub panel_font_size: f32,
    /// `agent.font_size` is unset: the panel's text follows the editor's own size (`guifont`) instead of
    /// `panel_font_size`, so the two panes are one size by default. A window with no editor of its own
    /// (a companion window) has nothing to follow and keeps `panel_font_size`.
    pub panel_font_follows_editor: bool,
    pub typing_cadence: Option<u32>,
    pub history_turns: usize,
    pub restore_policy: eitri_core::tab_restore::RestorePolicy,
    pub default_mode: Option<eitri_core::agent_bridge::SessionModeChoice>,
    /// `agent.default`: the agent a new tab runs. Claude when unset.
    pub default_agent: eitri_core::agent_backend::AgentId,
    /// `agent.codex.command`: the `codex` to run (an absolute path or a bare name), if `init.lua` named one.
    pub codex_command: Option<String>,
    /// The ACP agents `eitri.agent.register` accepted, in the order `init.lua` registered them.
    pub acp_agents: Vec<eitri_core::lua::agent::AgentRegistration>,
    pub on_permission: eitri_core::attention::ChatOnPermission,
    pub keymap: Rc<eitri_core::keymap::Keymap>,
    /// The automatic prefix-key moves this window applied, if the startup probe had answered in time.
    pub alt_mod: Option<eitri_core::keymap::alt_mod::Applied>,
    pub tmux_import: Option<eitri_core::keymap::TmuxImport>,
    pub tmux_skipped: Vec<eitri_core::keymap::tmux::notice::ImportHelpRow>,
    /// `keymap.which_key_delay`: how long the prefix waits for a key before the hint panel shows; `None` (the
    /// default) never shows it.
    pub which_key_delay: Option<std::time::Duration>,
    /// Which window manager the companion window asks to move focus (`companion.wm`). Read by every
    /// window so a bad value fails the same way everywhere; only the companion window uses it.
    pub companion_wm: eitri_core::compositor::WmChoice,
    /// `window.tiling`: whether chats and pages open as windows of the compositor.
    pub tiling: eitri_core::compositor::mode::TilingChoice,
    /// Whether turn review runs, shows a finished-turn hint, and draws completed edits live.
    pub review: ReviewConfig,
    /// `agent.editor.follow`: following for new tabs, off by default.
    pub editor_follow: bool,
    /// `agent.diagrams`: draw closed Mermaid fences in replies.
    pub diagrams: bool,
    /// `agent.thinking`: how the agent panel shows the agent's thinking.
    pub thinking_display: eitri_core::agent_prefs::ThinkingDisplay,
    /// `agent.editor.tools` and `agent.editor.tool.<name>`: which editor tools a session is given.
    pub editor_tools: eitri_core::editor_tools::switches::Switches,
    /// `keymap.nvim_prefix`: the left-hand side of the group of Normal-mode keys in the embedded nvim that run the
    /// prefix table's window and layout actions, or `None` (the default) for no group.
    pub nvim_prefix: Option<String>,
}

/// How big the agent panel's text is. One number: every other size in `index.css` is a ratio of
/// it, so this rescales the panel coherently instead of moving one label. It is NOT taken from
/// nvim's `guifont` height, which is the editor's size for a MONOSPACE face while the panel is
/// mostly proportional prose -- following it 1:1 would make the two panes disagree by however
/// much the two faces disagree at the same nominal size. Unset changes nothing.
///
/// Out of range is a startup failure naming the key, the same discipline as `agent.account`:
/// silently clamping a number someone typed is how a knob gets reported as broken. `Err` is the
/// text after "eitri: ".
pub fn parse_panel_font_size(raw: Option<&str>) -> Result<f32, String> {
    match raw {
        None => Ok(eitri_core::theme::DEFAULT_PANEL_FONT_SIZE_PX),
        Some(raw) => match raw.trim().parse::<f32>() {
            Ok(px) if eitri_core::theme::PANEL_FONT_SIZE_RANGE_PX.contains(&px) => {
                eprintln!("[panel] font size {px}px (init.lua's agent.font_size)");
                Ok(px)
            }
            Ok(px) => Err(format!(
                "eitri.config.set(\"agent.font_size\", {raw:?}): {px} is outside {:?}",
                eitri_core::theme::PANEL_FONT_SIZE_RANGE_PX
            )),
            Err(e) => Err(format!(
                "eitri.config.set(\"agent.font_size\", {raw:?}): not a number ({e})"
            )),
        },
    }
}

/// `companion.wm`: `"auto"` (the default), `"hyprland"`, `"sway"`, `"niri"`, `"gnome"` or `"none"`; anything
/// else is a startup failure naming the key, like `agent.font_size`. `Err` is the text after
/// "eitri: ".
pub fn parse_companion_wm(raw: Option<&str>) -> Result<eitri_core::compositor::WmChoice, String> {
    eitri_core::compositor::parse_config(raw)
}

/// `window.tiling`: `"auto"` (the default), `"eitri"` or `"compositor"`; anything else is a startup failure naming
/// the key. `Err` is the text after "eitri: ".
pub fn parse_tiling(raw: Option<&str>) -> Result<eitri_core::compositor::mode::TilingChoice, String> {
    eitri_core::compositor::mode::parse_tiling(raw)
}

/// `compositor` mode needs a Wayland compositor: on macOS it is refused, naming the key.
pub(crate) fn refuse_compositor_on_mac(
    choice: eitri_core::compositor::mode::TilingChoice,
    mac: bool,
) -> Result<(), String> {
    if mac && choice == eitri_core::compositor::mode::TilingChoice::Compositor {
        return Err(format!(
            "{} = \"compositor\" is not available on macOS",
            eitri_core::compositor::mode::TILING_KEY
        ));
    }
    Ok(())
}

/// The account this window spends, from `VERDANDI_CLAUDE_ACCOUNT` or else `init.lua`'s
/// `agent.account`, with the rest of the environment (`HOME`, `VERDANDI_CLAUDE_CONFIG_DIR`) read
/// through `env`. `Err` is the text after "eitri: " and names the source of the bad name.
pub fn resolve_account(
    config: &eitri_core::lua::config::ConfigStore,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<(agent::account::ClaudeAccount, agent::account::AccountSource)>, String> {
    let from_env = env("VERDANDI_CLAUDE_ACCOUNT");
    agent::account::resolve_for_from(from_env.as_deref(), config.get("agent.account"), env)
        .map_err(|err| format!("the configured claude account is unusable: {err}"))
}

/// What `init.lua` registered that the tmux import must leave alone: each Lua panel's key and each
/// Lua command's keybinding.
fn lua_claims(kernel: &Kernel, panels: &[LuaPanelMeta]) -> eitri_core::keymap::LuaClaims {
    eitri_core::keymap::LuaClaims {
        panel_keys: panels
            .iter()
            .filter_map(|p| p.key.clone().map(|key| (p.id.clone(), key)))
            .collect(),
        command_keybindings: kernel
            .commands
            .borrow()
            .iter()
            .filter_map(|(id, entry)| entry.keybinding.clone().map(|k| (id.clone(), k)))
            .collect(),
    }
}

/// Reads every `init.lua` key a window needs, in today's order, logging what it logs today, and
/// applies the two process-wide ones (`agent.user_settings`, `agent.account`). `Err` is the text
/// after "eitri: ".
///
/// The account is read here, once: this is the first point where `init.lua` has run, and still
/// before anything reads a transcript or starts a sidecar (the panel computes its greeting from a
/// WebView `ready` signal, i.e. after the main loop starts). Two sources, and the environment wins:
/// `eitri --account <name>` (and this host's own `VERDANDI_CLAUDE_ACCOUNT`, exported for Verdandi
/// and inherited by every `eitri` started from a terminal) arrives as that variable, and
/// `init.lua`'s `eitri.config.set("agent.account", "<name>")` is the per-machine default underneath
/// it -- which is what pins the account for a launch from the app menu, where no shell
/// configuration has run. Nothing set anywhere is the shipped default and changes nothing. A name
/// that is malformed or points at no directory is a hard startup failure naming the source -- never
/// a silent fallback to "whichever shell launched this window", which is the accident that made a
/// resumed session open empty on 2026-09-21 (see `agent::account`).
pub fn load(kernel: &Kernel, panels: &[LuaPanelMeta]) -> Result<WindowConfig, String> {
    settle(kernel);
    read(kernel, panels)
}

/// Loads a full window with the probe's answer as it stands. Other hosts use [`load`] without automatic moves.
pub fn load_with_alt_mod(
    kernel: &Kernel,
    panels: &[LuaPanelMeta],
    probe_now: impl FnOnce() -> Option<eitri_core::keymap::alt_mod::Answer>,
) -> Result<WindowConfig, String> {
    settle(kernel);
    read_with_alt_mod(kernel, panels, probe_now)
}

/// [`load`] without the settling: the first setting that is not one is the `Err`.
fn read(kernel: &Kernel, panels: &[LuaPanelMeta]) -> Result<WindowConfig, String> {
    read_with_alt_mod(kernel, panels, || None)
}

fn read_with_alt_mod(
    kernel: &Kernel,
    panels: &[LuaPanelMeta],
    probe_now: impl FnOnce() -> Option<eitri_core::keymap::alt_mod::Answer>,
) -> Result<WindowConfig, String> {
    let panel_font_size = parse_panel_font_size(kernel.config.borrow().get("agent.font_size"))?;
    let panel_font_follows_editor = kernel.config.borrow().get("agent.font_size").is_none();

    // How often the agent panel's stream reaches its page while the user types in the editor
    // (an even cadence, not a hold; `eitri_core::panel_cadence`). Unset is `DEFAULT_CADENCE_HZ` (5)
    // a second; `"off"` is today's full rate; anything else is a startup failure naming the key,
    // like `agent.font_size` above.
    let typing_cadence =
        eitri_core::panel_cadence::parse_config(kernel.config.borrow().get(eitri_core::panel_cadence::CADENCE_KEY))?;
    match typing_cadence {
        Some(hz) => eprintln!("[panel] stream cadence while typing in the editor: {hz}/s"),
        None => eprintln!("[panel] stream cadence while typing in the editor: off (full rate)"),
    }

    // Whether the launch offers the last window's tabs back (`agent.restore`: "offer", the default,
    // "auto" or "off"), and the mode new tabs start in (`agent.default_mode`: "manual", "auto" or
    // "bypass"; unset is auto).
    // Anything else is a startup failure naming the key, like `agent.font_size` above. Naming bypass
    // here is the one way a window starts in bypass without asking, because the answer is in a file
    // the user wrote.
    let restore_policy = eitri_core::tab_restore::RestorePolicy::parse(
        kernel.config.borrow().get(eitri_core::tab_restore::RESTORE_KEY),
    )?;
    // What new tabs start in is logged by `set_default_mode`, which knows whether a remembered
    // choice for this project beats this key.
    let default_mode = eitri_core::agent_prefs::parse_default_mode(
        kernel.config.borrow().get(eitri_core::agent_prefs::DEFAULT_MODE_KEY),
    )?;

    // The agent a new tab runs (`agent.default`: "claude", the default, "codex" or a name
    // `eitri.agent.register` accepted) and where the `codex` binary is (`agent.codex.command`, beaten by
    // `EITRI_CODEX`). A bad value of any of them is a startup failure naming it, like the keys above; a
    // `codex` that is not installed fails a Codex tab's start, never the window. The registrations are
    // read here, after the whole of `init.lua` ran, so the order of the two lines in it does not matter.
    let acp_agents = kernel.agents.borrow().agents().to_vec();
    let registered: Vec<&str> = acp_agents.iter().map(|a| a.name.as_str()).collect();
    let default_agent = eitri_core::agent_prefs::parse_agent_default(
        kernel.config.borrow().get(eitri_core::agent_prefs::AGENT_DEFAULT_KEY),
        &registered,
    )?;
    for registration in &acp_agents {
        eprintln!(
            "[agent] {} registered ({}; reads {})",
            registration.name,
            registration.command.first().map_or("", String::as_str),
            registration.project_files.join(", ")
        );
    }
    if default_agent != eitri_core::agent_backend::AgentId::Claude {
        eprintln!(
            "[agent] new tabs run {} (init.lua's agent.default)",
            default_agent.record_name()
        );
    }
    let codex_command = eitri_core::agent_prefs::parse_codex_command(
        kernel.config.borrow().get(eitri_core::agent_prefs::CODEX_COMMAND_KEY),
    )?;
    // `EITRI_CODEX` beats the key: a value the user exported that names no file fails the window
    // now, naming the variable, rather than every Codex tab later.
    eitri_core::agent_prefs::check_codex_env(
        std::env::var_os(agent::providers::codex::locate::CODEX_ENV).as_deref(),
        |p| p.is_file(),
    )?;

    // Whether sessions load the user's own Claude Code configuration (`agent.user_settings`: true,
    // the default, or false), pinned for the whole process before any session starts; the panel's
    // `prefix i` note and both backends read the one answer. Anything else is a startup failure
    // naming the key, like `agent.font_size` above.
    let user_settings = eitri_core::agent_prefs::parse_user_settings(
        kernel.config.borrow().get(eitri_core::agent_prefs::USER_SETTINGS_KEY),
    )?;
    agent::setting_sources::configure(user_settings);
    // The name the Claude CLI under a tab runs under (`agent.claude_entrypoint`: "eitri", the default, or
    // "sdk"), pinned before any sidecar starts. Only the local sidecar's environment carries it.
    let claude_entrypoint = eitri_core::agent_prefs::parse_claude_entrypoint(
        kernel
            .config
            .borrow()
            .get(eitri_core::agent_prefs::CLAUDE_ENTRYPOINT_KEY),
    )?;
    agent::claude_entrypoint::configure(claude_entrypoint);
    // A value already in Eitri's environment wins over the key (`agent::claude_entrypoint::override_for`), so the line
    // says which of the two decides.
    if std::env::var_os(agent::claude_entrypoint::ENTRYPOINT_VAR).is_some() {
        eprintln!(
            "[agent] the Claude CLI keeps the CLAUDE_CODE_ENTRYPOINT in Eitri's environment; agent.claude_entrypoint \
             does not apply"
        );
    } else if claude_entrypoint == agent::claude_entrypoint::ClaudeEntrypoint::Sdk {
        eprintln!(
            "[agent] the Claude CLI keeps the SDK's own entrypoint name (init.lua's agent.claude_entrypoint = \"sdk\")"
        );
    }
    let history_turns = eitri_core::agent_prefs::parse_history_turns(
        kernel.config.borrow().get(eitri_core::agent_prefs::HISTORY_TURNS_KEY),
    )?;
    agent::configure_history_turns(history_turns);
    let history_turns = agent::history_turns();
    if !user_settings {
        eprintln!("[agent] sessions do not load the user's own settings (init.lua's agent.user_settings = false)");
    }

    // What a card for a hidden chat does (the tray's chip and a toast, or with `reveal` the chat
    // itself). Anything but `badge`/`reveal` is a startup failure naming the key, like
    // `agent.font_size` above.
    let on_permission = eitri_core::attention::ChatOnPermission::parse(
        kernel.config.borrow().get(eitri_core::attention::ChatOnPermission::KEY),
    )?;

    // The one setting with no default to fall back on: a value for it that could not be stored must not leave the
    // window on whichever account the launching shell had.
    if let Some(why) = kernel.config.borrow().refusal_for("agent.account") {
        return Err(format!("the configured claude account is unusable: {why}"));
    }
    if let Some((account, source)) = resolve_account(&kernel.config.borrow(), |key| std::env::var(key).ok())? {
        eprintln!(
            "[account] claude account '{}' from {source} -> {}",
            account.name(),
            account.config_dir().display()
        );
        agent::account::configure(account);
    }

    // The keymap: stock tmux's defaults, prefix `Ctrl+b`, then the user's own
    // tmux config read from tmux's files (unless `keymap.from_tmux` is "off"), then `init.lua`'s
    // `eitri.keymap` calls. The tmux import never stops the window from opening: what it cannot
    // take is listed in the `?` overlay. An `init.lua` call that cannot be applied (a bad key, an unknown action
    // or option, a collision with a key Eitri keeps) is left out and said; a `set` on a default key takes it.
    // The import yields to what `init.lua` registered, so a config that started before it still starts.
    let lua_panel_ids: Vec<String> = panels.iter().map(|p| p.id.clone()).collect();
    let lua_claims = lua_claims(kernel, panels);
    let from_tmux = kernel
        .config
        .borrow()
        .get(eitri_core::keymap::tmux::SETTING)
        .map(str::to_owned);
    let home_dir = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let mut settled = eitri_core::keymap::Keymap::for_startup_settled(
        kernel.keymap.borrow().ops(),
        kernel.keymap.borrow().origins(),
        &lua_panel_ids,
        from_tmux.as_deref(),
        eitri_core::keymap::tmux::TmuxEnv::from_process,
        &lua_claims,
    );
    for problem in settled.problems {
        kernel.report_problem(problem);
    }
    let alt_mod = eitri_core::keymap::alt_mod::apply(&mut settled.keymap, probe_now(), kernel.keymap.borrow().ops());
    let (keymap, tmux_import) = (Rc::new(settled.keymap), settled.import);
    eprintln!(
        "{}",
        eitri_core::keymap::tmux::notice::log_line(tmux_import.as_ref(), home_dir.as_deref())
    );
    let tmux_skipped: Vec<eitri_core::keymap::tmux::notice::ImportHelpRow> = tmux_import
        .as_ref()
        .map(|import| eitri_core::keymap::tmux::notice::skipped_rows(import, home_dir.as_deref()))
        .unwrap_or_default();
    // Collision rule 4: a Lua command's accelerator that is the prefix or a root chord would never fire.
    for (id, entry) in kernel.commands.borrow().iter() {
        if let Some(keybinding) = &entry.keybinding {
            if let Err(err) = eitri_core::keymap::check_command_keybinding(id, keybinding, &keymap) {
                kernel.report_problem(format!("{err}; the command is registered and the key does nothing"));
            }
        }
    }
    println!(
        "[keymap] prefix {} ({} bindings)",
        keymap.prefix(),
        keymap.bindings().len()
    );

    // The hint panel's delay (`keymap.which_key_delay`): a whole number of milliseconds from 0 to 5000, or
    // `false`/`"off"`; anything else is a startup failure naming the key, like the keys around it.
    let which_key_delay = eitri_core::keymap::hints::parse_which_key_delay(
        kernel
            .config
            .borrow()
            .get(eitri_core::keymap::hints::WHICH_KEY_DELAY_KEY),
    )?;

    let companion_wm = parse_companion_wm(kernel.config.borrow().get(eitri_core::compositor::CONFIG_KEY))?;

    let editor_follow = eitri_core::agent_prefs::parse_editor_follow(
        kernel.config.borrow().get(eitri_core::agent_prefs::EDITOR_FOLLOW_KEY),
    )?;

    // How chats and pages open (`window.tiling`: "auto", the default, "eitri" or "compositor"). Anything else is a
    // startup failure naming the key, like `companion.wm`; macOS has no compositor mode to ask for.
    let tiling = parse_tiling(kernel.config.borrow().get(eitri_core::compositor::mode::TILING_KEY))?;
    refuse_compositor_on_mac(tiling, cfg!(target_os = "macos"))?;

    // Whether turn review runs (`review.enabled`, default true) and how it offers its key
    // (`review.hint`, default "key"). True adds counts and the running change line; false hides both.
    // An invalid value is a startup failure naming the key.
    let mut review = ReviewConfig {
        enabled: eitri_core::agent_prefs::parse_review_enabled(
            kernel.config.borrow().get(eitri_core::agent_prefs::REVIEW_ENABLED_KEY),
        )?,
        hint: eitri_core::agent_prefs::parse_review_hint(
            kernel.config.borrow().get(eitri_core::agent_prefs::REVIEW_HINT_KEY),
        )?,
        live: eitri_core::agent_prefs::parse_review_live(
            kernel.config.borrow().get(eitri_core::agent_prefs::REVIEW_LIVE_KEY),
        )?,
    };
    review.live &= review.enabled;

    // How the panel shows the agent's thinking (`agent.thinking`: "collapsed", the default, "preview",
    // "expanded" or "hidden"). Anything else is a startup failure naming the key, like the keys above.
    let diagrams =
        eitri_core::agent_prefs::parse_diagrams(kernel.config.borrow().get(eitri_core::agent_prefs::DIAGRAMS_KEY))?;
    let thinking_display = eitri_core::agent_prefs::parse_thinking_display(
        kernel.config.borrow().get(eitri_core::agent_prefs::THINKING_KEY),
    )?;
    if thinking_display != eitri_core::agent_prefs::ThinkingDisplay::Collapsed {
        eprintln!(
            "[panel] thinking shown {} (init.lua's agent.thinking)",
            thinking_display.as_str()
        );
    }

    // Which editor tools a session is given (`agent.editor.tools`, and `agent.editor.tool.<name>` for each). A value
    // that is not on or off, or a name no tool has, is a startup failure naming the key, like the keys above.
    let editor_tools = {
        use eitri_core::editor_tools::switches::{Switches, TOOLS_KEY, TOOL_KEY_PREFIX};
        let config = kernel.config.borrow();
        Switches::parse(config.get(TOOLS_KEY), &config.keys_under(TOOL_KEY_PREFIX))?
    };

    // The group of keys in the embedded nvim (`keymap.nvim_prefix`): off unless `init.lua` names a left-hand side.
    // Anything that cannot be one is a startup failure naming the key, like the keys above.
    let nvim_prefix = eitri_core::nvim_verbs::leader::parse_nvim_prefix(
        kernel
            .config
            .borrow()
            .get(eitri_core::nvim_verbs::leader::NVIM_PREFIX_KEY),
    )?;

    Ok(WindowConfig {
        panel_font_size,
        panel_font_follows_editor,
        typing_cadence,
        history_turns,
        restore_policy,
        default_mode,
        default_agent,
        codex_command,
        acp_agents,
        on_permission,
        keymap,
        alt_mod,
        tmux_import,
        tmux_skipped,
        which_key_delay,
        companion_wm,
        tiling,
        review,
        editor_follow,
        diagrams,
        thinking_display,
        editor_tools,
        nvim_prefix,
    })
}

impl WindowConfig {
    /// The settings that live on the panel itself: the typing cadence, the restore policy, the
    /// default mode and agent for new tabs, the registered agents, the `codex` command, the turn review
    /// switches and how thinking is shown.
    pub fn apply_to_panel(&self, panel: &AgentPanelHandle) {
        panel.set_typing_cadence(self.typing_cadence);
        panel.set_restore_policy(self.restore_policy);
        panel.set_default_mode(self.default_mode);
        panel.set_acp_agents(self.acp_agents.clone());
        panel.set_default_agent(self.default_agent.clone());
        panel.set_codex_command(self.codex_command.clone());
        panel.set_review(ReviewConfig {
            enabled: self.review.enabled,
            hint: self.review.hint,
            live: self.review.live,
        });
        panel.set_editor_follow(self.editor_follow);
        panel.set_diagrams_enabled(self.diagrams);
        panel.set_thinking_display(self.thinking_display);
        panel.set_editor_tools(self.editor_tools.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_window_reports_the_process_history_budget_in_force() {
        load_from("", &[]).unwrap();
        let kept = agent::history_turns();
        let requested = if kept == 10 { 20 } else { 10 };
        let config = load_from(&format!("eitri.config.set('agent.history_turns', {requested})"), &[]).unwrap();
        assert_eq!(config.history_turns, kept);
    }

    #[test]
    fn every_bad_value_keeps_its_startup_failure_text() {
        assert_eq!(
            parse_panel_font_size(Some("99")).unwrap_err(),
            "eitri.config.set(\"agent.font_size\", \"99\"): 99 is outside 9.0..=32.0"
        );
        let err = parse_panel_font_size(Some("x")).unwrap_err();
        assert!(
            err.starts_with("eitri.config.set(\"agent.font_size\", \"x\"): not a number ("),
            "{err}"
        );
    }

    /// `init.lua`'s review keys run through the real Lua engine: a boolean is read, a table is a
    /// startup failure naming the key.
    #[test]
    fn window_config_reads_both_review_keys() {
        use eitri_core::agent_prefs::ReviewHintLevel::{Full, Key, Off};
        let scratch = std::env::temp_dir().join(format!("eitri-review-keys-{}", uuid::Uuid::new_v4()));
        let config_dir = scratch.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let run = |lines: &str| {
            std::fs::write(config_dir.join("init.lua"), lines).unwrap();
            let engine = Kernel::new(config_dir.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
            engine.run_and_check_init_file(&config_dir.join("init.lua"))?;
            let config = engine.config.borrow();
            Ok::<_, String>((
                eitri_core::agent_prefs::parse_review_enabled(config.get(eitri_core::agent_prefs::REVIEW_ENABLED_KEY))?,
                eitri_core::agent_prefs::parse_review_hint(config.get(eitri_core::agent_prefs::REVIEW_HINT_KEY))?,
            ))
        };
        assert_eq!(run("-- nothing set\n"), Ok((true, Off)));
        assert_eq!(run("eitri.config.set(\"review.hint\", true)\n"), Ok((true, Full)));
        assert_eq!(run("eitri.config.set(\"review.enabled\", false)\n"), Ok((false, Off)));
        assert_eq!(run("eitri.config.set(\"review.hint\", \"key\")\n"), Ok((true, Key)));
        assert!(run("eitri.config.set(\"review.hint\", {})\n").is_err());
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    /// The two agent keys run through the real Lua engine: a good value is read, a bad one is a
    /// startup failure naming its key.
    #[test]
    fn window_config_reads_the_agent_keys() {
        use eitri_core::agent_backend::AgentId;
        let ok = load_from("", &[]).unwrap();
        assert_eq!(ok.default_agent, AgentId::Claude);
        assert_eq!(ok.codex_command, None);
        let set = load_from(
            "eitri.config.set(\"agent.default\", \"codex\")\neitri.config.set(\"agent.codex.command\", \"/opt/codex\")\n",
            &[],
        )
        .unwrap();
        assert_eq!(set.default_agent, AgentId::Codex);
        assert_eq!(set.codex_command.as_deref(), Some("/opt/codex"));
        let err = load_from("eitri.config.set(\"agent.default\", \"gemini\")\n", &[])
            .err()
            .unwrap();
        assert!(err.contains("agent.default"), "{err}");
        let err = load_from("eitri.config.set(\"agent.codex.command\", \"bin/codex\")\n", &[])
            .err()
            .unwrap();
        assert!(err.contains("agent.codex.command"), "{err}");
    }

    /// `agent.default` names a registered agent: accepted whether the registration comes before or after
    /// the `set` in `init.lua`, refused naming the key when nothing registered that name, and the
    /// registrations reach the window's configuration.
    #[test]
    fn window_config_reads_a_registered_default_and_the_registrations() {
        use eitri_core::agent_backend::AgentId;
        let register = "eitri.agent.register({ name = \"gem\", command = { \"gem\", \"--acp\" }, \
                        project_files = { \".gem/\", \"GEM.md\" } })\n";
        let set = "eitri.config.set(\"agent.default\", \"gem\")\n";
        for source in [format!("{set}{register}"), format!("{register}{set}")] {
            let config = load_from(&source, &[]).unwrap();
            assert_eq!(config.default_agent, AgentId::Acp("gem".into()));
            assert_eq!(config.acp_agents.len(), 1);
            assert_eq!(
                config.acp_agents[0].project_files,
                vec![".gem/".to_string(), "GEM.md".to_string()]
            );
        }
        let err = load_from(
            &format!("{register}eitri.config.set(\"agent.default\", \"other\")\n"),
            &[],
        )
        .err()
        .unwrap();
        assert!(err.contains("agent.default"), "{err}");
        assert!(err.contains("gem"), "{err}");
        let err = load_from("eitri.agent.register({ name = \"gem\", command = { \"gem\" } })\n", &[])
            .err()
            .unwrap();
        assert!(err.contains("project_files"), "{err}");
    }

    /// Every window reads `EITRI_CODEX` where it reads its keys: the full window, the companion window
    /// and the Mac host all go through `load`.
    #[test]
    fn load_checks_eitri_codex() {
        use eitri_core::source_scan as scan;
        let read = scan::rust_sources(&["panel/src"]);
        let source = scan::file_with(&read, "pub struct WindowConfig");
        let code = scan::code_only(&source.text);
        let reader = scan::functions(&code, "read_with_alt_mod");
        assert_eq!(reader.len(), 1, "shared reader not found");
        assert_eq!(scan::calls(reader[0], "check_codex_env"), 1);
        assert!(reader[0].contains("CODEX_ENV"));
        for (entry, delegate) in [
            ("load", "read"),
            ("read", "read_with_alt_mod"),
            ("load_with_alt_mod", "read_with_alt_mod"),
        ] {
            let functions = scan::functions(&code, entry);
            assert_eq!(functions.len(), 1, "{entry} not found");
            assert_eq!(
                scan::calls(functions[0], delegate),
                1,
                "{entry} must reach the shared reader"
            );
        }
    }

    #[test]
    fn window_config_refuses_a_bad_companion_wm_by_name() {
        let err = parse_companion_wm(Some("i3")).unwrap_err();
        assert!(err.contains("companion.wm"), "{err}");
        assert!(err.contains("\"i3\""), "{err}");
        assert_eq!(parse_companion_wm(None), Ok(eitri_core::compositor::WmChoice::Auto));
        assert_eq!(
            parse_companion_wm(Some("gnome")),
            Ok(eitri_core::compositor::WmChoice::Fixed(
                eitri_core::compositor::Wm::Gnome
            ))
        );
        assert_eq!(
            parse_companion_wm(Some("sway")),
            Ok(eitri_core::compositor::WmChoice::Fixed(
                eitri_core::compositor::Wm::Sway
            ))
        );
    }

    #[test]
    fn a_font_size_in_range_or_unset_is_accepted() {
        assert_eq!(
            parse_panel_font_size(None),
            Ok(eitri_core::theme::DEFAULT_PANEL_FONT_SIZE_PX)
        );
        assert_eq!(parse_panel_font_size(Some(" 14 ")), Ok(14.0));
    }

    /// `init.lua`'s `agent.account` run through the real Lua engine, from a scratch config
    /// directory, resolved against a scratch home: every bad value is a startup failure that names
    /// the key, never a window that quietly spends whichever account launched it.
    #[test]
    fn a_bad_agent_account_in_init_lua_is_a_startup_failure_naming_the_key() {
        let scratch = std::env::temp_dir().join(format!("eitri-account-test-{}", uuid::Uuid::new_v4()));
        let config_dir = scratch.join("config");
        let home = scratch.join("home");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(home.join(".claude-scratch")).unwrap();
        let home_text = home.to_string_lossy().into_owned();
        let env = |key: &str| (key == "HOME").then(|| home_text.clone());

        let run = |value: &str| {
            std::fs::write(
                config_dir.join("init.lua"),
                format!("eitri.config.set(\"agent.account\", {value})\n"),
            )
            .unwrap();
            let engine = Kernel::new(config_dir.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
            engine.run_and_check_init_file(&config_dir.join("init.lua"))?;
            let config = engine.config.borrow();
            resolve_account(&config, env)
                .map(|resolved| resolved.map(|(account, source)| (account.name().to_string(), source)))
        };

        let malformed = run("\"../x\"").unwrap_err();
        assert!(malformed.contains("init.lua's agent.account"), "{malformed}");
        assert!(malformed.contains("\"../x\""), "{malformed}");

        let missing = run("\"nosuch\"").unwrap_err();
        assert!(missing.contains("init.lua's agent.account"), "{missing}");
        assert!(
            missing.contains(&format!("{}/.claude-nosuch", home.display())),
            "{missing}"
        );

        for not_a_string in ["{}", "function() end"] {
            let refused = run(not_a_string).unwrap_err();
            assert!(
                refused.starts_with("eitri.config.set(\"agent.account\", ...): a "),
                "{not_a_string}: {refused}"
            );
            assert!(refused.contains("init.lua"), "the file is named: {refused}");
        }
        // `nil` unsets, like an empty string: nothing pinned, nothing refused.
        assert_eq!(run("nil"), Ok(None));
        assert_eq!(run("\"\""), Ok(None));
        // Lua turns these into text; neither names an account directory, so the check refuses them.
        for coerced in ["42", "true"] {
            let refused = run(coerced).unwrap_err();
            assert!(refused.contains("init.lua's agent.account"), "{coerced}: {refused}");
            assert!(refused.contains("has no config directory"), "{coerced}: {refused}");
        }

        assert_eq!(
            run("\"scratch\"").unwrap(),
            Some(("scratch".to_string(), agent::account::AccountSource::InitLua))
        );
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    /// The launcher's variable still outranks `init.lua`, and its refusal names it rather than the
    /// key it overrode.
    #[test]
    fn the_environment_outranks_init_lua_and_its_refusal_names_the_variable() {
        let scratch = std::env::temp_dir().join(format!("eitri-account-env-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(
            scratch.join("init.lua"),
            "eitri.config.set(\"agent.account\", \"work\")\n",
        )
        .unwrap();
        let kernel = Kernel::new(scratch.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
        kernel.run_and_check_init_file(&scratch.join("init.lua")).unwrap();
        std::fs::remove_dir_all(&scratch).unwrap();
        let store = &kernel.config;

        let env = |key: &str| match key {
            "VERDANDI_CLAUDE_ACCOUNT" => Some("../x".to_string()),
            "HOME" => Some("/nonexistent-home".to_string()),
            _ => None,
        };
        let err = resolve_account(&store.borrow(), env).unwrap_err();
        assert!(err.contains("VERDANDI_CLAUDE_ACCOUNT"), "{err}");
        assert!(!err.contains("init.lua"), "{err}");
    }

    /// Runs `init_lua` in a scratch config directory and loads the window config from it, with the
    /// tmux import off so nothing outside the scratch directory is read.
    fn load_from(init_lua: &str, panels: &[LuaPanelMeta]) -> Result<WindowConfig, String> {
        let scratch = std::env::temp_dir().join(format!("eitri-window-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        let init = scratch.join("init.lua");
        std::fs::write(
            &init,
            format!("eitri.config.set(\"keymap.from_tmux\", \"off\")\n{init_lua}"),
        )
        .unwrap();
        let kernel = Kernel::new(scratch.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
        let ran = kernel.run_and_check_init_file(&init);
        let loaded = ran.and_then(|()| read(&kernel, panels));
        std::fs::remove_dir_all(&scratch).unwrap();
        loaded
    }

    /// [`load`] on `init_lua` the way a window runs it: whatever the file did, a window config and the problems it
    /// had on the way.
    fn settled_from(init_lua: &str) -> (WindowConfig, Vec<String>) {
        let scratch = std::env::temp_dir().join(format!("eitri-window-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        let init = scratch.join("init.lua");
        std::fs::write(
            &init,
            format!("eitri.config.set(\"keymap.from_tmux\", \"off\")\n{init_lua}"),
        )
        .unwrap();
        let kernel = Kernel::new(scratch.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
        kernel.load_init_file(&init);
        let config = load(&kernel, &[]).expect("a window opens whatever init.lua did");
        let problems = kernel.startup_problems();
        std::fs::remove_dir_all(&scratch).unwrap();
        (config, problems)
    }

    #[test]
    fn an_account_that_could_not_be_stored_still_stops_the_start() {
        let scratch = std::env::temp_dir().join(format!("eitri-window-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        let init = scratch.join("init.lua");
        std::fs::write(&init, "eitri.config.set('agent.account', {})\n").unwrap();
        let kernel = Kernel::new(scratch.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
        kernel.load_init_file(&init);
        let err = load(&kernel, &[]).err().expect("no fallback account");
        std::fs::remove_dir_all(&scratch).unwrap();
        assert!(err.contains("agent.account") && err.contains("unusable"), "{err}");
    }

    #[test]
    fn a_bad_default_mode_starts_new_tabs_in_manual() {
        let (config, problems) = settled_from("eitri.config.set('agent.default_mode', 'manaul')\n");
        assert_eq!(
            config.default_mode,
            Some(eitri_core::agent_bridge::SessionModeChoice::Manual)
        );
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].contains("new tabs start in Manual until it is fixed"),
            "{problems:#?}"
        );
        let (config, _) = settled_from("pcall(eitri.config.set, 'agent.default_mode', {})\n");
        assert_eq!(
            config.default_mode,
            Some(eitri_core::agent_bridge::SessionModeChoice::Manual)
        );
        let (config, problems) = settled_from("eitri.config.set('agent.default_mode', 'bypass')\n");
        assert_eq!(
            config.default_mode,
            Some(eitri_core::agent_bridge::SessionModeChoice::Bypass)
        );
        assert!(problems.is_empty(), "a good value is the person's own: {problems:#?}");
    }

    #[test]
    fn review_live_reaches_the_window_only_when_review_is_enabled() {
        use eitri_core::agent_prefs::REVIEW_LIVE_DEFAULT;
        assert_eq!(load_from("", &[]).unwrap().review.live, REVIEW_LIVE_DEFAULT);
        let config = load_from("eitri.config.set('review.live', true)", &[]).unwrap();
        assert!(config.review.live);
        let config = load_from("eitri.config.set('review.live', false)", &[]).unwrap();
        assert!(!config.review.live);
        let config = load_from(
            "eitri.config.set('review.enabled', false)\neitri.config.set('review.live', true)",
            &[],
        )
        .unwrap();
        assert!(!config.review.live);
        let (config, problems) = settled_from("eitri.config.set('review.live', 'perhaps')");
        assert_eq!(config.review.live, REVIEW_LIVE_DEFAULT);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn every_bad_value_opens_the_window_on_its_default_and_is_said() {
        let (config, problems) = settled_from(
            "eitri.config.set('agent.font_size', 'big')\n\
             eitri.config.set('agent.restore', 'sometimes')\n\
             eitri.config.set('window.tiling', 'weird')\n\
             eitri.config.set('review.enabled', 'perhaps')\n\
             eitri.config.set('agent.editor.tools', 'some')\n\
             eitri.config.set('keymap.which_key_delay', 99999)\n",
        );
        assert_eq!(problems.len(), 6, "{problems:#?}");
        for key in [
            "agent.font_size",
            "agent.restore",
            "window.tiling",
            "review.enabled",
            "agent.editor.tools",
            "keymap.which_key_delay",
        ] {
            assert!(problems.iter().any(|line| line.contains(key)), "{key}: {problems:#?}");
        }
        assert!(config.panel_font_follows_editor, "an unset size follows the editor");
        assert_eq!(config.typing_cadence, load_defaults().typing_cadence);
        assert!(config.review.enabled);
        assert_eq!(config.which_key_delay, None);
    }

    fn load_defaults() -> WindowConfig {
        settled_from("").0
    }

    #[test]
    fn keymap_alt_mod_is_applied_during_window_config_after_the_users_calls() {
        use eitri_core::keymap::{alt_mod, KeySpec};
        let scratch = eitri_core::plugin::test_support::Scratch::new("window-alt-mod");
        let init = scratch.0.join("init.lua");
        for (calls, automatic) in [
            ("", true),
            ("eitri.keymap.use('i3-alt')", false),
            ("eitri.keymap.del('prefix', 'M-w')", false),
            ("eitri.keymap.set('prefix', 'M-w', 'zoom')", false),
            ("eitri.keymap.del('prefix', 'C-M-w')", false),
        ] {
            std::fs::write(&init, format!("eitri.config.set('keymap.from_tmux', 'off')\n{calls}")).unwrap();
            let kernel = Kernel::new(scratch.0.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
            kernel.load_init_file(&init);
            let config = load_with_alt_mod(&kernel, &[], || {
                Some(alt_mod::Answer {
                    desktop: alt_mod::Desktop::Sway,
                    modifier: Some(eitri_core::onboarding::WmMod::Alt),
                })
            })
            .unwrap();
            let row = config.keymap.lookup(&KeySpec::parse("C-M-w").unwrap());
            if automatic {
                assert!(
                    row.is_some(),
                    "the window applies the bundle when the answer is already in"
                );
                assert!(config.keymap.user_overrides().is_empty());
                assert!(kernel.startup_problems().is_empty());
            } else if calls.contains("use") {
                assert_eq!(row.unwrap().source, eitri_core::keymap::Source::User);
            } else {
                assert!(
                    row.is_none(),
                    "a user choice stops the entire automatic bundle: {calls}"
                );
            }
        }
    }

    #[test]
    fn a_keymap_call_that_cannot_be_applied_is_left_out_and_the_rest_binds() {
        let (config, problems) = settled_from(
            "eitri.keymap.set('prefix', 'g', 'no.such.action')\n\
             eitri.keymap.set('prefix', 'l', 'zoom')\n\
             eitri.keymap.set('panel', '<leader>e', 'tab.last')\n",
        );
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].contains("no.such.action") && problems[0].contains("left out"),
            "{problems:#?}"
        );
        let l = eitri_core::keymap::KeySpec::parse("l").unwrap();
        assert_eq!(
            config.keymap.lookup(&l).unwrap().action,
            eitri_core::keymap::Action::Zoom
        );
        assert_eq!(
            config.keymap.user_overrides(),
            ["prefix l (was tab.last)", "panel <leader>e (was tab.follow)"]
        );
    }

    #[test]
    fn a_bad_follow_key_fails_startup_naming_it() {
        #[derive(Default)]
        struct FollowPage(std::cell::RefCell<Vec<serde_json::Value>>);
        impl crate::panel_page::PageSurface for FollowPage {
            fn send(&self, json: &str) {
                self.0.borrow_mut().push(serde_json::from_str(json).unwrap());
            }
            fn is_visible(&self) -> bool {
                false
            }
            fn load_document(&self, _: &str, _: &str) {}
            fn set_background(&self, _: [u8; 3]) {}
        }
        assert!(!load_from("", &[]).unwrap().editor_follow);
        for source in [
            "eitri.config.set(\"agent.editor.follow\", true)",
            "eitri.config.set(\"agent.editor.follow\", \"on\")",
        ] {
            let config = load_from(source, &[]).unwrap();
            assert!(config.editor_follow);
            let page = Rc::new(FollowPage::default());
            let panel = AgentPanelHandle::for_host_test(page.clone());
            config.apply_to_panel(&panel);
            panel.page_message(
                eitri_core::tabs::ViewId::BASE,
                r#"{"type":"ready","request_id":"ready"}"#,
            );
            let initial = page
                .0
                .borrow()
                .iter()
                .rev()
                .find(|v| v["kind"] == "tabs")
                .unwrap()
                .clone();
            assert_eq!(initial["tabs"][0]["following"], true);
            panel.new_tab();
            let new = page
                .0
                .borrow()
                .iter()
                .rev()
                .find(|v| v["kind"] == "tabs")
                .unwrap()
                .clone();
            assert_eq!(new["tabs"].as_array().unwrap().len(), 2);
            assert!(new["tabs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|tab| tab["following"] == true));
        }
        for bad in ["\"maybe\"", "{}", "17"] {
            let source = format!("eitri.config.set(\"agent.editor.follow\", {bad})");
            let why = load_from(&source, &[]).err().expect("a bad switch refuses startup");
            assert!(why.contains("agent.editor.follow"), "{why}");
        }
    }

    #[test]
    fn a_bad_editor_tool_key_fails_startup_naming_it() {
        for (source, key) in [
            (
                "eitri.config.set(\"agent.editor.tool.no_such_tool\", \"off\")\n",
                "agent.editor.tool.no_such_tool",
            ),
            (
                "eitri.config.set(\"agent.editor.tool.open_file\", \"maybe\")\n",
                "agent.editor.tool.open_file",
            ),
            (
                "eitri.config.set(\"agent.editor.tools\", \"maybe\")\n",
                "agent.editor.tools",
            ),
        ] {
            let err = load_from(source, &[]).err().expect(source);
            assert!(err.contains(key), "{err}");
        }
        assert!(load_from("eitri.config.set(\"agent.editor.tool.open_file\", \"off\")\n", &[]).is_ok());
    }

    struct NoPage;

    impl crate::panel_page::PageSurface for NoPage {
        fn send(&self, _envelope_json: &str) {}
        fn is_visible(&self) -> bool {
            false
        }
        fn load_document(&self, _html: &str, _base_uri: &str) {}
        fn set_background(&self, _rgb: [u8; 3]) {}
    }

    #[test]
    fn apply_to_panel_hands_the_switches_over() {
        use agent::setting_sources::ProjectTrust;
        let names = |panel: &AgentPanelHandle| -> Vec<String> {
            panel
                .editor_tools_declared(ProjectTrust::Trusted)
                .map(|set| set.tools.into_iter().map(|tool| tool.name).collect())
                .unwrap_or_default()
        };
        let panel = AgentPanelHandle::for_host_test(Rc::new(NoPage));
        let all = names(&panel);
        assert!(all.iter().any(|name| name == "open_file"), "{all:?}");

        load_from("eitri.config.set(\"agent.editor.tool.open_file\", \"off\")\n", &[])
            .unwrap()
            .apply_to_panel(&panel);
        let without = names(&panel);
        assert!(!without.iter().any(|name| name == "open_file"), "{without:?}");
        assert_eq!(without.len() + 1, all.len());

        load_from("eitri.config.set(\"agent.editor.tools\", \"off\")\n", &[])
            .unwrap()
            .apply_to_panel(&panel);
        assert!(names(&panel).is_empty());
    }

    /// `window.tiling` through the real Lua engine: unset is `auto`, each word is read, anything else is a startup
    /// failure naming the key, and macOS refuses `compositor`.
    #[test]
    fn an_invalid_window_tiling_refuses_startup_naming_the_key() {
        use eitri_core::compositor::mode::TilingChoice;
        assert_eq!(load_from("", &[]).unwrap().tiling, TilingChoice::Auto);
        for (word, choice) in [
            ("auto", TilingChoice::Auto),
            ("eitri", TilingChoice::Eitri),
            ("compositor", TilingChoice::Compositor),
        ] {
            let loaded = load_from(&format!("eitri.config.set(\"window.tiling\", \"{word}\")"), &[]);
            if cfg!(target_os = "macos") && choice == TilingChoice::Compositor {
                assert!(
                    loaded.err().unwrap_or_default().contains("not available on macOS"),
                    "{word}"
                );
                continue;
            }
            assert_eq!(loaded.unwrap().tiling, choice, "{word}");
        }
        let err = load_from("eitri.config.set(\"window.tiling\", \"tiles\")", &[])
            .err()
            .expect("a bad value refuses the start");
        for needle in ["window.tiling", "\"tiles\"", "\"auto\"", "\"eitri\"", "\"compositor\""] {
            assert!(err.contains(needle), "{err} lacks {needle}");
        }
        let err = refuse_compositor_on_mac(TilingChoice::Compositor, true).unwrap_err();
        assert_eq!(err, "window.tiling = \"compositor\" is not available on macOS");
        for choice in [TilingChoice::Auto, TilingChoice::Eitri] {
            assert_eq!(refuse_compositor_on_mac(choice, true), Ok(()));
        }
        assert_eq!(refuse_compositor_on_mac(TilingChoice::Compositor, false), Ok(()));
    }

    /// `agent.thinking` through the real Lua engine: unset is collapsed, each word is read, anything else
    /// is a startup failure naming the key.
    #[test]
    fn window_config_reads_the_thinking_key() {
        use eitri_core::agent_prefs::ThinkingDisplay;
        assert_eq!(load_from("", &[]).unwrap().thinking_display, ThinkingDisplay::Collapsed);
        for display in [
            ThinkingDisplay::Collapsed,
            ThinkingDisplay::Preview,
            ThinkingDisplay::Expanded,
            ThinkingDisplay::Hidden,
        ] {
            let set = format!("eitri.config.set(\"agent.thinking\", \"{}\")\n", display.as_str());
            assert_eq!(load_from(&set, &[]).unwrap().thinking_display, display);
        }
        for bad in ["\"verbose\"", "true", "1"] {
            let err = load_from(&format!("eitri.config.set(\"agent.thinking\", {bad})\n"), &[])
                .err()
                .unwrap();
            assert!(err.contains("agent.thinking"), "{bad}: {err}");
        }
    }

    /// `keymap.which_key_delay` through the real Lua engine: unset is off, a number or `"off"` is read, a value out
    /// of range stops the load naming the key.
    #[test]
    fn window_config_reads_the_hint_panels_delay() {
        use std::time::Duration;
        assert_eq!(load_from("", &[]).unwrap().which_key_delay, None);
        let set = |value: &str| load_from(&format!("eitri.config.set(\"keymap.which_key_delay\", {value})\n"), &[]);
        assert_eq!(set("200").unwrap().which_key_delay, Some(Duration::from_millis(200)));
        assert_eq!(set("0").unwrap().which_key_delay, Some(Duration::ZERO));
        assert_eq!(set("\"off\"").unwrap().which_key_delay, None);
        assert_eq!(set("false").unwrap().which_key_delay, None);
        for bad in ["7000", "-5", "\"soon\""] {
            let err = set(bad).err().unwrap();
            assert!(err.contains("keymap.which_key_delay"), "{bad}: {err}");
        }
    }

    /// A Lua panel's id is what lets `init.lua` bind `module.<id>`; the loader gets it from the host's
    /// list, so a host that passes none refuses the binding, naming the call.
    #[test]
    fn a_lua_panels_id_lets_the_keymap_name_its_module() {
        let init = "eitri.keymap.set(\"prefix\", \"N\", \"module.notes\")\n";
        let notes = LuaPanelMeta {
            id: "notes".into(),
            key: Some("n".into()),
        };
        let loaded = load_from(init, std::slice::from_ref(&notes)).expect("the panel's module is nameable");
        assert!(loaded
            .keymap
            .bindings()
            .iter()
            .any(|b| format!("{:?}", b.action).contains("notes")));
        let (config, problems) = settled_from(init);
        assert_eq!(problems.len(), 1, "no such panel: {problems:?}");
        assert!(problems[0].contains("module.notes"), "{problems:?}");
        assert!(config
            .keymap
            .lookup(&eitri_core::keymap::KeySpec::parse("N").unwrap())
            .is_none());
    }

    /// A Lua panel's key is claimed against the tmux import (a tmux binding of that key is skipped, so a
    /// configuration that starts without the import still starts with it), alongside each Lua command's
    /// keybinding. This is the one place the claims are built, from the host's list and the kernel.
    #[test]
    fn a_lua_panels_key_and_a_commands_keybinding_become_claims() {
        let scratch = std::env::temp_dir().join(format!("eitri-claims-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&scratch).unwrap();
        let init = scratch.join("init.lua");
        std::fs::write(
            &init,
            "eitri.command.register({ id = \"hello\", title = \"Hello\", keybinding = \"<primary>g\", action = function() end })\n",
        )
        .unwrap();
        let kernel = Kernel::new(scratch.clone(), eitri_core::lua::kernel::refuse_panels).unwrap();
        kernel.run_and_check_init_file(&init).unwrap();
        std::fs::remove_dir_all(&scratch).unwrap();
        let panels = [
            LuaPanelMeta {
                id: "notes".into(),
                key: Some("n".into()),
            },
            LuaPanelMeta {
                id: "keyless".into(),
                key: None,
            },
        ];
        let claims = lua_claims(&kernel, &panels);
        assert_eq!(claims.panel_keys, [("notes".to_string(), "n".to_string())]);
        assert_eq!(
            claims.command_keybindings,
            [("hello".to_string(), "<primary>g".to_string())]
        );
    }
    #[test]
    fn diagram_setting_defaults_on_settles_and_reaches_the_panel() {
        let source = eitri_core::source_scan::read_required("panel/src/window_config.rs");
        let words: Vec<_> = source.text.split_whitespace().collect();
        for (field, key) in [("diagrams:", "agent.diagrams"), ("thinking_display:", "agent.thinking")] {
            let at = words
                .windows(2)
                .position(|pair| pair == ["pub", field])
                .expect("configuration field");
            let doc = words[..at]
                .iter()
                .rposition(|word| *word == "///")
                .expect("field documentation");
            assert!(words[doc..at].join(" ").contains(key), "{key} documents its own field");
        }
        assert!(load_from("", &[]).unwrap().diagrams);
        assert!(
            !load_from(r#"eitri.config.set("agent.diagrams", "off")"#, &[])
                .unwrap()
                .diagrams
        );
        assert!(load_from(r#"eitri.config.set("agent.diagrams", "bad")"#, &[]).is_err());
        let (config, problems) = settled_from(r#"eitri.config.set("agent.diagrams", "bad")"#);
        assert!(config.diagrams);
        assert!(problems.iter().any(|problem| problem.contains("agent.diagrams")));
    }
}
