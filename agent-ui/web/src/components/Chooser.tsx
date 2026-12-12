import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { KeyboardEvent, ReactNode, RefObject } from "react";
import type { ChooserEnvelope, PermissionModeChoice, RestoreOffer, TabId, TabInfo } from "../types";
import { choosable, chooserRows, pickerStep, relativeWhen, resumeMode, rowKey, tabStateWord } from "../chooser";
import type { ChooserRow } from "../chooser";
import { shortId } from "./SessionRow";
import { restoreSummary } from "./Dashboard";
import { isShiftTab, modeFixedMessage, modeKeyRoute } from "../modeKey";
import { isModifierKey } from "../typingGuard";
import { NO_TEXT_ASSIST } from "../textField";

type Props = {
  envelope: ChooserEnvelope;
  tabs: TabInfo[];
  active: TabId | null;
  defaultMode: PermissionModeChoice;
  projectDir: string;
  newTabChord: string;
  /** Bumped by `App` on `pane_focus` regaining focus, `enter_input` and `arrive`,
   *  so a chooser that lost DOM focus across a GTK round trip gets it back -- the rename input if
   *  one is open, else the filter input if one is open, else the root. Mount counts as a request
   *  too (initial value 0 or otherwise -- the effect below always runs on mount, like the old
   *  mount-only effect it replaces). */
  focusRequest: number;
  /** Bumped by `App.tsx`'s `dropPendingKeys()` on every cancel route this overlay
   *  never sees as a key of its own -- a focus round trip (`pane_focus`), `arrive`, a HINT, a tab
   *  switch, another overlay. It ends the chooser's own lone-`g` wait, as those routes end the
   *  panel's waiting prefix, count and leader sequence (`Shift+Tab`, which the chooser does see, ends
   *  it in `onKeyDown`). Optional, so this component's own tests need no stand-in. */
  dropKeysRequest?: number;
  /** The last window's tabs, while Rust offers them back (`Hello.restore`): the first row, so the dashboard's `s` can
   *  be reached from the editor. */
  restore?: RestoreOffer | null;
  onRestoreLast?: () => void;
  onSwitch: (tab: TabId) => void;
  onResume: (providerSessionId: string) => void;
  onNewSession: () => void;
  onCloseTab: (tab: TabId) => void;
  onRenameTab: (tab: TabId, name: string) => void;
  onCycleMode: () => void;
  /** `Shift+Tab` on an open tab's own row: toggles THAT tab's mode -- an open tab's mode
   *  is switchable, so the old "fixed for this session" flash was false. Only offered
   *  where Rust would act on it: leaving bypass (any tab, any state), or entering it on the active
   *  tab (Rust asks first; the prompt is answered here, in the chooser). */
  onCycleTabMode: (tab: TabId) => void;
  onLeave: () => void;
  /** The window-close prompt AND an open bypass confirm both own every key ahead of
   *  everything else here too -- lifted out of `App.tsx` for the same reason `EmptyTab` takes it.
   *  Tried first in `onKeyDown`, ahead of even this component's own Shift+Tab (`cycleMode`): a
   *  `y`/`Y`/anything-else answering the prompt must never also move the chooser's cursor or choose
   *  a row. */
  answerConfirm: (event: KeyboardEvent<HTMLDivElement>) => boolean;
};

function canChoose(row: ChooserRow): boolean {
  return choosable(row) || (row.kind === "record" && row.record.heldByPartner === true);
}

/** An IME's own Enter/Esc: `isComposing`, or the legacy 229 some WebKit builds still report. */
function composing(event: KeyboardEvent): boolean {
  return event.nativeEvent.isComposing || event.keyCode === 229;
}

function projectName(dir: string): string {
  const trimmed = dir.replace(/\/+$/, "");
  const segment = trimmed.slice(trimmed.lastIndexOf("/") + 1);
  return segment === "" ? dir : segment;
}

