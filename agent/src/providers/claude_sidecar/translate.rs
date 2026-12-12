//! Pure, I/O-free translation from the sidecar's wire-level `SessionEvent` (proto) to this crate's
//! own provider-neutral `AgentDomainEvent` (the event-flow layering: "Claude gRPC
//! event -> AgentDomainEvent"). No I/O, no async -- every case is covered by a plain unit test with
//! no sidecar process involved, matching this crate's own established preference for testing a
//! pure reducer/translator in isolation before any real-process integration test exercises it.

use super::translate_322;
use crate::process::{
    classify_cli_mode, classify_reported_cli_mode, classify_reported_cli_mode_planning, CliExpectation, CliModeReport,
    RequestedCliMode,
};
use crate::projection::TEXT_BLOCK_SEPARATOR;
use crate::{
    AgentDomainEvent, ContentKind, InitServer, PermissionOutcome, ResumeStatus, TokenUsage, TurnEndDetail, TurnOutcome,
    UsageInfo,
};
use claude_runtime_protocol::v1::session_event::Event as ProtoEvent;
use claude_runtime_protocol::v1::{
    CliPermissionModeKind, PermissionMode as ProtoPermissionMode, PermissionOrigin as ProtoPermissionOrigin,
    PermissionOutcome as ProtoPermissionOutcome, ResumeStatus as ProtoResumeStatus, SessionCloseReason,
    SessionEvent as ProtoSessionEvent, SessionReady, TurnOutcome as ProtoTurnOutcome, UserMessageDropReason,
};

/// What a `SessionReady` says the CLI runs in, judged against what the session asked for. The sidecar
/// states the mode as a kind beside the CLI's own string, and the kind is what is read.
///
/// `Unspecified` is a sidecar older than the field, or a CLI that named no mode, and then the string is
/// all there is: that sidecar's report of an ungated mode must still trip. A kind that names no mode a
/// session accepts closes it without a look at the string, a number this build has no kind for included
/// (read from the field, since the generated getter turns one into `Unspecified`), and so does a kind
/// that contradicts the string, which no correct sidecar sends: this check stops a session when in doubt.
/// On a session that offered plan mode, `plan` (kind and string agreeing) is its own report.
fn classify_session_ready(ready: &SessionReady, expect: CliExpectation) -> CliModeReport {
    let CliExpectation {
        requested,
        plan_offered,
    } = expect;
    let Ok(kind) = CliPermissionModeKind::try_from(ready.cli_permission_mode_kind) else {
        return CliModeReport::Ungated;
    };
    let spelling = match kind {
        CliPermissionModeKind::Unspecified => {
            return classify_reported_cli_mode_planning(&ready.permission_mode, requested, plan_offered)
        }
        CliPermissionModeKind::Default => "default",
        CliPermissionModeKind::Plan => "plan",
        CliPermissionModeKind::DontAsk => "dontAsk",
        CliPermissionModeKind::Auto => "auto",
        _ => return CliModeReport::Ungated,
    };
    if spelling == ready.permission_mode {
        classify_reported_cli_mode_planning(spelling, requested, plan_offered)
    } else {
        CliModeReport::Ungated
    }
}

/// Translates one proto `SessionEvent`'s wire fields into this crate's own domain events. Returns
/// nothing for a genuinely malformed message (unset `oneof`, or unparseable `input_json`/
/// `content_json`) -- logged via `eprintln!`, never panics, and the caller
/// (the watch loop) simply skips that one occurrence rather than tearing down the whole
/// stream over one bad event.
///
/// Usually one event. Two when a `SessionReady` reports a CLI permission mode that is not one the
/// session accepts: the session did open, AND it must be closed -- so both are said,
/// in that order, rather than one hiding the other. Two also on every `SessionReady` of a session
/// that asked for the CLI's auto mode and got a mode it accepts: the opening, then the mode
/// (`CliPermissionMode`), which the host's answer path reads. A `SessionReady` that carries the CLI's
/// init report adds its MCP servers last (`SessionServers`).
///
/// `expect` is what this session asked the CLI to run in (`build_create_request`) and whether it
/// offered plan mode, and is what the CLI's report is judged against
/// (`classify_reported_cli_mode_planning`).
///
/// **A session that offered plan mode** reports `plan` as `CliPlanMode`, and every mode it accepts
/// besides (`default` included, on a session created in `default`) as `CliPermissionMode`, never
/// `CliLeftAuto`: whether a report is a step out of plan mode, a fallback out of auto or a contradiction
/// depends on the plan phase, which the projection holds (`projection::planning`). A session without
/// the offer gets exactly the events it always did.
pub(crate) fn translate(event: ProtoSessionEvent, expect: impl Into<CliExpectation>) -> Vec<AgentDomainEvent> {
    translate_one(event, expect.into()).into_iter().flatten().collect()
}

