//! The panel's tick: every tab's backend drained in one pass, what that pass owes the pages sent once it is
//! collected, and when the next one is due.

use super::*;

/// What the tick's first step drained from the backends for the rest of the tick: each stream payload
/// with the view whose page it goes to, and what the second step answers.
pub(super) struct Pumped {
    pub(super) streams: Vec<(ViewId, Stream)>,
    pub(super) turn_ended: Vec<TabId>,
    pub(super) offers_changed: Vec<TabId>,
    pub(super) queue_changed: Vec<TabId>,
    pub(super) review_hints: Vec<eitri_core::turn_review::ReviewHint>,
}

/// The tick's first step: the start notes, every connect and handoff that finished, every session that
/// never opened, the teardowns that returned, and every tab's
/// backend drained (`TabSet::pump_views`). A tab the CLI-mode tripwire failed is shut down off this
/// thread, as a closed tab's is, and the shutdown denies what is still pending in it; a tab on screen in
/// some page also says why there, as a session that never opened does.
pub(super) fn tick_collect(state: &mut AgentPanelState, screen: &Screen, out: &mut Outbox) -> Pumped {
    let notes = state.start_notes.drain();
    out.send_all(ViewId::BASE, notes);
    collect_pending_starts(state, screen, out);
    restore_once_released(state, screen, out);
    collect_pending_handoffs(state, out);
    inbound::collect_task_commands(state, out);
    super::path_menu::poll(state, out);
    super::path_lookup::poll(state, out);
    super::symbol_lookup::poll(state, out);
    report_sessions_that_never_opened(state, screen, out);
    for tab in state.retiring.poll() {
        state.tabs.retire_done(tab);
    }
    // A closed tab's remote start that failed may have kept the stop of the sidecar it left running.
    if state.retiring.take_failed_connect() {
        state.remote_stops.send_now();
    }
    super::hand_over::poll(state, out);
    collect_history(state, out);
    // The project root travels in because the permission policy judges `Read`/`Grep`/`Glob`
    // paths against it -- see `AgentBackend::answer_what_needs_no_human`. A view counts as
    // mapped only while its page is live and on screen.
    poll_permission_sends(state, out);
    super::remote_sessions::note_server_roots(state);
    let project_dir = state.project_dir.clone();
    let pumped = state.tabs.pump_views(&project_dir, &|view| screen.shows(view));
    super::remote_tabs::tick(state, out);
    // Whose first text each payload carries, kept with it: the cadence may release it after
    // the tab, or that tab's turn, has changed (`panel_pacer::FirstText`).
    let mut streams: Vec<(ViewId, Stream)> = Vec::new();
    if let Some(payload) = pumped.active_payload {
        let active = state.tabs.active();
        let first_text = if pumped.first_text {
            first_text_of(&state.tabs, active)
        } else {
            None
        };
        streams.push((ViewId::BASE, (payload, first_text, pumped.active_class)));
    }
    for shown in pumped.view_payloads {
        let first_text = if shown.first_text {
            first_text_of(&state.tabs, shown.tab)
        } else {
            None
        };
        streams.push((shown.view, (shown.payload, first_text, shown.class)));
    }
    for tripped in pumped.tripped {
        let shown = state.shown_in(tripped.tab);
        state.retiring.backend(tripped.retired);
        if let Some(view) = shown {
            out.send(view, serialize_error_for_js(tripped.tab, &tripped.reason));
        }
    }
    Pumped {
        streams,
        turn_ended: pumped.turn_ended,
        offers_changed: pumped.offers_changed,
        queue_changed: pumped.queue_changed,
        review_hints: pumped.review_hints,
    }
}

/// The tick's second step, after the streams went through each page's cadence: what the pump said
/// changed, then every poll, then each page's `tabs` and `hello` if what they describe changed, the
/// attention, and the extra views left holding no tab.
pub(super) fn tick_send(
    state: &mut AgentPanelState,
    screen: &Screen,
    pumped: Pumped,
    attention_before: eitri_core::attention::Attention,
    out: &mut Outbox,
) {
    // A message put into a turn was read (its row went out above) or is held again.
    for tab in state.tabs.tabs() {
        if let Some(view) = state.page_of(tab.id) {
            if let Some(payload) = tab.send_sync_payload(true) {
                out.send(view, payload);
            }
        }
    }
    for tab in pumped.queue_changed {
        send_queue(state, tab, out);
    }
    // Prompts a linked window held until its presence marked their turns as running, and a remote tab's whose
    // provider call has answered.
    for sent in state.tabs.poll_turn_sends(std::time::Instant::now()) {
        apply_sent(state, screen, sent, out);
    }
    // A Stop that met a send the agent refused as busy put that send's text back in its draft: the page puts it in
    // its box as it does for a Stop during the wait.
    for (tab, texts) in state.tabs.take_stopped_sends() {
        if let Some(view) = state.page_of(tab) {
            out.send(
                view,
                eitri_core::agent_bridge::serialize_queue_taken_for_js(tab, &texts),
            );
        }
    }
    // A remote tab's interrupts whose provider call has answered: each owes its command, if its page is there.
    for done in state.tabs.poll_interrupts() {
        apply_interrupt_done(state, screen, done, out);
    }
    // The `!` lines that ended: each row went into its session, and its report goes out as a turn.
    for ended in state.tabs.poll_shell_lines() {
        let tab = ended.tab;
        match ended.flush {
            Some(flush) => apply_flush(state, screen, tab, flush, out),
            None => send_queue(state, tab, out),
        }
        if let (Some(text), Some(view)) = (ended.put_back, state.page_of(tab)) {
            out.send(
                view,
                eitri_core::agent_bridge::serialize_shell_put_back_for_js(tab, &text),
            );
        }
    }
    // A held message whose tab left without `close_tab`, which answers it (the window closing), is
    // answered by no one.
    let tabs = &state.tabs;
    state.owed.retain(|_, answer| match answer.what {
        Owed::HeldPrompt(tab) => tabs.send_is_held(tab),
        _ => true,
    });
    // A turn ended in these tabs; their queued messages go out now, and the window hears of each end.
    for tab in pumped.turn_ended {
        out.effect(Effect::TurnEnded);
        if let Some(flush) = state.tabs.flush_queue(tab) {
            apply_flush(state, screen, tab, flush, out);
        }
    }
    // A message a refused send left goes into the turn its tab now shows running; one typed behind a
    // card goes out once the card is answered.
    for tab in state.tabs.steer_waiting(super::inbound::now_ms()) {
        send_queue(state, tab, out);
    }
    for (tab, flush) in state.tabs.release_after_card() {
        apply_flush(state, screen, tab, flush, out);
    }
    // A turn's end snapshot landed: the status band's hint, in the page of the hint's tab's view. A
    // page that has not said `ready` (still loading, or reloading) has nothing to show it, so it
    // waits here for the page; the review itself is asked for by `c`, never by this.
    forget_hints_of_running_or_closed_tabs(state);
    let review_hints = hints_to_keep(state.review_hint, pumped.review_hints);
    keep_newest_hint_per_tab(&mut state.review_hints, review_hints);
    let hints = take_hints_for_ready_pages(state);
    if !hints.is_empty() {
        let sent: Vec<_> = hints.iter().map(|(_, hint)| hint.clone()).collect();
        keep_shown_hints(&mut state.shown_hints, &sent);
    }
    for (view, hint) in &hints {
        out.send(*view, eitri_core::agent_bridge::serialize_review_hint_for_js(hint));
    }
    // The agent's edits drawn in the editor as they land: before the flow's own tick, which takes what the editor
    // answers to them.
    poll_live_review(state);
    // A shown tab's offers changed (a card arrived or went): its page's third buttons follow.
    for tab in pumped.offers_changed {
        let payload = state.page_of(tab).and_then(|view| {
            state.tabs.get(tab).map(|t| {
                (
                    view,
                    eitri_core::agent_bridge::serialize_rule_offers_for_js(t.id, &t.session.rule_offers),
                )
            })
        });
        if let Some((view, payload)) = payload {
            out.send(view, payload);
        }
    }
    send_context_if_changed(state, out);
    poll_scratch_edits(state, out);
    poll_review_jobs(state, out);
    for (view, payload) in state.tabs.poll_history() {
        if state.ready(view) {
            out.send(view, payload);
        }
    }
    poll_question_sends(state, out);
    super::plan_glue::poll_plan_sends(state, out);
    super::plan_glue::poll_planning_switches(state, out);
    super::plan_glue::check_plan_transitions(state, out);
    super::inbound::poll_attachments(state, out);
    super::remote_entry::poll_remote(state, screen, out);
    super::editor_glue::poll(state, out);
    poll_proposal_jobs(state, out);
    poll_view_jobs(state, out);
    poll_editor_waits(state, out);
    super::inbound::poll_reset_checks(state, out);
    poll_review_flow(state, screen, out);
    // Before the tabs envelope, so a session the gate started this tick shows as starting at once.
    poll_trust(state, screen, out);
    apply_title_reads(state);
    send_chooser_titles_if_changed(state, out);
    send_tabs_if_changed(state, out);
    remember_tabs(state);
    if let Some(line) = unsaved_line(&agent::save_health::take_news()) {
        out.effect(Effect::Warning(line));
    }
    send_hello_if_open_sessions_changed(state, out);
    send_editor_notes(state, out);
    // After the payload, not before it: a reaction that sends the panel an envelope -- one
    // that lands on a card, say -- must find the card it names already there.
    report_attention(state, attention_before, out);
    judge_empty_views(state);
    tell_emptied_views(state, out);
}

/// What a tab says when the CLI left its auto mode and the tab followed it to manual.
const LEFT_AUTO_NOTE: &str = "this model cannot run auto mode: the tab is now manual";

/// What a tab owes the person about its tool server, in the page that shows the tab. A tab with no
/// ready page keeps its line: the slot it goes to is the page's, so nothing would ever say it.
fn send_editor_notes(state: &mut AgentPanelState, out: &mut Outbox) {
    for tab in state.tabs.take_left_auto_notes() {
        match state.page_of(tab) {
            Some(view) => {
                eprintln!("[permission] {LEFT_AUTO_NOTE}");
                out.send(view, eitri_core::agent_bridge::serialize_notice_for_js(LEFT_AUTO_NOTE));
            }
            None => state.tabs.owe_left_auto_note(tab),
        }
    }
    for (tab, note) in state.tabs.take_editor_notes() {
        match state.page_of(tab) {
            Some(view) => {
                eprintln!("[permission] {note}");
                out.send(view, eitri_core::agent_bridge::serialize_notice_for_js(&note));
            }
            None => state.tabs.owe_editor_note(tab),
        }
    }
}