/** Wraps the first case-insensitive match of `needle` in `text` with `<mark>`, so a filter shows
 *  where it matched. Renders `text` plain when `needle` is empty or does not occur. */
function Highlighted({ text, needle }: { text: string; needle: string }): ReactNode {
  if (needle === "") return text;
  const idx = text.toLowerCase().indexOf(needle);
  if (idx === -1) return text;
  return (
    <>
      {text.slice(0, idx)}
      <mark>{text.slice(idx, idx + needle.length)}</mark>
      {text.slice(idx + needle.length)}
    </>
  );
}

/** Row 1's leading text: the record's name (bold) then its title (muted), or just the title, or
 *  `untitled` (muted) when neither exists. */
function RecordLead({ name, title, needle }: { name: string | null; title: string | null; needle: string }): ReactNode {
  if (name !== null) {
    return (
      <>
        <strong>
          <Highlighted text={name} needle={needle} />
        </strong>
        {title !== null && (
          <span className="chooser-muted">
            {" "}
            <Highlighted text={title} needle={needle} />
          </span>
        )}
      </>
    );
  }
  if (title !== null) return <Highlighted text={title} needle={needle} />;
  return <span className="chooser-muted">untitled</span>;
}

/** The leading number an open tab's `ChooserTab.label` carries (`"<n> <name>"`, `tabs::label`),
 *  preferring the joined `TabInfo.number` when one is present. */
function tabNumber(tab: { tab: TabId; label: string }, info: TabInfo | null): number {
  if (info !== null) return info.number;
  return Number(tab.label.split(" ", 1)[0]) || 0;
}

/** The mode line, above the keys (a choice says what it does): what a resume of the row under the
 *  cursor will run in, and where. An open tab's own mode is no longer "fixed":
 *  the line says what `Shift+Tab` does to it from here -- see `tabModeRoute`.
 *
 *  The mode key cycles manual -> auto -> bypass (Claude Code's order), so the hint says "cycle" (it said
 *  "toggle" while the key was an auto/bypass toggle, 2026-09-27 to 2026-10-14; before that "cycle", after
 *  Claude Code's own N-mode footer).
 *
 *  Deliberately NOT `modePill` (`tabs.ts`) -- that helper's own established wording is `⏵⏵ auto on
 *  (shift+tab to cycle)` (`tabs.test.ts`), one word short of the chooser's
 *  `Resume in ⏵⏵ auto mode on (shift+tab to cycle)`: the
 *  chooser's own phrasing names the mode as a noun ("auto mode") before saying it is on, which
 *  reads better in a full sentence than the footer pill's terser form does. */
function modeLine(row: ChooserRow | undefined, active: TabInfo | null, defaultMode: PermissionModeChoice): ReactNode {
  // A filter matching nothing leaves no row under the cursor, and this read
  // `row.kind` on `undefined` -- the throw unmounted the whole panel. No row, no line (`keysLine` below
  // takes the same `undefined`).
  if (row === undefined) return null;
  if (row.kind === "restore") {
    return row.offer.bypass > 0
      ? "Each tab comes back in the mode it had; a tab saved in bypass asks first"
      : "Each tab comes back in the mode it had";
  }
  if (row.kind === "tab") {
    const mode = row.info?.mode ?? "auto";
    const route = tabModeRoute(row, active);
    const tail =
      route === "toggle" ? "(shift+tab to cycle)" : route === "ended" ? "· the session has ended" : "· switch to it to change";
    return (
      <>
        Tab {tabNumber(row.tab, row.info)} runs in <ModeGlyph mode={mode} /> {mode} mode on {tail}
      </>
    );
  }
  const { mode } = resumeMode(active, defaultMode);
  const verb = row.kind === "new" ? "Start" : "Resume";
  return (
    <>
      {verb} in <ModeGlyph mode={mode} /> {mode} mode on (shift+tab to cycle)
    </>
  );
}