/// `translate`'s body: `None` is nothing, and `Some` is one or two events.
fn translate_one(event: ProtoSessionEvent, expect: CliExpectation) -> Option<Vec<AgentDomainEvent>> {
    let requested = expect.requested;
    // The ENVELOPE's session_id, captured before the oneof is destructured. This is the sidecar's
    // own session id -- the value `CreateSession` returned and the one every subsequent RPC must be
    // addressed with.
    //
    // Do not use `SessionReady.session_id` (the inner field) for this, however much its name
    // suggests otherwise: Verdandi's kernel populates BOTH inner fields from the SDK's own
    // `system`/`init` message, so `SessionReady.session_id == SessionReady.provider_session_id ==
    // the Claude session UUID`, and the sidecar's id appears nowhere inside the message. Measured
    // against a real sidecar, 2026-09-11: CreateSessionResponse returned
    // 0124c913-eeb7-4eef-9436-9714eb1f596c while SessionReady carried
    // a9fd9d1a-92e2-4d0f-8b1f-56bb8c92436c in both inner fields. Trusting the inner field collapses
    // two identities into one and would send Claude's id back as a session_id, which the sidecar
    // answers with SESSION_NOT_FOUND. Reported to Verdandi as a wire-level naming defect; this
    // client does not depend on it being fixed.
    let envelope_session_id = event.session_id;
    let envelope_turn_id = event.turn_id;
    let envelope_sequence = event.sequence;
    let one = |event: AgentDomainEvent| Some(vec![event]);
    let occurred_at = (event.occurred_at != 0).then_some(event.occurred_at);
    match event.event? {
        // `permission_mode` is the CLI's own `system/init` report, re-sent every turn (read by
        // nothing before 2026-09-27). On a session that asked for `default`, anything less restrictive
        // than `default` must close the session, and stricter and unreported values are noted
        // by `CliModeNote`. On a session that asked for the CLI's auto mode, `auto` and its
        // `default` fallback are reported on as `CliPermissionMode`, and anything else closes it.
        ProtoEvent::SessionReady(ready) => {
            let report = classify_session_ready(&ready, expect);
            let reported = ready.permission_mode;
            let effort = ready.effort;
            let mut out = vec![AgentDomainEvent::SessionOpened {
                session_id: envelope_session_id,
                provider_session_id: ready.provider_session_id,
                model: ready.model,
                cwd: ready.cwd,
            }];
            match report {
                CliModeReport::Ungated => out.push(AgentDomainEvent::UngatedCliMode {
                    reported,
                    detail: "SessionReady".to_string(),
                }),
                CliModeReport::Plan => out.push(AgentDomainEvent::CliPlanMode {
                    source: "SessionReady".to_string(),
                }),
                CliModeReport::Auto | CliModeReport::AutoUnavailable => {
                    out.push(AgentDomainEvent::CliPermissionMode { reported });
                }
                // The creation mode, which ends a step out of plan mode.
                CliModeReport::Default if expect.plan_offered => {
                    out.push(AgentDomainEvent::CliPermissionMode { reported });
                }
                CliModeReport::Default | CliModeReport::Stricter | CliModeReport::Unreported => {}
            }
            // Empty says nothing: no read has answered, or the model takes no level. Neither ends a
            // level `ApplyEffort` or a reply reported.
            if !effort.is_empty() {
                out.push(AgentDomainEvent::EffortReported { effort: Some(effort) });
            }
            if let Some(init) = ready.init_fingerprint {
                out.push(AgentDomainEvent::SessionServers {
                    servers: init
                        .mcp_servers
                        .into_iter()
                        .map(|server| InitServer {
                            name: server.name,
                            status: server.status,
                            source: server.source,
                        })
                        .collect(),
                });
            }
            Some(out)
        }
        // The CLI moved its own mode, ahead of the next `SessionReady`, judged by the rule that judges
        // that report. Out of `auto` it goes on as `CliPermissionMode` plus what makes a live tab follow.
        ProtoEvent::CliModeReported(report) => {
            let reported = report.permission_mode;
            match classify_reported_cli_mode_planning(&reported, requested, expect.plan_offered) {
                CliModeReport::Ungated => one(AgentDomainEvent::UngatedCliMode {
                    reported,
                    detail: "CliModeReported".to_string(),
                }),
                CliModeReport::Plan => one(AgentDomainEvent::CliPlanMode {
                    source: "CliModeReported".to_string(),
                }),
                CliModeReport::Auto => one(AgentDomainEvent::CliPermissionMode { reported }),
                // Whether this is a fallback out of auto or a step out of plan mode is the projection's
                // to say (`projection::planning`).
                CliModeReport::AutoUnavailable | CliModeReport::Default if expect.plan_offered => {
                    one(AgentDomainEvent::CliPermissionMode { reported })
                }
                CliModeReport::AutoUnavailable => Some(vec![
                    AgentDomainEvent::CliPermissionMode { reported },
                    AgentDomainEvent::CliLeftAuto,
                ]),
                CliModeReport::Default | CliModeReport::Stricter | CliModeReport::Unreported => None,
            }
        }
        // The call's position on the session's stream is the envelope's: an adopting host reads on from
        // it (`GetClientToolCallStateResponse.through_sequence`).
        ProtoEvent::ClientToolCall(call) => one(AgentDomainEvent::ClientToolCall {
            call_id: call.call_id,
            tool_use_id: (!call.tool_use_id.is_empty()).then_some(call.tool_use_id),
            tool: call.tool,
            arguments_json: call.arguments_json,
            sequence: envelope_sequence,
        }),
        // The outcome stays behind: every outcome means the call is over, and the labels other than
        // answered, interrupted and closed are best-effort.
        ProtoEvent::ClientToolCallSettled(settled) => one(AgentDomainEvent::ClientToolCallSettled {
            call_id: settled.call_id,
        }),
        ProtoEvent::TurnStarted(started) => Some(translate_322::turn_started(started)),
        ProtoEvent::TextDelta(delta) => one(translate_322::delta(
            delta.turn_id,
            delta.text,
            delta.parent_tool_use_id,
            ContentKind::Text,
        )),
        ProtoEvent::ThinkingDelta(delta) => one(translate_322::delta(
            delta.turn_id,
            delta.text,
            delta.parent_tool_use_id,
            ContentKind::Thinking,
        )),
        ProtoEvent::ToolCallStarted(started) => match serde_json::from_str(&started.input_json) {
            Ok(input) => one(translate_322::child(
                started.parent_tool_use_id,
                AgentDomainEvent::ToolCallStarted {
                    turn_id: translate_322::bound(&started.turn_id, 128),
                    tool_use_id: translate_322::bound(&started.tool_use_id, 128),
                    name: translate_322::bound(&started.name, 128),
                    input,
                },
            )),
            Err(e) => {
                eprintln!("agent: ClaudeSidecarProvider: unparseable ToolCallStarted.input_json: {e}");
                None
            }
        },
        ProtoEvent::ToolCallCompleted(completed) => match serde_json::from_str(&completed.content_json) {
            Ok(content) => one(translate_322::child(
                completed.parent_tool_use_id,
                AgentDomainEvent::ToolCallCompleted {
                    turn_id: translate_322::bound(&completed.turn_id, 128),
                    tool_use_id: translate_322::bound(&completed.tool_use_id, 128),
                    content,
                    is_error: completed.is_error,
                },
            )),
            Err(e) => {
                eprintln!("agent: ClaudeSidecarProvider: unparseable ToolCallCompleted.content_json: {e}");
                None
            }
        },
        ProtoEvent::PermissionRequested(requested) => {
            // A malformed input arrives as the raw text, which the permission policy never allows (a card, or the
            // CLI's own classifier under auto).
            let input = crate::permission_policy::request_input(&requested.input_json, |e| {
                eprintln!("agent: ClaudeSidecarProvider: unparseable PermissionRequested.input_json, passing it on as text: {e}");
            });
            one(AgentDomainEvent::PermissionRequested {
                // Read before the fields below are moved out of `requested`.
                provider_prompt: provider_prompt_of(&requested),
                permission_id: requested.permission_id,
                // Through the shared rule rather than straight into `Some`: proto3 has no absent
                // string, so an id the provider never set arrives here as `""`, and `Some("")`
                // would compare equal to any other record whose id is also `""`.
                //
                // **What is NOT known:** whether a real sidecar ever sends one. Until 2026-09-15
                // this line wrapped unconditionally, which made
                // `claude_sidecar_conformance.rs`'s `assert!(tool_use_id.is_some(), ..)` true for
                // every possible wire value including `""` -- so that assertion has never
                // discriminated anything, and it is `#[ignore]`d and has not been run since this
                // change made it able to. Treat this as a hole being closed on principle, not as a
                // behaviour anyone has observed.
                // Cut as the call's own `ToolCallStarted` cut it, so the card still finds its call.
                tool_use_id: crate::projection::tool_use_link(translate_322::bound(&requested.tool_use_id, 128)),
                tool_name: requested.tool_name,
                input,
            })
        }
        ProtoEvent::PermissionResolved(resolved) => {
            let outcome = translate_permission_outcome(resolved.outcome());
            one(AgentDomainEvent::PermissionResolved {
                permission_id: resolved.permission_id,
                outcome,
            })
        }
        ProtoEvent::TurnCompleted(completed) => {
            let outcome = translate_turn_outcome(completed.outcome());
            // Why it ended, for the row the panel draws where a turn did not complete. The text of
            // an error result is in `errors` (its `result_text` is empty); an API error arrives as a
            // "success" result whose `result_text` is the error. A negative status is not one.
            let mut detail = TurnEndDetail::from_result(
                outcome,
                completed.is_error,
                &completed.result_text,
                completed.terminal_reason.clone(),
                completed.api_error_status.and_then(|status| u32::try_from(status).ok()),
                &completed.errors,
            );
            translate_322::turn_detail(&completed, &mut detail);
            one(AgentDomainEvent::TurnCompleted {
                turn_id: translate_322::bound(&completed.turn_id, 128),
                outcome,
                detail,
                result_text: completed.result_text,
                stop_reason: completed.stop_reason,
                // Verdandi's `TurnUsage` (capability `turn_usage`, `TurnCompleted.usage`), when the
                // SDK's result had a usable `modelUsage`. Unset -- a turn the kernel synthesized, or a
                // sidecar older than the field -- stays `None`, which is unknown and is the whole
                // reason the domain field is an `Option`: this site once sent `0.0`/`0` for every
                // turn, which the projection stored as a measured value indistinguishable from a real
                // free turn. Never put a placeholder here: send `Some` only for a figure that arrived.
                usage: completed.usage.and_then(usage_from_proto),
            })
        }
        ProtoEvent::SessionClosed(closed) => one(AgentDomainEvent::SessionClosed {
            reason: translate_close_reason(closed.reason()),
        }),
        ProtoEvent::ResumeOutcome(outcome) => {
            let status = translate_resume_status(outcome.status());
            one(AgentDomainEvent::ResumeOutcome {
                requested_provider_session_id: outcome.requested_provider_session_id,
                status,
                // The wire uses an empty string for "not set" on a plain string field. An empty id
                // is not an id, so it becomes None rather than travelling inward as `Some("")` and
                // failing an equality check for the wrong reason.
                attached_provider_session_id: Some(outcome.attached_provider_session_id).filter(|id| !id.is_empty()),
                forked: outcome.forked,
                detail: Some(outcome.detail).filter(|d| !d.trim().is_empty()),
            })
        }
        // The sidecar sends one of these for each assistant message the CLI writes while no turn of
        // this client's is open (a turn the CLI started by itself, a background agent): the one sign
        // here that Claude Code is working where the panel cannot show it.
        ProtoEvent::ProviderNotice(notice)
            if notice.kind == "assistant" && notice.subtype.as_deref() == Some("no_turn_in_progress") =>
        {
            one(AgentDomainEvent::CliWorkUnseen)
        }
        ProtoEvent::ProviderNotice(notice) => {
            // Every other notice is a diagnostic only -- never surfaced as a domain event.
            eprintln!(
                "agent: ClaudeSidecarProvider: ProviderNotice kind={} subtype={:?} (turn {})",
                notice.kind,
                notice.subtype,
                envelope_turn_id.unwrap_or_default()
            );
            None
        }
        // Capability 'set_permission_mode'. Emitted once per accepted switch, to
        // every watcher. **This client never asks for a switch**, so any
        // report is unsolicited: one naming `default` is folded as a no-op, and one naming anything
        // less restrictive -- or the BYPASS enum at all -- closes the session. The
        // `Bypass =>` pattern below is the wire guard's one allowlisted entry: it decodes a report
        // the sidecar sends; it never constructs a request.
        //
        // INTERACTIVE and VERDANDI_RULES are both Eitri's `Auto` (`capabilities_from_handshake`'s
        // note on verdandi_rules); UNSPECIFIED is not a mode anybody chose, so it is dropped, loudly
        // -- after the provider-mode check, which never depends on it. A report naming no CLI mode
        // at all closes the session whatever its enum says.
        ProtoEvent::PermissionModeChanged(changed) => {
            // A session created with the CLI's auto mode refuses every switch (the proto's
            // `SetPermissionModeRequest`), so a report of one is a peer breaking that rule, and what
            // the CLI runs in afterwards is unknown to the answer path: closed, whatever it names.
            if requested == RequestedCliMode::Auto {
                return one(AgentDomainEvent::UngatedCliMode {
                    reported: if changed.permission_mode.is_empty() {
                        "a mode switch".to_string()
                    } else {
                        changed.permission_mode
                    },
                    detail: "PermissionModeChanged".to_string(),
                });
            }
            let mode = match changed.mode() {
                ProtoPermissionMode::Bypass => Some(crate::PermissionMode::Bypass),
                ProtoPermissionMode::Interactive | ProtoPermissionMode::VerdandiRules => {
                    Some(crate::PermissionMode::Auto)
                }
                ProtoPermissionMode::Unspecified => None,
            };
            let ungated_by_name = classify_cli_mode(&changed.permission_mode) == CliModeReport::Ungated;
            if ungated_by_name || mode == Some(crate::PermissionMode::Bypass) {
                return one(AgentDomainEvent::UngatedCliMode {
                    // The CLI's own word when it gave one that trips; `BYPASS` when only the enum
                    // did (a contradictory report still fails closed).
                    reported: if ungated_by_name {
                        changed.permission_mode
                    } else {
                        "BYPASS".to_string()
                    },
                    detail: "PermissionModeChanged".to_string(),
                });
            }
            if changed.permission_mode.is_empty() {
                // The sidecar reports a switch only after one was asked for, and always names the
                // CLI's mode then; nothing here asks. A report that names none says nothing about
                // what the CLI runs in now, so the session cannot go on being answered as gated.
                return one(AgentDomainEvent::UngatedCliMode {
                    reported: "a mode switch".to_string(),
                    detail: "PermissionModeChanged".to_string(),
                });
            }
            let Some(mode) = mode else {
                eprintln!("agent: ClaudeSidecarProvider: PermissionModeChanged with no mode, dropping it");
                return None;
            };
            if changed.bypass_default_deny_applied {
                // Eitri states a non-empty deny list on every session (the `Artifact` tools only; bypass denies
                // nothing more, since a mode named bypass should hold every permission), which keeps the
                // floor off, so this must never happen. If it does, Verdandi now denies
                // Bash/Write/Edit/NotebookEdit.
                eprintln!("agent: ClaudeSidecarProvider: entering bypass applied Verdandi's conservative floor");
            }
            one(AgentDomainEvent::PermissionModeChanged {
                mode,
                provider_mode: changed.permission_mode,
                floor_applied: changed.bypass_default_deny_applied,
            })
        }
        // Capability 'permission_denied_events', on a session that stated a CLI permission mode --
        // which this client does only when it asks for auto. Informational: the CLI has already
        // refused the call and the model already has the refusal as its error result. The strings
        // are the CLI's, carried verbatim; an empty one is proto3's "unset", so it is no id.
        ProtoEvent::PermissionDenied(denied) => one(AgentDomainEvent::PermissionDenied {
            tool_use_id: crate::projection::tool_use_link(translate_322::bound(&denied.tool_use_id, 128)),
            tool_name: denied.tool_name,
            reason_type: denied.reason_type,
            reason: denied.reason,
        }),
        // Capability 'steer_turn': a message sent with `SteerTurn` reached the model. The wire carries
        // no text, so `text` is left empty here and filled in with what the user typed by the provider,
        // which kept it (`steer::SteerGate::pass`). `into_running_turn: false` (the CLI ran it as a turn
        // of its own, which the sidecar opened just before) is a delivery all the same: the row goes
        // where the model read it.
        ProtoEvent::UserMessageDelivered(delivered) => one(AgentDomainEvent::UserMessageDelivered {
            client_message_id: delivered.client_message_id,
            turn_id: translate_322::bound(&delivered.turn_id, 128),
            text: String::new(),
        }),
        ProtoEvent::UserMessageDropped(dropped) => one(AgentDomainEvent::UserMessageDropped {
            reason: drop_reason(dropped.reason()).to_string(),
            client_message_id: dropped.client_message_id,
        }),
        // Capability 'list_commands': the session's whole command list, each one replacing the last.
        // Untrusted text, bounded by the same rules as an ACP agent's list. Aliases are left out: the
        // menu offers one row per command, as Claude Code's does, and an alias typed in full is sent
        // as typed and resolved by the CLI.
        ProtoEvent::CommandsUpdated(updated) => one(AgentDomainEvent::CommandsAvailable {
            commands: crate::providers::acp::wire::bound_commands(updated.commands.into_iter().map(|command| {
                crate::providers::acp::wire::RawCommand {
                    name: command.name,
                    description: Some(command.description),
                    hint: Some(command.argument_hint),
                }
            })),
        }),
        ProtoEvent::TurnCauseUpdated(value) => one(translate_322::cause_updated(value)),
        ProtoEvent::CliCycleStarted(value) => one(translate_322::cycle(value)),
        ProtoEvent::BackgroundTasksChanged(value) => one(translate_322::roster(value, occurred_at)),
        ProtoEvent::TaskEvent(value) => translate_322::task(value, occurred_at).and_then(one),
        ProtoEvent::SessionNotice(value) => translate_322::notice(value).and_then(one),
        ProtoEvent::ConversationReset(value) => one(translate_322::reset(value)),
        ProtoEvent::InteractionRequested(value) => one(translate_322::requested(value, expect.plan_offered)),
        ProtoEvent::InteractionResolved(value) => translate_322::resolved(value).and_then(one),
    }
}

/// Why a message sent into the running turn will never reach the model, as the host shows it after
/// "held until the turn ends:".
fn drop_reason(reason: UserMessageDropReason) -> &'static str {
    match reason {
        UserMessageDropReason::Cancelled => "Claude cancelled it",
        UserMessageDropReason::Discarded => "Claude discarded it",
        UserMessageDropReason::Refused => crate::projection::CLI_REFUSED_DROP,
        UserMessageDropReason::SessionClosed => super::steer::SESSION_ENDED,
        UserMessageDropReason::Unspecified => "Claude did not take it",
    }
}

/// Which kind of request this is: `None` for the gate's own, `Some` with the
/// CLI's own words for a prompt the CLI raised itself after the gate answered.
///
/// UNSPECIFIED is what a sidecar older than the field sends, and the proto says to read it as HOOK;
/// provider fields on a HOOK request (which the proto says never happens) are not believed. A value
/// this client does not know fails toward a provider prompt the permission policy never judges AND
/// that no earlier approval answers in Auto (`unrecognized_origin`, `needs_its_own_card`): an unknown
/// kind of ask is a card of its own there. Bypass answers it like any other.
fn provider_prompt_of(requested: &claude_runtime_protocol::v1::PermissionRequested) -> Option<crate::ProviderPrompt> {
    if crate::permission_policy::is_gate_request(requested.origin) {
        return None;
    }
    let unrecognized_origin = match ProtoPermissionOrigin::try_from(requested.origin) {
        // The gate's own requests; `is_gate_request` above answers for them first.
        Ok(ProtoPermissionOrigin::Unspecified | ProtoPermissionOrigin::Hook) => return None,
        Ok(ProtoPermissionOrigin::ProviderPrompt) => None,
        Err(_) => {
            eprintln!(
                "agent: ClaudeSidecarProvider: PermissionRequested with unrecognized origin {}, treated as \
                 a CLI prompt that is a card of its own outside bypass",
                requested.origin
            );
            Some(requested.origin)
        }
    };
    Some(crate::ProviderPrompt {
        unrecognized_origin,
        reason: requested.provider_reason.clone(),
        description: requested.provider_description.clone(),
        blocked_path: requested.provider_blocked_path.clone(),
        matched_ask_rule: requested
            .provider_matched_ask_rule
            .as_ref()
            .map(|rule| crate::MatchedAskRule {
                source: rule.source.clone(),
                tool_name: rule.tool_name.clone(),
                rule_content: rule.rule_content.clone(),
            }),
    })
}

/// Verdandi's `TurnUsage` (capability `turn_usage`): session-cumulative, summed over every model
/// (`runtime.proto:844-869`). A non-finite or negative cost is dropped whole -- never half a figure.
fn usage_from_proto(u: claude_runtime_protocol::v1::TurnUsage) -> Option<UsageInfo> {
    (u.total_cost_usd.is_finite() && u.total_cost_usd >= 0.0).then(|| UsageInfo {
        cost_reported: true,
        total_cost_usd: u.total_cost_usd,
        num_turns: None,
        tokens: Some(TokenUsage {
            input: u.input_tokens,
            output: u.output_tokens,
            cache_creation: u.cache_creation_input_tokens,
            cache_read: u.cache_read_input_tokens,
        }),
        model: (!u.model.is_empty()).then_some(u.model),
    })
}

