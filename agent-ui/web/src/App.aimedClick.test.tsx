// @vitest-environment jsdom
/* The page moves under a resting mouse: a card is answered and the next one comes up, a box takes the keys and its buttons
   slide. An answer takes a press only when the mouse has moved since the answer came to stand there. */
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { refusedClickFlash } from "./app/flashes";
import { initialState } from "./reducer";
import { stubBandWidth } from "./testFixtures";

// The paint is what counts here.
vi.unmock("./afterPaint");

let messages: Record<string, unknown>[];
beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["Date", "performance", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "requestAnimationFrame", "cancelAnimationFrame"],
  });
  messages = [];
  window.webkit = { messageHandlers: { eitriAgent: { postMessage: (m) => messages.push(JSON.parse(m)) } } };
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

const FETCH = { seq: 1, permissionId: "fetch", toolUseId: null, toolName: "WebFetch", input: { url: "https://example.com/", prompt: "p" } };
const BASH = { seq: 2, permissionId: "bash", toolUseId: null, toolName: "Bash", input: { command: "make clean" } };
let revision = 3;
function dispatch(payload: unknown) { act(() => window.__eitriDispatch!(JSON.stringify(payload))); }
function waiting(...cards: unknown[]) {
  revision += 1;
  dispatch({ kind: "snapshot", tab: 1, throughRevision: revision, state: { ...initialState(), status: { kind: "running" }, pendingPermissions: cards } });
}
/** The boxes as they stand in a window: `at` tells where an element is drawn, and what is under a point is found by it. */
function drawn(at: (el: HTMLElement) => [x: number, y: number, w: number, h: number] | null) {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const [x, y, w, h] = at(this as HTMLElement) ?? [0, 0, 0, 0];
    return { x, y, left: x, top: y, right: x + w, bottom: y + h, width: w, height: h, toJSON: () => ({}) } as DOMRect;
  });
  return (container: Element, x: number, y: number): HTMLElement => {
    const hit = Array.from(container.querySelectorAll<HTMLElement>("*")).filter((el) => {
      const r = el.getBoundingClientRect();
      return r.left <= x && x < r.right && r.top <= y && y < r.bottom;
    });
    return hit[hit.length - 1];
  };
}
/** One card under the other, each 200 px high: the next one comes up as the one above it goes. */
const cards = (el: HTMLElement): [number, number, number, number] | null => {
  const card = el.closest(".permission-card");
  if (card === null || el.dataset.navAction === undefined) return null;
  const above = Array.from(document.querySelectorAll(".permission-card")).indexOf(card);
  return [{ allow: 80, always: 180, deny: 280 }[el.dataset.navAction] ?? 0, 190 + 200 * above, 90, 30];
};
function setup() {
  drawn(cards);
  const widen = stubBandWidth();
  const view = render(<App />);
  dispatch({ kind: "hello", backend: "legacy", projectDir: "/project", permissionModes: ["manual", "auto", "bypass"], resumableSessions: [], account: null });
  dispatch({ kind: "tabs", active: 1, tabs: [{ id: 1, number: 1, label: "1 new", name: null, state: "live", mode: "auto", marker: null, pending: 2, resumable: false, failure: null, title: null }] });
  waiting(FETCH, BASH);
  dispatch({ kind: "pane_focus", focused: true });
  act(() => widen(view.container));
  return view.container;
}