/** What `Shift+Tab` on an open tab's row does, matching what Rust's `TabSet::cycle_mode` would do
 *  with it: leaving bypass works on any tab in any state; manual -> auto works on any tab whose session
 *  has not ended, on screen or not, since it asks nothing; entering bypass is refused on an
 *  ended/failed tab (`modeKeyRoute`'s "fixed") and on a tab that is not the one on screen ("tab N is
 *  not the one on screen"), because only the tab on screen can show its question -- both said here
 *  instead of sending a command Rust would only refuse into a banner hidden under this overlay. */
function tabModeRoute(row: Extract<ChooserRow, { kind: "tab" }>, active: TabInfo | null): "toggle" | "ended" | "elsewhere" {
  const info = row.info;
  const route = modeKeyRoute({ confirmOpen: false, chooserOpen: false, tabState: info?.state ?? null, tabMode: info?.mode ?? null });
  if (route === "fixed") return "ended";
  if (info?.mode === "bypass" || info?.mode === "manual") return "toggle";
  return active !== null && row.tab.tab === active.id ? "toggle" : "elsewhere";
}

/** The `⏵⏵` glyph, split into its own span so the font stack and colour rules stay
 *  scoped to `.mode-glyph` alone -- the same span `StatusBand` already draws it with. */
function ModeGlyph({ mode }: { mode: PermissionModeChoice }) {
  return (
    <span className="mode-glyph" data-mode-name={mode}>
      ⏵⏵
    </span>
  );
}

/** The keys line, worded for the row under the cursor: only an open tab offers
 *  `ctrl+r rename` and `x close tab`, and only an open tab reads `enter switch` rather than
 *  `enter resume`. */
function keysLine(row: ChooserRow | undefined): string {
  const parts = [row?.kind === "tab" ? "enter switch" : row?.kind === "restore" ? "enter restore" : "enter resume", "/ filter"];
  if (row?.kind === "tab") parts.push("ctrl+r rename", "x close tab");
  parts.push("shift+tab mode", "esc");
  return parts.join(" · ");
}

/** `prefix w`. Owns every key while open, like the `?` overlay. Copies Claude Code's
 *  `/resume` picker (two-line rows, `/` to filter, `ctrl+r to rename`) with tmux `choose-tree`'s
 *  open-windows-first order. */