/// An unrecognized or unset status becomes `InitializationFailed`, never `Attached`.
///
/// The asymmetry is deliberate: the only dangerous default here is the one that says a resume
/// succeeded. "Something went wrong and I do not know what" is a true, if vague, statement; "your
/// conversation continued" would not be.
fn translate_resume_status(status: ProtoResumeStatus) -> ResumeStatus {
    match status {
        ProtoResumeStatus::Attached => ResumeStatus::Attached,
        ProtoResumeStatus::Rejected => ResumeStatus::Rejected,
        ProtoResumeStatus::InitializationFailed => ResumeStatus::InitializationFailed,
        ProtoResumeStatus::Unspecified => {
            eprintln!("agent: ClaudeSidecarProvider: ResumeStatus::Unspecified from the wire, treating as a failure");
            ResumeStatus::InitializationFailed
        }
    }
}

/// Whether `event` is a permission resolution whose outcome the sidecar sent as EXPIRED: not one it left
/// unspecified, which `translate` also reads as expired.
pub(crate) fn expired_on_the_wire(event: &ProtoSessionEvent) -> bool {
    matches!(
        &event.event,
        Some(ProtoEvent::PermissionResolved(resolved)) if resolved.outcome() == ProtoPermissionOutcome::Expired
    )
}

fn translate_permission_outcome(outcome: ProtoPermissionOutcome) -> PermissionOutcome {
    match outcome {
        ProtoPermissionOutcome::Allowed => PermissionOutcome::Allowed,
        ProtoPermissionOutcome::Denied => PermissionOutcome::Denied,
        ProtoPermissionOutcome::CancelledByInterrupt => PermissionOutcome::CancelledByInterrupt,
        ProtoPermissionOutcome::CancelledBySessionClose => PermissionOutcome::CancelledBySessionClose,
        ProtoPermissionOutcome::ProviderFailed => PermissionOutcome::ProviderFailed,
        ProtoPermissionOutcome::Expired => PermissionOutcome::Expired,
        ProtoPermissionOutcome::Deferred => PermissionOutcome::Deferred,
        ProtoPermissionOutcome::Unspecified => {
            eprintln!(
                "agent: ClaudeSidecarProvider: PermissionOutcome::Unspecified from the wire, treating as Expired"
            );
            PermissionOutcome::Expired
        }
    }
}

fn translate_turn_outcome(outcome: ProtoTurnOutcome) -> TurnOutcome {
    match outcome {
        ProtoTurnOutcome::Completed => TurnOutcome::Completed,
        ProtoTurnOutcome::Interrupted => TurnOutcome::Interrupted,
        ProtoTurnOutcome::Failed => TurnOutcome::Failed,
        ProtoTurnOutcome::LimitReached => TurnOutcome::LimitReached,
        ProtoTurnOutcome::Unspecified => {
            eprintln!("agent: ClaudeSidecarProvider: TurnOutcome::Unspecified from the wire, treating as Failed");
            TurnOutcome::Failed
        }
    }
}

/// `AgentDomainEvent::SessionClosed` carries a plain `String` reason, so the proto's typed
/// `SessionCloseReason` enum collapses to a short,
/// stable diagnostic string here rather than propagating a second parallel typed reason.
fn translate_close_reason(reason: SessionCloseReason) -> String {
    match reason {
        SessionCloseReason::ClosedByHost => "closed_by_host".to_string(),
        SessionCloseReason::ProviderExited => "provider_exited".to_string(),
        SessionCloseReason::ProviderFailed => "provider_failed".to_string(),
        SessionCloseReason::ToolPolicyViolation => "tool_policy_violation".to_string(),
        SessionCloseReason::Unspecified => "unspecified".to_string(),
    }
}

/// Splits consecutive sidecar assistant messages at a `TextDelta.message_id` change, the same rule
/// the legacy backend applies to the CLI's `message.id` (`session.rs`'s `AssistantText` arm).
/// `ProtoEvent::TextDelta` carries no message identity on the wire until capability
/// `text_delta_message_id`, so `before` is a no-op when `enabled` is `false` --
/// the capability this provider actually connected against, not a compile-time constant, since an
/// older sidecar must keep concatenating exactly as it always has.
///
/// Called once per raw proto event, before that event's own translation: only a `TextDelta` with
/// `Some(message_id)` can close the message before it, and only a `TurnStarted` clears the tracked
/// id (a new turn is already a new message, so there is nothing left to compare against). Every
/// other event -- `ThinkingDelta` included, despite carrying the same `message_id` field -- leaves
/// the tracked id untouched and never splits: thinking is not assistant text.
///
/// A subagent's reply is its own stream: its deltas never touch the main message's id, and each
/// subagent (by its `parent_tool_use_id`) is tracked on its own, closing its reply row at a change of
/// message id. A subagent's own tool call ends its reply, so it clears that subagent's id; a turn
/// start does not, since a background subagent goes on across turns. Nothing the translator sees says
/// a subagent is done (the result of its Agent call arrives at once for a background one), so the
/// tracked ids are bounded by recency instead: see `CHILD_REPLIES_KEPT`.
pub(crate) struct MessageSplit {
    enabled: bool,
    last_text: Option<String>,
    /// Whether the main reply with id `last_text` is still open for another text block: set by its text,
    /// cleared by a main-thread tool call and by a turn start. A subagent's reply is open while it has an
    /// entry in `children` (its own tool call removes it).
    main_open: bool,
    /// Per subagent (its call id, then the message id of the reply its stream has open), the one
    /// that sent a delta longest ago first.
    children: Vec<(String, String)>,
}

/// How many subagents' open replies one split tracks. A subagent that sent a delta recently is
/// never dropped for one that did not: past the bound the entry of the subagent silent longest goes,
/// which can only leave two replies of that one in a row if it speaks again.
const CHILD_REPLIES_KEPT: usize = 256;

impl MessageSplit {
    pub(crate) fn new(enabled: bool) -> Self {
        Self::resuming(enabled, None, false, Vec::new())
    }

    /// A split that goes on from another process's: `last_text` is the message id that split had
    /// translated last, and `children` the same for each subagent's open reply, so the first delta of
    /// a different message still opens a new one.
    pub(crate) fn resuming(
        enabled: bool,
        last_text: Option<String>,
        main_open: bool,
        children: Vec<(String, String)>,
    ) -> Self {
        Self {
            enabled,
            main_open: main_open && last_text.is_some(),
            last_text,
            children,
        }
    }

    /// The message id of each subagent's open reply, the longest silent first (see [`Self::resuming`]).
    pub(crate) fn child_replies(&self) -> &[(String, String)] {
        &self.children
    }

    /// Whether the main reply `last_text` names is still open for another text block.
    pub(crate) fn main_open(&self) -> bool {
        self.main_open
    }

    /// The message id of the last text delta translated, if any since the turn started.
    pub(crate) fn last_text(&self) -> Option<&str> {
        self.last_text.as_deref()
    }

    pub(crate) fn before(&mut self, event: &ProtoSessionEvent) -> Option<AgentDomainEvent> {
        if !self.enabled {
            return None;
        }
        match event.event.as_ref()? {
            ProtoEvent::TurnStarted(_) => {
                self.last_text = None;
                self.main_open = false;
                None
            }
            ProtoEvent::ToolCallStarted(started) => {
                match &started.parent_tool_use_id {
                    Some(parent) => self.children.retain(|(call, _)| call != parent),
                    None => self.main_open = false,
                }
                None
            }
            ProtoEvent::TextDelta(delta) => {
                let id = delta.message_id.as_ref()?;
                if let Some(parent) = &delta.parent_tool_use_id {
                    let previous = match self.children.iter().position(|(call, _)| call == parent) {
                        Some(at) => Some(self.children.remove(at).1),
                        None => {
                            if self.children.len() >= CHILD_REPLIES_KEPT {
                                self.children.remove(0);
                            }
                            None
                        }
                    };
                    self.children.push((parent.clone(), id.clone()));
                    return previous
                        .filter(|last| last != id)
                        .map(|_| AgentDomainEvent::SubagentFrame {
                            parent_tool_use_id: translate_322::bound(parent, 128),
                            frame: Box::new(AgentDomainEvent::AssistantMessageBoundary {
                                turn_id: translate_322::bound(&delta.turn_id, 128),
                            }),
                        });
                }
                let boundary = self.last_text.as_ref().is_some_and(|last| last != id).then(|| {
                    AgentDomainEvent::AssistantMessageBoundary {
                        turn_id: translate_322::bound(&delta.turn_id, 128),
                    }
                });
                self.last_text = Some(id.clone());
                self.main_open = true;
                boundary
            }
            _ => None,
        }
    }

    /// Puts [`TEXT_BLOCK_SEPARATOR`] in front of a `TextDelta` that starts a text block
    /// (`starts_block`, capability `text_block_start`) of the reply its stream has open: the same
    /// message id as that stream's last text, and no tool call since. The CLI draws each content block
    /// as its own row, so the blocks of one reply are paragraphs; glued, a table opening the second block
    /// is not a table. The history loader and the legacy backend apply the same rule to the blocks they
    /// see. A sidecar without the capability never sets `starts_block`, so its deltas are joined as they
    /// always were.
    ///
    /// Reads the state as it was before this event, so it is called before [`Self::before`] for the
    /// same event (which records it), and before the event is translated.
    pub(crate) fn separate_block(&self, event: &mut ProtoSessionEvent) {
        if !self.enabled {
            return;
        }
        let Some(ProtoEvent::TextDelta(delta)) = event.event.as_mut() else {
            return;
        };
        let (true, Some(id)) = (delta.starts_block, delta.message_id.as_ref()) else {
            return;
        };
        let open = match &delta.parent_tool_use_id {
            Some(parent) => self.children.iter().any(|(call, last)| call == parent && last == id),
            None => self.main_open && self.last_text.as_ref() == Some(id),
        };
        if open {
            delta.text.insert_str(0, TEXT_BLOCK_SEPARATOR);
        }
    }
}

/// Notes, once per session, a CLI permission mode that is stricter than `default` or not reported
/// at all. Neither closes the session -- a stricter mode still denies on a non-answer,
/// and an empty field is a sidecar older than it, neither a downgrade nor an all-clear -- but both
/// are worth one line, and `SessionReady` arrives every turn, so the line would otherwise repeat.
///
/// Per session, alongside `MessageSplit`, in the watch loop; `translate` itself stays pure.
///
/// On a session that asked for the CLI's auto mode the one line due is the fallback: the CLI runs
/// `default` instead, so Eitri's own policy answers its requests and none is deferred.
#[derive(Default)]
pub(crate) struct CliModeNote {
    expect: CliExpectation,
    noted: bool,
}

impl CliModeNote {
    pub(crate) fn new(expect: impl Into<CliExpectation>) -> Self {
        Self::resuming(expect, false)
    }

    /// A note that goes on from another process's, which may have printed its one line already.
    pub(crate) fn resuming(expect: impl Into<CliExpectation>, noted: bool) -> Self {
        Self {
            expect: expect.into(),
            noted,
        }
    }

    /// Whether the session's one line was printed.
    pub(crate) fn noted(&self) -> bool {
        self.noted
    }

