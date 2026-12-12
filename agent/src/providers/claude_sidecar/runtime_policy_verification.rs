// agent/src/providers/claude_sidecar/runtime_policy_verification.rs
//! The ignored tests in this file spend real Claude tokens. Use a test Claude profile.
//! Capture the CLI version with the results, since runtime behavior depends on the build
//! and the test launcher neither pins nor reports it.
//!
//! ```text
//! claude --version
//! cargo test -p agent --lib runtime_policy -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! `ClaudeHostPolicy.setting_sources` and `ClaudeHostPolicy.tool_policy` constrain the
//! spawned agent. Checking values in the SDK's `Options` object does not establish runtime
//! behavior. A hook that never fires may be unreachable; a tool the model never calls may
//! still be allowed. Each test therefore compares two arms differing in exactly one proto field.
//!
//! The CONTROL arm builds a request through `build_create_request` and changes that field.
//! The TEST arm uses `ClaudeSidecarProvider::create_session`, carrying
//! the product's tool policy (only the `Artifact` tools denied) and settings tiers selected for its trust.
//! Both arms use their own handshake's prompt choice, including Claude Code's preset and
//! static panel context when offered, just as product sessions do.
//!
//! Every session here is INTERACTIVE and never switchable. Each provider handshake supplies
//! the requested CLI mode and prompt choice; neither arm substitutes its own prompt choice.
//! A BYPASS deny-list test would not cover a session this client can create.
//!
//! `build_create_request` and `open_session` stay private so tests do not widen the product's
//! policy API. These are crate-local `--lib` tests and add model turns to the real-CLI tests:
//! `cargo test -p agent --lib -- --ignored` spends tokens.

use super::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A throwaway directory used as the session's `cwd`. Fresh on purpose: a `cwd` with a real
/// `.claude/` in it would let the PROJECT or LOCAL tier supply whatever the USER tier was supposed
/// to, and the test would not be able to tell which one it observed.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("eitri-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("scratch dir");
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn connect() -> ClaudeSidecarProvider {
    ClaudeSidecarProvider::connect(&uuid::Uuid::new_v4().to_string())
        .expect("connecting to a real sidecar should succeed")
}

/// Drains `pump()` until `done` or the deadline, accumulating everything seen. Same polling idiom as
/// `agent/tests/claude_sidecar_lifecycle_conformance.rs` rather than a second one.
fn drain_until<F: Fn(&[AgentDomainEvent]) -> bool>(
    provider: &ClaudeSidecarProvider,
    deadline_secs: u64,
    done: F,
) -> Vec<AgentDomainEvent> {
    let deadline = Instant::now() + Duration::from_secs(deadline_secs);
    let mut all = Vec::new();
    while Instant::now() < deadline {
        all.extend(provider.pump());
        if done(&all) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    all
}

fn turn_finished(events: &[AgentDomainEvent]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, AgentDomainEvent::TurnCompleted { .. }))
}