export function Chooser({
  envelope,
  tabs,
  active,
  defaultMode,
  projectDir,
  newTabChord,
  focusRequest,
  dropKeysRequest,
  restore = null,
  onRestoreLast,
  onSwitch,
  onResume,
  onNewSession,
  onCloseTab,
  onRenameTab,
  onCycleMode,
  onCycleTabMode,
  onLeave,
  answerConfirm,
}: Props) {
  const [filter, setFilter] = useState("");
  const [filtering, setFiltering] = useState(false);
  const [renaming, setRenaming] = useState<{ tab: TabId; value: string } | null>(null);
  // A local flash: why `Shift+Tab` on an open tab's row did nothing (`tabModeRoute`). Not the
  // window's own `showFlash`/footer -- the chooser is a full overlay drawn over it (`.chooser` is
  // `position: absolute; inset: 0`), so that flash would be invisible while this is open.
  const [flash, setFlash] = useState<{ text: string; seq: number } | null>(null);
  const flashSeq = useRef(0);
  useEffect(() => {
    if (flash === null) return;
    const seq = flash.seq;
    const timer = setTimeout(() => setFlash((f) => (f?.seq === seq ? null : f)), 2000);
    return () => clearTimeout(timer);
  }, [flash]);
  function showFlash(text: string) {
    flashSeq.current += 1;
    setFlash({ text, seq: flashSeq.current });
  }

  // Starts on the active tab's row, not row 1: the reader is most likely to stay or move one step. While the
  // last window's tabs are on offer it starts on that row: the empty tab is the only one open, and the offer
  // is what the person opened this list to take.
  const [cursor, setCursor] = useState(() => {
    const rows = chooserRows(envelope, tabs, "", restore);
    const offered = rows.findIndex((r) => r.kind === "restore");
    if (offered >= 0) return offered;
    return Math.max(0, rows.findIndex((r) => r.kind === "tab" && r.tab.tab === active));
  });
  const rootRef = useRef<HTMLDivElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const renameRef = useRef<HTMLInputElement>(null);
  const needle = filter.trim().toLowerCase();
  const rows = chooserRows(envelope, tabs, filter, restore);
  const current: ChooserRow | undefined = rows[Math.min(cursor, rows.length - 1)];
  // The cursor is an index into the filtered rows, and a new envelope (titles read after the chooser opened)
  // can change which rows a filter matches: then the cursor goes back to the row it was on, by what the row
  // is, so Enter never chooses a row the user did not move to. A row that left the list leaves the index.
  const anchor = useRef<{ envelope: ChooserEnvelope; key: string | null }>({ envelope, key: null });
  useLayoutEffect(() => {
    let key = current === undefined ? null : rowKey(current);
    if (anchor.current.envelope !== envelope && anchor.current.key !== null) {
      const at = rows.findIndex((r) => rowKey(r) === anchor.current.key);
      if (at >= 0) {
        if (at !== Math.min(cursor, rows.length - 1)) setCursor(at);
        key = anchor.current.key;
      }
    }
    anchor.current = { envelope, key };
  });
  const activeInfo = tabs.find((t) => t.id === active) ?? null;

  /** Replaces the old mount-only focus effect (`focusRequest` starts at some value
   *  either way, so mount still focuses). Re-focuses whichever of the rename input, the filter
   *  input or the root currently has the live control, on every bump from `App` -- not just once.
   *  No `select()` here (that would clobber a half-typed rename/filter value on a mere re-focus);
   *  the `[renamingTab]` effect below still selects, since ITS trigger really is a fresh rename. */
  useEffect(() => {
    if (renaming !== null) renameRef.current?.focus();
    else if (filtering) filterRef.current?.focus();
    else rootRef.current?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusRequest]);
  useEffect(() => {
    if (filtering) filterRef.current?.focus();
    else if (renaming === null) rootRef.current?.focus();
  }, [filtering, renaming]);
  // Keyed on the tab being renamed, not on the `renaming` object: every keystroke makes a new object, and selecting
  // again would make the next key replace everything typed so far.
  const renamingTab = renaming?.tab ?? null;
  useEffect(() => {
    if (renamingTab !== null) {
      renameRef.current?.focus();
      renameRef.current?.select();
    }
  }, [renamingTab]);
  useEffect(() => {
    rootRef.current?.querySelector(".chooser-row.current")?.scrollIntoView({ block: "nearest" });
  }, [cursor, filter]);

  /** One step of the list cursor, clamped to the rows: an empty list clamps to 0 (a `-1` left no row
   *  under the cursor once the filter was cleared again). */
  function moveCursor(step: 1 | -1) {
    setCursor((c) => Math.max(0, Math.min(c + step, rows.length - 1)));
  }

  function choose(row: ChooserRow | undefined) {
    if (row === undefined || !canChoose(row)) return;
    if (row.kind === "new") onNewSession();
    else if (row.kind === "restore") onRestoreLast?.();
    else if (row.kind === "tab") onSwitch(row.tab.tab);
    else onResume(row.record.providerSessionId);
  }

  function cycleMode(row: ChooserRow | undefined) {
    if (row === undefined) return;
    if (row.kind !== "tab") {
      onCycleMode();
      return;
    }
    const route = tabModeRoute(row, activeInfo);
    if (route === "toggle") onCycleTabMode(row.tab.tab);
    else if (route === "ended") showFlash(modeFixedMessage("r"));
    else showFlash(`switch to tab ${tabNumber(row.tab, row.info)} to change its mode`);
  }

  // vim's `gg` (missing until a GUI pass on 2026-09-26). A lone `g` waits for its next key
  // with no timeout, and that key either completes `gg` or cancels the wait -- swallowed, nothing runs,
  // as vim's `nv_g_cmd` does for a `g` no command follows. It used to drop the `g` and then do what the
  // key does, so `gx` asked to close a tab and `gEnter` chose a row. A bare modifier is not "the next
  // key" (the Shift of a `G`).
  const pendingG = useRef(false);
  // The window's own cancel routes (`dropKeysRequest`'s doc). Also runs on mount,
  // where there is nothing waiting yet.
  useEffect(() => {
    pendingG.current = false;
  }, [dropKeysRequest]);
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (composing(event)) return;
    // A bypass (or window-close) confirm owns every key ahead of everything else in
    // here too, even the filter/rename inputs and this component's own Shift+Tab below -- `j`/`k`/
    // `Enter` must never move the cursor or choose a row while it is answering a y/n instead.
    if (answerConfirm(event)) return;
    // Shift+Tab is claimed here even while the filter or rename input is focused --
    // App.tsx's document-capture router (`modeKey.ts`) already routed here (`route === "overlay"`)
    // because the chooser is open, and this component's own row-dependent choice (`cycleMode`) still
    // decides between `cycle_mode` and `cycle_default_mode`. Ahead of the filtering/renaming guard,
    // deliberately: that guard exists to stop navigation keys from fighting a typed value, but
    // Shift+Tab types nothing into either box.
    if (isShiftTab(event)) {
      event.preventDefault();
      event.stopPropagation();
      // Shift+Tab is a key after a waiting `g`, and (unlike a bare modifier) it does something
      // here -- so it ends the wait, as it drops the panel's own pending keys (`App.tsx`).
      pendingG.current = false;
      cycleMode(current);
      return;
    }
    if (filtering || renaming !== null) return;
    // `↓` and `Ctrl+n` are `j`, `↑` and `Ctrl+p` are `k`, and take the whole path below -- a pending
    // `g` and the allow-list included.
    const step = pickerStep(event);
    const key = step === null ? event.key : step > 0 ? "j" : "k";
    if (pendingG.current) {
      if (isModifierKey(event.key)) return;
      pendingG.current = false;
      event.preventDefault();
      event.stopPropagation();
      if (key === "g") setCursor(0);
      return;
    }
    // A `g` held with Ctrl, Alt or Meta is a chord for something else: it arms no `gg` wait, which would
    // swallow the next plain key (the same rule as the panel's own g/z/[/]).
    if (key === "g" && (event.ctrlKey || event.altKey || event.metaKey)) return;
    if (key === "g" || key === "G") {
      event.preventDefault();
      event.stopPropagation();
      if (key === "G") setCursor(Math.max(rows.length - 1, 0));
      else pendingG.current = true;
      return;
    }
    if (event.ctrlKey && key === "r") {
      event.preventDefault();
      event.stopPropagation();
      // From the tab's own name, as the tab bar's rename starts: the row's label carries its number too (and
      // ` · agent N` in an extra view), which Enter would otherwise save as part of the name.
      if (current?.kind === "tab") {
        const id = current.tab.tab;
        setRenaming({ tab: id, value: tabs.find((t) => t.id === id)?.name ?? "" });
      }
      return;
    }
    if (!["j", "k", "Enter", "x", "/", "Escape", "q"].includes(key)) return;
    event.preventDefault();
    event.stopPropagation();
    if (key === "j") moveCursor(1);
    else if (key === "k") moveCursor(-1);
    else if (key === "Enter") choose(current);
    else if (key === "x") {
      if (current?.kind === "tab") onCloseTab(current.tab.tab);
      // else: `x` is only bound on an open tab's row (the keys line says so); do nothing.
    } else if (key === "/") setFiltering(true);
    else if (key === "Escape" || key === "q") onLeave();
  }

  const shownCount = rows.filter((r) => r.kind !== "new" && r.kind !== "restore").length;
  const totalCount = envelope.open.length + envelope.records.length;
  const project = projectName(projectDir);

  return (
    <div className="chooser" role="dialog" aria-label="Choose a session" tabIndex={-1} ref={rootRef} onKeyDown={onKeyDown}>
      <div className="chooser-header">
        <span className="chooser-title">Sessions</span>
        <span className="chooser-project">{project}</span>
        <span className="chooser-counts">
          {needle === "" ? `${envelope.open.length} open · ${envelope.records.length} earlier` : `${shownCount} of ${totalCount}`}
          {needle === "" && envelope.limit !== undefined && ` · only the newest ${envelope.limit} are kept`}
        </span>
      </div>
      {filtering || filter !== "" ? (
        <input
          ref={filterRef}
          {...NO_TEXT_ASSIST}
          className="chooser-filter"
          aria-label="Filter sessions"
          placeholder="filter by name or title"
          value={filter}
          onChange={(e) => {
            setFilter(e.target.value);
            setCursor(0);
          }}
          onKeyDown={(event) => {
            if (composing(event)) return;
            // The four list keys move the list from the filter box too, and it keeps the keys --
            // `j`/`k` are typed text in here, so these are the only way to move while filtering.
            const step = pickerStep(event);
            if (step !== null) {
              event.preventDefault();
              event.stopPropagation();
              moveCursor(step);
              return;
            }
            if (event.key === "Enter" || event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              if (event.key === "Escape") setFilter("");
              setFiltering(false);
            }
          }}
        />
      ) : null}
      <ul className="chooser-list">
        {(() => {
          let group: "open" | "record" | null = null;
          const items: ReactNode[] = [];
          rows.forEach((row, index) => {
            const nextGroup = row.kind === "record" ? "record" : "open";
            if (nextGroup !== group) {
              items.push(
                <li key={`group-${nextGroup}`} className="chooser-group" aria-hidden="true">
                  {nextGroup === "open" ? "Open in this window" : `Earlier in ${project}`}
                </li>,
              );
            }
            group = nextGroup;
            items.push(
              <li key={`row-${index}`}>
                <ChooserRowItem
                  row={row}
                  current={index === cursor}
                  needle={needle}
                  newTabChord={newTabChord}
                  renaming={renaming}
                  renameRef={renameRef}
                  onClick={() => choose(row)}
                  onRenameChange={(value) => setRenaming((r) => (r === null ? r : { ...r, value }))}
                  onRenameCommit={() => {
                    if (renaming !== null) onRenameTab(renaming.tab, renaming.value);
                    setRenaming(null);
                  }}
                  onRenameCancel={() => setRenaming(null)}
                />
              </li>,
            );
          });
          return items;
        })()}
        {rows.length === 0 && <li className="chooser-empty">nothing matches</li>}
      </ul>
      <div className="chooser-mode-line">{flash !== null ? flash.text : modeLine(current, activeInfo, defaultMode)}</div>
      <div className="chooser-keys">{keysLine(current)}</div>
    </div>
  );
}