    /// The line to print for this event, the first time one is due.
    pub(crate) fn observe(&mut self, event: &ProtoSessionEvent) -> Option<String> {
        let (reported, source, report) = match event.event.as_ref()? {
            ProtoEvent::SessionReady(ready) => (
                ready.permission_mode.as_str(),
                "SessionReady",
                classify_session_ready(ready, self.expect),
            ),
            ProtoEvent::PermissionModeChanged(changed) => (
                changed.permission_mode.as_str(),
                "PermissionModeChanged",
                classify_reported_cli_mode(&changed.permission_mode, self.expect.requested),
            ),
            _ => return None,
        };
        let line = match report {
            CliModeReport::Stricter => {
                format!("[permission] the CLI reports permission mode '{reported}' in {source}, not 'default'")
            }
            CliModeReport::Unreported => format!(
                "[permission] {source} reports no CLI permission mode (a sidecar older than the field): \
                 neither a downgrade nor an all-clear"
            ),
            CliModeReport::AutoUnavailable => format!(
                "[permission] the CLI reports permission mode '{reported}' in {source} although this session \
                 asked for its auto mode (unavailable to it): Eitri's own policy answers, nothing is deferred"
            ),
            // A plan session's `plan` is the mode it was asked into, and its steps are the projection's.
            CliModeReport::Default | CliModeReport::Auto | CliModeReport::Ungated | CliModeReport::Plan => return None,
        };
        if std::mem::replace(&mut self.noted, true) {
            return None;
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claude_runtime_protocol::v1::{
        ClientToolCall, ClientToolCallOutcome, ClientToolCallSettled, InitFingerprint, InitMcpServer, MatchedAskRule,
        PermissionModeChanged, PermissionOrigin as ProtoPermissionOrigin, PermissionOutcome as ProtoPermOutcome,
        PermissionRequested, PermissionResolved, ProviderNotice, SessionCloseReason, SessionClosed, SessionReady,
        TextDelta, ThinkingDelta, ToolCallCompleted, ToolCallStarted, TurnCompleted, TurnOutcome as ProtoTOutcome,
        TurnStarted,
    };

    /// The single event the old `Option`-returning `translate` gave, for the tests written against
    /// it. Every event but a tripping `SessionReady` still translates to at most one; that one is
    /// tested through `super::translate` itself.
    fn translate(event: ProtoSessionEvent) -> Option<AgentDomainEvent> {
        let mut out = super::translate(event, RequestedCliMode::Default);
        assert!(out.len() <= 1, "expected at most one event, got {out:?}");
        out.pop()
    }

    fn wrap(event: ProtoEvent) -> ProtoSessionEvent {
        ProtoSessionEvent {
            session_id: "sess-1".into(),
            sequence: 1,
            occurred_at: 0,
            turn_id: None,
            event: Some(event),
        }
    }

    #[test]
    fn session_opened_takes_its_session_id_from_the_envelope_not_the_inner_message() {
        // The inner field is deliberately given a DIFFERENT (and, per the real sidecar, wrong)
        // value here: Verdandi's kernel fills both inner fields with the Claude session UUID, so
        // trusting `SessionReady.session_id` collapses the sidecar's identity into Claude's. The
        // envelope is the authority for which session an event belongs to.
        let event = wrap(ProtoEvent::SessionReady(SessionReady {
            session_id: "claude-uuid-not-the-sidecars".into(),
            provider_session_id: "claude-uuid-not-the-sidecars".into(),
            model: "claude-sonnet-5".into(),
            cwd: "/tmp".into(),
            // The sidecar reports the permission mode actually in force, so the host can detect a
            // mode that differs from its request. Empty here means unreported: noted without tripping
            // the mode guard, leaving exactly one event for this test.
            permission_mode: String::new(),
            // account_identity, init_fingerprint: read by nothing in this test.
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::SessionOpened {
                session_id: "sess-1".into(), // the envelope's, set by `wrap`
                provider_session_id: "claude-uuid-not-the-sidecars".into(),
                model: "claude-sonnet-5".into(),
                cwd: "/tmp".into(),
            })
        );
    }

    fn cli_mode_report(permission_mode: &str, requested: RequestedCliMode) -> Vec<AgentDomainEvent> {
        super::translate(
            ProtoSessionEvent {
                event: Some(ProtoEvent::CliModeReported(
                    claude_runtime_protocol::v1::CliModeReported {
                        permission_mode: permission_mode.into(),
                    },
                )),
                ..Default::default()
            },
            requested,
        )
    }

    /// The move out of auto says two things in this order: what the CLI runs now, and that a live tab must
    /// follow.
    #[test]
    fn a_report_out_of_auto_is_the_new_mode_then_the_move() {
        assert_eq!(
            cli_mode_report("default", RequestedCliMode::Auto),
            [
                AgentDomainEvent::CliPermissionMode {
                    reported: "default".into()
                },
                AgentDomainEvent::CliLeftAuto,
            ]
        );
    }

    #[test]
    fn a_report_of_auto_on_an_auto_session_moves_nothing() {
        assert_eq!(
            cli_mode_report("auto", RequestedCliMode::Auto),
            [AgentDomainEvent::CliPermissionMode {
                reported: "auto".into()
            }]
        );
    }

    /// The report is judged by the rule `SessionReady` is: it can close a session, and it can never make a
    /// session that asked for `default` read as running auto.
    #[test]
    fn a_report_of_a_wider_mode_closes_the_session_as_session_ready_would() {
        for (reported, requested) in [
            ("auto", RequestedCliMode::Default),
            ("bypassPermissions", RequestedCliMode::Default),
            ("acceptEdits", RequestedCliMode::Default),
            ("bypassPermissions", RequestedCliMode::Auto),
            ("plan", RequestedCliMode::Auto),
            ("dontAsk", RequestedCliMode::Auto),
        ] {
            let got = cli_mode_report(reported, requested);
            assert!(
                matches!(got.as_slice(), [AgentDomainEvent::UngatedCliMode { .. }]),
                "{reported} on {requested:?}: {got:?}"
            );
        }
    }

    #[test]
    fn a_report_of_default_on_a_session_that_asked_for_it_says_nothing() {
        assert_eq!(cli_mode_report("default", RequestedCliMode::Default), []);
    }

    fn ready_with_effort(effort: &str) -> Vec<AgentDomainEvent> {
        super::translate(
            ProtoSessionEvent {
                event: Some(ProtoEvent::SessionReady(claude_runtime_protocol::v1::SessionReady {
                    model: "m".into(),
                    permission_mode: "default".into(),
                    effort: effort.into(),
                    ..Default::default()
                })),
                ..Default::default()
            },
            RequestedCliMode::Default,
        )
    }

    #[test]
    fn session_ready_reports_the_effort_it_carries_and_says_nothing_of_an_empty_one() {
        assert!(ready_with_effort("high").contains(&AgentDomainEvent::EffortReported {
            effort: Some("high".into())
        }));
        assert!(!ready_with_effort("")
            .iter()
            .any(|event| matches!(event, AgentDomainEvent::EffortReported { .. })));
    }

    /// Every protocol 3.22 arm reaches the domain in either CLI mode, inside or outside a turn.
    #[test]
    fn each_protocol_3_22_arm_reaches_the_domain() {
        use claude_runtime_protocol::v1 as wire;
        let cause = || wire::TurnCause {
            kind: wire::TurnCauseKind::Task as i32,
            task_id: Some("b1".into()),
            description: Some("a task".into()),
            ..Default::default()
        };
        let task = || wire::BackgroundTask {
            task_id: "b1".into(),
            kind: wire::TaskKind::Workflow as i32,
            description: "a task".into(),
            ..Default::default()
        };
        let arms = [
            ProtoEvent::TurnCauseUpdated(wire::TurnCauseUpdated {
                turn_id: "t1".into(),
                cause: Some(cause()),
            }),
            ProtoEvent::CliCycleStarted(wire::CliCycleStarted {
                turn_id: "t1".into(),
                cause: Some(cause()),
            }),
            ProtoEvent::BackgroundTasksChanged(wire::BackgroundTasksChanged { tasks: vec![task()] }),
            ProtoEvent::TaskEvent(wire::TaskEvent {
                edge: wire::TaskEdge::Notified as i32,
                task_id: "b1".into(),
                task: Some(task()),
                status: Some(wire::TaskStatus::Killed as i32),
                summary: Some("done".into()),
                workflow_progress: Some(wire::WorkflowProgress {
                    phases: vec![wire::WorkflowPhase {
                        index: 1,
                        title: "a phase".into(),
                        kind: "parallel".into(),
                    }],
                    agents: vec![wire::WorkflowAgent {
                        index: 1,
                        label: "an agent".into(),
                        phase_index: 1,
                        state: "running".into(),
                        ..Default::default()
                    }],
                }),
                ..Default::default()
            }),
            ProtoEvent::SessionNotice(wire::SessionNotice {
                kind: wire::SessionNoticeKind::RateLimit as i32,
                level: wire::NoticeLevel::Warning as i32,
                content: Some("a notice".into()),
                rate_status: Some(wire::RateLimitStatus::Rejected as i32),
                ..Default::default()
            }),
            ProtoEvent::ConversationReset(wire::ConversationReset {
                new_conversation_id: "c2".into(),
                trigger: Some("clear".into()),
            }),
            ProtoEvent::InteractionRequested(wire::InteractionRequested {
                interaction_id: "i1".into(),
                tool_use_id: "toolu_1".into(),
                kind: wire::InteractionKind::Question as i32,
                payload: Some(wire::interaction_requested::Payload::Questions(wire::QuestionSet {
                    questions: vec![wire::Question {
                        question: "Which?".into(),
                        header: "Pick".into(),
                        multi_select: false,
                        options: vec![wire::QuestionOption {
                            label: "A".into(),
                            ..Default::default()
                        }],
                    }],
                })),
                unsupported_reason: None,
            }),
            ProtoEvent::InteractionResolved(wire::InteractionResolved {
                interaction_id: "i1".into(),
                outcome: wire::InteractionOutcome::Answered as i32,
                ..Default::default()
            }),
        ];
        assert_eq!(arms.len(), 8, "one per arm 3.22 adds");
        for arm in arms {
            for requested in [RequestedCliMode::Default, RequestedCliMode::Auto] {
                for turn_id in [None, Some("t1".to_string())] {
                    let mut event = wrap(arm.clone());
                    event.turn_id = turn_id;
                    assert_eq!(super::translate(event, requested).len(), 1, "{arm:?}");
                }
            }
        }
    }

    #[test]
    fn turn_started_translates() {
        let event = wrap(ProtoEvent::TurnStarted(TurnStarted {
            turn_id: "turn-1".into(),
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::TurnStarted {
                turn_id: "turn-1".into()
            })
        );
    }

    #[test]
    fn text_delta_translates_with_text_kind() {
        let event = wrap(ProtoEvent::TextDelta(TextDelta {
            turn_id: "turn-1".into(),
            text: "hi".into(),
            // `text_delta_message_id` carries the message identity used to split text runs.
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::ContentDelta {
                turn_id: "turn-1".into(),
                kind: ContentKind::Text,
                text: "hi".into()
            })
        );
    }

    #[test]
    fn thinking_delta_translates_with_thinking_kind() {
        let event = wrap(ProtoEvent::ThinkingDelta(ThinkingDelta {
            turn_id: "turn-1".into(),
            text: "hmm".into(),
            // message_id: as TextDelta.message_id, read by nothing yet.
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::ContentDelta {
                turn_id: "turn-1".into(),
                kind: ContentKind::Thinking,
                text: "hmm".into()
            })
        );
    }

    #[test]
    fn tool_call_started_parses_input_json() {
        let event = wrap(ProtoEvent::ToolCallStarted(ToolCallStarted {
            turn_id: "turn-1".into(),
            tool_use_id: "tu-1".into(),
            name: "Bash".into(),
            input_json: r#"{"command":"echo hi"}"#.into(),
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::ToolCallStarted {
                turn_id: "turn-1".into(),
                tool_use_id: "tu-1".into(),
                name: "Bash".into(),
                input: serde_json::json!({"command": "echo hi"}),
            })
        );
    }

    #[test]
    fn tool_call_started_drops_the_event_on_unparseable_input_json() {
        let event = wrap(ProtoEvent::ToolCallStarted(ToolCallStarted {
            turn_id: "turn-1".into(),
            tool_use_id: "tu-1".into(),
            name: "Bash".into(),
            input_json: "not json".into(),
            ..Default::default()
        }));
        assert_eq!(translate(event), None);
    }

    #[test]
    fn tool_call_completed_drops_the_event_on_unparseable_content_json() {
        let event = wrap(ProtoEvent::ToolCallCompleted(ToolCallCompleted {
            turn_id: "turn-1".into(),
            tool_use_id: "tu-1".into(),
            content_json: "not json".into(),
            is_error: false,
            ..Default::default()
        }));
        assert_eq!(translate(event), None);
    }

    #[test]
    fn tool_call_completed_parses_content_json() {
        let event = wrap(ProtoEvent::ToolCallCompleted(ToolCallCompleted {
            turn_id: "turn-1".into(),
            tool_use_id: "tu-1".into(),
            content_json: r#""hi""#.into(),
            is_error: false,
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::ToolCallCompleted {
                turn_id: "turn-1".into(),
                tool_use_id: "tu-1".into(),
                content: serde_json::json!("hi"),
                is_error: false,
            })
        );
    }

    #[test]
    fn permission_requested_carries_tool_use_id_and_parses_input_json() {
        let event = wrap(ProtoEvent::PermissionRequested(PermissionRequested {
            permission_id: "perm-1".into(),
            tool_use_id: "tu-1".into(),
            tool_name: "Write".into(),
            input_json: "{}".into(),
            // `origin` UNSPECIFIED and no provider fields: what a sidecar older than the `provider_permission_prompts` capability sends.
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::PermissionRequested {
                permission_id: "perm-1".into(),
                tool_use_id: Some("tu-1".into()),
                tool_name: "Write".into(),
                input: serde_json::json!({}),
                provider_prompt: None,
            })
        );
    }

    /// A gate request whose input is not JSON still reaches the policy, as the raw text.
    #[test]
    fn permission_requested_with_unparseable_input_json_is_delivered_as_text() {
        let event = wrap(ProtoEvent::PermissionRequested(PermissionRequested {
            permission_id: "perm-1".into(),
            tool_use_id: "tu-1".into(),
            tool_name: "Bash".into(),
            input_json: "{\"command\": \"rm -rf".into(),
            ..Default::default()
        }));
        match translate(event) {
            Some(AgentDomainEvent::PermissionRequested {
                input, permission_id, ..
            }) => {
                assert_eq!(permission_id, "perm-1");
                assert_eq!(input, serde_json::Value::String("{\"command\": \"rm -rf".into()));
            }
            other => panic!("expected the request to be delivered, got {other:?}"),
        }
    }

    /// proto3 has no absent string, so a `tool_use_id` the provider never set arrives here as
    /// `""` rather than as a missing field -- and `Some("")` downstream is a link that matches any
    /// other record whose id is also `""`. The conformance test against the real sidecar asserts
    /// it always sends a genuine id, so this arm is not expected to fire in practice; it exists
    /// because the wire type cannot rule it out and "no link" is the honest reading if it ever
    /// does. See `projection::tool_use_link`, the single definition both backends share.
    #[test]
    fn an_unset_proto3_tool_use_id_arrives_as_an_empty_string_and_is_not_treated_as_a_link() {
        let event = wrap(ProtoEvent::PermissionRequested(PermissionRequested {
            permission_id: "perm-1".into(),
            tool_use_id: String::new(),
            tool_name: "Write".into(),
            input_json: "{}".into(),
            ..Default::default()
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::PermissionRequested {
                permission_id: "perm-1".into(),
                tool_use_id: None,
                tool_name: "Write".into(),
                input: serde_json::json!({}),
                provider_prompt: None,
            })
        );
    }

    /// A `PermissionRequested` the CLI itself raised: origin PROVIDER_PROMPT,
    /// with the CLI's own words carried verbatim into `provider_prompt` -- the reason sentence the
    /// card shows, the subject, the blocked path, and the user's ask rule when one forced it.
    fn provider_prompt_wire(origin: i32) -> PermissionRequested {
        PermissionRequested {
            permission_id: "perm-2".into(),
            tool_use_id: "toolu_01NqRA82mkgduq2VkbswcvQQ".into(),
            tool_name: "Write".into(),
            input_json: r#"{"file_path":"/p/.git/probe","content":"o3 2"}"#.into(),
            origin,
            provider_reason: Some(
                "Claude requested permissions to edit /p/.git/probe which is a sensitive file.".into(),
            ),
            provider_description: Some(".git/probe".into()),
            provider_blocked_path: Some("/p/.git/probe".into()),
            provider_matched_ask_rule: Some(MatchedAskRule {
                source: "projectSettings".into(),
                tool_name: "Write".into(),
                rule_content: Some(".git/**".into()),
            }),
        }
    }

    #[test]
    fn a_provider_prompt_carries_the_clis_own_words_verbatim() {
        let event = wrap(ProtoEvent::PermissionRequested(provider_prompt_wire(
            ProtoPermissionOrigin::ProviderPrompt as i32,
        )));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::PermissionRequested {
                permission_id: "perm-2".into(),
                tool_use_id: Some("toolu_01NqRA82mkgduq2VkbswcvQQ".into()),
                tool_name: "Write".into(),
                input: serde_json::json!({ "file_path": "/p/.git/probe", "content": "o3 2" }),
                provider_prompt: Some(crate::ProviderPrompt {
                    reason: Some(
                        "Claude requested permissions to edit /p/.git/probe which is a sensitive file.".into()
                    ),
                    description: Some(".git/probe".into()),
                    blocked_path: Some("/p/.git/probe".into()),
                    matched_ask_rule: Some(crate::MatchedAskRule {
                        source: "projectSettings".into(),
                        tool_name: "Write".into(),
                        rule_content: Some(".git/**".into()),
                    }),
                    unrecognized_origin: None,
                }),
            })
        );
    }

    /// Every provider field is optional on the wire; a provider prompt that carries none of them is
    /// still the CLI's own prompt, never the gate's -- origin alone decides.
    #[test]
    fn a_provider_prompt_without_any_provider_field_is_still_one() {
        let event = wrap(ProtoEvent::PermissionRequested(PermissionRequested {
            permission_id: "perm-3".into(),
            tool_use_id: "tu-3".into(),
            tool_name: "Write".into(),
            input_json: "{}".into(),
            origin: ProtoPermissionOrigin::ProviderPrompt as i32,
            ..Default::default()
        }));
        match translate(event) {
            Some(AgentDomainEvent::PermissionRequested { provider_prompt, .. }) => {
                assert_eq!(provider_prompt, Some(crate::ProviderPrompt::default()));
                // It names no reason, rule or path, so nothing tells it from the user's own rule.
                assert!(provider_prompt.unwrap().needs_its_own_card());
            }
            other => panic!("expected a PermissionRequested, got {other:?}"),
        }
    }

    /// The gate's own request, from a sidecar with the capability (HOOK) or from one older than the
    /// field (UNSPECIFIED, which the proto says to read as HOOK), is never a provider prompt -- and
    /// provider fields a HOOK request should not carry are not believed if it does.
    #[test]
    fn a_hook_request_and_an_older_sidecars_unspecified_origin_are_the_gates_own() {
        for origin in [ProtoPermissionOrigin::Hook, ProtoPermissionOrigin::Unspecified] {
            let event = wrap(ProtoEvent::PermissionRequested(provider_prompt_wire(origin as i32)));
            match translate(event) {
                Some(AgentDomainEvent::PermissionRequested { provider_prompt, .. }) => {
                    assert_eq!(provider_prompt, None, "{origin:?}");
                }
                other => panic!("{origin:?}: expected a PermissionRequested, got {other:?}"),
            }
        }
    }

    /// A value this client does not know (a newer sidecar's) fails toward the CLI's own prompt: that
    /// kind is never judged by the permission policy, and in Auto it is a card, so an unknown origin
    /// can never be auto-allowed by the classifier as though the gate had asked.
    #[test]
    fn an_unrecognized_origin_is_treated_as_the_clis_own_prompt() {
        let event = wrap(ProtoEvent::PermissionRequested(PermissionRequested {
            permission_id: "perm-4".into(),
            tool_use_id: "tu-4".into(),
            tool_name: "Read".into(),
            input_json: r#"{"file_path":"main.rs"}"#.into(),
            origin: 7,
            ..Default::default()
        }));
        match translate(event) {
            Some(AgentDomainEvent::PermissionRequested { provider_prompt, .. }) => {
                let prompt = provider_prompt.expect("an unknown origin is never the gate's own request");
                assert_eq!(prompt.unrecognized_origin, Some(7));
                // The same standing as the user's own ask rule: in Auto a card of its own, not
                // answered on an approval of the same call's gate card.
                assert!(prompt.needs_its_own_card());
            }
            other => panic!("expected a PermissionRequested, got {other:?}"),
        }
    }

    /// The shared link rule applies to a provider prompt too: an empty proto3 id is no link, so a
    /// prompt with one can never be matched against another request's empty id.
    #[test]
    fn a_provider_prompt_with_an_empty_tool_use_id_carries_no_link() {
        let mut wire = provider_prompt_wire(ProtoPermissionOrigin::ProviderPrompt as i32);
        wire.tool_use_id = String::new();
        match translate(wrap(ProtoEvent::PermissionRequested(wire))) {
            Some(AgentDomainEvent::PermissionRequested {
                tool_use_id,
                provider_prompt,
                ..
            }) => {
                assert_eq!(tool_use_id, None);
                assert!(provider_prompt.is_some());
            }
            other => panic!("expected a PermissionRequested, got {other:?}"),
        }
    }

    #[test]
    fn permission_resolved_translates_every_outcome_value() {
        let cases = [
            (ProtoPermOutcome::Allowed, PermissionOutcome::Allowed),
            (ProtoPermOutcome::Denied, PermissionOutcome::Denied),
            (
                ProtoPermOutcome::CancelledByInterrupt,
                PermissionOutcome::CancelledByInterrupt,
            ),
            (
                ProtoPermOutcome::CancelledBySessionClose,
                PermissionOutcome::CancelledBySessionClose,
            ),
            (ProtoPermOutcome::ProviderFailed, PermissionOutcome::ProviderFailed),
            (ProtoPermOutcome::Expired, PermissionOutcome::Expired),
            (ProtoPermOutcome::Deferred, PermissionOutcome::Deferred),
        ];
        for (proto_outcome, expected) in cases {
            let event = wrap(ProtoEvent::PermissionResolved(PermissionResolved {
                permission_id: "perm-1".into(),
                outcome: proto_outcome as i32,
            }));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::PermissionResolved {
                    permission_id: "perm-1".into(),
                    outcome: expected
                })
            );
        }
    }

    /// The usage half of this used to be named "...and_zeroes_usage", and asserted a `0.0`/`0` that
    /// the wire never sent. `None` is the honest translation of a `TurnCompleted` whose `usage` is
    /// unset (a kernel-synthesized one, or a result with no usable `modelUsage`), and asserting it
    /// here is what stops a placeholder creeping back in. The mapped case, now that Verdandi's
    /// `TurnUsage` exists, is `turn_completed_maps_turn_usage_and_keeps_an_absent_one_unknown`.
    #[test]
    fn turn_completed_translates_every_outcome_value_and_reports_usage_as_unknown() {
        let cases = [
            (ProtoTOutcome::Completed, TurnOutcome::Completed),
            (ProtoTOutcome::Interrupted, TurnOutcome::Interrupted),
            (ProtoTOutcome::Failed, TurnOutcome::Failed),
            (ProtoTOutcome::LimitReached, TurnOutcome::LimitReached),
        ];
        for (proto_outcome, expected) in cases {
            let event = wrap(ProtoEvent::TurnCompleted(TurnCompleted {
                turn_id: "turn-1".into(),
                outcome: proto_outcome as i32,
                result_text: "done".into(),
                is_error: false,
                stop_reason: Some("end_turn".into()),
                // The rest of the result's fields: `turn_completed_carries_why_a_turn_did_not_complete`.
                ..Default::default()
            }));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::TurnCompleted {
                    turn_id: "turn-1".into(),
                    outcome: expected,
                    result_text: "done".into(),
                    stop_reason: Some("end_turn".into()),
                    usage: None,
                    detail: TurnEndDetail::from_result(expected, false, "done", None, None, &[]),
                })
            );
        }
    }

    /// The shapes the SDK ends a turn with, as Verdandi relays them: what each leaves for the row the
    /// panel draws where the turn ended.
    #[test]
    fn turn_completed_carries_why_a_turn_did_not_complete() {
        let detail_of = |completed: TurnCompleted| match translate(wrap(ProtoEvent::TurnCompleted(completed))) {
            Some(AgentDomainEvent::TurnCompleted { detail, .. }) => detail,
            other => panic!("{other:?}"),
        };
        let detail = |reason: Option<&str>, api_error_status: Option<u32>, message: Option<&str>| TurnEndDetail {
            origin_kind: None,
            num_turns: None,
            reason: reason.map(str::to_string),
            api_error_status,
            message: message.map(str::to_string),
        };

        // A rejected token, as recorded from the real CLI: a "success" result whose text is the error.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::Failed as i32,
                result_text: "Failed to authenticate. API Error: 401 OAuth access token is invalid.".into(),
                is_error: true,
                terminal_reason: Some("api_error".into()),
                api_error_status: Some(401),
                result_subtype: Some("success".into()),
                ..Default::default()
            }),
            detail(
                Some("api_error"),
                Some(401),
                Some("Failed to authenticate. API Error: 401 OAuth access token is invalid.")
            )
        );
        // An error result: no text, the words are in `errors`.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::LimitReached as i32,
                is_error: true,
                terminal_reason: Some("max_turns".into()),
                result_subtype: Some("error_max_turns".into()),
                errors: vec!["Reached maximum number of turns (3)".into()],
                ..Default::default()
            }),
            detail(Some("max_turns"), None, Some("Reached maximum number of turns (3)"))
        );
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::LimitReached as i32,
                is_error: true,
                terminal_reason: Some("blocking_limit".into()),
                errors: vec!["usage limit reached".into(), "  ".into(), "try again later".into()],
                ..Default::default()
            }),
            detail(
                Some("blocking_limit"),
                None,
                Some("usage limit reached\ntry again later")
            )
        );
        // A turn a hook stopped is not an error, and its text is the reply, not a reason.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::Failed as i32,
                is_error: false,
                result_text: "I stopped where the hook asked me to.".into(),
                terminal_reason: Some("hook_stopped".into()),
                ..Default::default()
            }),
            detail(Some("hook_stopped"), None, None)
        );
        // An interrupt is the user's own doing: its diagnostics are not shown.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::Interrupted as i32,
                is_error: true,
                terminal_reason: Some("aborted_streaming".into()),
                result_subtype: Some("error_during_execution".into()),
                errors: vec!["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null".into()],
                ..Default::default()
            }),
            detail(Some("aborted_streaming"), None, None)
        );
        // The end Verdandi synthesizes when the CLI died mid-turn says nothing more.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::Failed as i32,
                is_error: true,
                ..Default::default()
            }),
            TurnEndDetail::default()
        );
        // A negative status is not an HTTP status.
        assert_eq!(
            detail_of(TurnCompleted {
                outcome: ProtoTOutcome::Failed as i32,
                api_error_status: Some(-1),
                ..Default::default()
            })
            .api_error_status,
            None
        );
        // A long message is cut, on a character boundary.
        let long = "é".repeat(crate::MAX_TURN_END_MESSAGE_CHARS + 50);
        let message = detail_of(TurnCompleted {
            outcome: ProtoTOutcome::Failed as i32,
            errors: vec![long],
            ..Default::default()
        })
        .message
        .unwrap();
        assert_eq!(message.chars().count(), crate::MAX_TURN_END_MESSAGE_CHARS + 1);
        assert!(message.ends_with('…'), "{message}");
    }

    /// Verdandi's `TurnUsage` (capability `turn_usage`) reaches the domain event whole: every token
    /// count, the cost, and the model that did the work. An unset `usage` stays unknown -- never a
    /// zero -- and a cost that is not a measurement (NaN) drops the whole figure.
    #[test]
    fn turn_completed_maps_turn_usage_and_keeps_an_absent_one_unknown() {
        use claude_runtime_protocol::v1::TurnUsage as ProtoTurnUsage;
        let with = |usage| {
            translate(wrap(ProtoEvent::TurnCompleted(TurnCompleted {
                turn_id: "t".into(),
                usage,
                ..Default::default()
            })))
        };
        let Some(AgentDomainEvent::TurnCompleted { usage, .. }) = with(Some(ProtoTurnUsage {
            input_tokens: 10,
            output_tokens: 20,
            cache_creation_input_tokens: 300,
            cache_read_input_tokens: 4000,
            total_cost_usd: 0.0421,
            model: "claude-sonnet-5".into(),
        })) else {
            panic!()
        };
        assert_eq!(
            usage,
            Some(UsageInfo {
                cost_reported: true,
                total_cost_usd: 0.0421,
                num_turns: None,
                tokens: Some(TokenUsage {
                    input: 10,
                    output: 20,
                    cache_creation: 300,
                    cache_read: 4000
                }),
                model: Some("claude-sonnet-5".into()),
            })
        );
        let Some(AgentDomainEvent::TurnCompleted { usage, .. }) = with(None) else {
            panic!()
        };
        assert_eq!(usage, None, "no TurnUsage is unknown, never zero");
        let Some(AgentDomainEvent::TurnCompleted { usage, .. }) = with(Some(ProtoTurnUsage {
            total_cost_usd: f64::NAN,
            ..Default::default()
        })) else {
            panic!()
        };
        assert_eq!(usage, None, "a non-finite cost is not a measurement");
    }

    /// The rest of `usage_from_proto`'s rule: a bad cost is dropped whole (no half a figure with the
    /// tokens kept), and an honest report is kept whole -- a zero cost is a cost, and proto3's empty
    /// `model` string is "no model", not a model called "".
    #[test]
    fn turn_usage_with_a_bad_cost_is_dropped_whole_and_an_honest_one_is_kept_whole() {
        use claude_runtime_protocol::v1::TurnUsage as ProtoTurnUsage;
        let usage_of = |u: ProtoTurnUsage| match translate(wrap(ProtoEvent::TurnCompleted(TurnCompleted {
            turn_id: "t".into(),
            usage: Some(u),
            ..Default::default()
        }))) {
            Some(AgentDomainEvent::TurnCompleted { usage, .. }) => usage,
            other => panic!("expected a TurnCompleted, got {other:?}"),
        };
        for bad in [-0.01, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            assert_eq!(
                usage_of(ProtoTurnUsage {
                    input_tokens: 5,
                    output_tokens: 6,
                    total_cost_usd: bad,
                    model: "claude-sonnet-5".into(),
                    ..Default::default()
                }),
                None,
                "cost {bad} must drop the whole figure, tokens and model included"
            );
        }
        assert_eq!(
            usage_of(ProtoTurnUsage {
                input_tokens: 7,
                cache_read_input_tokens: 9,
                total_cost_usd: 0.0,
                ..Default::default()
            }),
            Some(UsageInfo {
                cost_reported: true,
                total_cost_usd: 0.0,
                num_turns: None,
                tokens: Some(TokenUsage {
                    input: 7,
                    output: 0,
                    cache_creation: 0,
                    cache_read: 9
                }),
                model: None,
            }),
            "a zero cost is not a bad cost, and an empty model is None"
        );
    }

    #[test]
    fn session_closed_translates_every_reason_value_to_a_stable_string() {
        let cases = [
            (SessionCloseReason::ClosedByHost, "closed_by_host"),
            (SessionCloseReason::ProviderExited, "provider_exited"),
            (SessionCloseReason::ProviderFailed, "provider_failed"),
        ];
        for (proto_reason, expected) in cases {
            let event = wrap(ProtoEvent::SessionClosed(SessionClosed {
                reason: proto_reason as i32,
            }));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::SessionClosed {
                    reason: expected.to_string()
                })
            );
        }
    }

    /// Exactly one notice is read: the assistant message the CLI wrote while no turn of this client's
    /// was open. Every other notice, the same kind with another subtype or none included, is a
    /// diagnostic and becomes nothing.
    #[test]
    fn only_the_no_turn_in_progress_notice_becomes_a_domain_event() {
        let notice = |kind: &str, subtype: Option<&str>| {
            wrap(ProtoEvent::ProviderNotice(ProviderNotice {
                kind: kind.into(),
                subtype: subtype.map(Into::into),
            }))
        };
        assert_eq!(
            translate(notice("assistant", Some("no_turn_in_progress"))),
            Some(AgentDomainEvent::CliWorkUnseen)
        );
        for (kind, subtype) in [
            ("diagnostic", None),
            ("assistant", None),
            ("assistant", Some("something_else")),
            ("stream_event", Some("no_turn_in_progress")),
        ] {
            assert_eq!(translate(notice(kind, subtype)), None, "{kind} {subtype:?}");
        }
    }

    #[test]
    fn a_client_tool_call_keeps_its_envelope_sequence_and_an_empty_use_id_is_none() {
        let call = |tool_use_id: &str| ProtoSessionEvent {
            sequence: 41,
            ..wrap(ProtoEvent::ClientToolCall(ClientToolCall {
                call_id: "call-1".into(),
                tool_use_id: tool_use_id.into(),
                tool: "open_file".into(),
                arguments_json: r#"{"path":"a"}"#.into(),
            }))
        };
        let expected = |tool_use_id: Option<&str>| AgentDomainEvent::ClientToolCall {
            call_id: "call-1".into(),
            tool_use_id: tool_use_id.map(str::to_owned),
            tool: "open_file".into(),
            arguments_json: r#"{"path":"a"}"#.into(),
            sequence: 41,
        };
        assert_eq!(translate(call("")), Some(expected(None)));
        assert_eq!(translate(call("toolu_1")), Some(expected(Some("toolu_1"))));
    }

    /// Every outcome means the call is over, so nothing past the id reaches the host.
    #[test]
    fn a_settled_call_is_its_id_whatever_the_outcome() {
        for outcome in [ClientToolCallOutcome::Answered, ClientToolCallOutcome::TimedOut] {
            let event = wrap(ProtoEvent::ClientToolCallSettled(ClientToolCallSettled {
                call_id: "call-1".into(),
                outcome: outcome as i32,
            }));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::ClientToolCallSettled {
                    call_id: "call-1".into()
                })
            );
        }
    }

    #[test]
    fn session_ready_reports_its_servers_with_their_source() {
        let ready_with = |mcp_servers: Vec<InitMcpServer>| {
            wrap(ProtoEvent::SessionReady(SessionReady {
                provider_session_id: "claude-1".into(),
                model: "m".into(),
                cwd: "/tmp".into(),
                init_fingerprint: Some(InitFingerprint {
                    mcp_servers,
                    ..Default::default()
                }),
                ..Default::default()
            }))
        };
        let events = super::translate(
            ready_with(vec![
                InitMcpServer {
                    name: "eitri".into(),
                    status: "connected".into(),
                    source: "sdk".into(),
                },
                InitMcpServer {
                    name: "theirs".into(),
                    status: "failed".into(),
                    source: String::new(),
                },
            ]),
            RequestedCliMode::Default,
        );
        assert_eq!(
            events,
            [
                opened(),
                AgentDomainEvent::SessionServers {
                    servers: vec![
                        InitServer {
                            name: "eitri".into(),
                            status: "connected".into(),
                            source: "sdk".into(),
                        },
                        InitServer {
                            name: "theirs".into(),
                            status: "failed".into(),
                            source: String::new(),
                        },
                    ],
                },
            ]
        );
        // A report that lists none replaces an earlier list; a `SessionReady` with no report says nothing.
        assert_eq!(
            super::translate(ready_with(Vec::new()), RequestedCliMode::Default),
            [opened(), AgentDomainEvent::SessionServers { servers: Vec::new() }]
        );
        assert_eq!(super::translate(ready(""), RequestedCliMode::Default), [opened()]);
    }

    fn ready(permission_mode: &str) -> ProtoSessionEvent {
        wrap(ProtoEvent::SessionReady(SessionReady {
            session_id: "claude-1".into(),
            provider_session_id: "claude-1".into(),
            model: "m".into(),
            cwd: "/tmp".into(),
            permission_mode: permission_mode.into(),
            ..Default::default()
        }))
    }

    fn ready_with_kind(permission_mode: &str, kind: i32) -> ProtoSessionEvent {
        wrap(ProtoEvent::SessionReady(SessionReady {
            session_id: "claude-1".into(),
            provider_session_id: "claude-1".into(),
            model: "m".into(),
            cwd: "/tmp".into(),
            permission_mode: permission_mode.into(),
            cli_permission_mode_kind: kind,
            ..Default::default()
        }))
    }

    fn opened() -> AgentDomainEvent {
        AgentDomainEvent::SessionOpened {
            session_id: "sess-1".into(),
            provider_session_id: "claude-1".into(),
            model: "m".into(),
            cwd: "/tmp".into(),
        }
    }

    fn mode_changed(mode: ProtoPermissionMode, provider_mode: &str) -> ProtoSessionEvent {
        wrap(ProtoEvent::PermissionModeChanged(PermissionModeChanged {
            mode: mode as i32,
            permission_mode: provider_mode.into(),
            bypass_default_deny_applied: false,
        }))
    }

    /// A `SessionReady` whose CLI reports a mode less restrictive than `default` -- a project's
    /// own `permissions.defaultMode`, most likely -- opened a session that must be closed. Both are
    /// said, the opening first. An unknown value resolves toward stopping.
    #[test]
    fn a_session_ready_reporting_a_less_restrictive_mode_opens_and_trips() {
        for reported in ["bypassPermissions", "acceptEdits", "auto", "weird"] {
            assert_eq!(
                super::translate(ready(reported), RequestedCliMode::Default),
                vec![
                    opened(),
                    AgentDomainEvent::UngatedCliMode {
                        reported: reported.into(),
                        detail: "SessionReady".into(),
                    },
                ],
                "{reported}"
            );
        }
    }

    #[test]
    fn a_session_ready_in_default_a_stricter_mode_or_none_only_opens() {
        for reported in ["default", "plan", "dontAsk", ""] {
            assert_eq!(
                super::translate(ready(reported), RequestedCliMode::Default),
                vec![opened()],
                "{reported:?}"
            );
        }
    }

    /// This client never requests a mode switch, so `PermissionModeChanged` is unsolicited.
    /// `default` folds to a no-op; a less restrictive mode, named explicitly or through the
    /// BYPASS enum alone, closes the session.
    #[test]
    fn a_permission_mode_change_trips_unless_it_reports_default() {
        assert_eq!(
            super::translate(
                mode_changed(ProtoPermissionMode::Bypass, "bypassPermissions"),
                RequestedCliMode::Default
            ),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "bypassPermissions".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
        assert_eq!(
            super::translate(
                mode_changed(ProtoPermissionMode::Interactive, "acceptEdits"),
                RequestedCliMode::Default
            ),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "acceptEdits".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
        // A contradictory report fails closed on the enum.
        assert_eq!(
            super::translate(
                mode_changed(ProtoPermissionMode::Bypass, "default"),
                RequestedCliMode::Default
            ),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "BYPASS".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
        assert_eq!(
            super::translate(
                mode_changed(ProtoPermissionMode::Interactive, "default"),
                RequestedCliMode::Default
            ),
            vec![AgentDomainEvent::PermissionModeChanged {
                mode: crate::PermissionMode::Auto,
                provider_mode: "default".into(),
                floor_applied: false,
            }]
        );
        // And UNSPECIFIED never hides an ungated name.
        assert_eq!(
            super::translate(
                mode_changed(ProtoPermissionMode::Unspecified, "bypassPermissions"),
                RequestedCliMode::Default
            ),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "bypassPermissions".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
    }

    /// The sidecar reports a switch only after one was asked for, always naming the CLI's mode, and
    /// this client never asks: a change that names no mode is a peer breaking that rule, so what the
    /// CLI runs in afterwards is unknown. Closed whatever the enum says; BYPASS keeps its own word.
    #[test]
    fn a_mode_change_that_names_no_mode_trips_a_default_session() {
        for mode in [
            ProtoPermissionMode::Interactive,
            ProtoPermissionMode::VerdandiRules,
            ProtoPermissionMode::Unspecified,
        ] {
            assert_eq!(
                super::translate(mode_changed(mode, ""), RequestedCliMode::Default),
                vec![AgentDomainEvent::UngatedCliMode {
                    reported: "a mode switch".into(),
                    detail: "PermissionModeChanged".into(),
                }],
                "{mode:?}"
            );
        }
        assert_eq!(
            super::translate(mode_changed(ProtoPermissionMode::Bypass, ""), RequestedCliMode::Default),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "BYPASS".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
        let none = wrap(ProtoEvent::PermissionModeChanged(PermissionModeChanged::default()));
        assert_eq!(
            super::translate(none, RequestedCliMode::Default),
            vec![AgentDomainEvent::UngatedCliMode {
                reported: "a mode switch".into(),
                detail: "PermissionModeChanged".into(),
            }]
        );
    }

    /// A kind the sidecar stated reads as its string always read, for both requests.
    #[test]
    fn a_stated_kind_agrees_with_what_its_string_always_meant() {
        use CliPermissionModeKind as Kind;
        for (kind, reported) in [
            (Kind::Default, "default"),
            (Kind::AcceptEdits, "acceptEdits"),
            (Kind::Plan, "plan"),
            (Kind::BypassPermissions, "bypassPermissions"),
            (Kind::DontAsk, "dontAsk"),
            (Kind::Auto, "auto"),
            (Kind::Unknown, "weird"),
        ] {
            for requested in [RequestedCliMode::Default, RequestedCliMode::Auto] {
                assert_eq!(
                    super::translate(ready_with_kind(reported, kind as i32), requested),
                    super::translate(ready(reported), requested),
                    "{reported:?} under {requested:?}"
                );
            }
        }
    }

    /// A sidecar older than the field sends no kind, so the string decides, and an ungated mode from
    /// such a sidecar still closes the session.
    #[test]
    fn no_kind_leaves_the_string_to_decide() {
        let none = CliPermissionModeKind::Unspecified as i32;
        assert_eq!(
            super::translate(ready_with_kind("bypassPermissions", none), RequestedCliMode::Default),
            super::translate(ready("bypassPermissions"), RequestedCliMode::Default),
        );
        assert_eq!(
            super::translate(ready_with_kind("", none), RequestedCliMode::Default),
            [opened()],
            "no kind and no string is unreported, not a trip"
        );
    }

    /// A sidecar newer than this build can state a kind it does not know. That is not the same as no
    /// kind, whatever the string beside it says.
    #[test]
    fn a_kind_this_build_does_not_know_closes_the_session() {
        for reported in ["default", "", "plan"] {
            for requested in [RequestedCliMode::Default, RequestedCliMode::Auto] {
                assert_eq!(
                    super::translate(ready_with_kind(reported, 99), requested),
                    [
                        opened(),
                        AgentDomainEvent::UngatedCliMode {
                            reported: reported.into(),
                            detail: "SessionReady".into(),
                        },
                    ],
                    "{reported:?} under {requested:?}"
                );
            }
        }
    }

    /// The kind and the string come from one report, so a disagreement is a broken sidecar: the session
    /// closes on either request, whichever of the two looks harmless.
    #[test]
    fn a_kind_that_contradicts_the_string_closes_the_session() {
        use CliPermissionModeKind as Kind;
        for (kind, reported) in [
            (Kind::Default, "bypassPermissions"),
            (Kind::Plan, "default"),
            (Kind::Auto, "default"),
            (Kind::Default, ""),
            (Kind::BypassPermissions, "default"),
            (Kind::Unknown, "default"),
        ] {
            for requested in [RequestedCliMode::Default, RequestedCliMode::Auto] {
                assert_eq!(
                    super::translate(ready_with_kind(reported, kind as i32), requested),
                    [
                        opened(),
                        AgentDomainEvent::UngatedCliMode {
                            reported: reported.into(),
                            detail: "SessionReady".into(),
                        },
                    ],
                    "{kind:?} with {reported:?} under {requested:?}"
                );
            }
        }
    }

    /// The note reads the same report `translate` does, so a contradiction earns no note.
    #[test]
    fn the_note_reads_the_kind_too() {
        use CliPermissionModeKind as Kind;
        let mut note = CliModeNote::default();
        assert_eq!(note.observe(&ready_with_kind("plan", Kind::Default as i32)), None);
        assert!(note
            .observe(&ready_with_kind("plan", Kind::Plan as i32))
            .is_some_and(|line| line.contains("'plan'")));
    }

    /// Stricter and unreported modes are one line per session, not one per turn's `SessionReady`;
    /// `default` and the tripping ones earn none here (the trip is `translate`'s).
    #[test]
    fn a_stricter_or_unreported_mode_is_noted_once_per_session() {
        let mut note = CliModeNote::default();
        assert_eq!(note.observe(&ready("default")), None);
        assert_eq!(note.observe(&ready("bypassPermissions")), None);
        let line = note
            .observe(&ready("plan"))
            .expect("the first stricter report is noted");
        assert!(line.contains("'plan'") && line.contains("SessionReady"), "{line}");
        assert_eq!(note.observe(&ready("plan")), None, "once per session");
        assert_eq!(note.observe(&ready("")), None, "once per session, whatever the reason");

        let mut fresh = CliModeNote::default();
        let line = fresh.observe(&ready("")).expect("an unreported mode is noted too");
        assert!(line.contains("no CLI permission mode"), "{line}");
        let mut other = CliModeNote::default();
        assert!(other
            .observe(&mode_changed(ProtoPermissionMode::Interactive, "dontAsk"))
            .is_some_and(|l| l.contains("PermissionModeChanged")));
    }

    /// A session requesting CLI auto accepts `auto` and its `default` fallback and reports
    /// which was selected through `CliPermissionMode` for the answer path. Everything else
    /// opens and trips, including stricter modes and empty reports that default sessions only note.
    #[test]
    fn a_session_that_asked_for_auto_accepts_auto_or_default_and_trips_on_anything_else() {
        let auto = RequestedCliMode::Auto;
        for accepted in ["auto", "default"] {
            assert_eq!(
                super::translate(ready(accepted), auto),
                vec![
                    opened(),
                    AgentDomainEvent::CliPermissionMode {
                        reported: accepted.into()
                    }
                ],
                "{accepted}"
            );
        }
        for reported in ["bypassPermissions", "acceptEdits", "plan", "dontAsk", "", "weird"] {
            assert_eq!(
                super::translate(ready(reported), auto),
                vec![
                    opened(),
                    AgentDomainEvent::UngatedCliMode {
                        reported: reported.into(),
                        detail: "SessionReady".into(),
                    },
                ],
                "{reported:?}"
            );
        }
    }

    /// The other half: a session that did not ask for auto never says `CliPermissionMode`, so the
    /// answer path can never read an `auto` it did not ask for -- and `auto` there still trips (the
    /// tests above, on `RequestedCliMode::Default`).
    #[test]
    fn a_session_that_asked_for_default_never_reports_a_cli_permission_mode() {
        for reported in ["default", "plan", "dontAsk", "", "auto", "bypassPermissions"] {
            assert!(
                !super::translate(ready(reported), RequestedCliMode::Default)
                    .iter()
                    .any(|e| matches!(e, AgentDomainEvent::CliPermissionMode { .. })),
                "{reported:?}"
            );
        }
    }

    /// A session created with the CLI's auto mode refuses every switch, so any report of one closes
    /// it -- `default` included, which a `default` session folds as a no-op.
    #[test]
    fn any_permission_mode_change_on_an_auto_session_trips() {
        for (mode, name, expected) in [
            (ProtoPermissionMode::Interactive, "default", "default"),
            (ProtoPermissionMode::Bypass, "bypassPermissions", "bypassPermissions"),
            (ProtoPermissionMode::Unspecified, "", "a mode switch"),
        ] {
            assert_eq!(
                super::translate(mode_changed(mode, name), RequestedCliMode::Auto),
                vec![AgentDomainEvent::UngatedCliMode {
                    reported: expected.into(),
                    detail: "PermissionModeChanged".into(),
                }],
                "{mode:?} {name:?}"
            );
        }
    }

    /// The CLI's own refusal reaches the domain verbatim, tied to its call; proto3's empty strings
    /// are no id (the shared link rule), and the optional fields stay absent when the CLI gave none.
    #[test]
    fn a_permission_denied_carries_the_clis_words_and_its_call() {
        use claude_runtime_protocol::v1::PermissionDenied as ProtoPermissionDenied;
        let event = wrap(ProtoEvent::PermissionDenied(ProtoPermissionDenied {
            tool_use_id: "toolu_017CZ9vk9wjuHQmght9KZgQo".into(),
            tool_name: "Bash".into(),
            reason_type: Some("classifier".into()),
            reason: Some("[Git Destructive]".into()),
        }));
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::PermissionDenied {
                tool_use_id: Some("toolu_017CZ9vk9wjuHQmght9KZgQo".into()),
                tool_name: "Bash".into(),
                reason_type: Some("classifier".into()),
                reason: Some("[Git Destructive]".into()),
            })
        );
        let bare = wrap(ProtoEvent::PermissionDenied(ProtoPermissionDenied {
            tool_name: "Bash".into(),
            ..Default::default()
        }));
        assert_eq!(
            translate(bare),
            Some(AgentDomainEvent::PermissionDenied {
                tool_use_id: None,
                tool_name: "Bash".into(),
                reason_type: None,
                reason: None,
            })
        );
    }

    /// On an auto session the fallback to `default` is the one line due, once; `auto` itself earns
    /// none.
    #[test]
    fn an_auto_session_notes_its_fallback_to_default_once() {
        let mut note = CliModeNote::new(RequestedCliMode::Auto);
        assert_eq!(note.observe(&ready("auto")), None);
        let line = note.observe(&ready("default")).expect("the fallback is noted");
        assert!(
            line.contains("asked for its auto mode") && line.contains("'default'"),
            "{line}"
        );
        assert_eq!(note.observe(&ready("default")), None, "once per session");
    }

    #[test]
    fn a_tool_policy_violation_close_has_its_own_reason() {
        assert_eq!(
            translate_close_reason(SessionCloseReason::ToolPolicyViolation),
            "tool_policy_violation"
        );
    }

    fn text(turn: &str, id: Option<&str>, text: &str) -> ProtoSessionEvent {
        wrap(ProtoEvent::TextDelta(TextDelta {
            turn_id: turn.into(),
            text: text.into(),
            message_id: id.map(Into::into),
            ..Default::default()
        }))
    }

    fn boundary(turn: &str) -> Option<AgentDomainEvent> {
        Some(AgentDomainEvent::AssistantMessageBoundary { turn_id: turn.into() })
    }

    /// A delta as a sidecar with `text_block_start` sends it, run through the split as the watch does:
    /// `separate_block`, then `before`. Returns the text that goes on to translation.
    fn through(split: &mut MessageSplit, parent: Option<&str>, id: &str, text: &str, starts_block: bool) -> String {
        let mut event = wrap(ProtoEvent::TextDelta(TextDelta {
            turn_id: "t1".into(),
            text: text.into(),
            message_id: Some(id.into()),
            parent_tool_use_id: parent.map(Into::into),
            starts_block,
        }));
        split.separate_block(&mut event);
        split.before(&event);
        match event.event {
            Some(ProtoEvent::TextDelta(delta)) => delta.text,
            other => panic!("{other:?}"),
        }
    }

    fn tool_call(split: &mut MessageSplit, parent: Option<&str>) {
        let event = wrap(ProtoEvent::ToolCallStarted(ToolCallStarted {
            turn_id: "t1".into(),
            tool_use_id: "toolu_1".into(),
            name: "Bash".into(),
            parent_tool_use_id: parent.map(Into::into),
            ..Default::default()
        }));
        split.separate_block(&mut event.clone());
        split.before(&event);
    }

    #[test]
    fn a_second_text_block_of_the_open_reply_is_a_new_paragraph() {
        let mut split = MessageSplit::new(true);
        assert_eq!(
            through(&mut split, None, "msg_a", "Intro", true),
            "Intro",
            "the first block"
        );
        assert_eq!(
            through(&mut split, None, "msg_a", " line", false),
            " line",
            "more of the same block"
        );
        assert_eq!(
            through(&mut split, None, "msg_a", "| a |", true),
            "\n\n| a |",
            "the next block of the same reply"
        );
        assert_eq!(through(&mut split, None, "msg_a", "\n|---|", false), "\n|---|");
        let thinking = wrap(ProtoEvent::ThinkingDelta(ThinkingDelta {
            turn_id: "t1".into(),
            text: "hm".into(),
            message_id: Some("msg_a".into()),
            ..Default::default()
        }));
        split.before(&thinking);
        assert_eq!(
            through(&mut split, None, "msg_a", "After", true),
            "\n\nAfter",
            "a thinking block between does not close the reply"
        );
        assert_eq!(
            through(&mut split, None, "msg_b", "Next", true),
            "Next",
            "another message is a new reply, split by its boundary instead"
        );
    }

    #[test]
    fn a_tool_call_or_a_turn_start_closes_the_reply_for_the_next_block() {
        let mut split = MessageSplit::new(true);
        through(&mut split, None, "msg_a", "Checking", true);
        tool_call(&mut split, None);
        assert_eq!(through(&mut split, None, "msg_a", "Done", true), "Done");
        split.before(&wrap(ProtoEvent::TurnStarted(TurnStarted {
            turn_id: "t2".into(),
            ..Default::default()
        })));
        assert_eq!(through(&mut split, None, "msg_a", "Again", true), "Again");
    }

    #[test]
    fn without_starts_block_or_the_capability_blocks_join_as_before() {
        let mut split = MessageSplit::new(true);
        through(&mut split, None, "msg_a", "Intro", false);
        assert_eq!(
            through(&mut split, None, "msg_a", "| a |", false),
            "| a |",
            "an older sidecar"
        );
        let mut off = MessageSplit::new(false);
        through(&mut off, None, "msg_a", "Intro", true);
        assert_eq!(
            through(&mut off, None, "msg_a", "| a |", true),
            "| a |",
            "no message ids, no split"
        );
    }

    #[test]
    fn a_subagents_blocks_are_separated_in_its_own_reply_only() {
        let mut split = MessageSplit::new(true);
        through(&mut split, None, "main", "Main", true);
        assert_eq!(
            through(&mut split, Some("p1"), "c1", "Sub", true),
            "Sub",
            "its first block"
        );
        assert_eq!(through(&mut split, Some("p1"), "c1", "| a |", true), "\n\n| a |");
        assert_eq!(
            through(&mut split, Some("p2"), "c1", "Other", true),
            "Other",
            "another subagent's first block, whatever its message id"
        );
        assert_eq!(
            through(&mut split, None, "main", "| m |", true),
            "\n\n| m |",
            "the main reply is still open"
        );
        tool_call(&mut split, Some("p1"));
        assert_eq!(
            through(&mut split, Some("p1"), "c1", "Done", true),
            "Done",
            "its tool call closed its reply"
        );
    }

    #[test]
    fn a_split_that_goes_on_after_a_move_keeps_the_handed_over_reply_open_or_closed() {
        let mut split = MessageSplit::resuming(true, Some("msg_a".into()), true, vec![("p1".into(), "c1".into())]);
        assert_eq!(through(&mut split, None, "msg_a", "| a |", true), "\n\n| a |");
        assert_eq!(through(&mut split, Some("p1"), "c1", "| b |", true), "\n\n| b |");
        let mut fresh = MessageSplit::resuming(true, None, true, Vec::new());
        assert_eq!(through(&mut fresh, None, "msg_a", "First", true), "First");
        let mut closed = MessageSplit::resuming(true, Some("msg_a".into()), false, Vec::new());
        assert_eq!(
            through(&mut closed, None, "msg_a", "Done", true),
            "Done",
            "a reply a tool call closed before the move stays closed"
        );
    }

    #[test]
    fn a_new_message_id_closes_the_message_before_it() {
        let mut split = MessageSplit::new(true);
        assert_eq!(
            split.before(&text("t1", Some("msg_a"), "After the table.")),
            None,
            "the first text opens"
        );
        assert_eq!(
            split.before(&text("t1", Some("msg_a"), " more")),
            None,
            "same message continues"
        );
        assert_eq!(split.before(&text("t1", Some("msg_b"), "TURN-1-DONE")), boundary("t1"));
        assert_eq!(split.before(&text("t1", None, "x")), None, "no id says nothing");
    }

    #[test]
    fn a_turn_starts_fresh_and_thinking_never_splits() {
        let mut split = MessageSplit::new(true);
        split.before(&text("t1", Some("msg_a"), "a"));
        assert_eq!(
            split.before(&wrap(ProtoEvent::TurnStarted(TurnStarted {
                turn_id: "t2".into(),
                ..Default::default()
            }))),
            None
        );
        assert_eq!(
            split.before(&text("t2", Some("msg_c"), "b")),
            None,
            "a new turn is already a new message"
        );
        let thinking = wrap(ProtoEvent::ThinkingDelta(ThinkingDelta {
            turn_id: "t2".into(),
            text: "…".into(),
            message_id: Some("msg_d".into()),
            ..Default::default()
        }));
        assert_eq!(split.before(&thinking), None);
    }

    fn child_text(parent: &str, id: &str, text: &str) -> ProtoSessionEvent {
        wrap(ProtoEvent::TextDelta(TextDelta {
            turn_id: "t1".into(),
            text: text.into(),
            message_id: Some(id.into()),
            parent_tool_use_id: Some(parent.into()),
            ..Default::default()
        }))
    }

    fn child_boundary(parent: &str) -> Option<AgentDomainEvent> {
        Some(AgentDomainEvent::SubagentFrame {
            parent_tool_use_id: parent.into(),
            frame: Box::new(AgentDomainEvent::AssistantMessageBoundary { turn_id: "t1".into() }),
        })
    }

    #[test]
    fn a_subagents_new_message_id_closes_its_reply_without_touching_the_main_one() {
        let mut split = MessageSplit::new(true);
        assert_eq!(split.before(&text("t1", Some("main"), "a")), None);
        assert_eq!(
            split.before(&child_text("p1", "c1", "First reply.")),
            None,
            "its first reply opens"
        );
        assert_eq!(
            split.before(&child_text("p1", "c1", " more")),
            None,
            "the same message continues"
        );
        assert_eq!(
            split.before(&child_text("p1", "c2", "Second reply.")),
            child_boundary("p1"),
            "another message of the same subagent"
        );
        assert_eq!(
            split.before(&child_text("p2", "c9", "Other.")),
            None,
            "another subagent has its own reply"
        );
        assert_eq!(
            split.before(&text("t1", Some("main"), "b")),
            None,
            "the main message went on"
        );
        assert_eq!(split.last_text(), Some("main"));
    }

    #[test]
    fn a_subagents_tool_call_ends_its_reply_and_a_turn_start_does_not() {
        let mut split = MessageSplit::new(true);
        split.before(&child_text("p1", "c1", "First reply."));
        split.before(&wrap(ProtoEvent::ToolCallStarted(ToolCallStarted {
            turn_id: "t1".into(),
            tool_use_id: "inner".into(),
            parent_tool_use_id: Some("p1".into()),
            ..Default::default()
        })));
        assert_eq!(
            split.before(&child_text("p1", "c2", "After the call.")),
            None,
            "a tool call already closed the row"
        );
        split.before(&wrap(ProtoEvent::TurnStarted(TurnStarted {
            turn_id: "t2".into(),
            ..Default::default()
        })));
        assert_eq!(
            split.before(&child_text("p1", "c3", "In the next turn.")),
            child_boundary("p1"),
            "a background subagent's reply goes on across turns"
        );
    }

    #[test]
    fn two_replies_of_one_subagent_with_no_call_between_are_two_rows() {
        let mut split = MessageSplit::new(true);
        let mut state = crate::AgentSessionProjection::default();
        state.apply(&AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        for event in [
            wrap(ProtoEvent::ToolCallStarted(ToolCallStarted {
                turn_id: "t1".into(),
                tool_use_id: "p1".into(),
                name: "Agent".into(),
                input_json: "{}".into(),
                ..Default::default()
            })),
            child_text("p1", "c1", "First reply."),
            child_text("p1", "c2", "Second reply."),
        ] {
            let mut events: Vec<_> = split.before(&event).into_iter().collect();
            events.extend(super::translate(event, RequestedCliMode::Default));
            for event in &events {
                state.apply(event);
            }
        }
        let rows: Vec<_> = state.tool_calls[0]
            .children
            .as_ref()
            .unwrap()
            .transcript
            .iter()
            .map(|row| row.text.as_str())
            .collect();
        assert_eq!(rows, ["First reply.", "Second reply."]);
    }

    #[test]
    fn finished_subagents_do_not_cost_a_live_one_its_split() {
        let mut split = MessageSplit::new(true);
        for at in 0..300 {
            let call = format!("done-{at}");
            assert_eq!(split.before(&child_text(&call, "only", "Its reply.")), None);
        }
        assert!(split.child_replies().len() <= CHILD_REPLIES_KEPT);
        assert_eq!(split.before(&child_text("live", "l1", "First reply.")), None);
        assert_eq!(
            split.before(&child_text("live", "l2", "Second reply.")),
            child_boundary("live")
        );
        let mut state = crate::AgentSessionProjection::default();
        state.apply(&AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        let mut split = MessageSplit::new(true);
        for call in (0..300)
            .map(|at| format!("done-{at}"))
            .chain(std::iter::once("live".to_string()))
        {
            let ids: &[&str] = if call == "live" { &["l1", "l2"] } else { &["only"] };
            for (at, id) in ids.iter().enumerate() {
                let event = child_text(&call, id, &format!("{call} reply {at}."));
                let mut events: Vec<_> = split.before(&event).into_iter().collect();
                events.extend(super::translate(event, RequestedCliMode::Default));
                for event in &events {
                    state.apply(event);
                }
            }
        }
        let live = state.tool_calls.iter().find(|call| call.tool_use_id == "live").unwrap();
        assert_eq!(live.children.as_ref().unwrap().transcript.len(), 2);
    }

    #[test]
    fn past_the_bound_only_the_subagent_silent_longest_is_forgotten() {
        let mut split = MessageSplit::new(true);
        for at in 0..CHILD_REPLIES_KEPT {
            split.before(&child_text(&format!("p{at}"), "a", "x"));
        }
        split.before(&child_text("newest", "a", "x"));
        assert_eq!(split.child_replies().len(), CHILD_REPLIES_KEPT);
        assert_eq!(split.before(&child_text("p1", "b", "y")), child_boundary("p1"));
        assert_eq!(split.before(&child_text("p0", "b", "y")), None, "the oldest entry went");
    }

    #[test]
    fn the_subagent_replies_a_watch_hands_over_are_the_ones_the_next_watch_splits_on() {
        let mut split = MessageSplit::new(true);
        split.before(&child_text("p1", "c1", "First reply."));
        let mut resumed = MessageSplit::resuming(true, None, false, split.child_replies().to_vec());
        assert_eq!(
            resumed.before(&child_text("p1", "c2", "Second reply.")),
            child_boundary("p1")
        );
    }

    #[test]
    fn without_the_capability_nothing_splits() {
        let mut split = MessageSplit::new(false);
        split.before(&text("t1", Some("msg_a"), "a"));
        assert_eq!(split.before(&text("t1", Some("msg_b"), "b")), None);
    }

    /// Both kinds of delivery are deliveries: folded into the running turn, or run as a turn of its
    /// own after it. The text is left for the provider, which kept what the user typed.
    #[test]
    fn a_delivered_message_translates_whether_or_not_it_joined_the_running_turn() {
        for (turn, into_running_turn) in [("t1", true), ("t2", false)] {
            let event = wrap(ProtoEvent::UserMessageDelivered(
                claude_runtime_protocol::v1::UserMessageDelivered {
                    client_message_id: "eitri-1-0".into(),
                    turn_id: turn.into(),
                    into_running_turn,
                },
            ));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::UserMessageDelivered {
                    client_message_id: "eitri-1-0".into(),
                    turn_id: turn.into(),
                    text: String::new(),
                })
            );
        }
    }

    #[test]
    fn a_dropped_message_translates_with_a_reason_the_held_note_can_show() {
        let cases = [
            (UserMessageDropReason::Cancelled, "Claude cancelled it"),
            (UserMessageDropReason::Discarded, "Claude discarded it"),
            (UserMessageDropReason::Refused, "Claude refused it"),
            (
                UserMessageDropReason::SessionClosed,
                "the session ended before Claude read it",
            ),
            (UserMessageDropReason::Unspecified, "Claude did not take it"),
        ];
        for (reason, words) in cases {
            let event = wrap(ProtoEvent::UserMessageDropped(
                claude_runtime_protocol::v1::UserMessageDropped {
                    client_message_id: "eitri-1-0".into(),
                    reason: reason as i32,
                },
            ));
            assert_eq!(
                translate(event),
                Some(AgentDomainEvent::UserMessageDropped {
                    client_message_id: "eitri-1-0".into(),
                    reason: words.into(),
                })
            );
        }
        // A reason a newer sidecar adds reads as the unspecified one.
        let event = wrap(ProtoEvent::UserMessageDropped(
            claude_runtime_protocol::v1::UserMessageDropped {
                client_message_id: "eitri-1-0".into(),
                reason: 99,
            },
        ));
        assert!(matches!(
            translate(event),
            Some(AgentDomainEvent::UserMessageDropped { reason, .. }) if reason == "Claude did not take it"
        ));
    }

    /// The CLI's list becomes the menu's rows: an argument hint is the row's hint (none when empty),
    /// aliases add no rows, and the list is bounded like an ACP agent's (a name with whitespace or an
    /// invisible character is dropped, a repeated name keeps its first entry, one leading `/` goes).
    #[test]
    fn the_command_list_translates_into_bounded_menu_rows() {
        let command =
            |name: &str, description: &str, hint: &str, aliases: &[&str]| claude_runtime_protocol::v1::SlashCommand {
                name: name.into(),
                description: description.into(),
                argument_hint: hint.into(),
                aliases: aliases.iter().map(|a| a.to_string()).collect(),
            };
        let event = wrap(ProtoEvent::CommandsUpdated(
            claude_runtime_protocol::v1::CommandsUpdated {
                commands: vec![
                    command("compact", "Clear history but keep a summary", "[instructions]", &[]),
                    command("clear", "Clear the conversation", "", &["reset", "new"]),
                    command("my-skill", "A user skill\nover two lines", "<file>", &[]),
                    command("/review", "Review a pull request", "", &[]),
                    command("bad name", "dropped", "", &[]),
                    command("hid\u{200b}den", "dropped", "", &[]),
                    command("compact", "a repeat", "", &[]),
                ],
            },
        ));
        let row = |name: &str, description: &str, hint: Option<&str>| crate::SlashCommand {
            name: name.into(),
            description: description.into(),
            hint: hint.map(str::to_string),
        };
        assert_eq!(
            translate(event),
            Some(AgentDomainEvent::CommandsAvailable {
                commands: vec![
                    row("compact", "Clear history but keep a summary", Some("[instructions]")),
                    row("clear", "Clear the conversation", None),
                    row("my-skill", "A user skill over two lines", Some("<file>")),
                    row("review", "Review a pull request", None),
                ],
            })
        );
        // An empty list is a list: the CLI offers nothing, and the menu falls back to nothing reported.
        let empty = wrap(ProtoEvent::CommandsUpdated(
            claude_runtime_protocol::v1::CommandsUpdated { commands: Vec::new() },
        ));
        assert_eq!(
            translate(empty),
            Some(AgentDomainEvent::CommandsAvailable { commands: Vec::new() })
        );
    }
}