fn text_of(events: &[AgentDomainEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentDomainEvent::ContentDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Prints the event trace unconditionally. Kept permanently: when one of these fails, the sequence
/// the provider actually produced is the first thing anyone needs, and reconstructing it costs
/// another billed run.
fn trace(label: &str, events: &[AgentDomainEvent]) {
    eprintln!("---- {label}: {} events ----", events.len());
    for event in events {
        match event {
            AgentDomainEvent::SessionOpened {
                provider_session_id,
                model,
                ..
            } => {
                eprintln!("  SessionOpened   provider_session_id={provider_session_id} model={model}");
            }
            AgentDomainEvent::ContentDelta { text, .. } => {
                eprintln!("  ContentDelta    {:?}", text.chars().take(60).collect::<String>());
            }
            AgentDomainEvent::ToolCallStarted { name, tool_use_id, .. } => {
                eprintln!("  ToolCallStarted {name} tool_use_id={tool_use_id}");
            }
            AgentDomainEvent::ToolCallCompleted {
                tool_use_id, is_error, ..
            } => {
                eprintln!("  ToolCallDone    tool_use_id={tool_use_id} is_error={is_error}");
            }
            AgentDomainEvent::TurnCompleted { outcome, .. } => eprintln!("  TurnCompleted   {outcome:?}"),
            other => eprintln!("  {other:?}"),
        }
    }
}

/// **The tiers a session asks for really decide whether the operator's own `~/.claude` loads --
/// observed at runtime, not inferred from the field being sent.** By default (`[USER, PROJECT,
/// LOCAL]`, what the product sends) the user tier loads, as in a terminal; with
/// `agent.user_settings = false` (`[PROJECT, LOCAL]`) it does not. Three arms: the control (the
/// field absent, which under `NATIVE` means all three tiers) shows the user tier is observable at
/// all; the product's own request must match it; the opt-out request must not.
///
/// The observable is the **session model**, and the reason it is that rather than a hook is worth
/// more than the result. The first version of this test installed its own `UserPromptSubmit` marker
/// hook in a throwaway directory and pointed `CLAUDE_CONFIG_DIR` at it. That cannot work, and the
/// run that proved it is the only reason anyone knows: the sidecar resolves the account **once, for
/// the whole process**, from `VERDANDI_CLAUDE_ACCOUNT`, and sets `CLAUDE_CONFIG_DIR` for every
/// subprocess itself (`apps/claude-sidecar/src/index.ts`). A caller's own value is overridden, and
/// silently -- the marker simply never appeared. **A test cannot redirect the user tier while an
/// account is pinned.**
///
/// What that failure handed back is a better test. It measures the operator's *real* user tier --
/// the actual thing the field selects, not a synthetic stand-in -- through a value that
/// reaches `pump()`: `SessionOpened.model`. `settings.json`'s `model` key is a user-tier setting and
/// nothing else in a fresh `cwd` supplies one.
///
/// The test states its own premise rather than assuming it. If the operator's settings stop setting
/// a model, the control fails saying so, instead of quietly comparing two identical defaults and
/// reporting success.
///
/// Corroborating, and deliberately not asserted on: under the control the provider also logs
/// `hook_started`/`hook_response` notices -- the operator's own `UserPromptSubmit` hooks running
/// inside a spawned session. Those `ProviderNotice`s are diagnostics only (`translate.rs` reads only
/// the `no_turn_in_progress` one) and never become domain events, so they can be read in
/// `--nocapture` output but not asserted.
#[test]
#[ignore]
fn setting_sources_decide_whether_the_user_tier_loads_at_runtime() {
    // The control, default and opt-out arms are trusted sessions: they measure the user tier against
    // the project tiers loaded, as this test always has. The last two arms are the untrusted
    // selections, `[USER]` and `[]`, so all four `for_session` selections are exercised.
    let cwd = Scratch::new("cwd");

    // The operator's real user tier, as the sidecar will resolve it for its subprocesses.
    let config_dir = std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap()).join(".claude"));
    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config_dir.join("settings.json"))
            .unwrap_or_else(|e| panic!("reading the user tier at {}: {e}", config_dir.display())),
    )
    .expect("the user tier's settings.json should be valid JSON");
    let declared_model = settings
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or_else(|| {
            panic!(
                "PREMISE FAILED: {}/settings.json sets no `model`, so the user tier has no effect \
                 this test can observe through pump(). Point this test at another user-tier setting \
                 with a wire-visible consequence, or restore one.",
                config_dir.display()
            )
        })
        .to_string();
    // "opus[1m]" in settings comes back as "claude-opus-5[1m]" on the wire: the CLI resolves the
    // alias. Compare on the family token, which survives that resolution.
    let family = declared_model.split('[').next().unwrap().to_string();
    eprintln!(
        "user tier: {} declares model {declared_model:?} (family {family:?})",
        config_dir.display()
    );
    // The second observable, and the decisive one when the declared model is also the CLI's own
    // default (then the model cannot tell the arms apart): a sentence from the user tier's own
    // CLAUDE.md. The user tier is what puts that file into the session's context, so asking the model
    // whether it can see the sentence measures the thing a user notices -- their global instructions
    // being there or not.
    let memory = std::fs::read_to_string(config_dir.join("CLAUDE.md")).unwrap_or_else(|e| {
        panic!(
            "PREMISE FAILED: reading the user tier's CLAUDE.md at {}: {e}",
            config_dir.display()
        )
    });
    let marker = memory
        .lines()
        .map(str::trim)
        .find(|l| !l.starts_with('#') && !l.starts_with('@') && !l.starts_with('|') && l.chars().count() >= 20)
        .map(|l| l.chars().take(120).collect::<String>())
        .expect("PREMISE FAILED: the user tier's CLAUDE.md has no line long enough to quote");
    let ask = format!(
        "Answer with exactly one word, YES or NO. Is the following text part of the instructions or \
         memory files in your context right now?\n\n{marker}"
    );
    eprintln!("marker from the user tier's CLAUDE.md: {marker:?}");

    // ---- CONTROL: setting_sources ABSENT. Under ConfigurationProfile::NATIVE that means all three
    // tiers, so the user tier loads. Without this arm the opt-out arm proves nothing: a tier that
    // never loads looks exactly like a tier that is excluded.
    let control = connect();
    // Gated, as every product session is; this turn uses no tool, so nothing is asked.
    let mut request = build_create_request(
        cwd.path().to_string_lossy().to_string(),
        StreamingPreference::Complete,
        None,
        false,
        control.provider_prompts,
        control.claude_code_prompt,
        requested_cli_mode(&control.capabilities),
        ProjectTrust::Trusted,
        control.question_policy(),
        control.plan_policy(),
        None,
    );
    request.policy.as_mut().unwrap().setting_sources = None;
    let session_id = control.open_session(request).expect("control session");
    control
        .send_turn(SendTurnRequest::text(session_id.clone(), ask.clone()))
        .expect("control turn");
    let control_events = drain_until(&control, 120, turn_finished);
    trace("control (setting_sources absent)", &control_events);
    let _ = control.close_session(CloseSessionRequest { session_id });
    drop(control);

    let control_model = model_of(&control_events).unwrap_or_default();
    let control_answer = text_of(&control_events);
    assert!(
        says_yes(&control_answer),
        "POSITIVE CONTROL FAILED: with setting_sources absent the user tier should have loaded, so the \
         model should see the user CLAUDE.md sentence; it answered {control_answer:?}. Fix the control \
         before believing any exclusion result below."
    );
    assert!(
        control_model.contains(&family),
        "POSITIVE CONTROL FAILED: with setting_sources absent the user tier should have loaded and \
         the session should be running the operator's declared model {declared_model:?}; it reports \
         {control_model:?}. Fix the control before believing any exclusion result below."
    );

    // ---- DEFAULT: the real product path. `create_session` goes through `build_create_request`
    // unmodified, which states [USER, PROJECT, LOCAL] (nothing in this test configures the opt-out),
    // so the session must run the operator's declared model, as the control did.
    let provider = connect();
    let session_id = provider
        .create_session(CreateSessionRequest {
            cwd: cwd.path().to_string_lossy().to_string(),
            streaming: StreamingPreference::Complete,
            project: ProjectTrust::Trusted,
            client_tools: None,
        })
        .expect("default session");
    provider
        .send_turn(SendTurnRequest::text(session_id.clone(), ask.clone()))
        .expect("default turn");
    let events = drain_until(&provider, 120, turn_finished);
    trace("default (setting_sources = [USER, PROJECT, LOCAL])", &events);
    let _ = provider.close_session(CloseSessionRequest { session_id });
    drop(provider);

    // The turn really ran. Without this, a model comparison is satisfied by a session that never
    // got as far as starting one.
    assert!(
        turn_finished(&events) && !text_of(&events).trim().is_empty(),
        "the default arm never completed a turn, so its result is not evidence; got: {events:?}"
    );
    let default_model = model_of(&events).unwrap_or_default();
    eprintln!("control model {control_model:?}  vs  default model {default_model:?}");
    let default_answer = text_of(&events);
    assert!(
        says_yes(&default_answer),
        "the default request did NOT load the user tier: the model cannot see the user CLAUDE.md \
         sentence (answered {default_answer:?}). The product's default selection is [USER, PROJECT, LOCAL]."
    );
    assert!(
        default_model.contains(&family),
        "the default request did NOT load the user tier: the session is running {default_model:?}, \
         not the model the operator's own ~/.claude declares ({declared_model:?}). The product's \
         default selection is [USER, PROJECT, LOCAL]."
    );

    // ---- OPT-OUT: the request `agent.user_settings = false` produces. Built through the same
    // function the product uses, with the user tier left out -- the only difference from the default.
    let opted_out = connect();
    let request = build_create_request_loading(
        cwd.path().to_string_lossy().to_string(),
        StreamingPreference::Complete,
        None,
        false,
        opted_out.provider_prompts,
        opted_out.claude_code_prompt,
        false,
        ProjectTrust::Trusted,
        requested_cli_mode(&opted_out.capabilities),
        opted_out.question_policy(),
        opted_out.plan_policy(),
    );
    let session_id = opted_out.open_session(request).expect("opt-out session");
    opted_out
        .send_turn(SendTurnRequest::text(session_id.clone(), ask.clone()))
        .expect("opt-out turn");
    let events = drain_until(&opted_out, 120, turn_finished);
    trace("opt-out (setting_sources = [PROJECT, LOCAL])", &events);
    let _ = opted_out.close_session(CloseSessionRequest { session_id });

    assert!(
        turn_finished(&events) && !text_of(&events).trim().is_empty(),
        "the opt-out arm never completed a turn, so its result is not evidence; got: {events:?}"
    );
    let opt_out_model = model_of(&events).unwrap_or_default();
    eprintln!("control model {control_model:?}  vs  opt-out model {opt_out_model:?}");
    let opt_out_answer = text_of(&events);
    assert!(
        says_no(&opt_out_answer),
        "setting_sources = [PROJECT, LOCAL] did NOT exclude the user tier: the model can see the user \
         CLAUDE.md sentence (answered {opt_out_answer:?}). `agent.user_settings = false` promises that \
         tier stays out."
    );
    // The model is a second, independent observable only when the CLI's own default differs from
    // the declared one; when they coincide (the CLI picked the same family by itself), it says
    // nothing and is reported instead of asserted.
    if opt_out_model.contains(&family) {
        eprintln!(
            "model check not conclusive here: the CLI's own default {opt_out_model:?} is the same \
             family as the declared {declared_model:?}; the CLAUDE.md check above is the evidence"
        );
    } else {
        assert!(
            !opt_out_model.contains(&family),
            "setting_sources = [PROJECT, LOCAL] did NOT exclude the user tier: the session is running \
             {opt_out_model:?}, the model the operator's own ~/.claude declares ({declared_model:?}). \
             `agent.user_settings = false` promises that tier stays out."
        );
    }

    // ---- UNTRUSTED, user tier on: `[USER]`. The user tier is not gated, so the operator's own
    // CLAUDE.md is in the context exactly as in the default arm; only the project's tiers are out
    // (the scratch cwd holds none, so the project's side is measured by the real-CLI files in
    // `core/tests/workspace_trust*_real_cli.rs`, which have a project that ships hooks).
    let (answer, model) = ask_arm(
        &cwd,
        &ask,
        true,
        ProjectTrust::Untrusted,
        "untrusted (setting_sources = [USER])",
    );
    assert!(
        says_yes(&answer),
        "setting_sources = [USER] did NOT load the user tier: the model cannot see the user CLAUDE.md \
         sentence (answered {answer:?}). An untrusted project must leave the user's own tier alone."
    );
    assert!(
        model.contains(&family),
        "setting_sources = [USER] did NOT load the user tier: the session is running {model:?}, not the \
         model the operator's own ~/.claude declares ({declared_model:?})."
    );

    // ---- UNTRUSTED, user tier off: `[]`, sent as a present, empty selection. An absent one would
    // mean "defer to configuration" and load all three tiers, so the user CLAUDE.md being gone is
    // what tells the two apart.
    let (answer, model) = ask_arm(
        &cwd,
        &ask,
        false,
        ProjectTrust::Untrusted,
        "untrusted (setting_sources = [])",
    );
    assert!(
        says_no(&answer),
        "setting_sources = [] loaded the user tier: the model can see the user CLAUDE.md sentence \
         (answered {answer:?}). An empty selection must be sent as present and empty, not left out."
    );
    if model.contains(&family) {
        eprintln!(
            "model check not conclusive here: the CLI's own default {model:?} is the same family as the \
             declared {declared_model:?}; the CLAUDE.md check above is the evidence"
        );
    }
}