/** jsdom's own pointer events may lack a position; these carry what the page reads. */
function pointer(type: "pointerdown" | "pointermove", target: Element, x: number, y: number, pointerType: string, which = 0) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: which });
  Object.defineProperty(event, "pointerType", { value: pointerType });
  fireEvent(target, event);
}
function press(target: Element, x: number, y: number, { pointerType = "mouse", detail = 1 } = {}) {
  pointer("pointerdown", target, x, y, pointerType);
  fireEvent.click(target, { detail, clientX: x, clientY: y });
}
const move = (x: number, y: number) => pointer("pointermove", document.body, x, y, "mouse");
/** Long enough for the page to be painted, and for an answer to have stood there. */
const paint = () => act(() => { vi.advanceTimersByTime(800); });
/** The hand comes from elsewhere and presses. */
function aimAt(target: Element, x: number, y: number, options = {}) {
  paint(); move(x + 40, y); move(x, y);
  press(target, x, y, options);
}
const button = (container: Element, action: string) => {
  const cards = container.querySelectorAll(".permission-card");
  return cards[cards.length - 1].querySelector<HTMLButtonElement>(`[data-nav-action="${action}"]`)!;
};
const answered = () => messages.filter((m) => m.type === "permission_response").map((m) => [m.permission_id, m.decision]);
/** The first card answered at (100, 200), and gone; the second one is what is left. */
function answerFirst(container: Element, options = {}) {
  aimAt(container.querySelector('.permission-card [data-nav-action="allow"]')!, 100, 200, options);
  expect(answered()).toEqual([["fetch", "allow"]]);
  waiting(BASH);
  paint();
}