/// The oldest pending card among `view`'s tabs.
pub(super) fn oldest_card_in(tabs: &eitri_core::tab_set::TabSet, view: ViewId) -> Option<TabId> {
    let stamps: Vec<(TabId, Option<u64>)> = tabs
        .tabs()
        .iter()
        .filter(|t| t.view_id() == view)
        .map(|t| (t.id, t.attention.oldest_pending_stamp()))
        .collect();
    eitri_core::tabs::oldest_card(&stamps)
}

/// Once the restore has settled, every attached extra view still holding no tab is owed to the
/// window as empty, once per window.
pub(super) fn judge_empty_views(state: &mut AgentPanelState) {
    if state.empty_views_judged || state.shutting_down || !restore_settled(state) {
        return;
    }
    state.empty_views_judged = true;
    let empty: Vec<ViewId> = state
        .pages
        .keys()
        .copied()
        .filter(|view| !view.is_base() && state.tabs.tab_in(*view).is_none())
        .collect();
    for view in empty {
        if !state.emptied_views.contains(&view) {
            state.emptied_views.push(view);
        }
    }
}

/// Owes the window each extra view left empty since it was last told, once each: the window removes the
/// view and idles its page, which comes back into the panel (so it is told after the step, never from
/// inside it).
pub(super) fn tell_emptied_views(state: &mut AgentPanelState, out: &mut Outbox) {
    let mut views = std::mem::take(&mut state.emptied_views);
    views.dedup();
    // A view given a tab again since (a restore, a new tab) is not empty any more.
    views.retain(|view| state.tabs.tab_in(*view).is_none());
    for view in views {
        eprintln!("[agent_panel] view {}: no tab left", view.number());
        out.effect(Effect::ViewEmpty(view));
    }
}

/// Owes the attention hook a report, if the window's value changed or any tab's own did (or a tab moved
/// to another view): each chat view's chip shows only its own tabs, so a view that turns unread while
/// another already is must still be redrawn, and two views handed a card in one pump must both be
/// named. The values are taken now, where the change happened; the hook reaches the layout and the top
/// bar, and is called once the step is over.
pub(super) fn report_attention(
    state: &mut AgentPanelState,
    before: eitri_core::attention::Attention,
    out: &mut Outbox,
) {
    if state.shutting_down {
        return;
    }
    report_busy(state, out);
    let after = state.tabs.attention();
    let now = state.tabs.tab_attentions();
    if after == before && now == state.reported_tabs {
        return;
    }
    let handed = eitri_core::tabs::views_handed_a_card(&state.reported_tabs, &now);
    state.reported_tabs = now;
    out.effect(Effect::Attention { before, after, handed });
}

/// Whether any tab has a turn running (one Claude Code started itself, whose start the panel never folded,
/// included), a session connecting, a question waiting or background work running. A session closed or
/// unavailable mid-turn drops out of the counts without a turn end.
pub(super) fn tabs_busy(tabs: &eitri_core::tab_set::TabSet) -> bool {
    tabs.running_count() > 0 || tabs.background_count() > 0 || tabs.tabs().iter().any(|tab| tab.cli_unseen_busy())
}

/// What a window's summary counts that no view's running or queued count shows: tabs with background work, turns
/// Claude Code started by itself, and unsent drafts that would not come back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SummaryCounts {
    background: usize,
    cli_busy: usize,
    drafts: usize,
}

pub(super) fn summary_counts(state: &AgentPanelState) -> SummaryCounts {
    SummaryCounts {
        background: state.tabs.background_count(),
        cli_busy: state.tabs.tabs().iter().filter(|tab| tab.cli_unseen_busy()).count(),
        drafts: state.tabs.unsaved_draft_count(
            state.restore_policy != eitri_core::tab_restore::RestorePolicy::Off,
            &state.mentions.held_by_tab(),
        ),
    }
}

/// Running-tab and queue counts invalidate the window's counts even when no attention mark moved; so do the counts
/// only a summary reads (`SummaryCounts`), told as the base view's change, which has the window counted again.
pub(super) fn report_busy(state: &mut AgentPanelState, out: &mut Outbox) {
    if state.shutting_down {
        return;
    }
    // The aggregate is read before the per-view comparison below returns early: a background task starting or
    // ending moves no view's running count.
    let busy = tabs_busy(&state.tabs);
    if busy != state.reported_busy {
        state.reported_busy = busy;
        out.effect(Effect::BusyChanged(busy));
    }
    let counts = summary_counts(state);
    let counts_moved = counts != state.reported_counts;
    state.reported_counts = counts;
    let (now, turns) = state.tabs.activity_and_turns();
    if now == state.reported_activity && turns == state.reported_turns && !counts_moved {
        return;
    }
    let mut changed: Vec<_> = now
        .iter()
        .filter(|entry| !state.reported_activity.contains(entry))
        .map(|(view, activity)| (*view, activity.running > 0))
        .collect();
    changed.extend(
        state
            .reported_activity
            .iter()
            .filter(|(view, _)| !now.iter().any(|(current, _)| current == view))
            .map(|(view, _)| (*view, false)),
    );
    // One turn ending as another starts leaves a view's counts as they were, and what waits for that one turn still
    // has to hear of it.
    for (view, _) in turns.symmetric_difference(&state.reported_turns) {
        if !changed.iter().any(|(seen, _)| seen == view) {
            let busy = now
                .iter()
                .any(|(current, activity)| current == view && activity.running > 0);
            changed.push((*view, busy));
        }
    }
    if counts_moved && !changed.iter().any(|(view, _)| *view == ViewId::BASE) {
        let busy = now
            .iter()
            .any(|(view, activity)| *view == ViewId::BASE && activity.running > 0);
        changed.push((ViewId::BASE, busy));
    }
    state.reported_activity = now;
    state.reported_turns = turns;
    out.effect(Effect::Busy { changed });
}

/// One line for what stopped reaching the disk since the last tick, so a second kind does not replace the first.
fn unsaved_line(news: &[agent::save_health::SaveFailure]) -> Option<String> {
    (!news.is_empty()).then(|| {
        let lines: Vec<String> = news.iter().map(agent::save_health::SaveFailure::text).collect();
        lines.join("; ")
    })
}

/// The window's wake, handed to every backend the tabs hold. A pair that cannot be made is logged, and the
/// tick then runs on its steady cadence as it always did.
pub(super) fn panel_wake(tabs: &mut eitri_core::tab_set::TabSet) -> Option<crate::panel_wake::PanelWake> {
    match crate::panel_wake::PanelWake::new() {
        Ok(wake) => {
            tabs.set_ui_wake(wake.waker());
            agent::save_health::set_wake(wake.waker());
            Some(wake)
        }
        Err(e) => {
            eprintln!(
                "[agent_panel] the panel's wake could not be made ({e}); it ticks every {:?}",
                AgentPanelHandle::TICK
            );
            None
        }
    }
}

/// Whether something the tick acts on can become ready without raising the wake, so the tick has to run on
/// its steady cadence: a worker reporting through a channel (a connect, a teardown, the trust check, a review or scratch job, the history's writer), a backend that does not announce
/// its folds, the review flow or the broker waiting on the editor, or a move waiting on its page or its presence.
pub(super) fn needs_polling(state: &AgentPanelState) -> bool {
    state.wake.is_none()
        || state.chat_moves.is_waiting()
        || state.hand_overs.is_waiting()
        || state.diagrams.needs_polling()
        || state.tabs.needs_polling()
        || state.tabs.attachments_pending()
        || super::inbound::owes_gone_imports(state)
        || state.tabs.history_pending()
        || !state.retiring.is_empty()
        || !state.pending_edits.is_empty()
        || !state.task_commands.is_empty()
        || !state.review_jobs.is_empty()
        || state.path_lookup.is_running()
        || state.symbol_lookup.is_running()
        || !state.question_sends.is_empty()
        || !state.plan_sends.is_empty()
        || !state.planning_switches.is_empty()
        || !state.permission_sends.is_empty()
        || state.remote.needs_polling()
        || !state.proposal_jobs.is_empty()
        || !state.view_jobs.is_empty()
        || !state.editor_waits.is_empty()
        || !state.reset_checks.is_empty()
        || !state.review_flow.is_idle()
        || state.editor_tools.needs_polling()
        || !state.editor_follower.is_idle()
        || !state.client_call_reads.is_empty()
        || state.mentions.is_waiting()
        || state.trust.is_busy()
        || state.history_writer.is_busy()
        || state.remote_prompts.needs_polling()
        || state.remote_sessions.needs_polling()
        || state.remote_stops.needs_polling()
}

/// The sooner of two moments a tick is due, either of which may not be set.
pub(super) fn earliest(a: Option<std::time::Instant>, b: Option<std::time::Instant>) -> Option<std::time::Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// An interrupt outcome belongs only to the session that sent it; its command is answered either way.
fn apply_interrupt_done(
    state: &mut AgentPanelState,
    screen: &Screen,
    done: eitri_core::tab_set::InterruptDone,
    out: &mut Outbox,
) {
    let owed = state
        .owed
        .take_where(|answer| answer.what == Owed::Interrupt(done.number));
    let request = owed
        .as_ref()
        .and_then(|answer| answer.page.map(|page| (page, answer.request_id.as_str())));
    if state
        .tabs
        .get(done.tab)
        .is_some_and(|tab| tab.backend_generation() == done.generation)
    {
        super::inbound::apply_outcome(state, screen, done.tab, request, done.outcome, out);
    } else if let Some((view, request_id)) = request {
        let result = done
            .outcome
            .as_ref()
            .map(|_| ())
            .map_err(|error| error.message.as_str());
        out.send(view, serialize_command_result_for_js(request_id, result));
    }
}

/// One stream payload for a page's pacer: the envelope, whose first text it carries, and its class.
pub(super) type Stream = (
    String,
    Option<crate::panel_pacer::FirstText>,
    eitri_core::panel_cadence::EnvelopeClass,
);

/// The first text `tab`'s turn trace waits for, as the pacer stamps it: that tab and turn, never
/// whichever tab is on screen when the stamp lands.
pub(super) fn first_text_of(tabs: &eitri_core::tab_set::TabSet, tab: TabId) -> Option<crate::panel_pacer::FirstText> {
    tabs.get(tab)
        .and_then(|t| t.session.turn_trace.as_ref())
        .map(|trace| crate::panel_pacer::FirstText {
            tab,
            turn: trace.submitted_at(),
        })
}

/// Applies the pacer's first-text stamps (`panel_pacer::Sent::first_text`): each to the tab and turn
/// its envelope was pumped for, at the moment it was handed to the page -- never to whichever tab
/// is active when this runs, and never to a later turn of the same tab
/// (`TurnTrace::mark_first_text_dispatched_for`). Called by the pump tick and before a
/// `turn_rendered` report is folded.
pub(super) fn stamp_first_text_dispatches(
    state_ref: &mut AgentPanelState,
    stamps: Vec<(crate::panel_pacer::FirstText, std::time::Instant)>,
) {
    for (first, at) in stamps {
        if let Some(trace) = state_ref
            .tabs
            .get_mut(first.tab)
            .and_then(|t| t.session.turn_trace.as_mut())
        {
            if trace.mark_first_text_dispatched_for(first.turn, at) && trace.is_complete() {
                trace.emit();
            }
        }
    }
}

