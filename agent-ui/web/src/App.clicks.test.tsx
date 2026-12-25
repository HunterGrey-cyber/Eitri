// @vitest-environment jsdom
/** The click rule (`./app/useAim`) for everything that waits: a question, a plan, a permission card. A click takes an
 *  answer once the pointer has moved since that answer came where it is, and one that takes nothing says why. */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
vi.unmock("./afterPaint");
import App from "./App";
import { applyEvents, initialState } from "./reducer";
import { EMPTY_PANEL_TABLE } from "./keymap";
import type { AgentDomainEvent, AgentUiState } from "./types";
import { cardClock, dispatch, HELLO, installWebkitStub, LIVE_TAB, wait } from "./testHarness";
import { stubBandWidth } from "./testFixtures";

const TAB = { ...LIVE_TAB, mode: "manual" };
let posted: Array<Record<string, unknown>>;
let widen: (container: HTMLElement) => void;
let revision = 3;
/** The mode plan mode was entered from: Bypass adds an approval that keeps it. */
let origin = "manual";
beforeAll(() => { Element.prototype.scrollIntoView = vi.fn(); });
beforeEach(() => { posted = installWebkitStub(); cardClock(); widen = stubBandWidth(); });
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); origin = "manual"; });

const OPENING: AgentDomainEvent[] = [
  { type: "user_prompt_submitted", text: "tidy up" },
  { type: "turn_started", turn_id: "t1" },
];
function hostState(more: AgentDomainEvent[] = []): AgentUiState {
  const base = initialState();
  const live = { ...base, status: { kind: "running" }, planning: { phase: "planning", origin },
    capabilities: { ...base.capabilities, interrupt: true, planMode: true } } as AgentUiState;
  return applyEvents(live, [...OPENING, ...more]);
}
/** The mouse moves to a place of the page. */
const mouseAt = (el: Element, clientX: number, clientY: number) => act(() => {
  el.dispatchEvent(Object.assign(new MouseEvent("pointermove", { bubbles: true, clientX, clientY }), { pointerType: "mouse" }));
});
/** Tab 1 live with a turn running, the pane focused, the keys in the empty box, which nobody has typed in; the pointer was
 *  over the page before, or not (`unseen`). */
function inTheBox(cardJump?: Record<string, unknown>, unseen = false) {
  revision = 3;
  const { container } = render(<App />);
  dispatch({ kind: "hello", ...HELLO });
  if (cardJump !== undefined) dispatch({ kind: "display", thinking: "collapsed", cardJump });
  dispatch({ kind: "tabs", active: 1, tabs: [TAB] });
  dispatch({ kind: "snapshot", tab: 1, throughRevision: 3, state: hostState() });
  dispatch({ kind: "keymap", prefix: "Ctrl+b", window: [], prefixKeys: [], panel: EMPTY_PANEL_TABLE, newTabChord: "Ctrl+b c" });
  dispatch({ kind: "pane_focus", focused: true });
  dispatch({ kind: "enter_input" });
  act(() => widen(container));
  wait(300);
  if (!unseen) mouseAt(container, 900, 900);
  expect(document.activeElement).toBe(box(container));
  return container;
}
const box = (c: HTMLElement) => c.querySelector<HTMLTextAreaElement>('[aria-label="Message the agent"]');
const draft = (c: HTMLElement) => box(c)?.value ?? c.querySelector(".composer-draft")?.textContent ?? "";
const band = (c: HTMLElement) => { act(() => widen(c)); return c.querySelector(".status-band")?.textContent ?? ""; };
const dock = (c: HTMLElement) => c.querySelector<HTMLElement>(".question-dock, .plan-dock");
/** Everything that would answer, approve, refuse or stop something. */
const DECIDES = ["permission_response", "editor_card_answer", "question_answer", "question_decline", "plan_resolve", "interrupt"];
const decided = () => posted.filter((m) => DECIDES.includes(m.type as string));
const codeOf = (ch: string) => (/^[a-z]$/i.test(ch) ? `Key${ch.toUpperCase()}` : /^\d$/.test(ch) ? `Digit${ch}` : ch === " " ? "Space" : ch);
const MODIFIERS = [["ctrlKey", "Control", "ControlLeft"], ["altKey", "Alt", "AltLeft"], ["shiftKey", "Shift", "ShiftLeft"]] as const;
/** One key where the keys are now, as a keyboard sends it: its modifiers down, itself down, the text it makes in a text
 *  field that lets it, itself up, the modifiers up. */
function press(key: string, init: Record<string, unknown> = {}, gap = 90) {
  const mods = MODIFIERS.filter(([flag]) => init[flag] === true);
  for (const [, name, code] of mods) {
    fireEvent.keyDown(document.activeElement ?? document.body, { ...init, key: name, code });
    wait(30);
  }
  const at = document.activeElement ?? document.body;
  const kept = fireEvent.keyDown(at, { key, code: codeOf(key), ...init });
  if (kept && (at instanceof HTMLTextAreaElement || at instanceof HTMLInputElement) && !at.readOnly && Array.from(key).length === 1 && init.ctrlKey !== true && init.altKey !== true) {
    fireEvent.change(at, { target: { value: at.value + key } });
  }
  fireEvent.keyUp(document.activeElement ?? document.body, { key, code: codeOf(key), ...init });
  for (const [, name, code] of mods) fireEvent.keyUp(document.activeElement ?? document.body, { key: name, code });
  if (gap > 0) wait(gap);
}
const write = (text: string, gap = 90) => { for (const ch of text) press(ch, {}, gap); };

function events(list: AgentDomainEvent[]) {
  dispatch({ kind: "events", tab: 1, fromRevision: revision, throughRevision: revision + list.length, events: list });
  revision += list.length;
}
const cardOf = (name: string, input: Record<string, unknown>, id = "perm-1"): AgentDomainEvent[] => [
  { type: "tool_call_started", turn_id: "t1", tool_use_id: `toolu_${id}`, name, input },
  { type: "permission_requested", permission_id: id, tool_use_id: `toolu_${id}`, tool_name: name, input },
];
const QUESTION: AgentDomainEvent[] = [{ type: "question_asked", interaction_id: "q1", tool_use_id: null, unsupported_reason: null, questions: [{
  question: "How shall the report be sorted?", header: "Sort", multi_select: false,
  options: [{ label: "By name", description: "", preview: null }, { label: "By price", description: "", preview: null }] }] } as unknown as AgentDomainEvent];
const PLAN: AgentDomainEvent[] = [{ type: "plan_proposed", interaction_id: "p1", tool_use_id: "toolu_exit", plan: "# Ship it", plan_sha256: "b".repeat(64),
  allowed_prompts: [], unsupported_reason: null } as unknown as AgentDomainEvent];
const EDITOR_CARD = { permission_id: "perm-1", tool_use_id: "toolu_perm-1", tool_name: "mcp__eitri__run_command" };
const PROMPTS: Record<string, AgentDomainEvent[]> = {
  question: QUESTION,
  plan: PLAN,
  Bash: cardOf("Bash", { command: "rm build" }),
  Edit: cardOf("Edit", { file_path: "/p/a.rs", old_string: "a", new_string: "b" }),
  Write: cardOf("Write", { file_path: "/p/new.rs", content: "x" }),
  WebFetch: cardOf("WebFetch", { url: "https://example.org", prompt: "read" }),
  "editor tools": cardOf(EDITOR_CARD.tool_name, { command: "make" }),
  "Codex command": cardOf("commandExecution", { command: "rm build" }),
  "ACP tool": cardOf("acp:execute", { title: "run it" }),
};
const byRow = () => { press("j", {}, 700); press("Enter", {}, 700); };
const picked = (c: HTMLElement) => c.querySelector('.question-option[aria-pressed="true"] strong')?.textContent ?? null;
const comes = (what: string) => events(PROMPTS[what]);
const planGone = (): AgentDomainEvent[] => [{ type: "plan_settled", interaction_id: "p1", outcome: "interrupted", mode_after: null, feedback: null, reason: null }];
const cardGone = (id = "perm-1"): AgentDomainEvent[] => [{ type: "permission_resolved", permission_id: id, outcome: "denied" } as unknown as AgentDomainEvent];