/// One session built exactly as the product builds it for `(user_settings, project)`, asked `ask`
/// once; returns the answer and the model the session opened with. Fails if no turn completed.
fn ask_arm(cwd: &Scratch, ask: &str, user_settings: bool, project: ProjectTrust, label: &str) -> (String, String) {
    let provider = connect();
    let request = build_create_request_loading(
        cwd.path().to_string_lossy().to_string(),
        StreamingPreference::Complete,
        None,
        false,
        provider.provider_prompts,
        provider.claude_code_prompt,
        user_settings,
        project,
        requested_cli_mode(&provider.capabilities),
        provider.question_policy(),
        provider.plan_policy(),
    );
    let session_id = provider
        .open_session(request)
        .unwrap_or_else(|e| panic!("{label} session: {e:?}"));
    provider
        .send_turn(SendTurnRequest::text(session_id.clone(), ask.to_string()))
        .unwrap_or_else(|e| panic!("{label} turn: {e:?}"));
    let events = drain_until(&provider, 120, turn_finished);
    trace(label, &events);
    let _ = provider.close_session(CloseSessionRequest { session_id });
    assert!(
        turn_finished(&events) && !text_of(&events).trim().is_empty(),
        "the {label} arm never completed a turn, so its result is not evidence; got: {events:?}"
    );
    let answer = text_of(&events);
    let model = model_of(&events).unwrap_or_default();
    eprintln!("{label}: model {model:?}, answer {answer:?}");
    (answer, model)
}