/// The first texts the pacer threw away (`Pacer::discard_pending`: a reload, a fresh `ready`, the
/// give-up page) reach the panel inside a snapshot, which it reports no paint for: each turn's
/// trace stops waiting for one, and prints now if that leaves nothing else to wait for -- no later
/// dispatch of this turn is coming to print it if the turn has already ended.
pub(super) fn trace_discarded_first_texts(
    state_ref: &mut AgentPanelState,
    discarded: Vec<crate::panel_pacer::FirstText>,
) {
    for first in discarded {
        if let Some(trace) = state_ref
            .tabs
            .get_mut(first.tab)
            .and_then(|t| t.session.turn_trace.as_mut())
        {
            if trace.mark_first_text_in_snapshot_for(first.turn) && trace.is_complete() {
                trace.emit();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_panel::tests::*;

    #[test]
    fn a_late_interrupt_failure_only_answers_its_command() {
        let (handle, _) = settled_panel();
        let dir = agent::state_dirs::test_workspace_dir("panel-stale-interrupt");
        let (tab, _) = live_tab(&handle, &dir);
        let mut state = handle.state.borrow_mut();
        let generation = state.tabs.get(tab).unwrap().backend_generation();
        let (_, replacement) = live_backend(&dir);
        let old = state
            .tabs
            .get_mut(tab)
            .unwrap()
            .set_backend(TabBackend::Live(replacement));
        let key = state.owed.owe(ViewId::BASE, "interrupt-old", Owed::Interrupt(7));
        let mut out = Outbox::default();
        apply_interrupt_done(
            &mut state,
            &Screen::nothing_shown(),
            eitri_core::tab_set::InterruptDone {
                number: 7,
                tab,
                generation,
                outcome: Err(eitri_core::agent_backend::BackendError {
                    message: "provider request timed out".into(),
                    benign: false,
                }),
            },
            &mut out,
        );
        assert!(
            state.tabs.get(tab).unwrap().live().is_some(),
            "the replacement remains live"
        );
        assert!(state.owed.get(&key).is_none(), "the old command was answered");
        let replies: Vec<_> = out.payloads().iter().map(|payload| json_of(payload)).collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["kind"], "command_result");
        assert_eq!(replies[0]["requestId"], "interrupt-old");
        assert_eq!(replies[0]["ok"], false);
        drop(state);
        drop(old);
        let _ = handle.shutdown();
    }

    /// A new tab whose session was given a tool, opened (so selected) in the base view.
    fn declaring_tab(handle: &AgentPanelHandle, dir: &std::path::Path) -> (TabId, std::sync::Arc<RecordingProvider>) {
        let provider = std::sync::Arc::new(RecordingProvider::client_tooling());
        let tools = agent::ClientToolSet {
            server_name: eitri_core::editor_tools::SERVER_NAME.into(),
            timeout_ms: 900_000,
            tools: vec![agent::ClientToolDecl {
                name: "open_file".into(),
                description: "opens a file".into(),
                input_schema_json: r#"{"type":"object"}"#.into(),
                always_load: true,
            }],
        };
        let conversation = agent::AgentConversation::create_with_tools(
            provider.clone(),
            dir,
            agent::setting_sources::ProjectTrust::Untrusted,
            Some(tools),
        )
        .unwrap();
        let mut state = handle.state.borrow_mut();
        let tab = state.tabs.open(AgentId::Claude);
        state
            .tabs
            .get_mut(tab)
            .unwrap()
            .set_backend(TabBackend::Live(AgentBackend::Conversation {
                agent: AgentId::Claude,
                conversation: Box::new(conversation),
            }));
        (tab, provider)
    }

    /// A chunk's reply raises no wake, so the tick that reads it has to be on its way already.
    #[test]
    fn a_call_in_flight_keeps_the_steady_tick_and_an_idle_broker_does_not() {
        use crate::agent_panel::editor_glue::tests::{fixture, state_call, state_reply};
        let panel = fixture("panel-broker-tick");
        let polls = || needs_polling(&panel.handle.state.borrow());
        panel.tick_until("the session to settle", || !polls());

        panel.provider.queue(state_call("c1"));
        panel.tick_until("the call to reach the editor", || panel.editor.asked().len() == 1);
        assert!(polls(), "the editor's answer has no wake of its own");
        let at = std::time::Instant::now();
        assert_eq!(
            panel.handle.run_tick(at),
            crate::panel_wake::NextTick::At(at + AgentPanelHandle::TICK)
        );

        panel.editor.answer_oldest(&state_reply());
        panel.tick_until("the answer", || !panel.provider.client_answers().is_empty());
        assert!(!polls(), "an idle broker leaves the tick to the wake");
    }

    /// A card can wait for minutes. Its answer comes as a page message, which raises the wake, so only its limit needs
    /// a tick of its own.
    #[test]
    fn a_waiting_card_leaves_the_tick_to_the_wake_and_its_limit() {
        use crate::agent_panel::editor_glue::tests::fixture;
        use crate::panel_wake::NextTick;
        let panel = fixture("panel-card-tick");
        let polls = || needs_polling(&panel.handle.state.borrow());
        panel.tick_until("the session to settle", || !polls());
        panel.raise_a_card("c1");
        panel.tick_until("the broker to stop polling", || !polls());
        let limit = {
            let state = panel.handle.state.borrow();
            assert!(!state.editor_tools.is_idle(), "the call is still open");
            state.editor_tools.next_card_limit().expect("the card's limit")
        };
        let at = std::time::Instant::now();
        assert_eq!(
            panel.handle.run_tick(at),
            NextTick::At(limit),
            "no 33 ms tick for a card"
        );
    }

    /// The line goes to the footer of the page in front of the person, so one about a tab out of sight
    /// waits until the tab is shown, and is said once.
    #[test]
    fn a_foreign_tool_server_is_said_once_its_tab_is_on_a_page() {
        let dir = agent::state_dirs::test_workspace_dir("panel-foreign-server");
        let (handle, page) = settled_panel();
        let (tab, provider) = declaring_tab(&handle, &dir);
        let other = handle.state.borrow_mut().tabs.open(AgentId::Claude);
        assert_eq!(handle.state.borrow().tabs.active(), other, "the tab is out of sight");
        provider.queue(agent::AgentDomainEvent::SessionServers {
            servers: vec![agent::InitServer {
                name: "eitri".into(),
                status: "connected".into(),
                source: "project".into(),
            }],
        });
        let said = || {
            page.sent
                .borrow()
                .iter()
                .map(|envelope| json_of(envelope))
                .filter(|envelope| envelope["kind"] == "notice")
                .filter(|envelope| {
                    envelope["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("not Eitri's"))
                })
                .count()
        };
        let reported = || {
            let state = handle.state.borrow();
            let Some(TabBackend::Live(backend)) = state.tabs.get(tab).map(|t| t.backend()) else {
                return false;
            };
            let folded = !backend.projection().init_servers.is_empty();
            folded
        };
        tick_handle_until(&handle, "the report", reported);
        for _ in 0..3 {
            handle.tick();
        }
        assert_eq!(said(), 0, "nothing is said for a tab out of sight");
        handle.state.borrow_mut().tabs.select(tab);
        tick_handle_until(&handle, "the line", || said() > 0);
        for _ in 0..3 {
            handle.tick();
        }
        assert_eq!(said(), 1, "said once");
        let _ = handle.shutdown();
    }

    /// The line says "this tab", so it goes to the page that shows that tab, once, and to no other.
    #[test]
    fn a_providers_line_goes_to_the_page_of_its_tab() {
        use eitri_core::test_providers::{empty_trust_plan, ExternalRecordingProvider};
        let (handle, base, second) = handle_with_two_pages();
        let tab = handle.open_in(view(2)).unwrap();
        let dir = agent::state_dirs::test_workspace_dir("panel-provider-line");
        let provider = std::sync::Arc::new(ExternalRecordingProvider::codex());
        let backend = AgentBackend::start_external_with(
            AgentId::Codex,
            provider.clone(),
            &dir,
            empty_trust_plan(),
            SessionModeChoice::Auto,
            None,
        )
        .expect("a scripted external start succeeds");
        handle
            .state
            .borrow_mut()
            .tabs
            .get_mut(tab)
            .unwrap()
            .set_backend(TabBackend::Live(backend));
        let said = |page: &RecordingPage| {
            page.sent
                .borrow()
                .iter()
                .map(|envelope| json_of(envelope))
                .filter(|envelope| envelope["kind"] == "notice" && envelope["text"] == "the tools are off")
                .count()
        };
        handle.tick();
        assert_eq!(said(&second), 0, "nothing is owed yet");
        provider.owe_editor_note("the tools are off");
        tick_handle_until(&handle, "the line", || said(&second) > 0);
        for _ in 0..3 {
            handle.tick();
        }
        assert_eq!(said(&second), 1, "said once");
        assert_eq!(said(&base), 0, "the base page shows another tab");
        let _ = handle.shutdown();
    }

    #[test]
    fn the_tick_runs_until_the_close_and_never_after() {
        let (handle, page) = handle_with_strict_page();
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r1"}"#);
        assert!(handle.tick());
        assert!(handle.tick());
        let watch = handle.shutdown();
        assert!(watch.is_empty(), "no tab ever started a backend");
        assert!(!handle.tick());
        let before = page.inner.sent.borrow().len();
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r2"}"#);
        assert_eq!(
            page.inner.sent.borrow().len(),
            before,
            "a closing panel answers nothing"
        );
    }

    /// What one tick of a settled panel costs: a ready page, one empty tab, a selection in the
    /// editor, nothing happening. For a measurement run by hand (`--ignored --nocapture`).
    #[test]
    #[ignore]
    fn measure_an_idle_tick() {
        let (handle, page) = handle_with_strict_page();
        page.inner.visible.set(true);
        let context = eitri_core::editor_context::EditorContext {
            file: "/p/src/main.rs".into(),
            selection: Some(eitri_core::editor_context::Selection {
                start_line: 10,
                end_line: 60,
                text: "x".repeat(2000),
            }),
            edit_request: None,
        };
        handle.state.borrow_mut().editor_context = Rc::new(move || Some(context.clone()));
        handle.state.borrow_mut().project_dir = PathBuf::from("/p");
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r1"}"#);
        for _ in 0..10 {
            handle.tick();
        }
        let sent = page.inner.sent.borrow().len();
        let ticks = 1000;
        let started = std::time::Instant::now();
        let (_, bytes) = eitri_core::alloc_count::bytes_allocated_by(|| {
            for _ in 0..ticks {
                handle.tick();
            }
        });
        let elapsed = started.elapsed();
        assert_eq!(page.inner.sent.borrow().len(), sent, "an idle tick sends nothing");
        eprintln!(
            "idle tick: {:?} and {} bytes allocated each",
            elapsed / ticks,
            bytes / ticks as usize
        );
    }

    /// Idle, the tick waits for the wake; every call into the panel and every page message raises it, and
    /// the tick it brings sends what the call changed.
    #[test]
    fn a_settled_panel_waits_and_a_call_into_it_wakes_the_tick() {
        let (handle, page) = settled_panel();
        let now = std::time::Instant::now();
        assert_eq!(handle.take_wake(now), None, "nothing raised");
        let sent = page.sent.borrow().len();
        handle.new_tab();
        let due = handle.take_wake(now).expect("a call into the panel wakes it");
        assert_eq!(handle.run_tick(due), crate::panel_wake::NextTick::OnWake);
        assert!(
            page.sent.borrow()[sent..].iter().any(|p| kind_of(p) == "tabs"),
            "the new tab reached the page"
        );
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r2"}"#);
        assert!(handle.take_wake(now).is_some(), "a page message wakes it");
    }

    /// A wake runs the tick no sooner than one `TICK` after the last one, so a stream of folds is taken in
    /// the batches a steady tick made; after a quiet stretch it runs at once.
    #[test]
    fn a_wake_runs_the_tick_no_sooner_than_one_tick_after_the_last() {
        let (handle, _page) = settled_panel();
        let at = std::time::Instant::now();
        handle.run_tick(at);
        handle.wake();
        assert_eq!(
            handle.take_wake(at + std::time::Duration::from_millis(5)),
            Some(at + AgentPanelHandle::TICK)
        );
        handle.wake();
        let later = at + std::time::Duration::from_secs(2);
        assert_eq!(handle.take_wake(later), Some(later));
    }

    /// An agent's events wake the tick: the backend's fold raises the wake, and the tick it brings sends
    /// them to the page. Then it waits again.
    #[test]
    fn a_backends_fold_wakes_the_tick_and_reaches_the_page() {
        agent::state_dirs::redirect_state_to_a_test_root();
        let dir = agent::state_dirs::test_workspace_dir("panel-fold-wakes");
        let (handle, page) = settled_panel();
        let (provider, backend) = live_backend(&dir);
        {
            let mut state = handle.state.borrow_mut();
            let tab = state.tabs.active();
            state.tabs.get_mut(tab).unwrap().set_backend(TabBackend::Live(backend));
        }
        // A backend put in place without the wake is polled; the tick that finds it tells it about the
        // wake (which raises it once), and runs once more.
        let at = std::time::Instant::now();
        assert_eq!(
            handle.run_tick(at),
            crate::panel_wake::NextTick::At(at + AgentPanelHandle::TICK)
        );
        let due = wait_for_wake(&handle);
        assert_eq!(handle.run_tick(due), crate::panel_wake::NextTick::OnWake);
        let sent = page.sent.borrow().len();
        provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        let due = wait_for_wake(&handle);
        assert_eq!(
            handle.run_tick(due),
            crate::panel_wake::NextTick::OnWake,
            "nothing left to poll"
        );
        assert!(
            page.sent.borrow()[sent..].iter().any(|p| kind_of(p) == "events"),
            "the fold reached the page: {:?}",
            &page.sent.borrow()[sent..]
        );
        let tabs = handle.state.borrow_mut().tabs.take_all();
        for tab in tabs {
            if let Some(retired) = tab.retired {
                retired.into_backend().shutdown();
            }
        }
    }

    /// A connect reports through a channel nobody is told about: the tick runs on its steady cadence while
    /// it is pending, collects it, runs once more, and then waits.
    #[test]
    fn a_pending_connect_is_polled_until_collected_and_once_more() {
        use crate::panel_wake::NextTick;
        let (handle, _page) = settled_panel();
        let (connect_tx, result_rx) = mpsc::channel::<Result<AgentBackend, BackendError>>();
        {
            let mut state = handle.state.borrow_mut();
            let tab = state.tabs.active();
            state
                .tabs
                .get_mut(tab)
                .unwrap()
                .set_backend(TabBackend::Starting(PendingStart {
                    request_id: "req-send".into(),
                    result_rx,
                    first_turn: None,
                    resume: None,
                    resumed_title: None,
                    resumed_name: None,
                }));
        }
        let at = std::time::Instant::now();
        assert_eq!(
            handle.run_tick(at),
            NextTick::At(at + AgentPanelHandle::TICK),
            "pending: polled"
        );
        drop(connect_tx);
        let at = at + AgentPanelHandle::TICK;
        assert_eq!(
            handle.run_tick(at),
            NextTick::At(at + AgentPanelHandle::TICK),
            "collected: once more"
        );
        let at = at + AgentPanelHandle::TICK;
        assert_eq!(handle.run_tick(at), NextTick::OnWake, "then it waits");
    }

    /// Each pending thing the tick polls keeps it on its steady cadence: a closed tab's teardown, the
    /// trust check, a review job, a scratch edit, the history's write. None of
    /// them, nothing to poll.
    #[test]
    fn every_unannounced_pending_job_keeps_the_tick_polling() {
        let (handle, _page) = settled_panel();
        let polls = |handle: &AgentPanelHandle| needs_polling(&handle.state.borrow());
        assert!(!polls(&handle));

        let (_task_tx, task_rx) = mpsc::channel();
        handle
            .state
            .borrow_mut()
            .task_commands
            .push(inbound::PendingTaskCommand {
                view: ViewId::BASE,
                tab: TabId(1),
                request_id: "task1".into(),
                task_id: "task".into(),
                reply: inbound::TaskCommandReply::Stop(task_rx),
            });
        assert!(polls(&handle), "a task RPC whose answer has no UI wake");
        handle.state.borrow_mut().task_commands.clear();
        assert!(!polls(&handle));

        let (done_tx, done_rx) = mpsc::channel();
        handle.state.borrow_mut().retiring.teardowns.push((None, done_rx));
        assert!(polls(&handle), "a teardown");
        done_tx.send(()).unwrap();
        handle.state.borrow_mut().retiring.poll();
        assert!(!polls(&handle));

        {
            let mut state = handle.state.borrow_mut();
            state.trust.wait_for(TabId(1), &Profile::Claude);
            state.trust.begin_check(&Profile::Claude);
        }
        assert!(polls(&handle), "the trust check's answer");
        let _ = handle.state.borrow_mut().trust.poll();
        assert!(!polls(&handle));

        let (_review_tx, review_rx) = mpsc::channel();
        handle.state.borrow_mut().review_jobs.push(PendingReview {
            request_id: "r".into(),
            view: ViewId::BASE,
            rx: review_rx,
            clears_hint: None,
        });
        assert!(polls(&handle), "a review job");
        handle.state.borrow_mut().review_jobs.clear();

        let (_proposal_tx, proposal_rx) = mpsc::channel();
        handle.state.borrow_mut().proposal_jobs.push(PendingProposal {
            request_id: "p".into(),
            view: ViewId::BASE,
            name: "a.rs".into(),
            rx: proposal_rx,
        });
        assert!(polls(&handle), "a proposal being read");
        handle.state.borrow_mut().proposal_jobs.clear();

        let (_view_tx, view_rx) = mpsc::channel();
        handle.state.borrow_mut().view_jobs.push(PendingView {
            asker: ViewAsker::Page {
                view: ViewId::BASE,
                request_id: "v".into(),
            },
            rx: view_rx,
        });
        assert!(polls(&handle), "a view being written");
        handle.state.borrow_mut().view_jobs.clear();

        // In a workspace under the state root, which is removed with it, not loose in the shared temp dir.
        let scratch_root = agent::state_dirs::test_workspace_dir("panel-scratch-polls");
        let mut scratch = eitri_core::scratch::ScratchDir::in_dir(&scratch_root).expect("a scratch directory");
        let (_request, edit) = scratch.prepare_edit("draft").unwrap();
        handle.state.borrow_mut().pending_edits.push(edit);
        assert!(polls(&handle), "a scratch edit");
        for edit in std::mem::take(&mut handle.state.borrow_mut().pending_edits) {
            edit.cleanup();
        }
        assert!(!polls(&handle));

        let history = agent::state_dirs::test_workspace_dir("panel-history-polls").join("eitri");
        std::fs::create_dir_all(&history).unwrap();
        let mut writer =
            eitri_core::prompt_history::HistoryWriter::new(Some(history.join("history")), "/projects/polls".into());
        writer.submit(&["a prompt".to_string()]);
        handle.state.borrow_mut().history_writer = writer;
        assert!(polls(&handle), "the history's write");
        handle.state.borrow_mut().history_writer.wait_answered();
        assert!(!polls(&handle));
    }

    /// A prompt reaches the window's copy and its page at once, with no disk touched on this thread; the
    /// history's writer writes it, the tick polls while that is out, and the writer's report brings in the
    /// prompt another window of the project had appended meanwhile.
    #[test]
    fn a_remembered_prompt_shows_at_once_and_the_writers_report_brings_in_another_windows() {
        let (handle, page) = settled_panel();
        let state_root = agent::state_dirs::test_workspace_dir("panel-history").join("eitri");
        std::fs::create_dir_all(&state_root).unwrap();
        let dir = state_root.join("history");
        let root = std::path::PathBuf::from("/projects/panel-history");
        eitri_core::prompt_history::append(&dir, &root, &["from the other window".to_string()]).unwrap();
        handle.state.borrow_mut().history_writer =
            eitri_core::prompt_history::HistoryWriter::new(Some(dir.clone()), root.clone());
        page.sent.borrow_mut().clear();

        handle.run(|state, out| remember_prompts(state, &["mine".to_string()], out));
        assert_eq!(handle.state.borrow().history, vec!["mine".to_string()]);
        assert_eq!(kinds(&page.sent.borrow()), vec!["history"], "told at once");
        assert!(needs_polling(&handle.state.borrow()), "the write is out");

        let mut at = std::time::Instant::now();
        while handle.state.borrow().history_writer.is_busy() {
            at += AgentPanelHandle::TICK;
            handle.run_tick(at);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        handle.run_tick(at + AgentPanelHandle::TICK);
        assert_eq!(
            handle.state.borrow().history,
            vec!["from the other window".to_string(), "mine".to_string()]
        );
        assert_eq!(
            kinds(&page.sent.borrow()),
            vec!["history", "history"],
            "told again with the file's"
        );
        assert!(!needs_polling(&handle.state.borrow()));
        assert_eq!(
            eitri_core::prompt_history::load(&dir, &root),
            eitri_core::prompt_history::Loaded::Entries(vec!["from the other window".to_string(), "mine".to_string()])
        );
    }

    #[test]
    fn prompt_history_failure_warns_once_and_recovery_allows_a_new_warning() {
        let (handle, _page) = settled_panel();
        let dir = agent::state_dirs::test_workspace_dir("panel-history-warning");
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, b"not a directory").unwrap();
        handle.state.borrow_mut().history_writer =
            eitri_core::prompt_history::HistoryWriter::new(Some(blocked.clone()), "/project".into());
        let warnings = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = warnings.clone();
        handle.on_warning(move |text| heard.borrow_mut().push(text.to_string()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        for _ in 0..2 {
            handle.run(|state, out| remember_prompts(state, &["mine".into()], out));
            while handle.state.borrow().history_writer.is_busy() {
                assert!(std::time::Instant::now() < deadline, "history write did not report");
                handle.run(|state, out| collect_history(state, out));
                std::thread::yield_now();
            }
        }
        assert_eq!(warnings.borrow().len(), 1);
        assert!(warnings.borrow()[0].contains("prompt history not saved:"));
        std::fs::remove_file(&blocked).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !matches!(
            eitri_core::prompt_history::load(&blocked, std::path::Path::new("/project")),
            eitri_core::prompt_history::Loaded::Entries(_)
        ) {
            assert!(std::time::Instant::now() < deadline, "history retry did not write");
            std::thread::yield_now();
        }
        // Submit another batch so its report proves that the successful retry was collected.
        handle.run(|state, out| remember_prompts(state, &["after".into()], out));
        while handle.state.borrow().history_writer.is_busy() {
            assert!(std::time::Instant::now() < deadline);
            handle.run(|state, out| collect_history(state, out));
            std::thread::yield_now();
        }
        std::fs::remove_dir_all(&blocked).unwrap();
        std::fs::write(&blocked, b"blocked again").unwrap();
        handle.run(|state, out| remember_prompts(state, &["again".into()], out));
        while handle.state.borrow().history_writer.is_busy() {
            assert!(std::time::Instant::now() < deadline);
            handle.run(|state, out| collect_history(state, out));
            std::thread::yield_now();
        }
        assert_eq!(warnings.borrow().len(), 2);
        handle
            .state
            .borrow_mut()
            .history_writer
            .finish()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }

    /// The review flow's work (here: the recovery journal read it starts once a document is ready and a
    /// review exists) reports through a worker nobody is told about: the tick runs on its steady cadence
    /// until the flow is idle, and then waits.
    #[test]
    fn a_busy_review_flow_keeps_the_tick_polling_until_it_is_idle() {
        use crate::panel_wake::NextTick;
        agent::state_dirs::redirect_state_to_a_test_root();
        let project = agent::state_dirs::test_workspace_dir("panel-review-flow-polls");
        let review_dir = agent::state_dirs::test_workspace_dir("panel-review-flow-polls-store");
        let (handle, _page) = settled_panel();
        {
            let mut state = handle.state.borrow_mut();
            let state = &mut *state;
            let options = eitri_core::turn_review::ReviewOptions {
                excludes: Some(None),
                trim_every: std::time::Duration::MAX,
                ..eitri_core::turn_review::ReviewOptions::default()
            };
            state
                .tabs
                .install_turn_review(eitri_core::turn_review::TurnReview::with_options(
                    Some(review_dir),
                    &project,
                    options,
                ))
                .unwrap();
            let _ = state.review_flow.document_ready(&state.tabs);
            assert!(!state.review_flow.is_idle(), "the journal read is out");
        }
        assert!(needs_polling(&handle.state.borrow()), "a busy review flow is polled");
        let mut at = std::time::Instant::now();
        let deadline = at + std::time::Duration::from_secs(10);
        loop {
            let next = handle.run_tick(at);
            if handle.state.borrow().review_flow.is_idle() && !needs_polling(&handle.state.borrow()) {
                break;
            }
            assert_eq!(next, NextTick::At(at + AgentPanelHandle::TICK), "polled while busy");
            assert!(std::time::Instant::now() < deadline, "the review flow never went idle");
            std::thread::sleep(std::time::Duration::from_millis(5));
            at += AgentPanelHandle::TICK;
        }
        // The tick that saw it go idle asked for one more; the one after waits.
        let next = handle.run_tick(at + AgentPanelHandle::TICK);
        assert_eq!(next, NextTick::OnWake);
    }

    /// A request held for its call raises no wake (the CLI waits on its answer, and the sidecar may never show the
    /// call), so the tick itself is due when the wait runs out; the tick then judges it (a card here: nothing says
    /// whether the CLI planned when it asked), and only the wake is waited on again.
    #[test]
    fn a_request_held_for_its_call_keeps_the_tick_due_until_it_is_released() {
        use crate::panel_wake::NextTick;
        agent::state_dirs::redirect_state_to_a_test_root();
        let dir = agent::state_dirs::test_workspace_dir("panel-held-request-tick");
        let (handle, _page) = settled_panel();
        let provider = std::sync::Arc::new(RecordingProvider::planning(false));
        let conversation =
            agent::AgentConversation::create(provider.clone(), &dir, agent::setting_sources::ProjectTrust::Untrusted)
                .unwrap();
        let tab = {
            let mut state = handle.state.borrow_mut();
            let tab = state.tabs.open(AgentId::Claude);
            state
                .tabs
                .get_mut(tab)
                .unwrap()
                .set_backend(TabBackend::Live(AgentBackend::Conversation {
                    agent: AgentId::Claude,
                    conversation: Box::new(conversation),
                }));
            tab
        };
        provider.queue(agent::AgentDomainEvent::CliPermissionMode {
            reported: "default".into(),
        });
        provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        provider.queue(agent::AgentDomainEvent::PermissionRequested {
            permission_id: "perm-b".into(),
            tool_use_id: Some("toolu_b".into()),
            tool_name: "Bash".into(),
            input: serde_json::json!({ "command": "touch x" }),
            provider_prompt: None,
        });
        let held = || handle.state.borrow().tabs.next_plan_sequence_release();
        tick_handle_until(&handle, "the request to wait for its call", || held().is_some());
        let at = std::time::Instant::now();
        let wait = std::time::Duration::from_millis(eitri_core::agent_backend::PLAN_SEQUENCE_WAIT_MS);
        match handle.run_tick(at) {
            NextTick::At(due) => {
                assert!(
                    due > at + AgentPanelHandle::TICK,
                    "not before the wait runs out: {due:?}"
                );
                assert!(due <= at + wait + std::time::Duration::from_millis(5), "by its end");
            }
            other => panic!("a held request with nothing else to wake the tick is never released: {other:?}"),
        }
        assert!(held().is_some(), "still waiting");
        // Its wait is over: the next tick judges it.
        let wall_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        handle.state.borrow_mut().tabs.hold_for_its_call_since(
            tab,
            "perm-b",
            wall_ms - eitri_core::agent_backend::PLAN_SEQUENCE_WAIT_MS - 1,
        );
        let mut at = at + AgentPanelHandle::TICK;
        handle.run_tick(at);
        assert_eq!(held(), None, "judged");
        assert!(
            handle
                .state
                .borrow()
                .tabs
                .get(tab)
                .unwrap()
                .attention
                .card_ids()
                .contains(&"perm-b".to_string()),
            "a card"
        );
        assert!(provider.decisions().is_empty(), "{:?}", provider.decisions());
        let mut settled = false;
        for _ in 0..5 {
            at += AgentPanelHandle::TICK;
            if handle.run_tick(at) == NextTick::OnWake {
                settled = true;
                break;
            }
        }
        assert!(settled, "nothing is due once it is judged");
    }

    /// The typing cadence's deadlines: the first key of a typing window wakes the tick, which tells the
    /// page and is due again at the window's end; later keys wake nothing.
    #[test]
    fn the_typing_cadence_names_when_the_tick_is_due() {
        use crate::panel_wake::NextTick;
        let (handle, page) = settled_panel();
        handle.set_typing_cadence(Some(2));
        handle.set_editor_has_keys(true);
        let at = std::time::Instant::now();
        let clock = crate::panel_pacer::TestClock::new(at);
        handle.take_wake(at);
        handle.run_tick(at);
        handle.note_editor_key();
        let due = handle.take_wake(at).expect("the first key wakes the tick");
        handle.note_editor_key();
        assert_eq!(handle.take_wake(at), None, "a later key does not");
        let sent = page.sent.borrow().len();
        clock.set(due);
        let NextTick::At(end) = handle.run_tick(due) else {
            panic!("the window's end is due")
        };
        assert!(
            page.sent.borrow()[sent..].iter().any(|p| p.contains("\"typing\":true")),
            "the page was told"
        );
        assert_eq!(end, at + eitri_core::panel_cadence::TYPING_WINDOW);
        clock.set(end);
        let next = handle.run_tick(end);
        assert!(
            page.sent.borrow().iter().any(|p| p.contains("\"typing\":false")),
            "the end was told"
        );
        assert_eq!(next, NextTick::OnWake);
    }

    /// The close stops the tick for good.
    #[test]
    fn the_close_stops_the_tick() {
        let (handle, _page) = settled_panel();
        let _ = handle.shutdown();
        assert!(
            handle.take_wake(std::time::Instant::now()).is_some(),
            "the close wakes it"
        );
        assert_eq!(
            handle.run_tick(std::time::Instant::now()),
            crate::panel_wake::NextTick::Stop
        );
    }

    #[test]
    fn the_busy_hook_hears_a_turn_start_and_end_with_no_card() {
        let dir = agent::state_dirs::test_workspace_dir("panel-busy-turn");
        let (handle, _page) = settled_panel();
        let (tab, provider) = live_tab(&handle, &dir);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        let state = Rc::downgrade(&handle.state);
        handle.on_busy(move |changed| {
            assert!(
                state.upgrade().unwrap().try_borrow_mut().is_ok(),
                "the step has released its state"
            );
            calls.borrow_mut().push(changed.to_vec());
        });
        handle.tick();
        heard.borrow_mut().clear();
        provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        tick_handle_until(&handle, "running report", || !heard.borrow().is_empty());
        assert_eq!(
            heard.borrow_mut().drain(..).collect::<Vec<_>>(),
            vec![vec![(ViewId::BASE, true)]]
        );
        assert_eq!(handle.state.borrow().tabs.attention().pending, 0);
        handle
            .state
            .borrow_mut()
            .tabs
            .queue_message(tab, "later", "later".into(), 1, false, agent::PromptOrigin::Typed)
            .unwrap();
        handle.tick();
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, true)]));
        provider.queue(agent::AgentDomainEvent::TurnCompleted {
            turn_id: "t1".into(),
            outcome: agent::TurnOutcome::Completed,
            result_text: String::new(),
            stop_reason: None,
            usage: None,
            detail: Default::default(),
        });
        tick_handle_until(&handle, "turn end report", || !heard.borrow().is_empty());
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
        // The report reads what the ingest thread folded, which can show the end a tick before the pump hears of it,
        // and the queue goes out on the pump's word. Its leaving is a change of its own to report.
        tick_handle_until(&handle, "the queue going out", || {
            handle.state.borrow().tabs.queued_count() == 0
        });
        heard.borrow_mut().clear();
        handle.tick();
        assert!(heard.borrow().is_empty());
        let _ = handle.shutdown();
    }

    #[test]
    fn the_busy_hook_hears_each_running_tab_change_in_one_view() {
        let dir = agent::state_dirs::test_workspace_dir("panel-busy-two-tabs");
        let (handle, _page) = settled_panel();
        let (first, backend) = live_backend(&dir);
        {
            let mut state = handle.state.borrow_mut();
            let tab = state.tabs.active();
            state.tabs.get_mut(tab).unwrap().set_backend(TabBackend::Live(backend));
        }
        let (_, second) = live_tab(&handle, &dir);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        handle.on_busy(move |changed| calls.borrow_mut().push(changed.to_vec()));
        handle.tick();
        heard.borrow_mut().clear();

        for (provider, running) in [(&first, 1), (&second, 2)] {
            provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
            tick_handle_until(&handle, "running tab count", || {
                handle.chat_summary().running == running
            });
            handle.tick();
            assert_eq!(
                heard.borrow_mut().drain(..).collect::<Vec<_>>(),
                vec![vec![(ViewId::BASE, true)]]
            );
        }
        for (provider, running) in [(&second, 1), (&first, 0)] {
            provider.queue(agent::AgentDomainEvent::TurnCompleted {
                turn_id: "t1".into(),
                outcome: agent::TurnOutcome::Completed,
                result_text: String::new(),
                stop_reason: None,
                usage: None,
                detail: Default::default(),
            });
            tick_handle_until(&handle, "ended tab count", || handle.chat_summary().running == running);
            handle.tick();
            assert_eq!(
                heard.borrow_mut().drain(..).collect::<Vec<_>>(),
                vec![vec![(ViewId::BASE, running > 0)]]
            );
        }
        assert_eq!(handle.chat_summary().queued, 0);
        handle.tick();
        assert!(heard.borrow().is_empty());
        let _ = handle.shutdown();
    }

    #[test]
    fn the_busy_hook_hears_a_change_whose_attention_did_not_move() {
        let dir = agent::state_dirs::test_workspace_dir("panel-busy-queue");
        let (handle, _page) = settled_panel();
        let (tab, _provider) = live_tab(&handle, &dir);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        handle.on_busy(move |changed| calls.borrow_mut().push(changed.to_vec()));
        handle.tick();
        heard.borrow_mut().clear();
        handle
            .state
            .borrow_mut()
            .tabs
            .queue_message(tab, "later", "later".into(), 1, false, agent::PromptOrigin::Typed)
            .unwrap();
        stepped(&handle.state, |state, out| {
            let before = state.tabs.attention();
            report_attention(state, before, out);
        });
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
        let before = handle.state.borrow().tabs.attention();
        handle.page_message(
            ViewId::BASE,
            &serde_json::json!({
                "type": "queue_message",
                "request_id": "q1",
                "tab": tab.0,
                "text": "next",
            })
            .to_string(),
        );
        handle.tick();
        assert_eq!(handle.state.borrow().tabs.queued_count(), 0);
        assert_eq!(handle.state.borrow().tabs.attention(), before);
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
        let _ = handle.shutdown();
    }

    #[test]
    fn the_busy_hook_reports_views_arriving_and_leaving_and_stops_at_shutdown() {
        let state = state_for_hooks(TabSet::new(BackendKind::Sidecar, SessionModeChoice::Auto));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        state.borrow_mut().busy_hook = Some(Rc::new(move |changed| calls.borrow_mut().push(changed.to_vec())));
        stepped(&state, report_busy);
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
        let two = ViewId::new(2).unwrap();
        stepped(&state, |state, out| {
            state.tabs.open(eitri_core::tab_set::AgentId::Claude);
            state.tabs.break_out(two).unwrap();
            report_busy(state, out);
        });
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(two, false)]));
        stepped(&state, |state, out| {
            state.tabs.join_back(two).unwrap();
            report_busy(state, out);
        });
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(two, false)]));
        stepped(&state, |state, out| {
            state.shutting_down = true;
            state.tabs.take_all();
            let before = state.tabs.attention();
            report_attention(state, before, out);
            report_busy(state, out);
        });
        assert!(heard.borrow().is_empty());
    }

    /// A window's summary counts unsent drafts that would not come back, which no view's activity shows: a draft
    /// typed in a tab with no session yet is told as the base view's change, once, and so is its clearing.
    #[test]
    fn a_draft_that_would_be_lost_is_told_as_the_base_views_change() {
        let state = state_for_hooks(TabSet::new(BackendKind::Sidecar, SessionModeChoice::Auto));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        state.borrow_mut().busy_hook = Some(Rc::new(move |changed| calls.borrow_mut().push(changed.to_vec())));
        stepped(&state, report_busy);
        heard.borrow_mut().clear();
        let tab = state.borrow_mut().tabs.open(eitri_core::tab_set::AgentId::Claude);
        stepped(&state, report_busy);
        heard.borrow_mut().clear();
        stepped(&state, |state, out| {
            state.tabs.set_draft(tab, "a prompt not sent yet");
            report_busy(state, out);
        });
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
        stepped(&state, report_busy);
        assert!(heard.borrow().is_empty(), "told once");
        stepped(&state, |state, out| {
            state.tabs.set_draft(tab, "");
            report_busy(state, out);
        });
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, false)]));
    }

    fn background_task(id: &str) -> agent::BackgroundTask {
        agent::BackgroundTask {
            task_id: id.into(),
            run_id: None,
            kind: agent::TaskKind::Shell,
            task_type: "shell".into(),
            description: "test".into(),
            subagent_type: None,
            parent_task_id: None,
            tool_use_id: None,
            ambient: false,
            workflow_name: None,
        }
    }

    /// Background work and a turn Claude Code started by itself move no view's running count, yet a window's summary
    /// counts them: each starting and each ending is told as the base view's change, so the window counts again.
    #[test]
    fn background_work_and_claude_codes_own_turns_are_told_as_the_base_views_change() {
        let dir = agent::state_dirs::test_workspace_dir("busy-summary-counts");
        let (handle, _, _) = handle_with_recording_page();
        let (provider, backend) = live_backend(&dir);
        {
            let mut state = handle.state.borrow_mut();
            let tab = state.tabs.active();
            state.tabs.get_mut(tab).unwrap().set_backend(TabBackend::Live(backend));
        }
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        handle.on_busy(move |changed| calls.borrow_mut().push(changed.to_vec()));
        handle.tick();
        heard.borrow_mut().clear();
        let base_told = |what: &str| {
            let told = heard.borrow_mut().drain(..).collect::<Vec<_>>();
            assert_eq!(told, vec![vec![(ViewId::BASE, false)]], "{what}");
        };

        for (tasks, count) in [(vec![background_task("bg")], 1), (vec![], 0)] {
            provider.queue(agent::AgentDomainEvent::BackgroundTasksChanged {
                tasks,
                occurred_at: None,
            });
            tick_handle_until(&handle, "the roster", || {
                handle.state.borrow().tabs.background_count() == count
            });
            handle.tick();
            base_told(&format!("background work now {count}"));
        }

        provider.queue(agent::AgentDomainEvent::CliWorkUnseen);
        tick_handle_until(&handle, "the unseen work", || handle.chat_summary().running == 1);
        handle.tick();
        base_told("a turn Claude Code started");
        assert_eq!(
            handle.state.borrow().tabs.running_count(),
            0,
            "the premise: no turn shown running"
        );
        provider.queue(agent::AgentDomainEvent::TurnCompleted {
            turn_id: "cli-turn".into(),
            outcome: agent::TurnOutcome::Completed,
            result_text: String::new(),
            stop_reason: None,
            usage: None,
            detail: Default::default(),
        });
        tick_handle_until(&handle, "its end", || handle.chat_summary().running == 0);
        handle.tick();
        base_told("its end");
        let _ = handle.shutdown();
    }

    /// The page's draft message is where a draft reaches the window: it is told at once, with no tick between.
    #[test]
    fn a_draft_message_is_told_as_the_base_views_change_at_once() {
        let (handle, _, _) = handle_with_recording_page();
        handle.page_message(ViewId::BASE, READY);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        handle.on_busy(move |changed| calls.borrow_mut().push(changed.to_vec()));
        handle.tick();
        heard.borrow_mut().clear();
        let tab = handle.state.borrow().tabs.active();
        let draft = |text: &str| {
            handle.page_message(
                ViewId::BASE,
                &serde_json::json!({ "type": "draft", "request_id": "d1", "tab": tab.0, "text": text }).to_string(),
            )
        };
        draft("a prompt in a tab with no session yet");
        assert_eq!(handle.unsaved_draft_count(), 1, "the premise: it would not come back");
        assert_eq!(
            heard.borrow_mut().drain(..).collect::<Vec<_>>(),
            vec![vec![(ViewId::BASE, false)]]
        );
        draft("a prompt in a tab with no session yet, longer");
        assert!(heard.borrow().is_empty(), "the count did not move");
        draft("");
        assert_eq!(
            heard.borrow_mut().drain(..).collect::<Vec<_>>(),
            vec![vec![(ViewId::BASE, false)]]
        );
    }

    /// A wait for one tab's turn listens for this: the counts come out the same when the turn ends as another starts.
    #[test]
    fn the_busy_hook_hears_one_turn_end_as_another_starts() {
        let dir = agent::state_dirs::test_workspace_dir("panel-busy-swap");
        let (handle, _page) = settled_panel();
        let (first, first_provider) = live_tab(&handle, &dir);
        let second = handle
            .state
            .borrow_mut()
            .tabs
            .open(eitri_core::tab_set::AgentId::Claude);
        let (second_provider, backend) = live_backend(&dir);
        let running = |tab| handle.state.borrow().tabs.get(tab).is_some_and(|t| t.turn_running());
        handle
            .state
            .borrow_mut()
            .tabs
            .get_mut(second)
            .unwrap()
            .set_backend(TabBackend::Live(backend));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let calls = heard.clone();
        handle.on_busy(move |changed| calls.borrow_mut().push(changed.to_vec()));
        first_provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        tick_handle_until(&handle, "the first turn", || running(first));
        handle.tick();
        heard.borrow_mut().clear();

        first_provider.queue(agent::AgentDomainEvent::TurnCompleted {
            turn_id: "t1".into(),
            outcome: agent::TurnOutcome::Completed,
            result_text: String::new(),
            stop_reason: None,
            usage: None,
            detail: Default::default(),
        });
        second_provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t2".into() });
        // Each conversation folds on its own thread: no tick runs until both have, so one report sees both.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while running(first) || !running(second) {
            assert!(std::time::Instant::now() < deadline, "the turns never swapped");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let activity = handle.state.borrow().tabs.view_activity();
        assert_eq!(
            activity,
            handle.state.borrow().reported_activity,
            "the counts did not move"
        );
        tick_handle_until(&handle, "the swap's report", || !heard.borrow().is_empty());
        assert_eq!(heard.borrow_mut().pop(), Some(vec![(ViewId::BASE, true)]));
        handle.tick();
        assert!(heard.borrow().is_empty(), "and once");
        let _ = handle.shutdown();
    }

    /// Each chat view's chip shows its own tabs, so the hook hears a tab's own change even when the
    /// window's sum stays where it was, and both views handed a card in one pump are named.
    #[test]
    fn the_attention_hook_hears_each_views_change_and_names_every_view_handed_a_card() {
        use agent::AgentDomainEvent;
        use eitri_core::attention::Attention;
        let mut tabs = TabSet::new(BackendKind::Sidecar, SessionModeChoice::Auto);
        let base = tabs.active();
        let moved = tabs.open(eitri_core::tab_set::AgentId::Claude);
        let two = ViewId::new(2).unwrap();
        assert_eq!(tabs.break_out(two), Ok(moved));
        let state = state_for_hooks(tabs);
        // Each call: whether the window's value changed, and the views handed a card.
        type Heard = Rc<RefCell<Vec<(bool, Vec<ViewId>)>>>;
        let heard: Heard = Rc::default();
        {
            let heard = heard.clone();
            state.borrow_mut().attention_hook = Some(Rc::new(
                move |before: Attention, after: Attention, handed: &[ViewId]| {
                    heard.borrow_mut().push((before != after, handed.to_vec()));
                },
            ));
        }
        let finished = AgentDomainEvent::TurnCompleted {
            turn_id: "t".into(),
            outcome: agent::TurnOutcome::Completed,
            result_text: String::new(),
            stop_reason: None,
            usage: None,
            detail: Default::default(),
        };
        let card = |id: &str| AgentDomainEvent::PermissionRequested {
            permission_id: id.into(),
            tool_use_id: None,
            tool_name: "Write".into(),
            input: serde_json::json!({}),
            provider_prompt: None,
        };
        let observe = |tab: TabId, event: &AgentDomainEvent| {
            let before = state.borrow().tabs.attention();
            state
                .borrow_mut()
                .tabs
                .get_mut(tab)
                .unwrap()
                .attention
                .observe(std::slice::from_ref(event), false);
            stepped(&state, |state, out| report_attention(state, before, out));
        };

        observe(base, &finished);
        assert_eq!(heard.borrow_mut().pop(), Some((true, vec![])));
        // The window was already unread: only agent 2's chip changes.
        observe(moved, &finished);
        assert_eq!(heard.borrow_mut().pop(), Some((false, vec![])));
        // Nothing changed: not told.
        observe(moved, &finished);
        assert_eq!(heard.borrow_mut().pop(), None);

        // agent 2 is handed a card first, the base view the newest, before one report.
        let before = state.borrow().tabs.attention();
        {
            let mut state = state.borrow_mut();
            state
                .tabs
                .get_mut(moved)
                .unwrap()
                .attention
                .observe(&[card("p1")], false);
            state
                .tabs
                .get_mut(base)
                .unwrap()
                .attention
                .observe(&[card("p2")], false);
        }
        stepped(&state, |state, out| report_attention(state, before, out));
        assert_eq!(heard.borrow_mut().pop(), Some((true, vec![two, ViewId::BASE])));
    }

    /// The trust worker builds the prompt beside its check and tells nobody when it is done: the prompt
    /// reaches the page only through the tick that polls the gate. Held on the worker, the tick keeps its
    /// steady cadence; let go, the prompt is sent and the tick waits for the answer.
    #[test]
    fn a_prompt_built_on_the_trust_worker_is_polled_for_until_it_reaches_the_page() {
        use crate::panel_wake::NextTick;
        let (handle, page) = settled_panel();
        let outer = agent::state_dirs::test_workspace_dir("panel-trust-polled");
        let home = outer.join("home");
        let state_home = outer.join("state");
        let root = home.join("p");
        std::fs::create_dir_all(root.join(".claude")).unwrap();
        std::fs::create_dir_all(&state_home).unwrap();
        std::fs::write(root.join(PROJECT_SETTINGS), session_start_hook("touch /tmp/never")).unwrap();
        let hold = crate::trust_gate::WorkerHold::closed();
        {
            let mut s = handle.state.borrow_mut();
            s.project_dir = root.clone();
            s.canonical_project_dir = root.to_string_lossy().into_owned();
            let store =
                eitri_core::project_trust::TrustStore::new(Some(state_home.as_os_str()), Some(home.as_os_str()));
            s.trust = TrustGate::new_held(store, root.clone(), Some(home.clone()), hold.clone());
            let tab = s.tabs.active();
            gate_start(&mut s, tab, first_send("r1", "hello")).unwrap();
        }
        let sent = page.sent.borrow().len();
        let prompt_sent = || page.sent.borrow()[sent..].iter().any(|p| kind_of(p) == "trust_prompt");
        let mut at = std::time::Instant::now();
        for _ in 0..5 {
            assert_eq!(
                handle.run_tick(at),
                NextTick::At(at + AgentPanelHandle::TICK),
                "the worker owes an answer: polled"
            );
            at += AgentPanelHandle::TICK;
        }
        assert!(!prompt_sent());
        hold.open();
        tick_until_quiet(&handle, at);
        assert!(
            prompt_sent(),
            "the prompt reached the page: {:?}",
            &page.sent.borrow()[sent..]
        );
    }

    /// How the panel's Rust half spends time on one long streamed reply, at three sizes: opt-in
    /// (`cargo test -p eitri-panel long_reply_cost -- --ignored --nocapture`), it prints a table and asserts only that the
    /// text arrived whole. A speed test names no absolute bound; what matters is whether the cost of a tick grows with the
    /// text already held, and how large the snapshot a fresh page is owed gets.
    #[test]
    #[ignore = "a measurement: prints a table, asserts no time"]
    fn long_reply_cost() {
        agent::state_dirs::redirect_state_to_a_test_root();
        let dir = agent::state_dirs::test_workspace_dir("panel-long-reply");
        let batch: usize = std::env::var("LONG_REPLY_BATCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1024);
        for size in [100_000usize, 400_000, 1_200_000] {
            let (handle, page, _host) = handle_with_recording_page();
            page.visible.set(true);
            handle.page_message(ViewId::BASE, READY);
            let (tab, provider) = live_tab(&handle, &dir);
            provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
            handle.tick();
            let batches = size.div_ceil(batch);
            let (mut times, mut bytes) = (Vec::new(), Vec::new());
            let started = std::time::Instant::now();
            for i in 0..batches {
                let head = format!("line {i} ");
                let text = format!("{head}{}\n", "x".repeat(batch.saturating_sub(head.len() + 1)));
                provider.queue(agent::AgentDomainEvent::ContentDelta {
                    turn_id: "t1".into(),
                    kind: agent::ContentKind::Text,
                    text,
                });
                let sent_before: usize = page.sent.borrow().iter().map(String::len).sum();
                let t0 = std::time::Instant::now();
                handle.tick();
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
                bytes.push(page.sent.borrow().iter().map(String::len).sum::<usize>() - sent_before);
            }
            let streamed = started.elapsed().as_secs_f64() * 1000.0;
            let held = handle
                .state
                .borrow()
                .tabs
                .get(tab)
                .unwrap()
                .live()
                .unwrap()
                .projection()
                .transcript
                .iter()
                .map(|entry| entry.text.len())
                .sum::<usize>();
            // A page that comes up now (a reload, a switch back) is owed the whole state.
            page.sent.borrow_mut().clear();
            let t0 = std::time::Instant::now();
            handle.page_message(ViewId::BASE, READY);
            let ready_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let ready_bytes: usize = page.sent.borrow().iter().map(String::len).sum();
            let tenth = (batches / 10).max(1);
            let mean = |xs: &[f64]| xs.iter().sum::<f64>() / xs.len().max(1) as f64;
            let first = mean(&times[..tenth]);
            let last = mean(&times[times.len() - tenth..]);
            let sent_first = bytes[..tenth].iter().sum::<usize>() as f64 / tenth as f64;
            let sent_last = bytes[bytes.len() - tenth..].iter().sum::<usize>() as f64 / tenth as f64;
            eprintln!(
                "[long-reply] rust {size} B: {batches} ticks, total {streamed:.0} ms, first-tenth tick {first:.3} ms / {sent_first:.0} B sent, \
                 last-tenth tick {last:.3} ms / {sent_last:.0} B sent (x{:.1} time), projection holds {held} B, ready snapshot {ready_ms:.1} ms / {ready_bytes} B",
                last / first.max(1e-6)
            );
        }
    }

    /// What a tab of one agent kind is driven through: a way to queue its provider's events.
    struct Driven {
        tab: TabId,
        queue: Box<dyn Fn(agent::AgentDomainEvent)>,
    }

    impl Driven {
        fn start(&self, turn: &str) {
            (self.queue)(agent::AgentDomainEvent::TurnStarted { turn_id: turn.into() });
        }

        fn end(&self, turn: &str, outcome: agent::TurnOutcome) {
            (self.queue)(agent::AgentDomainEvent::TurnCompleted {
                turn_id: turn.into(),
                outcome,
                result_text: String::new(),
                stop_reason: None,
                usage: None,
                detail: Default::default(),
            });
        }

        fn background(&self, running: u32) {
            (self.queue)(agent::AgentDomainEvent::BackgroundCalls { running });
        }
    }

    /// A tab of `agent` in the base view, over a scripted provider of that kind.
    fn driven_tab(handle: &AgentPanelHandle, dir: &std::path::Path, agent: AgentId) -> Driven {
        match agent {
            AgentId::Claude => {
                let (tab, provider) = live_tab(handle, dir);
                Driven {
                    tab,
                    queue: Box::new(move |event| provider.queue(event)),
                }
            }
            other => {
                use eitri_core::test_providers::{empty_trust_plan, ExternalRecordingProvider};
                let provider = std::sync::Arc::new(match &other {
                    AgentId::Codex => ExternalRecordingProvider::codex(),
                    AgentId::Acp(_) => ExternalRecordingProvider::named("acp:gem", false),
                    AgentId::Claude => unreachable!(),
                });
                let backend = AgentBackend::start_external_with(
                    other.clone(),
                    provider.clone(),
                    dir,
                    empty_trust_plan(),
                    SessionModeChoice::Auto,
                    None,
                )
                .expect("a scripted external start succeeds");
                let mut state = handle.state.borrow_mut();
                let tab = state.tabs.open(other);
                state.tabs.get_mut(tab).unwrap().set_backend(TabBackend::Live(backend));
                Driven {
                    tab,
                    queue: Box::new(move |event| provider.inner.queue(event)),
                }
            }
        }
    }

    /// A panel with the two activity hooks recording what they hear.
    fn hooked_panel() -> (AgentPanelHandle, Rc<RefCell<Vec<bool>>>, Rc<std::cell::Cell<usize>>) {
        let (handle, _page) = settled_panel();
        let busy = Rc::new(RefCell::new(Vec::new()));
        let ends = Rc::new(std::cell::Cell::new(0));
        handle.on_busy_changed({
            let busy = busy.clone();
            let state = Rc::downgrade(&handle.state);
            move |on| {
                assert!(
                    state.upgrade().unwrap().try_borrow_mut().is_ok(),
                    "the step has released its state"
                );
                busy.borrow_mut().push(on);
            }
        });
        handle.on_turn_ended({
            let ends = ends.clone();
            move || ends.set(ends.get() + 1)
        });
        handle.tick();
        busy.borrow_mut().clear();
        ends.set(0);
        (handle, busy, ends)
    }

    fn tick_a_few(handle: &AgentPanelHandle) {
        for _ in 0..4 {
            handle.tick();
        }
    }

    #[test]
    fn busy_changes_fire_once_for_claude_codex_and_acp_tabs() {
        for (label, agent) in [
            ("claude", AgentId::Claude),
            ("codex", AgentId::Codex),
            ("acp", AgentId::Acp("gem".into())),
        ] {
            let dir = agent::state_dirs::test_workspace_dir(&format!("panel-busy-edge-{label}"));
            let (handle, busy, ends) = hooked_panel();
            let tab = driven_tab(&handle, &dir, agent);
            assert!(!handle.busy(), "{label}: idle before a turn");
            tab.start("t1");
            tick_handle_until(&handle, "the busy edge", || !busy.borrow().is_empty());
            tick_a_few(&handle);
            assert_eq!(*busy.borrow(), [true], "{label}: one edge for the turn's start");
            assert!(handle.busy(), "{label}: the getter agrees");
            tab.end("t1", agent::TurnOutcome::Completed);
            tick_handle_until(&handle, "the idle edge", || busy.borrow().len() == 2);
            tick_a_few(&handle);
            assert_eq!(*busy.borrow(), [true, false], "{label}: one edge for the turn's end");
            assert!(!handle.busy(), "{label}: idle again");
            assert_eq!(ends.get(), 1, "{label}: one turn end");
            let _ = handle.shutdown();
        }
    }

    /// Claude's tasks list and Codex's calls left running report background work, which keeps the panel busy
    /// after its turn ended; an ACP agent reports none, so its tab is busy only while a turn runs.
    #[test]
    fn background_work_keeps_busy_after_the_turn_ends() {
        for (label, agent) in [("claude", AgentId::Claude), ("codex", AgentId::Codex)] {
            let dir = agent::state_dirs::test_workspace_dir(&format!("panel-busy-background-{label}"));
            let (handle, busy, ends) = hooked_panel();
            let tab = driven_tab(&handle, &dir, agent);
            tab.start("t1");
            tab.background(1);
            tick_handle_until(&handle, "the busy edge", || !busy.borrow().is_empty());
            tab.end("t1", agent::TurnOutcome::Completed);
            tick_handle_until(&handle, "the turn's end", || ends.get() == 1);
            tick_a_few(&handle);
            assert_eq!(
                *busy.borrow(),
                [true],
                "{label}: the background work keeps it busy after the turn"
            );
            assert!(handle.busy(), "{label}");
            tab.background(0);
            tick_handle_until(&handle, "the idle edge", || busy.borrow().len() == 2);
            tick_a_few(&handle);
            assert_eq!(*busy.borrow(), [true, false], "{label}: idle once the last task ended");
            assert_eq!(ends.get(), 1, "{label}: the background edge is no turn end");
            let _ = handle.shutdown();
        }
    }

    /// A turn Claude Code started itself runs where the panel cannot show it: the panel is busy until the
    /// completion that closes it, which is a turn end.
    #[test]
    fn a_turn_the_cli_started_itself_keeps_the_panel_busy() {
        let dir = agent::state_dirs::test_workspace_dir("panel-busy-cli-unseen");
        let (handle, busy, ends) = hooked_panel();
        let tab = driven_tab(&handle, &dir, AgentId::Claude);
        (tab.queue)(agent::AgentDomainEvent::CliWorkUnseen);
        tick_handle_until(&handle, "the busy edge", || !busy.borrow().is_empty());
        assert!(handle.busy());
        assert_eq!(handle.running_count(), 0, "the panel runs no turn of its own");
        tab.end(agent::NO_OPEN_TURN_ID, agent::TurnOutcome::Completed);
        tick_handle_until(&handle, "the idle edge", || busy.borrow().len() == 2);
        tick_a_few(&handle);
        assert_eq!(*busy.borrow(), [true, false]);
        assert_eq!(ends.get(), 1, "the closing completion is a turn end");
        assert!(!handle.busy());
        let _ = handle.shutdown();
    }

    #[test]
    fn turn_end_fires_once_per_tab() {
        let dir = agent::state_dirs::test_workspace_dir("panel-turn-end-per-tab");
        let (handle, busy, ends) = hooked_panel();
        let first = driven_tab(&handle, &dir, AgentId::Claude);
        let second = driven_tab(&handle, &dir, AgentId::Codex);
        assert_ne!(first.tab, second.tab);
        first.start("t1");
        second.start("t2");
        // The busy edge, not the count alone: the count reads the projections, which their workers move between ticks,
        // and a tick that first sees the turns already ended would never see the window busy.
        tick_handle_until(&handle, "both running, told busy", || {
            handle.running_count() == 2 && *busy.borrow() == [true]
        });
        // One completes, one is interrupted: both are turn ends.
        first.end("t1", agent::TurnOutcome::Completed);
        second.end("t2", agent::TurnOutcome::Interrupted);
        tick_handle_until(&handle, "both ends", || ends.get() == 2);
        tick_a_few(&handle);
        assert_eq!(ends.get(), 2, "once per tab, interrupts included");
        assert_eq!(*busy.borrow(), [true, false], "and the aggregate flipped once each way");
        let _ = handle.shutdown();
    }

    #[test]
    fn a_session_closed_mid_turn_ends_busy_without_a_turn_end() {
        let dir = agent::state_dirs::test_workspace_dir("panel-closed-mid-turn");
        let (handle, busy, ends) = hooked_panel();
        let tab = driven_tab(&handle, &dir, AgentId::Claude);
        tab.start("t1");
        tick_handle_until(&handle, "the busy edge", || !busy.borrow().is_empty());
        (tab.queue)(agent::AgentDomainEvent::SessionClosed { reason: "gone".into() });
        tick_handle_until(&handle, "the idle edge", || busy.borrow().len() == 2);
        tick_a_few(&handle);
        assert_eq!(*busy.borrow(), [true, false]);
        assert_eq!(ends.get(), 0, "a session that closed ended no turn");
        assert!(!handle.busy());
        let _ = handle.shutdown();
    }

    /// A turn that changed one file, through the tick: its page is told the turn ended, then sent the
    /// status band's hint with the count, at the default `"key"` level.
    #[test]
    fn a_turn_that_changed_a_file_sends_its_page_the_band_hint_after_the_turns_end() {
        agent::state_dirs::redirect_state_to_a_test_root();
        let dir = agent::state_dirs::test_workspace_dir("panel-probe-band-hint");
        std::fs::write(dir.join("w.txt"), "one\ntwo\n").unwrap();
        let review_dir = agent::state_dirs::test_workspace_dir("panel-probe-band-hint-store");
        let (handle, page) = settled_panel();
        {
            let mut state = handle.state.borrow_mut();
            state.review_hint = eitri_core::agent_prefs::ReviewHintLevel::Key;
            let options = eitri_core::turn_review::ReviewOptions {
                excludes: Some(None),
                trim_every: std::time::Duration::MAX,
                ..eitri_core::turn_review::ReviewOptions::default()
            };
            state
                .tabs
                .install_turn_review(eitri_core::turn_review::TurnReview::with_options(
                    Some(review_dir),
                    &dir,
                    options,
                ))
                .unwrap();
        }
        let (tab, provider) = live_tab(&handle, &dir);
        provider.open_session("sess-probe", &dir);
        provider.queue(agent::AgentDomainEvent::TurnStarted { turn_id: "t1".into() });
        tick_handle_until(&handle, "the base", || {
            handle
                .state
                .borrow()
                .tabs
                .turn_review()
                .unwrap()
                .turns("sess-probe")
                .first()
                .is_some_and(|r| matches!(r.base, eitri_core::turn_review::Snap::Taken { .. }))
        });
        std::fs::write(dir.join("w.txt"), "one\nthree\n").unwrap();
        provider.queue(agent::AgentDomainEvent::TurnCompleted {
            turn_id: "t1".into(),
            outcome: agent::TurnOutcome::Completed,
            result_text: String::new(),
            stop_reason: None,
            usage: None,
            detail: Default::default(),
        });
        tick_handle_until(&handle, "the review hint", || {
            page.sent
                .borrow()
                .iter()
                .any(|p| serde_json::from_str::<serde_json::Value>(p).unwrap()["kind"] == "review_hint")
        });
        let sent = page.sent.borrow();
        let kinds: Vec<serde_json::Value> = sent.iter().map(|p| serde_json::from_str(p).unwrap()).collect();
        let ended = kinds
            .iter()
            .position(|v| {
                v["kind"] == "events"
                    && v["events"]
                        .as_array()
                        .is_some_and(|e| e.iter().any(|e| e["type"] == "turn_completed"))
            })
            .expect("the turn's end reached the page");
        let hints: Vec<(usize, &serde_json::Value)> = kinds
            .iter()
            .enumerate()
            .filter(|(_, v)| v["kind"] == "review_hint")
            .collect();
        assert_eq!(hints.len(), 1, "{sent:?}");
        let (at, hint) = hints[0];
        assert!(at > ended, "the hint follows the turn's end: {sent:?}");
        assert_eq!(
            (hint["tab"].as_u64(), hint["turn"].as_u64(), hint["files"].as_u64()),
            (Some(tab.0), Some(1), Some(1))
        );
    }
}