function ChooserRowItem({
  row,
  current,
  needle,
  newTabChord,
  renaming,
  renameRef,
  onClick,
  onRenameChange,
  onRenameCommit,
  onRenameCancel,
}: {
  row: ChooserRow;
  current: boolean;
  needle: string;
  newTabChord: string;
  renaming: { tab: TabId; value: string } | null;
  renameRef: RefObject<HTMLInputElement>;
  onClick: () => void;
  onRenameChange: (value: string) => void;
  onRenameCommit: () => void;
  onRenameCancel: () => void;
}) {
  const classes = ["chooser-row", current ? "current" : "", canChoose(row) ? "" : "unchoosable"].filter(Boolean).join(" ");
  // The current row's sign cell is the panel's cursor, a solid block holding `›`, in
  // place of whatever sign the row has (a GUI pass on 2026-09-26 found it was never drawn).
  const cursorSign = <span className="chooser-sign">›</span>;
  if (row.kind === "new") {
    return (
      <div className={classes} onClick={onClick}>
        {current ? cursorSign : <span className="chooser-sign" />}
        <span className="chooser-line1">
          <span className="chooser-lead">+ New session</span>
          <span className="chooser-right chooser-muted">{newTabChord}</span>
        </span>
      </div>
    );
  }
  if (row.kind === "restore") {
    return (
      <div className={classes} onClick={onClick}>
        {current ? cursorSign : <span className="chooser-sign" />}
        <span className="chooser-line1">
          <span className="chooser-lead">↻ Restore last session</span>
        </span>
        <span className="chooser-line2 chooser-muted">{restoreSummary(row.offer)}</span>
      </div>
    );
  }
  if (row.kind === "tab") {
    const isRenaming = renaming !== null && renaming.tab === row.tab.tab;
    const word = tabStateWord(row.info);
    const sign = word === "running" ? "running" : word === "done, unread" ? "unread" : null;
    const mode = row.info?.mode ?? "auto";
    const title = row.info?.title ?? null;
    // Every row once read "⏵⏵ auto · sidecar", which no other session picker shows and which said
    // nothing: bypass is the one mode worth a glance here (auto is the default and carries nothing
    // new); the backend name is gone entirely (it lives only in `prefix i` / `<leader>i`,
    // `DetailPopover`).
    const bypass = mode === "bypass";
    return (
      <div className={classes} onClick={onClick}>
        {current ? cursorSign : <span className={sign === null ? "chooser-sign" : `chooser-sign chooser-sign-${sign}`} />}
        <span className="chooser-line1">
          {isRenaming ? (
            <input
              ref={renameRef}
              {...NO_TEXT_ASSIST}
              className="chooser-rename"
              aria-label={`Rename tab ${row.tab.tab}`}
              value={renaming!.value}
              onClick={(e) => e.stopPropagation()}
              onChange={(e) => onRenameChange(e.target.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                if (event.key === "Enter") {
                  event.preventDefault();
                  event.stopPropagation();
                  onRenameCommit();
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  onRenameCancel();
                }
              }}
            />
          ) : (
            <span className="chooser-lead">
              <Highlighted text={row.tab.label} needle={needle} />
            </span>
          )}
          <span className="chooser-right">
            {row.tab.marker === "needs_input" && `⚑${row.tab.pending > 1 ? row.tab.pending : ""} `}
            {/* An empty (not-started) tab's own label already says "new" (`tabs::label`); its state
                word would only repeat it. */}
            {word !== "new" && word}
          </span>
        </span>
        {(bypass || title !== null) && (
          <span className="chooser-line2 chooser-muted">
            {/* The same `.mode-glyph[data-mode-name="bypass"]` token the band and the mode line
                above already colour bypass with (`--nv-error`) -- no new colour invented. */}
            {bypass && (
              <>
                <ModeGlyph mode="bypass" /> bypass
              </>
            )}
            {bypass && title !== null && " · "}
            {title}
          </span>
        )}
      </div>
    );
  }
  const record = row.record;
  return (
    <div className={classes} onClick={onClick}>
      {current ? cursorSign : <span className="chooser-sign">{record.heldElsewhere && !record.heldByPartner ? "⊘" : ""}</span>}
      <span className="chooser-line1">
        <span className="chooser-lead">
          <RecordLead name={record.name} title={record.title} needle={needle} />
        </span>
        <span className="chooser-right">{relativeWhen(Date.now(), record.updatedAt)}</span>
      </span>
      <span className="chooser-line2 chooser-muted">
        {/* No longer "sidecar · <id>" -- the backend carries nothing (every
            release build reads "sidecar"), the short id is what tells an untitled record apart. */}
        {record.heldByPartner ? `in window ${record.partnerWindow ?? 2}` : record.heldElsewhere ? "open in another window, can't be resumed here" : shortId(record.providerSessionId)}
      </span>
    </div>
  );
}