describe("a press on an answer that came under the resting mouse", () => {
  it.each([["allow", 100], ["deny", 300]] as const)("answers nothing on the next card (%s), says why, and counts once the pointer has moved", (action, x) => {
    const container = setup();
    answerFirst(container);
    press(button(container, action), x, 200, { detail: 2 });
    expect(answered()).toHaveLength(1);
    expect(container.querySelector(".band-message")?.textContent).toBe(refusedClickFlash("again"));
    press(button(container, action), x, 200);
    expect(answered()).toHaveLength(1);
    expect(container.querySelector(".band-message")?.textContent).toBe(refusedClickFlash("unaimed"));
    move(x + 3, 200);
    press(button(container, action), x + 3, 200);
    expect(answered(), "less than 4 px is a hand at rest").toHaveLength(1);
    move(x + 4, 200);
    press(button(container, action), x + 4, 200);
    expect(answered()).toEqual([["fetch", "allow"], ["bash", action]]);
  });

  it("covers the button that saves a rule", () => {
    const container = setup();
    dispatch({ kind: "rule_offers", tab: 1, offers: { bash: "Bash(make *)" } });
    answerFirst(container);
    press(button(container, "always"), 100, 200);
    expect(answered()).toHaveLength(1);
  });

  it("covers the same card, given back after its answer was refused", () => {
    const container = setup();
    waiting(BASH);
    aimAt(button(container, "allow"), 100, 200);
    const sent = messages.find((m) => m.type === "permission_response")!;
    dispatch({ kind: "command_result", requestId: sent.request_id, ok: false, error: "not saved" });
    expect(button(container, "allow").disabled).toBe(false);
    paint();
    press(button(container, "allow"), 100, 200);
    expect(answered()).toHaveLength(1);
    move(110, 200);
    press(button(container, "allow"), 110, 200);
    expect(answered()).toHaveLength(2);
  });

  it.each([
    ["question", ".question-option", { type: "question_asked", interaction_id: "x1", tool_use_id: null, unsupported_reason: null, questions: [{
      question: "Which first?", header: "Order", multi_select: false,
      options: [{ label: "By name", description: "", preview: null }, { label: "By price", description: "", preview: null }] }] }],
    ["plan", ".plan-dock", { type: "plan_proposed", interaction_id: "x1", tool_use_id: "t", plan: "# Ship it",
      plan_sha256: "b".repeat(64), allowed_prompts: [], unsupported_reason: null }],
  ])("covers a %s that comes up there, its buttons and its keys", (_what, selector, event) => {
    const container = setup();
    answerFirst(container);
    waiting();
    dispatch({ kind: "events", tab: 1, fromRevision: revision, throughRevision: revision + 1, events: [event] });
    revision += 1;
    act(() => vi.advanceTimersByTime(1000));
    const dock = () => container.querySelector<HTMLElement>(".question-dock, .plan-dock")!;
    const holder = document.activeElement;
    expect(holder?.closest(".question-dock, .plan-dock") ?? null).toBeNull();
    /** With the focus a real press gives, unless something stops it. */
    const pressWithFocus = (x: number) => {
      const target = container.querySelector<HTMLElement>(selector)!;
      pointer("pointerdown", target, x, 200, "mouse");
      if (fireEvent.mouseDown(target, { clientX: x, clientY: 200 })) act(() => target.focus());
      fireEvent.click(target, { detail: 1, clientX: x, clientY: 200 });
    };
    const before = dock().innerHTML;
    pressWithFocus(100);
    expect(dock().innerHTML).toBe(before);
    expect(dock().dataset.active).toBe("false");
    expect(document.activeElement).toBe(holder);
    expect(container.querySelector(".band-message")?.textContent).toBe(refusedClickFlash("unaimed"));
    move(110, 200);
    pressWithFocus(110);
    expect(dock().dataset.active).toBe("true");
  });

  it("opens no link of a plan that comes up there", () => {
    const container = setup();
    answerFirst(container);
    waiting();
    dispatch({ kind: "events", tab: 1, fromRevision: revision, throughRevision: revision + 1, events: [{ type: "plan_proposed", interaction_id: "x1",
      tool_use_id: "t", plan: "See [the docs](https://example.com/docs).", plan_sha256: "b".repeat(64), allowed_prompts: [], unsupported_reason: null }] });
    revision += 1;
    const link = container.querySelector(".plan-body a")!;
    pointer("pointerdown", link, 100, 200, "mouse");
    expect(fireEvent.click(link, { detail: 1, clientX: 100, clientY: 200 }), "the browser's own answer to the click is stopped").toBe(false);
  });

  it("has no time limit", () => {
    const container = setup();
    answerFirst(container);
    act(() => vi.advanceTimersByTime(600_000));
    press(button(container, "allow"), 100, 200);
    expect(answered()).toHaveLength(1);
  });

  it("counts after the pointer went away and came back to the very spot", () => {
    const container = setup();
    answerFirst(container);
    move(140, 200);
    move(100, 200);
    press(button(container, "allow"), 100, 200);
    expect(answered()).toHaveLength(2);
  });

  it("is refused by where the button went down, not by where it came up", () => {
    const container = setup();
    answerFirst(container);
    pointer("pointerdown", button(container, "allow"), 100, 200, "mouse");
    move(120, 200);
    fireEvent.click(button(container, "allow"), { detail: 1, clientX: 120, clientY: 200 });
    expect(answered()).toHaveLength(1);
  });

  it.each([true, false])("is judged from where the mouse was when the first press answered, its last move told: %s", (told) => {
    const container = setup();
    const first = container.querySelector('.permission-card [data-nav-action="allow"]')!;
    paint(); move(140, 200); move(100, 200);
    pointer("pointerdown", first, 100, 200, "mouse");
    if (told) move(105, 200);
    fireEvent.click(first, { detail: 1, clientX: 105, clientY: 200 });
    waiting(BASH);
    paint();
    move(105, 200);
    press(button(container, "allow"), 105, 200);
    expect(answered()).toHaveLength(1);
  });

  it.each(["touch", "pen"])("is refused also after a %s moved elsewhere", (pointerType) => {
    const container = setup();
    answerFirst(container);
    pointer("pointermove", document.body, 300, 400, pointerType);
    pointer("pointerdown", document.body, 300, 400, pointerType);
    press(button(container, "allow"), 100, 200);
    expect(answered()).toHaveLength(1);
  });

  it.each(["touch", "pen"])("is taken from a %s that comes down elsewhere, not where it was", (pointerType) => {
    const container = setup();
    answerFirst(container, { pointerType });
    press(button(container, "allow"), 100, 200, { pointerType });
    expect(answered()).toHaveLength(1);
    press(button(container, "allow"), 105, 200, { pointerType });
    expect(answered()).toHaveLength(2);
  });

  it("answers nothing on a card that came up under the resting mouse with nothing pressed before", () => {
    const container = setup();
    waiting();
    paint(); move(140, 200); move(100, 200);
    waiting(BASH);
    paint();
    press(button(container, "allow"), 100, 200);
    expect(answered()).toEqual([]);
    move(104, 200);
    press(button(container, "allow"), 104, 200);
    expect(answered()).toEqual([["bash", "allow"]]);
  });

  it("counts at once from a hand that came there, whatever was under it before", () => {
    const container = setup();
    waiting(BASH);
    aimAt(button(container, "allow"), 100, 200);
    expect(answered()).toEqual([["bash", "allow"]]);
  });

  it("does not take a hand that trembles or slips with the button down for a move", () => {
    const container = setup();
    answerFirst(container);
    for (const x of [102, 100, 98, 100, 102]) { move(x, 200); press(button(container, "allow"), x, 200); }
    expect(answered()).toHaveLength(1);
    const slip = new MouseEvent("pointermove", { bubbles: true, clientX: 130, clientY: 200, buttons: 1 });
    pointer("pointerdown", button(container, "allow"), 102, 200, "mouse");
    fireEvent(document.body, slip);
    fireEvent.click(button(container, "allow"), { detail: 1, clientX: 130, clientY: 200 });
    press(button(container, "allow"), 130, 200);
    expect(answered()).toHaveLength(1);
  });

  it.each([5, 15, 23])("does not take a hand that comes to rest %i px on, just after the button was let go, for a move", (slip) => {
    const container = setup();
    aimAt(container.querySelector('.permission-card [data-nav-action="allow"]')!, 100, 200);
    waiting(BASH);
    for (let i = 1; i <= 5; i++) { act(() => { vi.advanceTimersByTime(60); }); move(100 + slip * i / 5, 200); }
    press(button(container, "allow"), 100 + slip, 200);
    paint();
    press(button(container, "allow"), 100 + slip, 200);
    move(100 + slip + 3, 200);
    press(button(container, "allow"), 100 + slip + 3, 200);
    expect(answered()).toHaveLength(1);
    move(100 + slip + 4, 200);
    press(button(container, "allow"), 100 + slip + 4, 200);
    expect(answered()).toHaveLength(2);
  });

  it.each([
    ["24 px in the first moment", 124, 100, 300, null],
    ["less in the first moment", 123, 100, 900, "unaimed"],
    ["4 px after it", 104, 750, 800, null],
    ["24 px, and pressed as the card has only just come", 124, 50, 100, "early"],
  ] as const)("counts a real move alone while the card has just come: %s", (_, to, moved, pressed, refused) => {
    const container = setup();
    waiting();
    paint(); move(140, 200); move(100, 200);
    waiting(BASH);
    act(() => { vi.advanceTimersByTime(moved); });
    move((100 + to) / 2, 200); move(to, 200);
    act(() => { vi.advanceTimersByTime(pressed - moved); });
    press(button(container, "allow"), to, 200);
    expect(answered()).toHaveLength(refused === null ? 1 : 0);
    if (refused === null) return;
    expect(container.querySelector(".band-message")?.textContent).toBe(refusedClickFlash(refused));
    paint(); move(to + 4, 200);
    press(button(container, "allow"), to + 4, 200);
    expect(answered()).toHaveLength(1);
  });

  it("takes the first press on each of four cards in a row from a hand that goes from one to the next", () => {
    const container = setup();
    const bash = (id: number) => ({ ...BASH, seq: 10 + id, permissionId: `b${id}` });
    move(20, 200);
    for (const id of [0, 1, 2, 3]) {
      waiting(bash(id));
      const action = id % 2 === 0 ? "allow" : "always";
      if (id % 2 === 1) dispatch({ kind: "rule_offers", tab: 1, offers: { [`b${id}`]: "Bash(make *)" } });
      const x = action === "allow" ? 100 : 200;
      act(() => { vi.advanceTimersByTime(200); });
      for (const back of [60, 30, 0]) move(x - back, 200);
      act(() => { vi.advanceTimersByTime(150); });
      press(button(container, action), x, 200);
      expect(answered()).toHaveLength(id + 1);
      act(() => { vi.advanceTimersByTime(100); });
    }
  });

  it("does not take the mouse for moved that left the page and is back", () => {
    const container = setup();
    waiting(BASH);
    paint(); move(140, 200); move(100, 200);
    fireEvent(document.body, Object.assign(new MouseEvent("pointerout", { bubbles: true, relatedTarget: null }), { pointerType: "mouse" }));
    press(button(container, "allow"), 100, 200);
    expect(answered()).toEqual([]);
  });
});