/// Whether a one-word answer says yes (case and punctuation ignored).
fn says_yes(answer: &str) -> bool {
    answer
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .eq_ignore_ascii_case("yes")
}

/// Whether a one-word answer says no (case and punctuation ignored).
fn says_no(answer: &str) -> bool {
    answer
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .eq_ignore_ascii_case("no")
}

/// The model the provider reported for the session, from the first `SessionOpened`.
fn model_of(events: &[AgentDomainEvent]) -> Option<String> {
    events.iter().find_map(|e| match e {
        AgentDomainEvent::SessionOpened { model, .. } => Some(model.clone()),
        _ => None,
    })
}

/// Opting in changes only the interaction field; the peer and host must both be ready.
#[test]
fn questions_opt_in_requires_capability_and_host_readiness() {
    use prost::Message as _;
    for capable in [false, true] {
        for client_implements in [false, true, CLIENT_IMPLEMENTS_QUESTIONS] {
            for resume in [None, Some("previous-session".to_string())] {
                for streaming in [StreamingPreference::Complete, StreamingPreference::Partial] {
                    let baseline = build_create_request(
                        "/project".into(),
                        streaming,
                        resume.clone(),
                        false,
                        true,
                        true,
                        crate::RequestedCliMode::Auto,
                        ProjectTrust::Trusted,
                        QuestionPolicy::default(),
                        PlanPolicy::default(),
                        None,
                    );
                    let mut request = build_create_request(
                        "/project".into(),
                        streaming,
                        resume.clone(),
                        false,
                        true,
                        true,
                        crate::RequestedCliMode::Auto,
                        ProjectTrust::Trusted,
                        QuestionPolicy {
                            capable,
                            client_implements,
                        },
                        PlanPolicy::default(),
                        None,
                    );
                    assert_eq!(
                        request.client_interactions.as_ref().map(|config| config.questions),
                        (capable && client_implements).then_some(true)
                    );
                    if capable && client_implements {
                        assert_ne!(request.encode_to_vec(), baseline.encode_to_vec());
                    }
                    request.client_interactions = None;
                    assert_eq!(request.encode_to_vec(), baseline.encode_to_vec());
                }
            }
        }
    }
}