describe("a click counts once the pointer has moved since its answer came", () => {
  const HEIGHTS: Array<[string, number]> = [
    ["button", 24], ["textarea", 60], [".plan-hint, .question-keys, .prompt-draft, .permission-card-draft", 20], [".question-preview, .plan-body", 90],
    [".permission-card input, .permission-card-line", 30], [".question-footer, .plan-footer, .permission-card-stale", 16], ["p", 20],
  ];
  const BOX = 80;
  /** What takes room in `within`, in its order, with its height. */
  const blocks = (within: Element) => Array.from(within.querySelectorAll<HTMLElement>("*")).flatMap((el) => {
    const height = HEIGHTS.find(([is]) => el.matches(is))?.[1];
    const empty = el.matches(".question-footer, .plan-footer") && el.textContent === "";
    return height === undefined || empty || el.parentElement!.closest("button, .plan-body, .question-preview") ? [] : [{ el, height }];
  });
  let cardTop = 100;
  /** Moves everything down by so much, as a layout does that has changed. */
  let lift = 0;
  /** The conversation is longer than the pane and follows its end. */
  let follows = false;
  /** Where the box's menu or the which-key box stands, from top to bottom. */
  let floats: [number, number] | null = null;
  /** Everything a `ResizeObserver` of the page watches, with what it calls. */
  let watched: Array<[Element, () => void]> = [];
  /** The lower edge of what the list shows, and with it where a card stands. */
  let shows: number | null = null;
  const LIST_END = 600;
  const topOf = (el: HTMLElement): number => {
    const within = el.closest(".question-dock, .plan-dock, .permission-card");
    if (within === null) return 0;
    const all = blocks(within);
    const at = all.findIndex((b) => b.el === el);
    if (at < 0) return 0;
    const sum = (list: typeof all) => list.reduce((n, b) => n + b.height, 0);
    if (within.matches(".permission-card")) {
      if (!follows) return cardTop + lift + sum(all.slice(0, at));
      const cards = Array.from(document.querySelectorAll(".permission-card"));
      const below = cards.slice(cards.indexOf(within) + 1).reduce((n, card) => n + sum(blocks(card)), 0);
      return LIST_END + lift - below - sum(all.slice(at));
    }
    const composer = document.querySelector<HTMLElement>(".composer")!;
    const foot = 700 - (composer.hidden || composer.hasAttribute("data-behind") ? 0 : BOX);
    return foot + lift - sum(all.slice(at));
  };
  beforeEach(() => {
    lift = 0;
    follows = false;
    floats = null;
    shows = null;
    cardTop = 100;
    watched = [];
    const Fake = globalThis.ResizeObserver;
    vi.stubGlobal("ResizeObserver", class extends Fake {
      constructor(private readonly told: ResizeObserverCallback) { super(told); }
      observe(el: Element) { super.observe(el); watched.push([el, () => this.told([], this)]); }
    });
    const real = HTMLElement.prototype.getBoundingClientRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (floats !== null && this.matches(".slash-menu, .which-key-box, .keymap-overlay, .chooser, .slash-picker")) return new DOMRect(0, floats[0], 300, floats[1] - floats[0]);
      if (this.matches(".question-dock, .plan-dock")) return new DOMRect(0, 0, 200, 900);
      if (shows !== null && this.matches(".message-list")) return new DOMRect(0, 0, 300, shows);
      if (shows !== null && this.matches(".permission-card")) return new DOMRect(0, cardTop + lift, 300, 200);
      if (!this.matches(".question-dock button, .plan-dock button, .permission-card button")) return real.call(this);
      return new DOMRect(0, topOf(this), 200, 24);
    });
  });
  afterEach(() => { vi.restoreAllMocks(); });
  const ANSWERS = ".question-dock button, .plan-dock button, .permission-card button[data-nav-action]";
  const answers = (c: HTMLElement) => Array.from(c.querySelectorAll<HTMLButtonElement>(ANSWERS));
  const nameOf = (b: HTMLElement | undefined) => b && (b.dataset.answer ?? b.dataset.navAction ?? b.textContent);
  const under = (c: HTMLElement, y: number) => answers(c).find((b) => topOf(b) <= y && y < topOf(b) + 24);
  const tell = (el: Element, type: string, y: number, init: Record<string, unknown> = {}) => {
    const ev = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: 50, clientY: y, ...init });
    Object.defineProperty(ev, "pointerType", { value: init.pointerType ?? "mouse" });
    act(() => { el.dispatchEvent(ev); });
    return ev;
  };
  /** The mouse leaves the page over `el`. */
  const leave = (el: Element, y: number, pointerType = "mouse") => tell(el, "pointerout", y, { pointerType, relatedTarget: null });
  /** A press on `el` and its click; the focus goes where a browser moves it, unless the page keeps it. */
  const pressOn = (el: HTMLElement, y: number, x = 50) => {
    tell(el, "pointerdown", y, { clientX: x });
    if (!tell(el, "mousedown", y, { clientX: x }).defaultPrevented) act(() => el.closest<HTMLElement>("input, textarea, [tabindex]")?.focus());
    tell(el, "pointerup", y, { clientX: x });
    tell(el, "click", y, { clientX: x, detail: 1 });
    act(() => vi.advanceTimersByTime(0));
  };
  const move = (c: HTMLElement, y: number) => tell(under(c, y) ?? c.querySelector(".agent-ui-conversation")!, "pointermove", y);
  /** A press and its click at `y`; `detail` as the browser counts it. Returns the answer that lay there. */
  const click = (c: HTMLElement, y: number, detail = 1, pointerType = "mouse") => {
    const el = under(c, y);
    const at = el ?? c.querySelector(".agent-ui-conversation")!;
    tell(at, "pointerdown", y, { pointerType });
    tell(at, "mousedown", y);
    if (el === undefined || !el.disabled) tell(at, "click", y, { detail });
    act(() => vi.advanceTimersByTime(0));
    return nameOf(el);
  };
  const middle = (b: HTMLElement) => topOf(b) + 12;
  /** The page is painted with what `lift` moved, as after a scroll of its list. */
  const repaint = (c: HTMLElement) => void fireEvent.scroll(c.querySelector(".message-list")!);
  const asked = (count: number, multi: boolean, preview: string | null = null): AgentDomainEvent[] => [{ ...QUESTION[0], questions: Array.from({ length: count }, (_, q) => ({
    question: `Q${q}`, header: `Q${q}`, multi_select: multi,
    options: ["one", "two", "three"].map((label, i) => ({ label, description: "", preview: preview && `${preview} ${i}` })) })) } as unknown as AgentDomainEvent];
  /** `raise` makes the prompt wait; `session` offers the allowance of a card. */
  const BOXES: Array<{ name: string; raise: () => void; from?: string }> = [
    { name: "a plan of three actions", raise: () => comes("plan") },
    { name: "a plan of four actions", raise: () => comes("plan"), from: "bypass" },
    { name: "a question of one page", raise: () => events(asked(1, false)) },
    { name: "a question with previews", raise: () => events(asked(1, false, "look")) },
    { name: "a question of two pages", raise: () => events(asked(2, false)) },
    { name: "a question that takes several", raise: () => events(asked(1, true)) },
    { name: "two questions that take several", raise: () => events(asked(2, true)) },
    { name: "a card with its reason field", raise: () => comes("Bash") },
    { name: "a card with a rule", raise: () => { comes("Bash"); dispatch({ kind: "rule_offers", tab: 1, offers: { "perm-1": "Bash(rm *)" } } as never); } },
    { name: "a card with the session line", raise: () => { comes("Codex command"); dispatch({ kind: "rule_offers", tab: 1, offers: {}, sessions: { "perm-1": "this command in this session" } } as never); } },
  ];
  /** All that a click may have done: what was sent, and what is picked, typed or open. */
  const done = (c: HTMLElement) => JSON.stringify([decided(), Array.from(c.querySelectorAll('.question-option[aria-pressed="true"]'), (b) => b.textContent!.replace(/[^a-z]/gi, "")),
    c.querySelector(".question-head")?.textContent ?? "", c.querySelector(".plan-feedback") !== null]);
  for (const { name, raise, from } of BOXES) {
    for (const keys of ["the box", "the prompt"] as const) {
      it(`${name}, ${keys} having the keys: the second click does what that button does, or nothing`, () => {
        const open = () => {
          origin = from ?? "manual";
          const c = inTheBox({ auto: keys === "the prompt" });
          raise();
          wait(1000);
          return c;
        };
        const count = answers(open()).length;
        cleanup();
        expect(count).toBeGreaterThan(1);
        for (let i = 0; i < count; i++) {
          for (const gap of [200, 800, 1500, 5000]) {
            posted.length = 0;
            const c = open();
            const y = middle(answers(c)[i]);
            move(c, y);
            const first = click(c, y);
            wait(gap);
            const before = done(c);
            const second = click(c, y, gap < 500 ? 2 : 1);
            wait(500);
            const what = `${first} then ${second}, ${gap} ms`;
            if (second !== first) expect(done(c), what).toBe(before);
            if (gap < 500) expect(done(c), what).toBe(before);
            cleanup();
          }
        }
      }, 60_000);
    }
  }
  const WEB = () => cardOf("WebFetch", { url: "https://example.org", prompt: "read" }, "p-a");
  const RESOLVED = { type: "permission_resolved", permission_id: "p-a", outcome: "allowed" } as unknown as AgentDomainEvent;
  /** What comes up once the first card is answered, and how far its answer is off the press: the same height, lower, taller. */
  const NEXT: Array<[string, () => AgentDomainEvent[], number]> = [
    ["Bash of the same height", () => cardOf("Bash", { command: "touch x" }, "p-b"), 0],
    ["a lower Bash", () => cardOf("Bash", { command: "touch x" }, "p-b"), -5],
    ["a taller Edit", () => cardOf("Edit", { file_path: "/p/a.rs", old_string: "a", new_string: "b" }, "p-b"), 5],
    ["a plan", () => PLAN, 0],
    ["a question", () => asked(1, false), 0],
  ];
  for (const [what, next, off] of NEXT) {
    it(`two presses in place answer the first card alone: ${what} after it`, () => {
      for (const nth of [0, 1, 2]) {
        for (const [gap, px] of [[200, 0], [800, 0], [1500, 0], [5000, 0], [1500, 2], [1500, 4], [200, 6], [1500, 6]] as const) {
          const name = `answer ${nth + 1}, ${gap} ms, ${px} px`;
          const c = inTheBox({ auto: false });
          events(WEB());
          wait(1000);
          const y = middle(answers(c)[0]);
          move(c, y);
          click(c, y);
          expect(decided().map((m) => m.permission_id), name).toEqual(["p-a"]);
          events([RESOLVED, ...next()]);
          const came = () => answers(c).filter((b) => !b.disabled);
          if (came()[nth] === undefined) {
            cleanup();
            posted.length = 0;
            continue;
          }
          // The answer comes up under the press, wherever what is new is drawn.
          lift = y - middle(came()[nth]) - off;
          wait(gap);
          const count = decided().length;
          const had = done(c);
          if (px > 0) move(c, y + px);
          const hit = click(c, y + px, gap < 500 && px === 0 ? 2 : 1);
          expect(hit, name).toBeDefined();
          wait(300);
          if (px >= 4 && gap >= 250) expect(done(c), name).not.toBe(had);
          else {
            expect(done(c), name).toBe(had);
            expect(decided(), name).toHaveLength(count);
            expect(band(c), name).toMatch(/move the pointer first|double click|again after a pause/);
          }
          cleanup();
          posted.length = 0;
          lift = 0;
        }
      }
    }, 60_000);
  }
  /** A press whose click comes at `to`: the hand slipped along the button, by way of `over`. */
  const slip = (c: HTMLElement, y: number, to: number, pointerType = "mouse", over = to) => {
    const el = under(c, y)!;
    tell(el, "pointerdown", y, { pointerType });
    tell(el, "mousedown", y);
    wait(60);
    for (const x of [over, to]) tell(el, "pointermove", y, { clientX: x, pointerType, buttons: 1 });
    tell(el, "pointerup", y, { clientX: to, pointerType });
    tell(el, "mouseup", y, { clientX: to });
    tell(el, "click", y, { clientX: to, detail: 1 });
    act(() => vi.advanceTimersByTime(0));
  };
  const at = (c: HTMLElement, y: number, x: number, pointerType = "mouse") => {
    const el = under(c, y)!;
    tell(el, "pointerdown", y, { clientX: x, pointerType });
    tell(el, "mousedown", y, { clientX: x });
    tell(el, "click", y, { clientX: x, detail: 1 });
    act(() => vi.advanceTimersByTime(0));
  };
  const drift = (c: HTMLElement, y: number, x: number, pointerType = "mouse") =>
    tell(under(c, y) ?? c.querySelector(".agent-ui-conversation")!, "pointermove", y, { clientX: x, pointerType });
  /** The box with its first answer pressed, and what comes under the pointer once that is taken. */
  const AFTER: Array<[string, () => void, (() => AgentDomainEvent[]) | null]> = [
    ["the next card", () => events(WEB()), () => cardOf("Bash", { command: "touch x" }, "p-b")],
    ["a plan after a card", () => events(WEB()), () => PLAN],
    ["a question after a card", () => events(WEB()), () => asked(1, false)],
    ["the next page, up to Submit", () => events(asked(2, true)), null],
  ];
  for (const [what, first, next] of AFTER) {
    /** Up to the paint of what comes, with the pointer at `x` by then. */
    const taken = (press: (c: HTMLElement, y: number) => void, before: (c: HTMLElement, y: number) => void = () => {}) => {
      const c = inTheBox({ auto: false });
      first();
      wait(1000);
      const from = next === null ? answers(c).find((b) => /Next/.test(b.textContent ?? ""))! : answers(c)[0];
      expect(from).toBeDefined();
      const y = middle(from);
      drift(c, y, 50);
      const had = done(c);
      press(c, y);
      expect(done(c), "the first press counts").not.toBe(had);
      before(c, y);
      if (next !== null) events([RESOLVED, ...next()]);
      const came = answers(c).filter((b) => !b.disabled);
      const target = next === null ? came.find((b) => /Submit/.test(b.textContent ?? ""))! : came[0];
      expect(target).toBeDefined();
      lift = y - middle(target);
      return { c, y };
    };
    const ends = () => { cleanup(); posted.length = 0; lift = 0; };
    it(`the distance runs from where the pointer rests as the new answers are painted, not from the press: ${what}`, () => {
      for (const by of [0, 5, 12, 40]) {
        for (const gap of [200, 800, 1500, 5000]) {
          const name = `slipped by ${by} px, ${gap} ms`;
          const { c, y } = taken((el, at) => slip(el, at, 50 + by));
          wait(gap);
          const had = done(c);
          at(c, y, 50 + by);
          wait(50);
          expect(done(c), name).toBe(had);
          expect(band(c), name).toContain("move the pointer first");
          wait(700);
          drift(c, y, 54 + by);
          drift(c, y, 50 + by);
          wait(50);
          at(c, y, 50 + by);
          wait(50);
          expect(done(c), `${name}, 4 px off and back`).not.toBe(had);
          ends();
        }
      }
    }, 60_000);
    it(`a hand that slips once the button is let go, by less than 24 px in the answers' first 0.7 s, has not moved: ${what}`, () => {
      for (const steps of [[55], [58], [65], [53, 56, 59], [73]]) {
        for (const after of [100, 400]) {
          for (const gap of [1500, 5000]) {
            const name = `${steps} at ${after} ms, ${gap} ms`;
            const { c, y } = taken((el, down) => at(el, down, 50));
            wait(after);
            for (const x of steps) { drift(c, y, x); wait(20); }
            wait(gap);
            const x = steps.at(-1)!;
            const had = done(c);
            at(c, y, x);
            wait(50);
            expect(done(c), name).toBe(had);
            expect(band(c), name).toContain("move the pointer first");
            drift(c, y, x + 4);
            at(c, y, x + 4);
            wait(50);
            expect(done(c), `${name}, 4 px more`).not.toBe(had);
            ends();
          }
        }
      }
    }, 60_000);
    it(`who goes to an answer is taken at once from 24 px away, and from 4 px once it has stood 0.7 s: ${what}`, () => {
      // Where the pointer goes, when after the answers came, and when the button goes down there.
      for (const [from, to, when, press, counts] of [[50, 90, 100, 300, true], [50, 74, 100, 800, true], [50, 60, 750, 800, true], [35, 50, 100, 600, false], [35, 50, 400, 900, false]] as const) {
        const name = `${from} to ${to} at ${when} ms, pressed at ${press} ms`;
        const { c, y } = taken((el, down) => at(el, down, 50), (el, down) => { if (next !== null) wait(100); drift(el, down, from); });
        if (next === null) { lift += 5; repaint(c); }
        wait(when);
        for (let i = 1; i <= 5; i++) drift(c, y, from + ((to - from) * i) / 5);
        wait(press - when);
        const had = done(c);
        at(c, y, to);
        wait(50);
        if (counts) expect(done(c), name).not.toBe(had);
        else {
          expect(done(c), name).toBe(had);
          expect(band(c), name).toContain("move the pointer first");
          wait(800);
          drift(c, y, to + 4);
          at(c, y, to + 4);
          wait(50);
          expect(done(c), `${name}, 4 px more`).not.toBe(had);
        }
        ends();
      }
    });
    it(`a hand that slips within a refused press has aimed at nothing: ${what}`, () => {
      for (const [over, to] of [[56, 56], [56, 50]]) {
        const { c, y } = taken((el, down) => at(el, down, 50));
        wait(1000);
        const had = done(c);
        slip(c, y, to, "mouse", over);
        expect(done(c), `to ${to}, the press`).toBe(had);
        wait(1000);
        at(c, y, to);
        wait(50);
        expect(done(c), `to ${to}, the next one there`).toBe(had);
        expect(band(c)).toContain("move the pointer first");
        drift(c, y, to + 4);
        at(c, y, to + 4);
        wait(50);
        expect(done(c), `to ${to}, after a move`).not.toBe(had);
        ends();
      }
    });
    it(`a pen that hovers: where it was last seen as the answers were painted counts, touching or not: ${what}`, () => {
      for (const [before, after, tap, counts] of [[56, [], 56, false], [50, [], 50, false], [56, [], 50, true], [50, [56, 50], 50, true]] as const) {
        const { c, y } = taken((el, down) => at(el, down, 50, "pen"), (el, down) => { if (next !== null) wait(100); drift(el, down, before, "pen"); });
        wait(1000);
        const had = done(c);
        for (const x of after) drift(c, y, x, "pen");
        at(c, y, tap, "pen");
        wait(50);
        if (counts) expect(done(c), `${before} ${after} ${tap}`).not.toBe(had);
        else expect(done(c), `${before} ${after} ${tap}`).toBe(had);
        ends();
      }
    });
    it(`a move before the new answers are painted lets go of nothing, and a paint that moves them again starts anew: ${what}`, () => {
      const early = taken((el, at) => slip(el, at, 50), (el, at) => { if (next !== null) wait(100); drift(el, at, 60); });
      wait(1500);
      let had = done(early.c);
      at(early.c, early.y, 60);
      wait(50);
      expect(done(early.c)).toBe(had);
      expect(band(early.c)).toContain("move the pointer first");
      ends();
      const { c, y } = taken((el, at) => slip(el, at, 50));
      wait(300);
      drift(c, y, 53);
      lift += 5;
      repaint(c);
      wait(300);
      drift(c, y, 56);
      wait(1000);
      had = done(c);
      at(c, y, 56);
      wait(50);
      expect(done(c)).toBe(had);
      ends();
    });
    it(`a finger or a pen that slipped: its last touch stands for the rest: ${what}`, () => {
      for (const by of ["touch", "pen"]) {
        const { c, y } = taken((el, at) => slip(el, at, 62, by));
        wait(1500);
        const had = done(c);
        at(c, y, 62, by);
        wait(50);
        expect(done(c), by).toBe(had);
        at(c, y, 67, by);
        wait(50);
        expect(done(c), by).not.toBe(had);
        ends();
      }
    });
  }
  for (const [what, next, off] of NEXT) {
    it(`a hand that drifts while the answered card still stands, its buttons pushed up by its new line: ${what} after it`, () => {
      for (const [after, gap] of [[40, 800], [40, 1500], [40, 5000], [300, 1500], [40, 200]] as const) {
        const name = `${after} ms after the release, ${gap} ms`;
        follows = true;
        const c = inTheBox({ auto: false });
        events(WEB());
        wait(1000);
        const y = middle(answers(c)[0]);
        drift(c, y, 50);
        at(c, y, 50);
        expect(decided().map((m) => m.permission_id), name).toEqual(["p-a"]);
        wait(after);
        expect(middle(answers(c)[0]), "the answered card has moved").toBeLessThan(y);
        drift(c, y, 55);
        wait(100);
        events([RESOLVED, ...next()]);
        lift = y - middle(answers(c).filter((b) => !b.disabled)[0]) - off;
        wait(gap);
        const had = done(c);
        at(c, y, 55);
        wait(100);
        expect(done(c), name).toBe(had);
        expect(band(c), name).toContain("move the pointer first");
        wait(700);
        drift(c, y, 60);
        at(c, y, 60);
        wait(50);
        expect(done(c), `${name}, moved`).not.toBe(had);
        cleanup();
        posted.length = 0;
        lift = 0;
      }
    });
  }
  it("four cards in a row, each aimed at: every first press counts, at a quick pace too", () => {
    for (const [far, there, press] of [[60, 300, 800], [60, 200, 350], [6, 820, 850]]) {
      const c = inTheBox({ auto: false });
      let x = 50;
      for (let i = 0; i < 4; i++) {
        const name = `card ${i + 1}, ${far} px, there at ${there} ms, pressed at ${press} ms`;
        events([...(i > 0 ? cardGone(`p-${i - 1}`) : []), ...cardOf("Bash", { command: `touch ${i}` }, `p-${i}`)]);
        wait(there - 50);
        const y = middle(answers(c)[0]);
        for (let step = 1; step <= 6; step++) drift(c, y, x + (far * step) / 6);
        x += far;
        wait(50 + press - there);
        at(c, y, x);
        expect(decided(), name).toHaveLength(i + 1);
        wait(100);
      }
      cleanup();
      posted.length = 0;
    }
  });
  it("every press on an answer that takes nothing says a word: not painted yet, gone or moved under the press, twice in a row, over what the band says", () => {
    const over = () => events([{ type: "session_notice", kind: "notification", level: "notice", content: "a word of the agent's", scalars: {} } as unknown as AgentDomainEvent]);
    for (const what of ["Bash", "plan", "question"]) {
      const c = inTheBox({ auto: false });
      comes(what);
      const y = middle(answers(c)[0]);
      const said = (press: () => void, word: string, name: string) => {
        const had = done(c);
        over();
        expect(band(c), name).not.toContain(word);
        press();
        wait(50);
        expect(done(c), name).toBe(had);
        expect(band(c), name).toContain(word);
      };
      said(() => at(c, y, 50), "move the pointer first", `${what}, not painted yet`);
      wait(1000);
      said(() => at(c, y, 900), "move the pointer first", `${what}, once`);
      said(() => at(c, y, 900), "move the pointer first", `${what}, twice`);
      drift(c, y, 950);
      said(() => {
        const el = under(c, y)!;
        tell(el, "pointerdown", y, { clientX: 950 });
        tell(el, "mousedown", y, { clientX: 950 });
        lift = 200;
        const now = c.querySelector(".agent-ui-conversation")!;
        tell(now, "pointerup", y, { clientX: 950 });
        tell(now, "click", y, { clientX: 950, detail: 1 });
      }, "just changed", `${what}, moved away under the press`);
      cleanup();
      posted.length = 0;
      lift = 0;
    }
  });
  /** What puts an answer under a pointer at rest, or makes the one there another, with the way to say which. */
  const CHANGES: Array<[string, (c: HTMLElement, y: number) => void]> = [
    ["the list scrolls", (c, y) => { lift = y - middle(answers(c)[2]); repaint(c); }],
    ["the list scrolls away and back", (c) => {
      for (const by of [-60, 0]) { lift = by; repaint(c); wait(100); }
    }],
    ["another tab, and back", () => {
      const tabs = [TAB, { ...TAB, id: 2 }];
      dispatch({ kind: "tabs", active: 2, tabs } as never);
      dispatch({ kind: "snapshot", tab: 2, throughRevision: 1, state: hostState() });
      wait(300);
      dispatch({ kind: "tabs", active: 1, tabs } as never);
      dispatch({ kind: "snapshot", tab: 1, throughRevision: revision, state: hostState(PROMPTS.Bash) });
      dispatch({ kind: "rule_offers", tab: 1, offers: { "perm-1": "Bash(rm *)" } } as never);
    }],
    ["the keys sheet, closed again", () => { press("F1", {}, 300); press("Escape", {}, 300); }],
    ["the rule offered is another", () => dispatch({ kind: "rule_offers", tab: 1, offers: { "perm-1": "Bash(*)" } } as never)],
    ["the answer was refused by the host", (c, y) => {
      click(c, y);
      wait(100);
      dispatch({ kind: "command_result", requestId: decided()[0].request_id, ok: false, error: "no" } as never);
      posted.length = 0;
    }],
    ["the answer was refused by the host before any frame showed it gone", (c, y) => {
      click(c, y);
      dispatch({ kind: "command_result", requestId: decided()[0].request_id, ok: false, error: "no" } as never);
      posted.length = 0;
    }],
    ["the mouse left the page, and is back by the press itself", (c, y) => void leave(under(c, y)!, y)],
    ["the pane was zoomed, and the mouse is told to be elsewhere in it", (c, y) => {
      act(() => { window.dispatchEvent(new Event("resize")); });
      drift(c, y, 350);
    }],
    ["a finger touched another place", (c) => {
      const list = c.querySelector(".message-list")!;
      for (const type of ["pointerdown", "pointerup", "pointerout"]) tell(list, type, 850, { pointerType: "touch" });
    }],
    ["the mouse left the page, and was then seen where it rests", (c, y) => {
      move(c, y - 60);
      leave(c, y - 60);
      wait(300);
      move(c, y);
    }],
  ];
  for (const [what, change] of CHANGES) {
    it(`an answer comes anew from the paint that shows it so, and the first press after a move counts: ${what}`, () => {
      const c = inTheBox({ auto: false });
      comes("Bash");
      dispatch({ kind: "rule_offers", tab: 1, offers: { "perm-1": "Bash(rm *)" } } as never);
      wait(1000);
      const y = middle(answers(c)[1]);
      move(c, y - 10);
      move(c, y);
      wait(300);
      change(c, y);
      wait(5000);
      expect(under(c, y)).toBeDefined();
      click(c, y);
      wait(50);
      expect(decided()).toEqual([]);
      expect(band(c)).toContain("move the pointer first");
      move(c, y + 5);
      click(c, y + 5);
      wait(50);
      expect(decided()).toHaveLength(1);
    });
  }
  it("a mouse that the page has not seen yet has rested there; a finger and a pen have come", () => {
    for (const [by, counts] of [["mouse", false], ["touch", true], ["pen", true]] as const) {
      const c = inTheBox({ auto: false }, true);
      comes("Bash");
      wait(5000);
      click(c, middle(answers(c)[0]), 1, by);
      expect(decided(), by).toHaveLength(counts ? 1 : 0);
      cleanup();
      posted.length = 0;
    }
  });
  it("Next and nothing else is taken in place: it answers nothing, and Submit in its place does", () => {
    const c = inTheBox({ auto: false });
    events(asked(3, true));
    wait(1000);
    const next = () => answers(c).at(-1)!;
    const y = middle(next());
    move(c, y);
    for (const page of ["Q1", "Q2"]) {
      click(c, y);
      expect(c.querySelector(".question-head")!.textContent).toContain(page);
      lift += y - middle(next());
      wait(800);
    }
    expect(next().textContent).toContain("Submit");
    for (const gap of [0, 800, 5000]) {
      wait(gap);
      click(c, y);
      expect(decided()).toEqual([]);
      expect(band(c)).toContain("move the pointer first");
    }
    move(c, y + 4);
    click(c, y + 4);
    expect(decided()).toHaveLength(1);
  });
  it("a press refused for its time alone counts in place as soon as that is over, when the pointer had moved", () => {
    const c = inTheBox({ auto: false });
    comes("Bash");
    wait(100);
    const y = middle(answers(c)[0]);
    move(c, y - 5);
    move(c, y);
    click(c, y);
    expect(decided()).toEqual([]);
    expect(band(c)).toContain("again after a pause");
    wait(200);
    click(c, y);
    expect(decided()).toHaveLength(1);
  });
  it("a refused click on a card leaves the focus in the box", () => {
    const c = inTheBox({ auto: false });
    comes("Bash");
    wait(100);
    const y = middle(answers(c)[0]);
    move(c, y);
    expect(click(c, y)).toBe("allow");
    expect(decided()).toEqual([]);
    expect(document.activeElement).toBe(box(c));
  });
  it("a click on a card that has only just come, the pointer having moved, leaves the focus in the box too", () => {
    const c = inTheBox({ auto: false });
    move(c, 300);
    comes("Bash");
    wait(100);
    const el = under(c, middle(answers(c)[0]))!;
    move(c, middle(el));
    pressOn(el, middle(el));
    expect(band(c)).toContain("again after a pause");
    expect(document.activeElement).toBe(box(c));
  });
  it("the second press of a double click on a card leaves the focus in the box as well", () => {
    const c = inTheBox({ auto: false });
    comes("Bash");
    wait(1000);
    const el = under(c, middle(answers(c)[0]))!;
    move(c, 300);
    move(c, middle(el));
    expect(tell(el, "mousedown", middle(el), { detail: 2 }).defaultPrevented).toBe(true);
  });
  it("a prompt that comes up under a resting pointer takes no press until that has moved, however long it stands there", () => {
    for (const what of ["Bash", "plan", "question"]) {
      for (const [gap, px, counts] of [[200, 0, false], [800, 0, false], [1500, 0, false], [5000, 0, false], [5000, 3, false], [500, 6, false], [800, 6, true], [100, 6, false]] as const) {
        const name = `${what} ${gap} ms ${px} px`;
        const c = inTheBox({ auto: false });
        move(c, 300);
        comes(what);
        lift = 300 - middle(answers(c)[1]);
        dispatch({ kind: "pane_focus", focused: true });
        wait(gap);
        const had = done(c);
        if (px > 0) move(c, 300 + px);
        expect(click(c, 300 + px), name).toBeDefined();
        wait(50);
        if (counts) expect(done(c), name).not.toBe(had);
        else {
          expect(done(c), name).toBe(had);
          expect(band(c), name).toMatch(/move the pointer first|again after a pause/);
        }
        cleanup();
        posted.length = 0;
        lift = 0;
      }
    }
  });
  it("an option pressed right after the dock has moved ticks nothing, the pointer moving or not", () => {
    const c = inTheBox({ auto: false });
    events(asked(1, false));
    wait(1000);
    const y = middle(answers(c)[2]);
    move(c, y);
    // The box folds away, and the dock comes down by it.
    lift = 48;
    repaint(c);
    wait(100);
    drift(c, y, 90);
    at(c, y, 90);
    expect(picked(c)).toBeNull();
    expect(band(c)).toContain("again after a pause");
    wait(700);
    at(c, y, 90);
    expect(picked(c)).toBe("one");
  });
  it("a press is judged where it went down: the card may move before the click, but it must be the same answer", () => {
    for (const when of ["as the press takes the focus from the box", "between mouse up and click"]) {
      for (const lands of ["the same", "another"]) {
        const name = `${when}, ${lands}`;
        const c = inTheBox({ auto: false });
        write("half a draft");
        comes("Bash");
        wait(1000);
        const [approve, deny] = answers(c);
        const y = middle(approve);
        move(c, y);
        tell(approve, "pointerdown", y);
        tell(approve, "mousedown", y);
        if (when.startsWith("as")) act(() => { box(c)!.blur(); lift = -68; });
        wait(80);
        tell(approve, "mouseup", y);
        if (!when.startsWith("as")) act(() => { lift = -68; });
        wait(20);
        tell(lands === "the same" ? approve : deny, "click", y, { detail: 1 });
        wait(50);
        expect(decided(), name).toEqual(lands === "the same" ? [expect.objectContaining({ decision: "allow" })] : []);
        expect(draft(c), name).toBe("half a draft");
        cleanup();
        posted.length = 0;
        lift = 0;
      }
    }
  });
  it("a finger or a pen: a touch elsewhere is a move, one in place is none once something else stands there", () => {
    for (const by of ["touch", "pen"]) {
      const c = inTheBox({ auto: false });
      events(asked(1, false));
      wait(1000);
      const [one, two] = answers(c).map(middle);
      click(c, one, 1, by);
      expect(picked(c), by).toBe("one");
      wait(800);
      click(c, two, 1, by);
      expect(picked(c), by).toBe("two");
      lift = two - one;
      wait(1500);
      expect(click(c, two, 1, by)).toBe("0 0");
      expect(picked(c), by).toBe("two");
      cleanup();
      posted.length = 0;
      lift = 0;
    }
  });
  it("a real press answers at the first one, in every state, and nothing moves under it", () => {
    const STATES: Array<[string, (c: HTMLElement, what: string) => void]> = [
      ["the box empty", () => {}],
      ["a draft in the box", () => {}],
      ["BROWSE", () => press("Escape", {}, 700)],
      ["after i", () => { press("Escape", {}, 700); press("i", {}, 700); }],
      ["the prompt has taken the keys", () => {}],
      ["entered by the person", (_, what) => { press("Escape", {}, 700); if (what === "Bash") press("n", { altKey: true }, 700); else byRow(); }],
    ];
    for (const what of ["plan", "question", "Bash"]) {
      for (const [state, reach] of STATES) {
        const count = what === "plan" ? 3 : 2;
        for (let i = 0; i < count; i++) {
          const name = `${what}, ${state}, answer ${i + 1}`;
          const c = inTheBox({ auto: state === "the prompt has taken the keys" });
          if (state === "a draft in the box") write("half");
          comes(what);
          wait(1000);
          reach(c, what);
          const button = answers(c)[i];
          const y = middle(button);
          move(c, y - 40);
          move(c, y);
          tell(button, "pointerdown", y);
          tell(button, "mousedown", y);
          wait(120);
          expect(middle(button), `${name}: it stands still`).toBe(y);
          tell(button, "pointerup", y);
          tell(button, "mouseup", y);
          tell(button, "click", y, { detail: 1 });
          wait(100);
          if (what === "Bash") expect(decided(), name).toHaveLength(1);
          else if (what === "question") expect(decided().length > 0 || picked(c) !== null, name).toBe(true);
          else if (i === 0) expect(c.querySelector(".plan-feedback"), name).not.toBeNull();
          else expect(decided(), name).toHaveLength(1);
          cleanup();
          posted.length = 0;
        }
      }
    }
  });
  it("after a click that approved a plan, Ctrl+c stops the turn at once", () => {
    const c = inTheBox({ auto: false });
    comes("plan");
    wait(1000);
    press("Escape", {}, 700);
    press("i", {}, 700);
    const y = middle(answers(c)[1]);
    move(c, y);
    click(c, y);
    expect(decided()).toHaveLength(1);
    events(planGone());
    wait(300);
    press("c", { ctrlKey: true }, 100);
    expect(decided().map((m) => m.type)).toEqual(["plan_resolve", "interrupt"]);
  });
  /** The first press at `y` after what `did` there does nothing and says why; the first one after a move of 5 px counts. */
  const anew = (c: HTMLElement, y: number, name: string) => {
    const had = done(c);
    expect(click(c, y), name).toBeDefined();
    wait(100);
    expect(done(c), name).toBe(had);
    expect(band(c), name).toContain("move the pointer first");
    wait(700);
    move(c, y + 5);
    click(c, y + 5);
    wait(100);
    expect(done(c), `${name}, moved`).not.toBe(had);
  };
  for (const what of ["Bash"]) {
    const second = (c: HTMLElement) => middle(answers(c)[1]);
    it(`${what}: a click on a row of the box's menu, then a press in place on the answer that lay under it`, () => {
      for (const gap of [1000, 400]) {
        for (const first of ["the menu", "the prompt"]) {
          const name = `${first} first, ${gap} ms`;
          const c = inTheBox({ auto: false });
          if (first === "the menu") write("/com");
          comes(what);
          if (first !== "the menu") write("/com");
          floats = [0, 900];
          wait(1000);
          const row = c.querySelector(".slash-menu-row")!;
          expect(row, name).not.toBeNull();
          const y = second(c);
          tell(row, "pointermove", y - 30);
          tell(row, "pointermove", y);
          for (const type of ["pointerdown", "mousedown", "click"]) tell(row, type, y, { detail: 1 });
          expect(c.querySelector(".slash-menu"), name).toBeNull();
          floats = null;
          wait(gap);
          expect(second(c), name).toBe(y);
          anew(c, y, name);
          cleanup();
          posted.length = 0;
        }
      }
    });
    it(`${what}: what a menu covered that only grows shorter is live from the paint that shows it bare`, () => {
      const c = inTheBox({ auto: false });
      comes(what);
      wait(500);
      write("/c");
      wait(1000);
      const y = second(c);
      floats = [y - 40, 900];
      write("o");
      const row = c.querySelector(".slash-menu-row")!;
      tell(row, "pointermove", y - 30);
      tell(row, "pointermove", y);
      wait(300);
      floats = [y + 40, 900];
      write("m");
      expect(c.querySelector(".slash-menu")).not.toBeNull();
      repaint(c);
      wait(600);
      expect(second(c)).toBe(y);
      anew(c, y, "a shorter menu");
    });
  }
  it("the which-key box over a card: a move over it is none for the answer beneath", () => {
    const c = inTheBox({ auto: false });
    press("Escape", {}, 700);
    comes("Bash");
    wait(1000);
    const y = middle(answers(c)[0]);
    press("z", {}, 400);
    const hints = c.querySelector(".which-key-box")!;
    expect(hints).not.toBeNull();
    floats = [0, 900];
    wait(100);
    tell(hints, "pointermove", y - 30);
    tell(hints, "pointermove", y);
    press("Escape", {}, 0);
    expect(c.querySelector(".which-key-box")).toBeNull();
    floats = null;
    wait(1000);
    anew(c, y, "which-key");
  });
  const SHEETS: Array<[string, () => void]> = [
    ["the keys sheet", () => press("F1", {}, 0)],
    ["the session list", () => dispatch({ kind: "chooser", open: [], records: [] })],
  ];
  const INSTEAD: Array<[string, () => void]> = [
    ["a y/n question", () => dispatch({ kind: "confirm_close", tab: 1, lines: ["close 1? (y/n)"] })],
    ["the tab's name", () => dispatch({ kind: "begin_rename", tab: 1, current: "x" })],
    ["the : line", () => dispatch({ kind: "open_command_line" })],
    ["the session details", () => dispatch({ kind: "tab_detail", tab: 1, rows: [{ label: "model", value: "x" }] } as never)],
  ];
  for (const [sheet, open] of SHEETS) {
    it(`${sheet} over a card, and something else in its place at once: the way over the sheet is none to the answer beneath`, () => {
      let bared = 0;
      for (const [name, instead] of INSTEAD) {
        const c = inTheBox({ auto: false });
        press("Escape", {}, 700);
        comes("Bash");
        wait(1000);
        const y = middle(answers(c)[0]);
        open();
        floats = [0, 900];
        wait(300);
        const over = c.querySelector(".keymap-overlay, .chooser, .slash-picker")!;
        expect(over, name).not.toBeNull();
        tell(over, "pointermove", y - 30);
        tell(over, "pointermove", y);
        instead();
        wait(1000);
        const gone = c.querySelector(".keymap-overlay, .chooser, .slash-picker") === null;
        if (gone) bared += 1;
        expect(click(c, y), name).toBe("allow");
        wait(300);
        expect(decided(), name).toEqual([]);
        if (gone) expect(band(c), name).not.toContain("close the list");
        cleanup();
        posted.length = 0;
        floats = null;
      }
      expect(bared, "that took the sheet's place").toBeGreaterThan(0);
    });
  }
  for (const head of [false, true]) it(`a card ${head ? "that shows its head alone" : "wholly below what the list shows"} is not live: one that a plan's end bares under the pointer waits for a move`, () => {
    const c = inTheBox({ auto: false });
    comes("plan");
    comes("Bash");
    const manual = () => c.querySelector<HTMLElement>('[data-choice="approve_manual"]')!;
    const allow = () => c.querySelector<HTMLElement>('[data-nav-action="allow"]')!;
    cardTop += topOf(manual()) - topOf(allow());
    shows = head ? cardTop + 10 : 60;
    expect([cardTop < shows, topOf(allow()) > shows]).toEqual([head, true]);
    repaint(c);
    wait(1000);
    const y = middle(manual());
    expect(middle(allow())).toBe(y);
    tell(manual(), "pointermove", y - 30);
    tell(manual(), "pointermove", y);
    pressOn(manual(), y);
    expect(decided()).toHaveLength(1);
    events(planGone());
    shows = 900;
    repaint(c);
    wait(1000);
    anew(c, y, "the card bared");
  });
  it("the distance is how far the pointer is, no sum of steps: 2 px to and fro over refused presses", () => {
    const c = inTheBox({ auto: false });
    drift(c, 112, 50);
    comes("Bash");
    lift = 112 - middle(answers(c)[0]);
    wait(1000);
    const y = middle(answers(c)[0]);
    const el = answers(c)[0];
    for (let i = 0; i < 4; i++) {
      drift(c, y, 52);
      tell(el, "pointerdown", y, { clientX: 52 });
      tell(el, "mousedown", y, { clientX: 52 });
      tell(el, "pointermove", y, { clientX: 50, buttons: 1 });
      tell(el, "pointerup", y, { clientX: 50 });
      tell(el, "click", y, { clientX: 50, detail: 1 });
      wait(1000);
      expect(decided(), `${i}`).toEqual([]);
      expect(band(c)).toContain("move the pointer first");
    }
  });
  it("a hand that slips within a refused press and then trembles has not moved", () => {
    for (const by of [2, 5, 7, 9]) {
      const c = inTheBox({ auto: false });
      drift(c, 112, 50);
      comes("Bash");
      lift = 112 - middle(answers(c)[0]);
      wait(1000);
      const y = middle(answers(c)[0]);
      const el = answers(c)[0];
      tell(el, "pointerdown", y, { clientX: 50 });
      for (let x = 51; x <= 50 + by; x++) tell(el, "pointermove", y, { clientX: x, buttons: 1 });
      tell(el, "pointerup", y, { clientX: 50 + by });
      tell(el, "click", y, { clientX: 50 + by, detail: 1 });
      wait(1000);
      drift(c, y, 51 + by);
      at(c, y, 51 + by);
      wait(300);
      expect(decided(), `${by}`).toEqual([]);
      cleanup();
      posted.length = 0;
      lift = 0;
    }
  });
  it("a press on the prompt while a menu lies over its answers says so; what a link or another button does is not talked about", () => {
    let c = inTheBox({ auto: false });
    events([{ ...PLAN[0], plan: "see [docs](https://example.org/a)" } as AgentDomainEvent]);
    wait(1000);
    const body = c.querySelector<HTMLElement>(".plan-body")!;
    tell(body, "pointerdown", 300, { button: 2 });
    tell(body.querySelector("a")!, "pointerdown", 300);
    expect(band(c)).not.toContain("move the pointer");
    cleanup();
    c = inTheBox({ auto: false });
    comes("Bash");
    wait(1000);
    write("/com");
    floats = [0, 900];
    repaint(c);
    wait(300);
    const card = c.querySelector<HTMLElement>(".permission-card")!;
    tell(card, "pointermove", 320);
    const focus = document.activeElement;
    pressOn(card, 330);
    expect(document.activeElement).toBe(focus);
    expect(band(c)).toContain("close the list first: Esc");
  });
  it("a mouse that is elsewhere with no move between has the page moved under it; a finger or a pen has come", () => {
    for (const by of ["mouse", "touch", "pen"]) {
      const c = inTheBox({ auto: false });
      comes("Bash");
      const y = middle(answers(c)[0]);
      drift(c, y, 50, by);
      wait(1000);
      cleanup();
      const again = inTheBox({ auto: false });
      drift(again, y, 50, by);
      comes("Bash");
      wait(1000);
      at(again, y, 58, by);
      expect(decided(), by).toHaveLength(by === "mouse" ? 0 : 1);
      if (by === "mouse") {
        expect(band(again)).toContain("move the pointer first");
        drift(again, y, 63);
        at(again, y, 63);
        expect(decided()).toHaveLength(1);
      }
      cleanup();
      posted.length = 0;
    }
  });
  it("a finger or a pen that the page loses is not the mouse that left it", () => {
    for (const by of ["touch", "pen"]) {
      const c = inTheBox({ auto: false });
      comes("Bash");
      wait(1000);
      const y = middle(answers(c)[0]);
      drift(c, y - 20, 50, by);
      leave(c, y - 20, by);
      at(c, y, 50, by);
      expect(decided(), by).toHaveLength(1);
      cleanup();
      posted.length = 0;
    }
  });
  it("a finger that comes down again where it was has not moved, though the page has changed its size meanwhile", () => {
    const c = inTheBox({ auto: false });
    comes("Bash");
    const y = middle(answers(c)[0]);
    cleanup();
    const again = inTheBox({ auto: false });
    drift(again, y, 50, "touch");
    act(() => { window.dispatchEvent(new Event("resize")); });
    comes("Bash");
    wait(1000);
    at(again, y, 50, "touch");
    expect(decided()).toEqual([]);
    expect(band(again)).toContain("move the pointer first");
    expect(c).not.toBe(again);
  });
  /** What came under the resting pointer, the place pressed in it, and what would answer it were the person in it. */
  const BESIDE: Array<[string, () => AgentDomainEvent[], string]> = [
    ["a plan", () => PLAN, ".plan-body"], ["a question", () => asked(1, false), ".question-dock .question-text"],
    ["a card's reason field", () => cardOf("Bash", { command: "touch x" }, "p-b"), ".permission-card input:enabled"],
  ];
  for (const [what, next, where] of BESIDE) {
    it(`a press beside the answers of what came up under a resting pointer goes to nothing: ${what}`, () => {
      for (const moves of [0, 3, 5]) {
        for (const taken of [false, true]) {
          const name = `${moves} px${taken ? ", the prompt having the keys" : ""}`;
          const c = inTheBox();
          // Over a draft a dock leaves the box the keys.
          if (!taken) write("half a draft");
          events(WEB());
          wait(1000);
          const y = middle(answers(c)[0]);
          move(c, y - 40);
          move(c, y);
          click(c, y);
          expect(decided()).toHaveLength(1);
          events([RESOLVED, ...next()]);
          wait(1500);
          posted.length = 0;
          const el = c.querySelector<HTMLElement>(where)!;
          expect(el, name).not.toBeNull();
          if (moves > 0) tell(el, "pointermove", y + moves);
          const focus = document.activeElement;
          pressOn(el, y + moves);
          if (moves >= 4) expect(document.activeElement === focus, name).toBe(taken && !what.startsWith("a card"));
          else {
            expect(document.activeElement, name).toBe(focus);
            expect(band(c), name).toContain("move the pointer first");
          }
          expect(decided(), name).toEqual([]);
          cleanup();
          posted.length = 0;
        }
      }
    });
  }
  it("a press beside answers that nobody can give now takes the focus as ever", () => {
    const c = inTheBox({ auto: false });
    comes("plan");
    wait(1000);
    const y = middle(answers(c)[1]);
    move(c, y);
    click(c, y);
    wait(100);
    expect(answers(c).every((b) => b.disabled)).toBe(true);
    act(() => box(c)?.focus());
    pressOn(c.querySelector<HTMLElement>(".plan-body")!, y);
    expect(document.activeElement).toBe(dock(c));
  });
  it("places are looked at again when only the box, the dock or the pane has changed its size: the first aimed click counts", () => {
    for (const what of ["plan", "Bash"]) {
      const c = inTheBox({ auto: false });
      write("half a draft");
      comes(what);
      wait(1000);
      // The draft goes on to a second line: the page is not drawn anew, the list has less room.
      lift = -24;
      act(() => { for (const [el, told] of watched) if (el.matches(".message-list")) told(); });
      wait(400);
      const y = middle(answers(c)[1]);
      move(c, y - 20);
      move(c, y);
      const had = done(c);
      click(c, y);
      wait(50);
      expect(done(c), what).not.toBe(had);
      cleanup();
      posted.length = 0;
      lift = 0;
    }
  });
  it("a plan whose answers move as the message box grows by a line while the person types: what comes under the resting pointer waits for a move", () => {
    for (const gap of [200, 800, 1500]) {
      const c = inTheBox({ auto: false });
      write("half a draft");
      comes("plan");
      wait(1000);
      // Aimed at the first answer; the line the draft grows by puts the second one there.
      const [first, second] = answers(c).map(middle);
      move(c, first - 40);
      move(c, first);
      write("x");
      lift = first - second;
      act(() => { for (const [el, told] of watched) if (el.matches(".message-list")) told(); });
      wait(gap);
      expect(nameOf(under(c, first))).toBe("approve_manual");
      anew(c, first, `${gap} ms`);
      cleanup();
      posted.length = 0;
      lift = 0;
    }
  });
  it("an answer that creeps by less than 4 px in all stays live for a hand that has aimed", () => {
    const c = inTheBox({ auto: false });
    comes("Bash");
    wait(1000);
    const y = middle(answers(c)[0]);
    move(c, y - 10);
    move(c, y);
    for (let i = 0; i < 3; i++) {
      lift += 1;
      repaint(c);
      wait(100);
    }
    click(c, y);
    expect(decided()).toHaveLength(1);
  });
  it("small moves add up over refused clicks: 3 px three times", () => {
    const c = inTheBox({ auto: false });
    drift(c, 112, 50);
    comes("Bash");
    lift = 112 - middle(answers(c)[0]);
    wait(1000);
    const y = middle(answers(c)[0]);
    drift(c, y, 53);
    at(c, y, 53);
    wait(300);
    expect(decided()).toEqual([]);
    expect(band(c)).toContain("move the pointer first");
    for (const x of [56, 59]) {
      drift(c, y, x);
      at(c, y, x);
      wait(300);
    }
    expect(decided()).toHaveLength(1);
  });
  for (const what of ["plan", "question"]) {
    it(`${what}: an answer refused by the host at once is live anew`, () => {
      const c = inTheBox({ auto: false });
      if (what === "plan") comes("plan");
      else events(asked(1, true));
      wait(1000);
      const send = () => (what === "plan" ? answers(c)[1] : answers(c).at(-1)!);
      if (what === "question") {
        move(c, middle(answers(c)[0]));
        click(c, middle(answers(c)[0]));
        wait(700);
      }
      const y = middle(send());
      move(c, y - 10);
      move(c, y);
      click(c, y);
      expect(decided()).toHaveLength(1);
      dispatch({ kind: "command_result", requestId: decided()[0].request_id, ok: false, error: "no" } as never);
      // The line that says so is drawn below the answers; they stand where they were.
      lift = y - middle(send());
      posted.length = 0;
      wait(1500);
      expect(send().disabled).toBe(false);
      expect(middle(send())).toBe(y);
      click(c, y);
      wait(50);
      expect(decided()).toEqual([]);
      expect(band(c)).toContain("move the pointer first");
      move(c, y + 5);
      click(c, y + 5);
      expect(decided()).toHaveLength(1);
    });
  }
  it("a click no pointer made counts once the answer has been drawn for its time", () => {
    const c = inTheBox({ auto: false });
    comes("plan");
    wait(100);
    act(() => c.querySelector<HTMLElement>('[data-choice="approve_manual"]')!.click());
    expect(decided()).toEqual([]);
    wait(400);
    act(() => c.querySelector<HTMLElement>('[data-choice="approve_manual"]')!.click());
    expect(decided()).toEqual([expect.objectContaining({ choice: "approve_manual" })]);
  });
});