const PLAN = { type: "plan_proposed", interaction_id: "x1", tool_use_id: "t", plan: "# Ship it", plan_sha256: "b".repeat(64), allowed_prompts: [], unsupported_reason: null };
function comes(event: unknown) {
  dispatch({ kind: "events", tab: 1, fromRevision: revision, throughRevision: revision + 1, events: [event] });
  revision += 1;
  act(() => { vi.advanceTimersByTime(1000); });
}
/** What a hand at rest does: press after press where the mouse is, with the focus a real press gives. */
function pressHere(container: Element, under: ReturnType<typeof drawn>, x: number, y: number) {
  const target = under(container, x, y);
  pointer("pointerdown", target, x, y, "mouse");
  if (fireEvent.mouseDown(target, { clientX: x, clientY: y })) act(() => target.closest<HTMLElement>("textarea, [tabindex='0']")?.focus());
  const up = under(container, x, y);
  fireEvent.click(up === target ? target : target.closest(".plan-dock, .question-dock") ?? container, { detail: 1, clientX: x, clientY: y });
  act(() => { vi.advanceTimersByTime(300); });
}
const decided = () => messages.filter((m) => String(m.type).startsWith("plan_") && m.type !== "plan_feedback_draft" || m.type === "question_answer" || m.type === "question_decline");
const inPlan = (el: HTMLElement) => ({ active: el.closest<HTMLElement>(".plan-dock")?.dataset.active === "true", open: document.querySelector(".plan-feedback") !== null });