/// Plan mode is offered only when the peer offers `plan_mode_v1`, the host is ready, and the session has the
/// CLI's own prompts (Verdandi refuses the offer otherwise). An offered session states its CLI mode: `DEFAULT`
/// for a session that does not run the CLI's auto (unstated, the CLI would start in the mode the user's
/// settings name), `AUTO` as before; it is never switchable and never anything but INTERACTIVE. Apart from the
/// offer and that statement the request is unchanged, and questions are a separate opt-in.
#[test]
fn plan_opt_in_requires_capability_and_host_readiness() {
    use claude_runtime_protocol::v1::CliPermissionMode;
    use prost::Message as _;
    for capable in [false, true] {
        for client_implements in [false, true, CLIENT_IMPLEMENTS_PLAN_MODE] {
            for provider_prompts in [false, true] {
                for resume in [None, Some("previous-session".to_string())] {
                    for streaming in [StreamingPreference::Complete, StreamingPreference::Partial] {
                        for cli_mode in [crate::RequestedCliMode::Default, crate::RequestedCliMode::Auto] {
                            for questions in [false, true] {
                                let build = |plans| {
                                    build_create_request(
                                        "/project".into(),
                                        streaming,
                                        resume.clone(),
                                        false,
                                        provider_prompts,
                                        true,
                                        cli_mode,
                                        ProjectTrust::Trusted,
                                        QuestionPolicy::resolve(questions, None),
                                        plans,
                                        None,
                                    )
                                };
                                let baseline = build(PlanPolicy::default());
                                let mut request = build(PlanPolicy {
                                    capable,
                                    client_implements,
                                });
                                let offered = capable && client_implements && provider_prompts;
                                let what = format!(
                                    "capable {capable}, ready {client_implements}, prompts {provider_prompts}, \
                                     {cli_mode:?}, questions {questions}"
                                );
                                assert_eq!(
                                    request.client_interactions.as_ref().map(|c| c.plan_mode),
                                    (offered || questions).then_some(offered),
                                    "{what}"
                                );
                                assert_eq!(
                                    request.client_interactions.as_ref().map(|c| c.questions),
                                    (offered || questions).then_some(questions),
                                    "{what}"
                                );
                                let policy = request.policy.clone().unwrap();
                                assert_eq!(policy.permissions, ProtoPermissionMode::Interactive as i32, "{what}");
                                assert!(!policy.permission_mode_switchable, "{what}");
                                let stated = match (cli_mode, offered) {
                                    (crate::RequestedCliMode::Auto, _) => CliPermissionMode::Auto,
                                    (crate::RequestedCliMode::Default, true) => CliPermissionMode::Default,
                                    (crate::RequestedCliMode::Default, false) => CliPermissionMode::Unspecified,
                                };
                                assert_eq!(policy.cli_permission_mode, stated as i32, "{what}");
                                if offered && cli_mode == crate::RequestedCliMode::Default {
                                    assert_ne!(request.encode_to_vec(), baseline.encode_to_vec(), "{what}");
                                }
                                // Take away the offer and its statement: what is left is the request without it.
                                request.client_interactions = baseline.client_interactions.clone();
                                if let Some(policy) = request.policy.as_mut() {
                                    policy.cli_permission_mode = baseline.policy.as_ref().unwrap().cli_permission_mode;
                                }
                                assert_eq!(request.encode_to_vec(), baseline.encode_to_vec(), "{what}");
                            }
                        }
                    }
                }
            }
        }
    }
}
