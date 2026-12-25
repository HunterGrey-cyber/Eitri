//! A backend starting for a tab: late, resumed, handed off or refused, and the mode a tab can still be switched to.
#![cfg(test)]

use super::*;

/// A connect finishing after its tab closes is never installed elsewhere; the closed tab's
/// receiver returns the backend for shutdown.
#[test]
fn a_late_start_for_a_closed_tab_is_returned_for_shutdown() {
    let dir = workspace("tabs-late-start");
    let mut set = set();
    let keep = set.active();
    let doomed = set.open(AgentId::Claude);
    let (tx, result_rx) = mpsc::channel();
    set.get_mut(doomed).unwrap().backend = TabBackend::Starting(PendingStart {
        request_id: "req-1".into(),
        result_rx,
        first_turn: None,
        resume: None,
        resumed_title: None,
        resumed_name: None,
    });
    assert_eq!(set.running_count(), 1, "a connect counts as running");
    let closed = set.remove(doomed).unwrap();
    let (_provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    assert!(set.collect_starts().is_empty(), "no tab in the set was waiting for it");
    assert!(set.tabs().iter().all(|t| t.live().is_none()));
    assert_eq!(set.active(), keep);
    let TabBackend::Starting(pending) = closed.tab.backend else {
        panic!("the closed tab kept its pending start")
    };
    let mut orphan = pending.result_rx.try_recv().unwrap().map_err(|e| e.message).unwrap();
    orphan.shutdown();
}

/// A resumed record's rename wins over its title and becomes the tab's own `name`, also used
/// in the `prefix ,` detail popover. A rename made while connecting is newer and wins over both.
#[test]
fn a_resume_installs_the_records_rename_as_the_tabs_name_unless_renamed_meanwhile() {
    let dir = workspace("tabs-resume-name");
    let mut set = set();
    let first = set.active();
    let tx = starting(&mut set, first, Some("fix the parser"), Some("parser work"));
    tx.send(Ok(live(&dir).1)).unwrap();
    set.collect_starts();
    let tab = set.get(first).unwrap();
    assert_eq!(tab.name.as_deref(), Some("parser work"));
    assert_eq!(tab.session.title.as_deref(), Some("fix the parser"));
    assert_eq!(tab.label_name(), "parser work");

    let second = set.open(AgentId::Claude);
    let tx = starting(&mut set, second, Some("fix the parser"), Some("parser work"));
    set.rename(second, "mine");
    tx.send(Ok(live(&dir).1)).unwrap();
    set.collect_starts();
    assert_eq!(set.get(second).unwrap().name.as_deref(), Some("mine"));
    shut_down_all(&mut set);
}

/// `react` acts only when `arrived` grows. The window total must not decrease on session install,
/// reset or tab close, or a simultaneous card in another tab could fail to raise it.
#[test]
fn the_windows_arrived_count_never_goes_down() {
    let dir = workspace("tabs-arrived");
    let mut set = set();
    let first = set.active();
    set.get_mut(first).unwrap().attention.observe(&[write("p1")], false);
    assert_eq!(set.attention().arrived, 1);

    let tx = starting(&mut set, first, None, None);
    tx.send(Ok(live(&dir).1)).unwrap();
    set.collect_starts();
    assert_eq!(set.attention().pending, 0, "a new session holds no card");
    assert_eq!(set.attention().arrived, 1, "installing a session kept the count");

    let second = set.open(AgentId::Claude);
    set.get_mut(second).unwrap().attention.observe(&[write("p2")], false);
    set.get_mut(second).unwrap().backend = TabBackend::Failed { reason: "x".into() };
    set.reset(second).unwrap();
    assert_eq!(set.attention().arrived, 2, "a reset kept the count");
    set.remove(second).unwrap();
    assert_eq!(set.attention().arrived, 2, "a close kept the count");
    shut_down_all(&mut set);
}

#[test]
fn a_new_session_starts_with_no_per_session_state() {
    let dir = workspace("tabs-fresh-session");
    let mut set = set();
    let id = set.active();
    let (_, backend) = live(&dir);
    let tab = set.get_mut(id).unwrap();
    tab.backend = TabBackend::Live(backend);
    tab.session.title = Some("old title".into());
    tab.session.title_from_record = true;
    tab.attention.observe(&[write("old-card")], false);
    tab.session.turn_trace = Some(crate::turn_trace::TurnTrace::started_now());
    tab.session.reported_start_failure = true;
    tab.session
        .rule_offers
        .insert("old-card".into(), agent::PrefixRule::parse("Bash(ls *)").unwrap());
    tab.session.rule_offers_seen.push("old-card".into());
    tab.session.was_running = true;
    let call = CandidateCall {
        tool_name: "Write".into(),
        input: serde_json::json!({"file_path": "old.rs"}),
    };
    tab.session.note_ledger.record(
        "old-call".into(),
        NoteCandidate::Rule {
            rule: "Bash(ls *)".into(),
            call: call.clone(),
        },
    );
    tab.session
        .note_ledger
        .record("old-call".into(), NoteCandidate::AutoEdit(call));
    tab.session.creates_file_unsent.insert("old-call".into());
    tab.session.turn_clock = Some(("old-turn".into(), 1));
    tab.session.turn_times_unsent = 1;
    tab.session.host_answered.insert("old-card".into());
    tab.session
        .human_allowed
        .record("old-call", "Write", &serde_json::json!({}));
    tab.session
        .note_ledger
        .record("old-call".into(), NoteCandidate::PromptNote("old note".into()));
    tab.session.user_answered.insert("old-card".into());
    let TabBackend::Live(mut backend) = std::mem::replace(&mut tab.backend, TabBackend::NotStarted) else {
        unreachable!()
    };
    backend.shutdown();
    let tx = starting(&mut set, id, None, None);
    tx.send(Ok(live(&dir).1)).unwrap();
    assert!(matches!(
        set.collect_starts().as_slice(),
        [StartCollected::Installed { .. }]
    ));
    let tab = set.get(id).unwrap();
    assert!(tab.session.human_allowed.is_empty());
    assert!(tab.session.title.is_none());
    assert!(!tab.session.title_from_record);
    assert_eq!(tab.attention.attention().pending, 0);
    assert!(!tab.attention.attention().unread);
    assert!(tab.session.turn_trace.is_none());
    assert!(!tab.session.reported_start_failure);
    assert!(tab.session.rule_offers.is_empty());
    assert!(tab.session.rule_offers_seen.is_empty());
    assert!(!tab.session.was_running);
    assert!(tab.session.note_ledger.is_empty());
    assert!(tab.session.creates_file_unsent.is_empty());
    assert!(tab.session.turn_clock.is_none());
    assert_eq!(tab.session.turn_times_unsent, 0);
    assert!(tab.session.host_answered.is_empty());
    assert!(tab.session.user_answered.is_empty());
    shut_down_all(&mut set);
}

/// The tiers are named as the start begins, and the user may type and queue while the backend
/// connects; installing the backend must not throw any of that away.
#[test]
fn a_tab_keeps_what_it_gathered_while_its_backend_started() {
    let dir = workspace("tabs-kept-while-starting");
    let mut set = set();
    let id = set.active();
    let tx = starting(&mut set, id, None, None);
    set.queue_message(
        id,
        "queued while starting",
        "queued while starting".into(),
        1,
        true,
        PromptOrigin::Typed,
    )
    .unwrap();
    let tab = set.get_mut(id).unwrap();
    tab.session.project_tiers = Some(agent::setting_sources::ProjectTrust::Untrusted);
    tab.session.stale = true;
    tab.session.queue_error = Some("refused flush".into());
    tab.session.queue_note = Some("held note".into());
    tab.replace_draft("typed while starting".into());
    tab.session.left_view = Some(ViewId::BASE);
    tx.send(Ok(live(&dir).1)).unwrap();
    assert!(matches!(
        set.collect_starts().as_slice(),
        [StartCollected::Installed { .. }]
    ));
    let tab = set.get(id).unwrap();
    assert!(matches!(tab.backend(), TabBackend::Live(_)));
    assert_eq!(
        tab.session.project_tiers,
        Some(agent::setting_sources::ProjectTrust::Untrusted)
    );
    assert_eq!(tab.session.left_view, Some(ViewId::BASE));
    assert!(tab.session.stale);
    assert_eq!(
        tab.session.queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        ["queued while starting"]
    );
    assert_eq!(tab.session.queue_error.as_deref(), Some("refused flush"));
    assert_eq!(tab.session.queue_note.as_deref(), Some("held note"));
    assert_eq!(tab.session.draft, "typed while starting");
    shut_down_all(&mut set);
}

#[test]
fn a_handed_off_tab_keeps_its_resume_command_and_title_across_a_pump() {
    let dir = workspace("tabs-handoff-pump");
    let mut set = set();
    let id = set.active();
    let tab = set.get_mut(id).unwrap();
    tab.backend = TabBackend::Live(live(&dir).1);
    tab.session.title = Some("continue this conversation".into());
    let command =
        agent::handoff::ClaudeResumeCommand::for_session(dir.to_str().unwrap(), "1857dcd5-973b-46a2").unwrap();
    let mut backend = set.take_for_handoff(id).unwrap().into_backend();
    backend.shutdown();
    set.retire_done(id);
    set.get_mut(id).unwrap().last_handoff = Some(command);
    let before = set.active_state_payloads();
    for _ in 0..2 {
        set.pump_views(&dir, &|_| true);
    }
    let tab = set.get(id).unwrap();
    assert!(matches!(tab.backend, TabBackend::NotStarted));
    assert_eq!(tab.session.title.as_deref(), Some("continue this conversation"));
    assert_eq!(
        tab.last_handoff.as_ref().unwrap().provider_session_id(),
        "1857dcd5-973b-46a2"
    );
    assert_eq!(set.active_state_payloads(), before);
}

#[test]
fn a_finished_start_installs_into_its_own_tab_with_its_first_turn() {
    let dir = workspace("tabs-install");
    let mut set = set();
    let first = set.active();
    let second = set.open(AgentId::Claude);
    set.rename(first, "docs");
    let (tx, result_rx) = mpsc::channel();
    set.get_mut(first).unwrap().backend = TabBackend::Starting(PendingStart {
        request_id: "req-7".into(),
        result_rx,
        first_turn: Some(FirstTurn {
            typed_by_person: true,
            wire: "ctx\n\nhi".into(),
            typed: "hi".into(),
            shell_line: false,
            attachments: Vec::new(),
        }),
        resume: None,
        resumed_title: None,
        resumed_name: None,
    });
    let (_provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    let collected = set.collect_starts();
    assert!(matches!(
        collected.as_slice(),
        [StartCollected::Installed { tab, request_id, first_turn: Some(turn), .. }]
            if *tab == first && request_id == "req-7" && turn.typed == "hi"
    ));
    assert!(set.get(first).unwrap().live().is_some());
    assert_eq!(set.active(), second, "installing does not switch tabs");

    let (tx, result_rx) = mpsc::channel();
    set.get_mut(second).unwrap().backend = TabBackend::Starting(PendingStart {
        request_id: "req-8".into(),
        result_rx,
        first_turn: None,
        resume: None,
        resumed_title: None,
        resumed_name: None,
    });
    drop(tx);
    let collected = set.collect_starts();
    assert!(matches!(collected.as_slice(), [StartCollected::Failed { tab, .. }] if *tab == second));
    assert!(
        matches!(set.get(second).unwrap().backend, TabBackend::Failed { .. }),
        "failures stay in their tab"
    );
    assert_eq!(set.get(second).unwrap().wire_state(), TabStateWire::Failed);
    assert!(
        set.get(first).unwrap().live().is_some(),
        "and the other tab is untouched"
    );
    shut_down_all(&mut set);
}

#[test]
fn a_resume_of_a_session_open_in_a_tab_switches_to_it_and_one_held_elsewhere_is_refused() {
    let dir = workspace("tabs-resume-route");
    let mut set = set();
    let holder = set.active();
    let (provider, backend) = live(&dir);
    set.get_mut(holder).unwrap().backend = TabBackend::Live(backend);
    provider.open_session("claude-open", &dir);
    until("the session id", || {
        set.get(holder).unwrap().provider_session_id().is_some()
    });
    assert_eq!(set.open_sessions(), vec![(AgentId::Claude, "claude-open".to_string())]);
    let other = set.open(AgentId::Claude);

    assert_eq!(
        set.route_resume(other, &AgentId::Claude, "claude-open", true),
        ResumeRoute::SwitchTo(holder)
    );
    assert_eq!(set.active(), holder, "switched, nothing started");
    // Session ids are each agent's own: another agent's session of the same id is not this one.
    assert_eq!(
        set.route_resume(other, &AgentId::Codex, "claude-open", false),
        ResumeRoute::StartIn(other),
        "another agent's session of the same id is resumed, not switched to"
    );
    set.select(holder);
    assert_eq!(
        set.route_resume(holder, &AgentId::Claude, "claude-elsewhere", true),
        ResumeRoute::Refuse("open in another window".to_string())
    );
    assert_eq!(
        set.route_resume(other, &AgentId::Claude, "claude-free", false),
        ResumeRoute::StartIn(other),
        "an empty tab takes it"
    );
    let before = set.tabs().len();
    let ResumeRoute::StartIn(new_tab) = set.route_resume(holder, &AgentId::Claude, "claude-free", false) else {
        panic!("a busy tab resumes into a new one")
    };
    assert_ne!(new_tab, holder);
    assert_eq!(set.tabs().len(), before + 1);
    shut_down_all(&mut set);
}

/// Entering bypass asks for confirmation both before and after a session starts. A live active
/// Auto tab receives `Confirm`, just like an empty tab; leaving bypass is immediate in either state.
#[test]
fn a_rename_is_normalized_and_the_mode_can_still_be_switched_after_the_session_starts() {
    let dir = workspace("tabs-rename-mode");
    let mut set = set();
    let tab = set.active();
    assert!(set.rename(tab, "  docs  "));
    assert_eq!(set.get(tab).unwrap().label_name(), "docs");
    assert!(set.rename(tab, ""));
    assert_eq!(set.get(tab).unwrap().name, None);
    assert!(!set.rename(TabId(99), "x"));

    // Before the session starts (NotStarted, auto), entering bypass asks and confirming also
    // moves the window default, so a fresh tab inherits bypass without another question.
    let first_plan = plan(set.cycle_mode(tab, ViewId::BASE));
    assert_eq!(first_plan.scope, BypassScope::Tab(tab));
    assert_eq!(
        set.confirm_bypass(first_plan.scope, first_plan.nonce, ViewId::BASE),
        Ok(ConfirmOutcome::Entered { approved: 0 })
    );
    assert_eq!(
        set.default_mode(),
        SessionModeChoice::Bypass,
        "new tabs take the remembered mode"
    );
    let next = set.open(AgentId::Claude);
    assert_eq!(set.get(next).unwrap().mode, SessionModeChoice::Bypass);

    let (_provider, backend) = live(&dir);
    set.get_mut(tab).unwrap().backend = TabBackend::Live(backend);
    // Leaving bypass works even when `next`, rather than `tab`, is on screen.
    // Only entering bypass requires the tab to be active.
    assert_eq!(
        set.cycle_mode(tab, ViewId::BASE),
        Ok(ModeCycle::Changed(SessionModeChoice::Manual)),
        "leaving bypass on a live tab moves at once, to manual"
    );
    // Manual -> auto moves at once too, and needs no tab on screen.
    assert_eq!(
        set.cycle_mode(tab, ViewId::BASE),
        Ok(ModeCycle::Changed(SessionModeChoice::Auto))
    );
    // Entering bypass again asks just as before the session existed, once `tab` is active again.
    set.select(tab);
    let second_plan = plan(set.cycle_mode(tab, ViewId::BASE));
    assert_eq!(second_plan.scope, BypassScope::Tab(tab));
    shut_down_all(&mut set);
}

/// A history with one restored prompt, as a resume's connect worker hands it over.
fn restored_history(prompt: &str) -> agent::AgentSessionProjection {
    let mut history = agent::AgentSessionProjection::default();
    history.user_prompts.push(agent::UserPromptRecord {
        seq: 1,
        text: prompt.into(),
        delivered: false,
        attachments: Vec::new(),
    });
    history
}

fn snapshot_of(payloads: &[String]) -> Option<serde_json::Value> {
    payloads
        .iter()
        .map(|payload| serde_json::from_str::<serde_json::Value>(payload).unwrap())
        .find(|envelope| envelope["kind"] == "snapshot")
}

/// A resume's history arriving before its session is live is drawn once, as an early snapshot under the
/// starting tab; the backend that installs replaces it with its own, and says the page already drew it.
#[test]
fn a_resumes_early_history_is_drawn_while_it_starts_and_replaced_when_it_installs() {
    let dir = workspace("tabs-early-history");
    let mut set = set();
    let tab = set.active();
    let tx = starting(&mut set, tab, None, None);
    let (early, arriving) = early_history_channel();
    set.expect_early_history(tab, arriving);
    assert!(set.collect_early_histories().is_empty(), "nothing has arrived");
    assert!(
        snapshot_of(&set.state_payloads(tab)).is_none(),
        "a start with no history draws none"
    );

    early.deliver(restored_history("what changed yesterday?"));
    assert_eq!(set.collect_early_histories(), vec![tab]);
    assert!(set.collect_early_histories().is_empty(), "reported once");
    let snapshot = snapshot_of(&set.state_payloads(tab)).expect("the early history is drawn");
    assert_eq!(snapshot["early"], true);
    assert_eq!(snapshot["state"]["userPrompts"][0]["text"], "what changed yesterday?");
    assert_eq!(
        set.get(tab).unwrap().wire_state(),
        TabStateWire::Starting,
        "the tab is still starting"
    );

    tx.send(Ok(live(&dir).1)).unwrap();
    assert!(matches!(
        set.collect_starts().as_slice(),
        [StartCollected::Installed { early: true, .. }]
    ));
    let snapshot = snapshot_of(&set.state_payloads(tab)).expect("the session's own snapshot");
    assert!(
        snapshot.get("early").is_none(),
        "the backend's projection replaced the early one"
    );
    shut_down_all(&mut set);
}

/// A start that fails drops its early history: no session took it up, and the failed tab draws none.
#[test]
fn a_failed_start_drops_its_early_history() {
    let mut set = set();
    let tab = set.active();
    let tx = starting(&mut set, tab, None, None);
    let (early, arriving) = early_history_channel();
    set.expect_early_history(tab, arriving);
    early.deliver(restored_history("an old question"));
    set.collect_early_histories();
    tx.send(Err(BackendError {
        message: "the provider refused the resume".into(),
        benign: false,
    }))
    .unwrap();
    assert!(matches!(
        set.collect_starts().as_slice(),
        [StartCollected::Failed { .. }]
    ));
    assert!(snapshot_of(&set.state_payloads(tab)).is_none());
}

/// A history arriving for a start that is no longer the tab's (a new start began) is not drawn.
#[test]
fn a_new_start_draws_no_history_of_the_one_before() {
    let mut set = set();
    let tab = set.active();
    let _tx = starting(&mut set, tab, None, None);
    let (early, arriving) = early_history_channel();
    set.expect_early_history(tab, arriving);
    let (_tx2, result_rx) = mpsc::channel();
    set.start(
        tab,
        PendingStart {
            request_id: "req-2".into(),
            result_rx,
            first_turn: None,
            resume: Some("another".into()),
            resumed_title: None,
            resumed_name: None,
        },
    );
    early.deliver(restored_history("the earlier start's"));
    assert!(set.collect_early_histories().is_empty());
    assert!(snapshot_of(&set.state_payloads(tab)).is_none());
}

fn queue_typed(set: &mut TabSet, tab: TabId, text: &str) {
    assert!(set
        .queue_message(tab, text, text.into(), 1, true, agent::PromptOrigin::Typed)
        .is_ok());
}

fn refused() -> StartResult {
    Err(BackendError {
        message: "the provider refused the resume".into(),
        benign: false,
    })
}

/// A message typed while a resume starts goes to that session once it is live, and to nothing before.
#[test]
fn a_message_queued_while_a_resume_starts_goes_to_that_session_once_it_is_live() {
    let dir = workspace("tabs-early-queue-live");
    let mut set = set();
    let tab = set.active();
    let tx = starting(&mut set, tab, None, None);
    queue_typed(&mut set, tab, "and the tests?");
    assert!(set.flush_queue(tab).is_none(), "nothing is live to take it");
    let (provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    set.collect_starts();
    let flush = set.flush_queue(tab).expect("the queue goes to the resumed session");
    assert!(flush.outcome.is_ok());
    assert_eq!(provider.turns(), vec!["and the tests?".to_string()]);
    shut_down_all(&mut set);
}

/// A resume by hand that is refused keeps what was typed while it started in the failed tab's queue, sent to
/// nothing; `r` returns it as the draft, and the fresh session started there takes none of it by itself.
#[test]
fn a_message_queued_while_a_refused_resume_started_is_never_sent_to_a_fresh_session() {
    let dir = workspace("tabs-early-queue-refused");
    let mut set = set();
    let tab = set.active();
    let tx = starting(&mut set, tab, None, None);
    queue_typed(&mut set, tab, "for the old session");
    tx.send(refused()).unwrap();
    set.collect_starts();
    assert_eq!(set.get(tab).unwrap().session.queue.len(), 1, "still shown, not sent");
    assert!(set.flush_queue(tab).is_none());

    set.reset(tab).unwrap();
    let t = set.get(tab).unwrap();
    assert!(t.session.queue.is_empty());
    assert_eq!(t.draft(), "for the old session");
    let tx = starting(&mut set, tab, None, None);
    let (provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    set.collect_starts();
    assert!(set.flush_queue(tab).is_none(), "the fresh session is given nothing");
    assert!(provider.turns().is_empty());
    shut_down_all(&mut set);
}

/// A restore whose resume is refused hands its tab back empty: what was typed while it started comes back as
/// that composer's draft, ahead of what the draft held, and a fresh session started there takes none of it.
#[test]
fn a_message_queued_while_a_refused_restore_started_comes_back_as_the_draft() {
    let dir = workspace("tabs-early-queue-restore");
    let mut set = set();
    let tab = set.active();
    let tx = starting(&mut set, tab, None, None);
    queue_typed(&mut set, tab, "first");
    set.set_draft(tab, "still typing");
    tx.send(refused()).unwrap();
    set.collect_starts();
    set.discard_failed_restore(tab, Some((SessionModeChoice::Auto, AgentId::Claude)));
    let t = set.get(tab).unwrap();
    assert_eq!(t.wire_state(), TabStateWire::NotStarted);
    assert!(
        t.session.queue.is_empty(),
        "nothing is left queued for a session that never came back"
    );
    assert_eq!(t.draft(), "first\n\nstill typing");

    let tx = starting(&mut set, tab, None, None);
    let (provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    set.collect_starts();
    assert!(set.flush_queue(tab).is_none(), "the fresh session is given nothing");
    assert!(provider.turns().is_empty());
    shut_down_all(&mut set);
}

/// A refused restored tab the restore made is closed: what was typed in it goes to the composer on screen, after
/// what that holds, and is sent nowhere.
#[test]
fn a_message_queued_in_a_refused_restored_tab_that_closes_goes_to_the_composer_on_screen() {
    let dir = workspace("tabs-early-queue-closed");
    let mut set = set();
    let shown = set.active();
    let (provider, backend) = live(&dir);
    set.get_mut(shown).unwrap().backend = TabBackend::Live(backend);
    set.set_draft(shown, "mine");
    let other = set.open(AgentId::Claude);
    set.select(shown);
    let tx = starting(&mut set, other, None, None);
    queue_typed(&mut set, other, "for the refused one");
    tx.send(refused()).unwrap();
    set.collect_starts();
    set.discard_failed_restore(other, None);
    assert!(set.get(other).is_none());
    let t = set.get(shown).unwrap();
    assert_eq!(t.draft(), "mine\n\nfor the refused one");
    assert!(t.session.queue.is_empty());
    assert!(set.flush_queue(shown).is_none());
    assert!(provider.turns().is_empty(), "the session on screen was sent nothing");
    shut_down_all(&mut set);
}

/// A `!` line handed back with words typed as a prompt comes after them, wherever the two are joined: ahead of them,
/// Enter would run the words as part of the line.
#[test]
fn a_bang_line_handed_back_never_leads_words_typed_as_a_prompt() {
    let mut set = set();
    let tab = set.active();
    let _tx = starting(&mut set, tab, None, None);
    queue_typed(&mut set, tab, "!sleep 60");
    queue_typed(&mut set, tab, "fix it");
    set.set_draft(tab, "make clean");
    set.get_mut(tab).unwrap().backend = TabBackend::NotStarted;
    assert!(set.queue_back_to_draft(tab));
    assert_eq!(set.get(tab).unwrap().draft(), "fix it\n\nmake clean\n\n!sleep 60");

    // `r` on an ended or failed tab.
    let ended = set.open(AgentId::Claude);
    let _tx = starting(&mut set, ended, None, None);
    queue_typed(&mut set, ended, "!sleep 60");
    set.set_draft(ended, "make clean");
    set.get_mut(ended).unwrap().backend = TabBackend::Failed { reason: "test".into() };
    set.reset(ended).unwrap();
    assert_eq!(set.get(ended).unwrap().draft(), "make clean\n\n!sleep 60");

    // A refused restore's queue given to the tab on screen, whose box holds a line not sent yet.
    set.select(tab);
    set.set_draft(tab, "!ls");
    let other = set.open(AgentId::Claude);
    set.select(tab);
    let tx = starting(&mut set, other, None, None);
    queue_typed(&mut set, other, "for the refused one");
    tx.send(refused()).unwrap();
    set.collect_starts();
    set.discard_failed_restore(other, None);
    assert_eq!(set.get(tab).unwrap().draft(), "for the refused one\n\n!ls");
}

/// A start that will not happen hands its queue back as the draft; a fresh session started after is given none of it.
#[test]
fn a_queue_handed_back_as_the_draft_is_never_sent_to_a_fresh_session() {
    let dir = workspace("tabs-queue-back");
    let mut set = set();
    let tab = set.active();
    let _tx = starting(&mut set, tab, None, None);
    queue_typed(&mut set, tab, "for the old session");
    set.set_draft(tab, "still typing");
    set.get_mut(tab).unwrap().backend = TabBackend::NotStarted;
    assert!(set.queue_back_to_draft(tab));
    assert!(!set.queue_back_to_draft(tab), "nothing is left to hand back");
    let t = set.get(tab).unwrap();
    assert!(t.session.queue.is_empty());
    assert_eq!(t.draft(), "for the old session\n\nstill typing");
    let tx = starting(&mut set, tab, None, None);
    let (provider, backend) = live(&dir);
    tx.send(Ok(backend)).unwrap();
    set.collect_starts();
    assert!(set.flush_queue(tab).is_none());
    assert!(provider.turns().is_empty());
    shut_down_all(&mut set);
}