describe("a box that moves under the mouse as it is pressed", () => {
  it.each([[100], [250], [400]])("approves no plan whose buttons slid down there, in a wide window: at x %i", (x) => {
    const container = setup();
    // The message box goes as the plan takes the keys, and the whole box comes down by its height.
    const under = drawn((el) => {
      if (!el.closest(".plan-dock")) return null;
      const down = inPlan(el).active ? 72 : 0;
      if (el.classList.contains("plan-dock")) return [25, 594 + down, 603, 272];
      const i = ["keep_planning", "approve_manual", "approve_auto"].indexOf(el.dataset.choice ?? "");
      return i < 0 ? null : [[38, 778 + down, 150, 40], [194, 778 + down, 160, 40], [361, 778 + down, 141, 40]][i] as [number, number, number, number];
    });
    waiting();
    comes(PLAN);
    move(700, 300); move(x, 858);
    const seen = [];
    for (let i = 0; i < 4; i++) { seen.push(under(container, x, 858).dataset.choice); pressHere(container, under, x, 858); }
    expect(seen[0]).toBeUndefined();
    expect(seen[1], "a button is there by the second press").toBeDefined();
    expect(decided()).toEqual([]);
    expect(container.querySelector(".band-message")?.textContent).toBe(refusedClickFlash("unaimed"));
    move(260, 860); move(254, 862);
    pressHere(container, under, 254, 862);
    expect(decided()).toHaveLength(1);
  });

  it("approves no plan whose buttons slid up there as the feedback field opened, in a narrow window", () => {
    const container = setup();
    const under = drawn((el) => {
      if (!el.closest(".plan-dock")) return null;
      const { active, open } = inPlan(el);
      const y = open ? 676 : active ? 790 : 718;
      if (el.classList.contains("plan-dock")) return [18, y - 184, 369, 445];
      if (el.tagName === "TEXTAREA") return [31, 760, 350, 55];
      const i = ["keep_planning", "approve_manual", "approve_auto"].indexOf(el.dataset.choice ?? "");
      return i < 0 ? null : [[31, y, 150, 40], [187, y, 162, 40], [31, y + 46, 141, 36]][i] as [number, number, number, number];
    });
    waiting();
    comes(PLAN);
    move(300, 300); move(105, 740);
    const seen = [];
    for (let i = 0; i < 4; i++) { seen.push(under(container, 105, 740).dataset.choice); pressHere(container, under, 105, 740); }
    expect(seen.slice(0, 2)).toEqual(["keep_planning", "approve_auto"]);
    expect(container.querySelector(".plan-feedback")).not.toBeNull();
    expect(decided()).toEqual([]);
    move(120, 745);
    pressHere(container, under, 120, 745);
    expect(decided()).toHaveLength(1);
  });

  it("picks and sends nothing of a question whose rows slid there, and ticks and unticks one in place", () => {
    const container = setup();
    const under = drawn((el) => {
      const box = el.closest<HTMLElement>(".question-dock");
      if (!box) return null;
      const down = box.dataset.active === "true" ? 72 : 0;
      if (el === box) return [25, 500 + down, 603, 366];
      const n = Array.from(box.querySelectorAll("button")).indexOf(el as HTMLButtonElement);
      return n < 0 ? null : [38, 560 + n * 40 + down, 580, 36];
    });
    waiting();
    comes({ type: "question_asked", interaction_id: "x2", tool_use_id: null, unsupported_reason: null, questions: [{ question: "Which?", header: "Days", multi_select: true,
      options: [{ label: "Monday", description: "", preview: null }, { label: "Friday", description: "", preview: null }] }] });
    const ticked = () => Array.from(container.querySelectorAll('.question-option[aria-pressed="true"]')).map((el) => (el as HTMLElement).dataset.answer);
    move(700, 300); move(100, 648);
    pressHere(container, under, 100, 648);
    const first = ticked();
    for (let i = 0; i < 3; i++) pressHere(container, under, 100, 648);
    expect(ticked()).toEqual(first);
    move(100, 655); 
    const here = under(container, 100, 655).dataset.answer!;
    const was = ticked().includes(here);
    pressHere(container, under, 100, 655);
    expect(ticked().includes(here)).toBe(!was);
    pressHere(container, under, 100, 655);
    expect(ticked().includes(here), "the same row, in its place: no move is asked for").toBe(was);
    expect(decided()).toEqual([]);
  });

  const look = () => { fireEvent.scroll(document.body); paint(); };

  it("answers nothing twice on a card that was given back before a frame showed it gone", () => {
    const container = setup();
    waiting(BASH);
    aimAt(button(container, "allow"), 100, 200);
    const sent = messages.find((m) => m.type === "permission_response")!;
    dispatch({ kind: "command_result", requestId: sent.request_id, ok: false, error: "not saved" });
    expect(button(container, "allow").disabled).toBe(false);
    press(button(container, "allow"), 100, 200);
    expect(answered()).toHaveLength(1);
    paint(); move(110, 200);
    press(button(container, "allow"), 110, 200);
    expect(answered()).toHaveLength(2);
  });

  it("answers nothing on a button that the pinned header hid when the mouse went there", () => {
    const container = setup();
    const at = { y: 160 };
    const header = document.createElement("div");
    header.className = "prompt-header";
    drawn((el) => el.matches(".message-list") ? [0, 100, 600, 700] : el.matches(".permission-card") ? [0, 110, 600, 200] : el === header ? [0, 100, 600, 95] : el.dataset.navAction === "allow" ? [80, at.y, 90, 30] : null);
    waiting(BASH);
    container.querySelector(".agent-ui-conversation")!.append(header);
    look();
    move(300, 180); move(100, 180);
    header.remove();
    at.y += 2;
    look();
    press(button(container, "allow"), 100, 180);
    expect(answered()).toEqual([]);
    move(105, 180);
    press(button(container, "allow"), 105, 180);
    expect(answered()).toHaveLength(1);
  });

  it("takes the part of a button that a header leaves free, and one that crept away from an aimed mouse by less than a move", () => {
    const container = setup();
    const at = { x: 80, y: 190, w: 100 };
    const header = document.createElement("div");
    header.className = "prompt-header";
    drawn((el) => el === header ? [0, 100, 600, 95] : el.dataset.navAction === "allow" ? [at.x, at.y, at.w, 30] : null);
    waiting(BASH);
    container.querySelector(".agent-ui-conversation")!.append(header);
    look();
    move(300, 210); move(100, 210);
    at.y += 2;
    look();
    press(button(container, "allow"), 100, 210);
    expect(answered()).toHaveLength(1);
  });

  it("asks for a move on a question that took another one's place under the same name", () => {
    const container = setup();
    drawn((el) => el.dataset.answer === "0" ? [80, 190, 100, 30] : null);
    waiting();
    const ask = (question: string) => comes({ type: "question_asked", interaction_id: "x3", tool_use_id: null, unsupported_reason: null,
      questions: [{ question, header: "Order", multi_select: false, options: [{ label: "Yes", description: "", preview: null }, { label: "No", description: "", preview: null }] }] });
    const picked = () => container.querySelectorAll('.question-option[aria-pressed="true"]').length;
    ask("Keep them?");
    move(300, 200); move(100, 200);
    ask("Delete them?");
    press(container.querySelector(".question-option")!, 100, 200);
    expect(picked()).toBe(0);
    paint(); move(110, 200);
    press(container.querySelector(".question-option")!, 110, 200);
    expect(picked()).toBe(1);
  });

  it("asks for a move on a plan that came again and wants more", () => {
    const container = setup();
    drawn((el) => el.dataset.choice === "approve_manual" ? [80, 190, 100, 30] : null);
    waiting();
    comes(PLAN);
    move(300, 200); move(100, 200);
    comes({ ...PLAN, allowed_prompts: [{ tool: "Bash", prompt: "delete the build" }] });
    press(container.querySelector('[data-choice="approve_manual"]')!, 100, 200);
    expect(decided()).toEqual([]);
    paint(); move(110, 200);
    press(container.querySelector('[data-choice="approve_manual"]')!, 110, 200);
    expect(decided()).toHaveLength(1);
  });

  it("asks for a move once a list has gone from over a button that a header covers in part", () => {
    const container = setup();
    const [header, list] = ["prompt-header", "keymap-overlay"].map((name) => Object.assign(document.createElement("div"), { className: name }));
    drawn((el) => el === header ? [0, 100, 600, 95] : el === list ? [0, 0, 600, 900] : cards(el));
    waiting(BASH);
    const page = container.querySelector(".agent-ui-conversation")!;
    page.append(header);
    look(); move(300, 210); move(100, 210);
    page.append(list); look();
    list.remove(); look();
    press(button(container, "allow"), 100, 210);
    expect(answered()).toEqual([]);
  });

  it("takes the first aimed press after a tab switch, the mouse moved in one go", () => {
    const container = setup();
    waiting(BASH);
    paint(); move(300, 200); move(400, 300);
    const tab = (id: number) => ({ id, number: id, label: `${id} new`, name: null, state: "live", mode: "auto", marker: null, pending: 1, resumable: false, failure: null, title: null });
    dispatch({ kind: "tabs", active: 2, tabs: [tab(1), tab(2)] });
    revision += 1;
    dispatch({ kind: "snapshot", tab: 2, throughRevision: revision, state: { ...initialState(), status: { kind: "running" }, pendingPermissions: [BASH] } });
    paint(); move(100, 200);
    press(button(container, "allow"), 100, 200);
    expect(answered()).toEqual([["bash", "allow"]]);
  });

  it("takes the first aimed press again after a plan's answer was refused", () => {
    const container = setup();
    drawn((el) => el.dataset.choice === "approve_manual" ? [80, 190, 100, 30] : null);
    waiting();
    comes(PLAN);
    const manual = () => container.querySelector('[data-choice="approve_manual"]')!;
    move(300, 200); move(100, 200);
    press(manual(), 100, 200);
    const sent = decided()[0];
    expect(sent).toBeDefined();
    paint();
    dispatch({ kind: "command_result", requestId: sent.request_id, ok: false, error: "not saved" });
    paint(); move(300, 200); move(100, 200);
    press(manual(), 100, 200);
    expect(decided()).toHaveLength(2);
  });

  it("answers nothing that a list lay over, though the mouse moved on the list", () => {
    const container = setup();
    waiting(BASH);
    const list = document.createElement("div");
    list.className = "slash-menu";
    const under = drawn((el) => el === list ? [0, 100, 600, 300] : cards(el));
    container.querySelector(".agent-ui-conversation")!.append(list);
    fireEvent.keyDown(document.body, { key: "Shift" });
    paint(); move(140, 300); move(100, 200);
    list.remove();
    press(under(container, 100, 200), 100, 200);
    expect(answered()).toEqual([]);
    paint(); move(110, 200);
    press(button(container, "allow"), 110, 200);
    expect(answered()).toEqual([["bash", "allow"]]);
  });
});
