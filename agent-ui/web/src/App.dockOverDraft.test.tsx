// @vitest-environment jsdom
/**
 * A person writes, and a question or a plan waits: what is typed as words ends in the message box and answers nothing.
 * Whole sentences are typed as real keys, each where the keys are at that moment.
 */
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { initialState } from "./reducer";
import type { AgentUiState } from "./types";

const TAB = { id: 1, number: 1, label: "1 new", name: null, state: "live", mode: "manual", marker: null, pending: 0, resumable: true, failure: null, title: null };
let messages: Record<string, unknown>[];
let now: number;
let revision: number;
beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "setImmediate", "clearImmediate", "Date", "requestAnimationFrame", "cancelAnimationFrame"],
  });
  messages = []; now = 1000; revision = 3;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  window.webkit = { messageHandlers: { eitriAgent: { postMessage: (m) => messages.push(JSON.parse(m)) } } };
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.useRealTimers(); });
function pause(ms: number) { act(() => { now += ms; vi.advanceTimersByTime(ms); }); }
function dispatch(payload: unknown) { act(() => window.__eitriDispatch!(JSON.stringify(payload))); }
function events(...list: Record<string, unknown>[]) {
  dispatch({ kind: "events", tab: 1, fromRevision: revision, throughRevision: revision + list.length, events: list });
  revision += list.length;
}

type What = "question" | "plan";
const comes = (what: What, id = "x1") => events(what === "question"
  ? { type: "question_asked", interaction_id: id, tool_use_id: null, unsupported_reason: null, questions: [{ question: "How shall the report be sorted?",
      header: "Sort", multi_select: false, options: [{ label: "By name", description: "", preview: null }, { label: "By price", description: "", preview: null }] }] }
  : { type: "plan_proposed", interaction_id: id, tool_use_id: "toolu_exit", plan: "# Ship it", plan_sha256: "b".repeat(64), allowed_prompts: [], unsupported_reason: null });
const settles = (what: What, id = "x1") => events(what === "question"
  ? { type: "question_settled", interaction_id: id, outcome: "answered", answers: [], reason: null }
  : { type: "plan_settled", interaction_id: id, outcome: "approved", mode_after: "manual", feedback: null, reason: null });

/** Tab 1 live, planning from Manual, the keys in the empty message box. */
function inTheBox(): HTMLElement {
  revision = 3;
  const { container } = render(<App />);
  dispatch({ kind: "hello", backend: "sidecar", projectDir: "/project", permissionModes: ["manual", "auto", "bypass"], resumableSessions: [], account: null });
  dispatch({ kind: "tabs", active: 1, tabs: [TAB] });
  const base = initialState();
  dispatch({ kind: "snapshot", tab: 1, throughRevision: 3, state: { ...base, status: { kind: "running" }, transcript: [{ seq: 0, text: "Prior answer" }],
    capabilities: { ...base.capabilities, planMode: true }, planning: { phase: "planning", origin: "manual" } } as AgentUiState });
  dispatch({ kind: "pane_focus", focused: true });
  dispatch({ kind: "enter_input" });
  pause(300);
  expect(document.activeElement).toBe(box(container));
  return container;
}
const box = (c: HTMLElement) => c.querySelector<HTMLTextAreaElement>('[aria-label="Message the agent"]');
const boxShown = (c: HTMLElement) => c.querySelector(".composer")!.closest("[hidden]") === null;
const inDock = () => document.activeElement?.closest(".question-dock, .plan-dock") != null;
const line = (c: HTMLElement) => c.querySelector(".activity-line")?.textContent;
const mode = (c: HTMLElement) => c.querySelector('[data-testid="mode-block"]')?.getAttribute("data-mode");
const decided = () => messages.filter((m) => ["question_answer", "question_decline", "plan_resolve", "permission_response", "interrupt"].includes(m.type as string));
const sent = () => messages.filter((m) => ["send_message", "queue_message", "send_now"].includes(m.type as string)).map((m) => m.text);

const codeOf = (ch: string) => (/^[a-z]$/i.test(ch) ? `Key${ch.toUpperCase()}` : /^\d$/.test(ch) ? `Digit${ch}` : ch === " " ? "Space" : ch);
/** One key where the keys are now: down, the text it makes in a text field that lets it, up. */
function press(key: string, init: Record<string, unknown> = {}, gap = 90) {
  const at = document.activeElement ?? document.body;
  const kept = fireEvent.keyDown(at, { key, code: codeOf(key), ...init });
  if (kept && at instanceof HTMLTextAreaElement && key.length === 1 && init.ctrlKey !== true) {
    const [from, to] = [at.selectionStart, at.selectionEnd];
    fireEvent.change(at, { target: { value: at.value.slice(0, from) + key + at.value.slice(to) } });
    at.setSelectionRange(from + 1, from + 1);
  }
  fireEvent.keyUp(document.activeElement ?? document.body, { key, code: codeOf(key), ...init });
  if (gap > 0) pause(gap);
}
const write = (text: string) => { for (const ch of text) press(ch); };

const dock = (c: HTMLElement) => c.querySelector<HTMLElement>(".question-dock, .plan-dock")!;
const bandSays = (c: HTMLElement) => c.querySelector(".band-message")?.textContent ?? "";
const cardComes = () => events({ type: "permission_requested", permission_id: "p1", tool_use_id: null, tool_name: "Bash", input: { command: "ls" } });
/** The person goes to what waits, by BROWSE (`Ctrl+k`, `i`), and looks at it. */
function goesIn() {
  dispatch({ kind: "nav_key", direction: "up" }); pause(400);
  press("i"); pause(1200);
  expect(inDock()).toBe(true);
}

describe.each<What>(["question", "plan"])("words typed while a %s has the keys", (what) => {
  it.each(["we will see", "and use 2", "look at all 3 of them, jk", "2 more tests, please", "3 more tests, please", "3rd one", "just do it", "keep going", "Hold on"])("go to the message box whole: %s", (words) => {
    // The third row of the question is the person's own answer: its number opens the field.
    if (what === "question" && words.startsWith("3")) return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    write(words);
    expect(box(c)!.value).toBe(words);
    expect(document.activeElement).toBe(box(c));
    expect(boxShown(c)).toBe(true);
    pause(650);
    press("Enter");
    expect(decided()).toEqual([]);
    expect(sent()).toEqual([words]);
  });
  it("go there from any row of it", () => {
    for (const steps of [1, 3]) {
      const c = inTheBox();
      comes(what); pause(400);
      goesIn();
      for (let i = 0; i < steps; i++) { press("j"); pause(1200); }
      write(steps === 1 ? "just do it" : "keep going"); pause(650); press("Enter");
      expect(decided()).toEqual([]);
      expect(sent()).toEqual([steps === 1 ? "just do it" : "keep going"]);
      expect(dock(c)).not.toBeNull();
      cleanup();
      messages.length = 0;
    }
  });
  it("lose no letter when they are typed slowly", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    for (const ch of "hi there") press(ch, {}, 300);
    expect(box(c)!.value).toBe("hi there");
  });
  it("begin with a character of the third level too", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    fireEvent.keyDown(document.activeElement!, { key: "AltGraph", code: "AltRight" });
    press("@", { modifierAltGraph: true }); write("src");
    expect(box(c)!.value).toBe("@src");
  });
  it("end the history search that was open in the message box", () => {
    const c = inTheBox();
    press("r", { ctrlKey: true });
    expect(c.querySelector(".history-search")).not.toBeNull();
    comes(what); pause(1200);
    act(() => dock(c).focus()); pause(400);
    expect(inDock()).toBe(true);
    write("we will see");
    expect(box(c)!.value).toBe("we will see");
    pause(650); press("Enter");
    expect(decided()).toEqual([]);
  });
  it("are dropped whole while the draft is open in Neovim, and the box says so", () => {
    const c = inTheBox();
    dispatch({ kind: "scratch", tab: 1, editing: true });
    comes(what); pause(1200);
    act(() => dock(c).focus()); pause(400);
    expect(inDock()).toBe(true);
    write(what === "plan" ? "we will see" : "and use 2"); pause(650); press("Enter");
    expect(decided()).toEqual([]);
    expect(box(c)!.value).toBe("");
    pause(1200); press("Enter"); pause(50);
    if (what === "question") expect(decided()).toEqual([expect.objectContaining({ type: "question_answer", answers: [expect.objectContaining({ option_indexes: [0] })] })]);
    else expect(c.querySelector(".plan-feedback")).not.toBeNull();
  });
  it("leave a quick `i`, choice and Enter as they are", () => {
    for (const [gap, key] of [[120, "2"], [180, "j"], [180, "2"]] as const) {
      if (what === "plan") return;
      const c = inTheBox();
      comes(what); pause(400);
      dispatch({ kind: "nav_key", direction: "up" }); pause(100);
      dispatch({ kind: "nav_key", direction: "down" }); pause(100);
      press("Escape", {}, gap); press("i", {}, gap); press(key, {}, 300); press("Enter");
      expect(decided()).toEqual([expect.objectContaining({ type: "question_answer", answers: [expect.objectContaining({ option_indexes: [1] })] })]);
      expect(c.querySelector(".question-dock")).not.toBeNull();
      cleanup();
      messages.length = 0;
    }
  });
  it("answer nothing when they are typed slowly either", () => {
    for (const words of ["just do it", "2nd one", "kind of"]) {
      const c = inTheBox();
      comes(what); pause(400);
      goesIn();
      press("j"); pause(1200);
      for (const ch of words) press(ch, {}, 400);
      expect(box(c)!.value).toBe(words);
      press("Enter");
      expect(decided()).toEqual([]);
      expect(sent()).toEqual([words]);
      cleanup();
      messages.length = 0;
    }
  });
  it("leave a typed answer to the question's own field", () => {
    if (what === "plan") return;
    for (const [to, answer, gap] of [["jj", "blue", 90], ["jj", "hello", 90], ["jj |", "blue", 90], ["jj|", "later", 90], ["3|", "hello there", 90], ["3|", "3 more", 90], ["3|", "keep the names", 90], ["3|", "2 spaces", 90], ["jj|", " two", 300]] as const) {
      const c = inTheBox();
      comes(what); pause(400);
      goesIn();
      for (const ch of to) if (ch === "|") pause(1200); else press(ch);
      for (const ch of answer) press(ch, {}, gap);
      expect(dock(c).querySelector("textarea")!.value, to + answer).toBe(answer.trimStart());
      expect(box(c)!.value).toBe("");
      pause(400); press("Enter");
      expect(decided()).toEqual([expect.objectContaining({ type: "question_answer", answers: [expect.objectContaining({ other_text: answer.trimStart() })] })]);
      cleanup();
      messages.length = 0;
    }
  });
  it.each([["3", "by size"], ["3", "just this"], ["3", "keep the names"], ["3", "no, hold it"], ["3", "3 more"], ["3", " two"], ["3", "1"], ["j3", "later"]])(
    "belong to the question's field from the first key after its number: %s, then %s", (to, answer) => {
      if (what === "plan") return;
      for (const gap of [15, 90, 500, 900]) {
        const c = inTheBox();
        comes(what); pause(400);
        goesIn();
        for (const ch of to) press(ch, {}, gap);
        for (const ch of answer) press(ch, {}, 60);
        expect(dock(c).querySelector("textarea")!.value, `${gap}`).toBe(answer);
        expect(box(c)!.value).toBe("");
        press("Enter");
        expect(sent()).toEqual([]);
        expect(decided()).toEqual([expect.objectContaining({ type: "question_answer", answers: [expect.objectContaining({ option_indexes: [], other_text: answer })] })]);
        cleanup();
        messages.length = 0;
      }
    });
  it("are the answer whole where the mark stood on its row already", () => {
    if (what === "plan") return;
    for (const answer of ["30 seconds", "3 files", "13 files"]) {
      inTheBox();
      comes(what); pause(400);
      goesIn();
      press("j"); press("j"); pause(1200);
      write(answer); press("Enter");
      expect(decided(), answer).toEqual([expect.objectContaining({ answers: [expect.objectContaining({ other_text: answer })] })]);
      expect(sent()).toEqual([]);
      cleanup();
      messages.length = 0;
    }
  });
  it("are the answer's after its number, whatever was ticked before and with Enter after the number or not", () => {
    if (what === "plan") return;
    for (const to of [["1", "3", "Enter"], ["1", "3"], ["j", " ", "3"], [" ", "3", "Enter"]]) {
      const c = inTheBox();
      events({ type: "question_asked", interaction_id: "m1", tool_use_id: null, unsupported_reason: null, questions: [{ question: "Which days?", header: "Days",
        multi_select: true, options: [{ label: "Monday", description: "", preview: null }, { label: "Friday", description: "", preview: null }] }] });
      pause(400);
      goesIn();
      for (const key of to) press(key);
      write("by size");
      expect(dock(c).querySelector("textarea")!.value, to.join("+")).toBe("by size");
      expect(box(c)!.value).toBe("");
      expect(dock(c).querySelectorAll('.question-option[aria-pressed="true"]').length, to.join("+")).toBe(2);
      expect(decided()).toEqual([]);
      cleanup();
      messages.length = 0;
    }
  });
  it("lose no digit where the row is ticked already and empty, and none is added to a kept answer", () => {
    if (what === "plan") return;
    const c = inTheBox();
    events({ type: "question_asked", interaction_id: "m2", tool_use_id: null, unsupported_reason: null, questions: [{ question: "How big?", header: "Size",
      multi_select: true, options: [{ label: "Small", description: "", preview: null }, { label: "Large", description: "", preview: null }] }] });
    pause(400);
    goesIn();
    const field = () => dock(c).querySelector("textarea")!.value;
    press("j"); press("j"); press(" "); pause(1200);
    write("30 MB");
    expect(field()).toBe("30 MB");
    press("Escape"); pause(300);
    press("3"); write(", or less");
    expect(field()).toBe("30 MB, or less");
    press("Escape"); pause(1200);
    press("1", {}, 300); press("3", {}, 300); press("3", {}, 300); write("!");
    expect(field()).toBe("30 MB, or less!");
    expect(box(c)!.value).toBe("");
  });
  it("stay with their own question, and with the kept answer the person came back to", () => {
    if (what === "plan") return;
    const ask = (id: string, multi: boolean, count: number) => {
      events({ type: "question_asked", interaction_id: id, tool_use_id: null, unsupported_reason: null, questions: Array.from({ length: count }, (_, i) => ({
        question: `Which one? ${i}`, header: `Q${i}`, multi_select: multi, options: [{ label: "A", description: "", preview: null }, { label: "B", description: "", preview: null }] })) });
      pause(400);
      goesIn();
    };
    const field = (c: HTMLElement) => dock(c).querySelector("textarea")!.value;
    let c = inTheBox();
    ask("p1", false, 2);
    press("3"); write("red"); press("Escape"); press("l"); press("3"); write("blue");
    expect(field(c)).toBe("blue");
    press("Escape"); pause(1200); press("h"); pause(1200); press("3");
    expect(field(c)).toBe("red");
    cleanup();
    c = inTheBox();
    ask("p2", false, 1);
    press("3"); write("red"); press("Escape"); press("1"); pause(300); press("3"); write("blue");
    expect(field(c)).toBe("redblue");
    cleanup();
    c = inTheBox();
    ask("p3", true, 1);
    press("ArrowDown"); press("ArrowDown"); press("k"); press(" "); press("3"); write("blue");
    expect(field(c)).toBe("blue");
    expect(dock(c).querySelectorAll('.question-option[aria-pressed="true"]').length).toBe(2);
    expect(sent()).toEqual([]);
  });
  it("are sent by the first Enter after a click back into their field", () => {
    if (what === "plan") return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press("3"); write("red"); press("Escape"); pause(300); press("3");
    const field = dock(c).querySelector("textarea")!;
    fireEvent.pointerDown(field); fireEvent.mouseDown(field); act(() => field.focus());
    press("Enter");
    expect(decided()).toHaveLength(1);
  });
  it("are sent by the first Enter when they were pasted", () => {
    if (what === "plan") return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press("3");
    fireEvent.change(dock(c).querySelector("textarea")!, { target: { value: "by size" } });
    press("Enter");
    expect(decided()).toEqual([expect.objectContaining({ answers: [expect.objectContaining({ other_text: "by size" })] })]);
  });
  it("are the answer's after its number pressed again, or after a space that picked a row", () => {
    if (what === "plan") return;
    for (const to of [["3", "Escape", "3"], [" ", "3"]]) {
      inTheBox();
      comes(what); pause(400);
      goesIn();
      for (const key of to) press(key);
      write("by size"); press("Enter");
      expect(sent(), to.join("+")).toEqual([]);
      expect(decided()).toEqual([expect.objectContaining({ answers: [expect.objectContaining({ option_indexes: [], other_text: "by size" })] })]);
      cleanup();
      messages.length = 0;
    }
  });
  it("find a kept answer's field open again after its number, and a held number writes nothing", () => {
    if (what === "plan") return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press("3"); write("red"); press("Escape"); pause(300); press("1"); pause(300);
    press("3"); press("Enter");
    expect(decided()).toEqual([]);
    write(" blue");
    expect(dock(c).querySelector("textarea")!.value).toBe("red blue");
    press("Escape"); pause(300);
    press("3", {}, 0);
    for (let i = 0; i < 4; i++) press("3", { repeat: true }, 30);
    write("!");
    expect(dock(c).querySelector("textarea")!.value).toBe("red blue!");
    press("Enter");
    expect(decided()).toHaveLength(1);
  });
  it("are a sentence after a longer number, and the answer after a number corrected", () => {
    if (what === "plan") return;
    for (const words of ["13 more tests", "93 more tests", "23rd street"]) {
      inTheBox();
      comes(what); pause(400);
      goesIn();
      write(words); press("Enter");
      expect(sent()).toEqual([words]);
      expect(decided()).toEqual([]);
      cleanup();
      messages.length = 0;
    }
    inTheBox();
    comes(what); pause(400);
    goesIn();
    press("1", {}, 300); press("3"); write("blue"); press("Enter");
    expect(sent()).toEqual([]);
    expect(decided()).toEqual([expect.objectContaining({ answers: [expect.objectContaining({ option_indexes: [], other_text: "blue" })] })]);
  });
  it("leave the field shut for a number in the middle of a sentence", () => {
    if (what === "plan") return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    write("jk 3");
    expect(document.activeElement).toBe(dock(c));
    write(" of them");
    expect(box(c)!.value).toBe("jk 3 of them");
    expect(dock(c).querySelector("textarea")?.value ?? "").toBe("");
  });
  it("go there whole after a slip taken back", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press("2"); press("1"); press("Backspace"); write(" more tests"); press("Enter");
    expect(box(c)!.value).toBe("");
    expect(sent()).toEqual(["2 more tests"]);
    expect(decided()).toEqual([]);
  });
  it("go there whole with a digit before an `i`", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press("1", {}, what === "plan" ? 300 : 90); write("inch");
    expect(box(c)!.value).toBe("1inch");
  });
  it("answer nothing whatever known keys they begin with, from any row but the answer's own", () => {
    const known = [..."hjkl123 "];
    const starts = [...known, ...known.flatMap((a) => known.map((b) => a + b)), "kk ", "jj ", "ljj ", "3 3", "33 ", "jkj", "2j ", "k 3"];
    for (const row of [0, 1, 3]) {
      const c = inTheBox();
      comes(what); pause(400);
      goesIn();
      for (let i = 0; i < row; i++) press("j", {}, 10);
      pause(1200);
      for (const start of starts) {
        write(start + "x");
        const field = dock(c).querySelector("textarea");
        const byNumber = what === "question" ? /^ ?(?:[hjkl12]*[hjkl])?3/.exec(start) : null;
        // Two j or k and at once a letter: the person walked to the answer's row and types there. Its number opens it.
        if (byNumber !== null || (/^[hl]*[jk]{2,}$/.test(start) && field?.value)) {
          expect(field?.value, `${row}: "${start}"`).toBe(byNumber === null ? "x" : start.slice(byNumber[0].length) + "x");
          fireEvent.change(field!, { target: { value: "" } });
          press("Escape");
        } else {
          expect(box(c)!.value, `${row}: "${start}"`).toBe(start + "x");
          fireEvent.change(box(c)!, { target: { value: "" } });
        }
        dispatch({ kind: "nav_key", direction: "up" }); pause(400);
        press("i"); pause(1200);
        if (what === "question") {
          const rows = [...dock(c).querySelectorAll(".question-option")];
          for (let i = rows.findIndex((r) => r.getAttribute("data-focused") === "true"); i !== row; i = (i + 1) % rows.length) press("j", {}, 10);
          pause(1200);
        }
      }
      expect(decided()).toEqual([]);
      cleanup();
    }
  });
  it("and an Enter at a finished draft, however long after, sends it when it appears", () => {
    const c = inTheBox();
    write("all of it"); pause(5000);
    comes(what); pause(400);
    expect(document.activeElement).toBe(box(c));
    press("Enter");
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["all of it"]);
  });
  it("come after an `i` that is not one of them, as from BROWSE", () => {
    inTheBox();
    comes(what); pause(400);
    goesIn();
    press("i"); write("and use 2"); pause(650); press("Enter");
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["and use 2"]);
  });
  it("lose none when it appears at any place of the sentence", () => {
    const words = "hold 1 day, all 2 jk will";
    for (let at = 0; at <= words.length; at++) {
      const c = inTheBox();
      write(words.slice(0, at));
      comes(what);
      write(words.slice(at));
      pause(650);
      expect(box(c)!.value, `at ${at}`).toBe(words);
      press("Enter");
      expect(decided(), `at ${at}`).toEqual([]);
      expect(sent(), `at ${at}`).toEqual([words]);
      cleanup();
      messages.length = 0;
    }
  });
  it("join the draft where its caret was", () => {
    const c = inTheBox();
    write("one two");
    // `A` placed the caret at the end once; it is not asked again.
    dispatch({ kind: "nav_key", direction: "up" }); pause(400); press("A", { shiftKey: true }); pause(400);
    box(c)!.setSelectionRange(4, 4); fireEvent.mouseUp(box(c)!);
    comes(what); pause(400);
    goesIn();
    write("jump ");
    expect(box(c)!.value).toBe("one jump two");
  });
  it("undo what their first keys did in it", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    const before = dock(c).innerHTML;
    press("j"); press("l"); press("l"); press(" "); press("2");
    press("x");
    expect(box(c)!.value).toBe("jll 2x");
    // But for who has the keys.
    const inside = (html: string) => html.replace(/<div class="dock-keys"[^]*?<\/div>| data-active="[^"]*"|<div class="way-in">[^<]*<\/div>/g, "");
    expect(inside(dock(c).innerHTML)).toBe(inside(before));
    press("Escape"); press("i"); pause(1200); press("Enter");
    if (what === "plan") expect(decided()).toEqual([]);
    else expect(decided()).toEqual([expect.objectContaining({ type: "question_answer", answers: [expect.objectContaining({ option_indexes: [0] })] })]);
  });
  it("leave what was chosen before a pause as it was chosen", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    press(what === "question" ? "2" : "j"); pause(1200);
    write("sorry");
    expect(box(c)!.value).toBe("sorry");
    if (what === "question") expect(c.querySelectorAll('.question-option[aria-pressed="true"]')).toHaveLength(1);
  });
  it("undo no click that came between them", () => {
    if (what === "plan") return;
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    pause(700);
    press("j");
    const option = c.querySelectorAll<HTMLElement>(".question-option")[1];
    expect(fireEvent.mouseDown(option), "a press moves no focus: the box below would go and the click miss").toBe(false);
    // The hand comes from elsewhere: a press where the mouse only rested would not count.
    for (const x of [300, 40]) act(() => { document.body.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: x, clientY: 40 })); });
    fireEvent(option, new MouseEvent("pointerdown", { bubbles: true, clientX: 40, clientY: 40 }));
    fireEvent.click(option, { detail: 1, clientX: 40, clientY: 40 });
    press("x");
    expect(c.querySelectorAll('.question-option[aria-pressed="true"]')).toHaveLength(1);
    expect(box(c)!.value).toBe("x");
  });
  it("are not a key held down from before", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    for (let i = 0; i < 5; i++) fireEvent.keyDown(document.activeElement!, { key: "x", code: "KeyX", repeat: true });
    expect(inDock()).toBe(true);
    expect(box(c)!.value).toBe("");
  });
  it("stay where they are in its own text field", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    if (what === "question") { press("j"); pause(400); press("j"); pause(400); write("we will see"); }
    else { press("Enter"); pause(400); write("we will see"); }
    expect(box(c)!.value).toBe("");
    expect(dock(c).querySelector("textarea")!.value).toBe("we will see");
  });
  it("end in no field of it when the person left it for BROWSE", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    if (what === "question") { press("j"); pause(400); press("j"); pause(400); write("blue"); }
    else { press("Enter"); pause(400); write("blue"); }
    pause(400);
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    expect(mode(c)).toBe("browse");
    expect(inDock()).toBe(false);
    press("Enter", { ctrlKey: true }); press("Enter");
    expect(decided()).toEqual([]);
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    const field = dock(c).querySelector("textarea")!;
    act(() => field.focus()); pause(50);
    expect(document.activeElement, "a click back into the field stays there").toBe(field);
    expect(boxShown(c)).toBe(false);
  });
  it("say the way back to it, which leads there again", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    expect(line(c)).not.toContain(" — ");
    write("we");
    expect(line(c)).toContain(what === "question" ? "Claude has a question — Esc, then i to answer" : "plan needs review — Esc, then i to review");
    pause(400);
    press("Escape");
    expect(boxShown(c)).toBe(true);
    press("i"); pause(400);
    expect(inDock()).toBe(true);
    expect(boxShown(c)).toBe(false);
    settles(what);
    expect(document.activeElement).toBe(box(c));
    expect(box(c)!.value).toBe("we");
  });
  it("keep the keys in the message box after a trip to BROWSE and back to it", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    write("we");
    dispatch({ kind: "nav_key", direction: "up" });
    expect(mode(c)).toBe("browse");
    fireEvent.focus(c.querySelector(".composer-browse-hint")!);
    expect(document.activeElement).toBe(box(c));
    write(" all 1 l"); pause(650); press("Enter");
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["we all 1 l"]);
  });
  it("send no draft at an arrival, which lands in BROWSE when the box had the keys", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    write("we"); pause(400);
    press("Escape"); pause(400);
    dispatch({ kind: "pane_focus", focused: false }); pause(400);
    dispatch({ kind: "pane_focus", focused: true });
    dispatch({ kind: "focus_permission", tab: 1 });
    expect(mode(c)).toBe("browse");
    press("Enter", {}, 0);
    expect(sent()).toEqual([]);
    expect(decided()).toEqual([]);
  });
  it("and card mode entered from it goes back to it", () => {
    const c = inTheBox();
    cardComes(); comes(what); pause(400);
    goesIn();
    press("n", { altKey: true, code: "KeyN" }); pause(400);
    expect(inDock()).toBe(false);
    press("Escape"); pause(400);
    expect(inDock()).toBe(true);
    expect(boxShown(c)).toBe(false);
  });
  it("take the keys back on a click in it, and a click on the message box gives them there", () => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    write("we"); pause(400);
    fireEvent.blur(box(c)!, { relatedTarget: dock(c) });
    expect(mode(c)).toBe("input");
    act(() => dock(c).focus());
    expect(inDock()).toBe(true);
    expect(boxShown(c)).toBe(false);
  });
});

it("a second Enter right after the one that led to the question answers nothing", () => {
  const c = inTheBox();
  comes("question"); pause(400);
  dispatch({ kind: "nav_key", direction: "up" }); pause(400);
  press("G"); pause(400);
  press("Enter");
  expect(inDock()).toBe(true);
  press("Enter");
  expect(decided()).toEqual([]);
  pause(400); press("Enter");
  expect(decided()).toHaveLength(1);
  expect(c.querySelector(".question-dock")).not.toBeNull();
});

/** A band wide enough for its message. */
function wideBand(run: (measured: () => void) => void) {
  const seen: { callback: ResizeObserverCallback; el: Element }[] = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(private callback: ResizeObserverCallback) {}
    observe(el: Element) { seen.push({ callback: this.callback, el }); }
    unobserve() {}
    disconnect() {}
  });
  run(() => act(() => seen.forEach(({ callback, el }) => {
    const width = el.classList.contains("status-band") ? 900 : 7.2;
    if (el.closest(".status-band")) callback([{ target: el, contentRect: { width } } as unknown as ResizeObserverEntry], {} as ResizeObserver);
  })));
  vi.unstubAllGlobals();
}

it.each<What>(["question", "plan"])("the band's way to type leads to the message box, and is gone once a %s has the keys", (what) => {
  wideBand((measured) => {
    const c = inTheBox();
    measured();
    comes(what); pause(400);
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    press("G"); pause(400); press("j"); pause(400); press("j");
    expect(bandSays(c)).toBe("Ctrl+j to type");
    press("i");
    pause(400);
    press("i"); pause(100);
    expect(inDock()).toBe(true);
    expect(bandSays(c)).not.toContain("to type");
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    dispatch({ kind: "nav_key", direction: "down" });
    expect(document.activeElement).toBe(box(c));
    expect(boxShown(c)).toBe(true);
    write("we");
    expect(box(c)!.value).toBe("we");
  });
});

it("a refused approval does not pull the keys out of the box the person went back to", () => {
  const c = inTheBox();
  comes("plan"); pause(400);
  goesIn();
  press("l"); pause(1200); press("Enter");
  const id = decided()[0].request_id;
  write("all");
  dispatch({ kind: "command_result", requestId: id, ok: false, error: "a call still runs" });
  pause(50);
  expect(document.activeElement).toBe(box(c));
  write(" of it");
  expect(box(c)!.value).toBe("all of it");
  expect(c.querySelector(".plan-footer")?.textContent).toContain("a call still runs");
});

it("a typed answer stays in the question it was begun in, and one walked to begins there", () => {
  const c = inTheBox();
  events({ type: "question_asked", interaction_id: "x1", tool_use_id: null, unsupported_reason: null, questions: ["Sort?", "Group?"].map((question) => ({
    question, header: question, multi_select: false, options: [{ label: "By name", description: "", preview: null }, { label: "By price", description: "", preview: null }] })) });
  pause(400);
  goesIn();
  press("3"); pause(1200);
  write("later");
  const field = () => dock(c).querySelector("textarea")!;
  expect(dock(c).textContent).toContain("Sort?");
  expect(field().value).toBe("later");
  press("Escape"); pause(1200);
  for (const key of "ljj") press(key, {}, 300);
  write("blue");
  expect(dock(c).textContent).toContain("Group?");
  expect(field().value).toBe("blue");
  expect(box(c)!.value).toBe("");
});

describe("what the box and the band say about its keys", () => {
  const keyLine = (c: HTMLElement) => c.querySelector<HTMLElement>(".dock-keys")!;
  const wayIn = (c: HTMLElement) => c.querySelector(".dock-hint .way-in")?.textContent;
  it.each([["question", "answer"], ["plan", "review"]] as const)("the %s's key line shows only while its box has the keys, and else the way there", (what, verb) => {
    const c = inTheBox();
    write("some words"); comes(what); pause(50);
    expect(inDock()).toBe(false);
    expect(keyLine(c).style.visibility).toBe("hidden");
    expect(wayIn(c)).toBe(`Esc, then i to ${verb} by key`);
    goesIn();
    expect(keyLine(c).style.visibility).toBe("");
    expect(wayIn(c)).toBeUndefined();
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    expect(keyLine(c).style.visibility).toBe("hidden");
    expect(wayIn(c)).toBe(`i to ${verb} by key`);
  });
  it("a refused click changes nothing for the Enter after the number that opened the field again", () => {
    const c = inTheBox();
    comes("question"); pause(1200);
    press("3"); write("red"); press("Escape"); press("1"); pause(1200); press("3"); pause(1200);
    const option = dock(c).querySelector<HTMLElement>("[data-answer]")!;
    for (const type of ["pointerdown", "mousedown", "pointerup", "click"]) {
      fireEvent(option, Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, detail: 1 }), { pointerType: "mouse" }));
    }
    press("Enter");
    expect(decided()).toEqual([]);
  });
  it("a refused press on the notes changes nothing for that Enter either, one that counts does", () => {
    for (const moves of [false, true]) {
      const c = inTheBox();
      events({ type: "question_asked", interaction_id: "x1", tool_use_id: null, unsupported_reason: null, questions: [{ question: "Which?", header: "Sort", multi_select: false,
        options: [{ label: "By name", description: "", preview: "one" }, { label: "By price", description: "", preview: "two" }] }] });
      goesIn();
      press("n"); write("why"); press("Escape"); pause(1200);
      press("3"); write("red"); press("Escape"); press("1"); pause(1200); press("3"); pause(1200);
      const notes = dock(c).querySelector<HTMLTextAreaElement>('[aria-label="Notes"]')!;
      expect(document.activeElement?.getAttribute("aria-label")).toBe("Type something");
      const tell = (type: string, x: number) => fireEvent(notes, Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, detail: 1, clientX: x }), { pointerType: "mouse" }));
      if (moves) { tell("pointermove", 90); tell("pointermove", 9); }
      tell("pointerdown", 9);
      if (tell("mousedown", 9)) act(() => notes.focus());
      expect(document.activeElement === notes).toBe(moves);
      press("Enter");
      if (!moves) expect(decided()).toEqual([]);
      cleanup(); messages.length = 0;
    }
  });
  it("the way to a box is not said where its keys would go elsewhere: another pane, card mode", () => {
    const c = inTheBox();
    write("some words"); comes("question"); pause(50);
    expect(wayIn(c)).toBe("Esc, then i to answer by key");
    dispatch({ kind: "pane_focus", focused: false });
    expect(wayIn(c)).toBeUndefined();
    expect(line(c)).not.toContain("then i");
    dispatch({ kind: "pane_focus", focused: true });
    expect(wayIn(c)).toBe("Esc, then i to answer by key");
    events({ type: "permission_requested", permission_id: "p1", tool_use_id: null, tool_name: "Bash", input: { command: "ls" } }); pause(1200);
    press("n", { altKey: true }); pause(400);
    expect(wayIn(c)).toBeUndefined();
  });
  it.each(["question", "plan"] as const)("a click on the %s's box counts though a key of the message box was never told let go", (what) => {
    const c = inTheBox();
    write("some words");
    fireEvent.keyDown(box(c)!, { key: "n", code: "KeyN" });
    comes(what); pause(1000);
    const answer = dock(c).querySelector<HTMLElement>("[data-answer]")!;
    const tell = (type: string, x: number, detail = 0) => fireEvent(answer, Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: 9, detail }), { pointerType: "mouse" }));
    tell("pointermove", 90); pause(50); tell("pointermove", 9);
    tell("pointerdown", 9, 1); tell("mousedown", 9, 1); tell("pointerup", 9, 1); tell("click", 9, 1);
    if (what === "question") expect(answer.getAttribute("aria-pressed") === "true" || decided().length === 1).toBe(true);
    else expect(decided().length === 1 || c.querySelector(".plan-feedback") !== null).toBe(true);
  });
  it("Alt+n in the question's box names no key that would answer it", () => wideBand((measured) => {
    const c = inTheBox();
    measured();
    write("w"); comes("question"); goesIn();
    press("n", { altKey: true });
    expect(bandSays(c)).toContain("no card");
    expect(bandSays(c)).not.toContain("Enter");
    expect(decided()).toEqual([]);
  }));
  it("an Enter that comes with the way in answers nothing and says so", () => wideBand((measured) => {
    const c = inTheBox();
    measured();
    write("w"); comes("question");
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    press("i"); press("Enter");
    expect(decided()).toEqual([]);
    expect(bandSays(c)).toContain("press Enter again");
    pause(400); press("Enter");
    expect(decided()).toHaveLength(1);
  }));
  it("an i too soon after a j says that the next one goes to the question", () => wideBand((measured) => {
    const c = inTheBox();
    measured();
    write("w"); comes("question");
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    press("j"); press("i");
    expect(inDock()).toBe(false);
    expect(bandSays(c)).toContain("press it again to answer");
    pause(400); press("i"); pause(100);
    expect(inDock()).toBe(true);
    expect(bandSays(c)).not.toContain("press it again");
  }));
  it("a note just written stays when Esc and i follow at once", () => {
    const c = inTheBox();
    events({ type: "question_asked", interaction_id: "n1", tool_use_id: null, unsupported_reason: null, questions: [{ question: "Which look?", header: "Look",
      multi_select: false, options: [{ label: "Wide", description: "", preview: "W" }, { label: "Narrow", description: "", preview: "N" }] }] });
    goesIn();
    press("n"); write("OK"); press("Escape"); press("i");
    expect(inDock()).toBe(false);
    expect(box(c)!.value).toBe("");
    pause(1200); goesIn();
    expect(dock(c).textContent + [...dock(c).querySelectorAll("textarea")].map((f) => f.value).join()).toContain("OK");
    expect(decided()).toEqual([]);
  });
});

describe("a box that took the keys by itself", () => {
  const asks = (multi: boolean) => events({ type: "question_asked", interaction_id: "x1", tool_use_id: null, unsupported_reason: null,
    questions: [{ question: "How shall the report be sorted?", header: "Sort", multi_select: multi,
      options: ["By name", "By price", "By date"].map((label) => ({ label, description: "", preview: null })) }] });
  const boxes: [string, () => void][] = [["question", () => asks(false)], ["question with several answers", () => asks(true)], ["plan", () => comes("plan")]];
  const marked = (c: HTMLElement) => dock(c).querySelector('[data-focused="true"]')?.textContent;

  it.each(boxes)("takes no letter for a move, however long before the Enter: %s", (_, appears) => {
    for (const words of ["k", "kk", "j", "jj", "h", "l", "ll", "hl", "gg", "G", "n"]) {
      for (const [before, between] of words.length > 1 ? [[1500, 1000]] : [[400, 200], [1500, 1000]]) {
        const c = inTheBox();
        pause(3000);
        appears(); pause(before);
        expect(inDock()).toBe(true);
        const at = marked(c);
        write(words);
        expect(marked(c)).toBe(at);
        expect([words, box(c)!.value]).toEqual([words, words]);
        expect(document.activeElement).toBe(box(c));
        pause(between);
        press("Enter");
        expect([words, before, decided()]).toEqual([words, before, []]);
        expect(sent()).toEqual([words]);
        cleanup(); messages = [];
      }
    }
  });
  it("is moved in and answered by arrows, Tab, digits and Enter", () => {
    let c = inTheBox();
    asks(false); pause(400);
    press("ArrowDown"); pause(400); press("Enter");
    expect(decided()).toMatchObject([{ type: "question_answer", answers: [{ option_indexes: [1] }] }]);
    cleanup(); messages = [];
    c = inTheBox();
    asks(false); pause(400);
    press("3"); pause(400); press("Enter");
    expect(decided()).toMatchObject([{ type: "question_answer", answers: [{ option_indexes: [2] }] }]);
    for (const key of ["Tab", "ArrowRight"]) {
      cleanup(); messages = [];
      c = inTheBox();
      comes("plan"); pause(400);
      press(key); pause(400);
      expect(marked(c)).toContain("Manual");
      press("Enter");
      expect(decided()).toMatchObject([{ type: "plan_resolve", choice: "approve_manual" }]);
    }
  });
  it.each<What>(["question", "plan"])("has its letters once the person went there: %s", (what) => {
    const c = inTheBox();
    comes(what); pause(400);
    goesIn();
    const at = marked(c);
    press(what === "plan" ? "l" : "j");
    expect(marked(c)).not.toBe(at);
    expect(box(c)!.value).toBe("");
  });
  it.each(boxes)("still takes none after card mode was left for it: %s", (_, appears) => {
    for (const words of ["l", "k", "j"]) {
      inTheBox();
      cardComes(); appears(); pause(1000);
      press("n", { altKey: true }); pause(400);
      press("Escape"); pause(400);
      expect(inDock()).toBe(true);
      write(words); pause(400); press("Enter");
      expect([words, decided()]).toEqual([words, []]);
      expect(sent()).toEqual([words]);
      cleanup(); messages = [];
    }
  });
  it("takes back what the digits before the letters did", () => {
    const ticked = (c: HTMLElement) => dock(c).querySelectorAll('.question-option[aria-pressed="true"]').length;
    for (const [keys, words] of [[["2", "Backspace", "k", "e"], "ke"], [["2", "", "i", "n"], "2in"], [["1", "k"], "1k"], [["1", " ", "k"], "1 k"]] as [string[], string][]) {
      const c = inTheBox();
      asks(true); pause(400);
      for (const key of keys) { if (key === "") pause(300); else press(key); }
      expect(box(c)!.value).toBe(words);
      expect([words, ticked(c)]).toEqual([words, 0]);
      cleanup();
    }
  });
  it("names only the keys it takes", () => {
    for (const what of ["question", "plan"] as const) {
      const c = inTheBox();
      comes(what); pause(400);
      const keys = () => dock(c).querySelector(".dock-keys")!.textContent!;
      expect(keys()).not.toMatch(/\b[hjk]\/|gg/);
      expect(keys()).toContain("↑/↓");
      goesIn();
      expect(keys()).toContain("j/k");
      cleanup();
    }
  });
});

/** A word written with an input method and sent: WebKitGTK tells the keys the method takes as keyCode 229, and their
 *  release not at all or under the real key's name; the Enter it lets through is told the same way. */
function composeAndSend(c: HTMLElement, { release = false, how = "space" }: { release?: boolean; how?: "space" | "digit" | "Esc" } = {}) {
  const field = box(c)!;
  const taken = (code: string, more: Record<string, unknown> = {}) => {
    fireEvent.keyDown(field, { key: "Unidentified", code: "Unidentified", keyCode: 229, ...more });
    if (release) fireEvent.keyUp(field, { key: code, code });
    pause(90);
  };
  fireEvent.keyDown(field, { key: "Unidentified", code: "KeyN", keyCode: 229 });
  fireEvent.compositionStart(field);
  for (const code of ["KeyI", "KeyH", "KeyA", "KeyO"]) taken(code, { isComposing: true });
  taken(how === "space" ? "Space" : how === "digit" ? "Digit2" : "Escape", { isComposing: true });
  if (how !== "Esc") fireEvent.change(field, { target: { value: "你好" } });
  fireEvent.compositionEnd(field);
  pause(400);
  if (how === "Esc") return;
  fireEvent.keyDown(field, { key: "Enter", code: "Enter", keyCode: 229 });
  if (sent().length === 0) press("Enter");
  if (box(c)!.value !== "") fireEvent.change(field, { target: { value: "" } });
}
describe.each<What>(["question", "plan"])("a %s after a word written with an input method", (what) => {
  const ways = [{ release: false }, { release: true }, { how: "digit" }, { how: "Esc" }] as const;
  it.each(ways)("is answered by its keys: %j", (way) => {
    const c = inTheBox();
    composeAndSend(c, way);
    pause(3000); comes(what); pause(1400);
    expect(inDock()).toBe(true);
    press(what === "plan" ? "ArrowRight" : "2"); pause(700); press("Enter");
    expect(decided()).toMatchObject([what === "plan" ? { type: "plan_resolve", choice: "approve_manual" } : { type: "question_answer", answers: [{ option_indexes: [1] }] }]);
  });
  it.each(ways)("and by a click, though the one before it was left: %j", (way) => {
    const c = inTheBox();
    composeAndSend(c, way);
    pause(3000); comes(what); pause(500); settles(what); pause(500); comes(what, "x2"); pause(1400);
    const answer = dock(c).querySelectorAll<HTMLElement>("[data-answer], [data-choice]")[1]!;
    const tell = (type: string, x: number, detail = 0) => fireEvent(answer, Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: 9, detail }), { pointerType: "mouse" }));
    tell("pointermove", 90); pause(50); tell("pointermove", 9);
    tell("pointerdown", 9, 1); tell("mousedown", 9, 1); tell("pointerup", 9, 1); tell("click", 9, 1);
    if (what === "question") expect(answer.getAttribute("aria-pressed") === "true" || decided().length === 1).toBe(true);
    else expect(decided()).toMatchObject([{ type: "plan_resolve", choice: "approve_manual" }]);
  });
  it.each(["a key let through inside the word", "an Enter taken after it"])("is answered though the release was never told of %s", (which) => {
    const c = inTheBox();
    const field = box(c)!;
    if (which.startsWith("a key")) {
      fireEvent.compositionStart(field);
      fireEvent.keyDown(field, { key: "Shift", code: "ShiftLeft", keyCode: 16 });
      fireEvent.compositionEnd(field);
    } else {
      fireEvent.compositionStart(field); fireEvent.compositionEnd(field);
      fireEvent.keyDown(field, { key: "Enter", code: "Enter", keyCode: 229 });
    }
    messages = [];
    pause(3000); comes(what); pause(1400);
    press(what === "plan" ? "ArrowRight" : "2"); pause(700); press("Enter");
    expect(decided()).toHaveLength(1);
  });
  it("takes nothing while a key pressed before it came is still down", () => {
    const c = inTheBox();
    pause(3000);
    fireEvent.keyDown(box(c)!, { key: "Shift", code: "ShiftLeft", keyCode: 16 });
    comes(what); pause(1400);
    press("Enter"); pause(700);
    expect(decided()).toEqual([]);
    fireEvent.keyUp(document.activeElement!, { key: "Shift", code: "ShiftLeft", keyCode: 16 });
    press(what === "plan" ? "ArrowRight" : "2"); pause(700); press("Enter");
    expect(decided()).toHaveLength(1);
  });
});
describe.each<What>(["question", "plan"])("a click on a %s that hits no button", (what) => {
  const click = (el: Element, detail = 1) => {
    fireEvent.pointerDown(el);
    if (fireEvent.mouseDown(el)) act(() => el.closest<HTMLElement>(".question-dock, .plan-dock")?.focus());
    fireEvent.pointerUp(el); fireEvent.mouseUp(el); fireEvent.click(el, { detail });
  };
  it.each(["l", "ll", "hl", "k", "kk", "j", "i", "hello", "xe hello"])("gives it the keys and no letter: %s", (words) => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    expect(inDock()).toBe(false);
    click(dock(c)); pause(900);
    expect(inDock()).toBe(true);
    write(words); pause(700); press("Enter"); pause(300);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual([`so ${words}`]);
  });
  it("nor does a key picked with the mouse in the which-key box", () => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    dispatch({ kind: "nav_key", direction: "up" }); pause(700); press("z"); pause(1500);
    const row = [...c.querySelectorAll<HTMLElement>(".which-key-box .wk-entry")].find((e) => e.querySelector(".wk-key")!.textContent === "a")!;
    click(row); pause(900);
    expect(inDock()).toBe(true);
    write("ll"); pause(700); press("Enter"); pause(300);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["so ll"]);
  });
  if (what === "question") it("begins no answer of one's own either, though the mark was left on that row", () => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    click(dock(c)); pause(900);
    press("ArrowDown"); press("ArrowDown"); pause(700);
    dispatch({ kind: "nav_key", direction: "up" }); pause(700);
    fireEvent.focus(c.querySelector(".composer-browse-hint")!); pause(700);
    expect(document.activeElement).toBe(box(c));
    click(dock(c)); pause(900);
    expect(inDock()).toBe(true);
    write("l"); pause(700); press("Enter"); pause(300);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["so l"]);
  });
  if (what === "question") it("lets an answer begin on that row once the arrows led there", () => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    click(dock(c)); pause(900);
    press("ArrowDown"); press("ArrowDown"); pause(700);
    write("later"); pause(700); press("Enter"); pause(300);
    expect(decided()).toMatchObject([{ answers: [{ option_indexes: [], other_text: "later" }] }]);
  });
  it("answers nothing by l and Enter, twice, over an empty box a message has just left", () => {
    const c = inTheBox();
    write("go on"); press("Enter"); pause(400);
    messages = [];
    comes(what); pause(1400);
    expect(box(c)!.value).toBe("");
    expect(inDock()).toBe(false);
    click(dock(c)); pause(900);
    press("l"); press("Enter"); press("l"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["l", "l"]);
  });
  it.each(["another pane and back", "nothing"])("ends the letters an entry by key turned on, with %s between", (between) => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    dispatch({ kind: "nav_key", direction: "up" }); pause(700); press("i"); pause(700);
    expect(inDock()).toBe(true);
    if (between !== "nothing") { dispatch({ kind: "pane_focus", focused: false }); pause(3000); dispatch({ kind: "pane_focus", focused: true }); }
    click(dock(c)); pause(900);
    write("ll"); pause(700); press("Enter"); pause(300);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["so ll"]);
  });
  it("leaves the letters to who then goes in by key", () => {
    const c = inTheBox();
    write("so "); comes(what); pause(1400);
    click(dock(c)); pause(900);
    dispatch({ kind: "nav_key", direction: "up" }); pause(700);
    expect(mode(c)).toBe("browse");
    press("i"); pause(700);
    expect(inDock()).toBe(true);
    press(what === "plan" ? "l" : "j"); pause(700); press("Enter");
    expect(decided()).toHaveLength(1);
    expect(decided()[0]).toMatchObject(what === "plan" ? { choice: "approve_manual" } : { answers: [{ option_indexes: [1] }] });
  });
});
describe.each<What>(["question", "plan"])("a %s after a key the page made", (what) => {
  it("is answered though Ctrl+[ was Esc before", () => {
    const c = inTheBox();
    fireEvent.keyDown(box(c)!, { key: "Control", code: "ControlLeft" });
    fireEvent.keyDown(box(c)!, { key: "[", code: "BracketLeft", ctrlKey: true });
    fireEvent.keyUp(document.activeElement!, { key: "[", code: "BracketLeft", ctrlKey: true });
    fireEvent.keyUp(document.activeElement!, { key: "Control", code: "ControlLeft" });
    pause(700);
    expect(mode(c)).toBe("browse");
    press("i"); pause(3000);
    comes(what); pause(1400);
    expect(inDock()).toBe(true);
    press(what === "plan" ? "ArrowRight" : "2"); pause(700); press("Enter");
    expect(decided()).toHaveLength(1);
  });
  it("is answered though a key was picked with the mouse in the which-key box", () => {
    const c = inTheBox();
    dispatch({ kind: "nav_key", direction: "up" }); pause(400);
    press("g"); pause(1500);
    const row = [...c.querySelectorAll<HTMLElement>(".which-key-box .wk-entry")][0]!;
    fireEvent.click(row); pause(700);
    press("i"); pause(3000);
    comes(what); pause(1400);
    expect(inDock()).toBe(true);
    press(what === "plan" ? "ArrowRight" : "2"); pause(700); press("Enter");
    expect(decided()).toHaveLength(1);
  });
  it("leaves the keys to an open history search that lost the focus for a moment", () => {
    const c = inTheBox();
    press("r", { ctrlKey: true }); pause(200);
    act(() => (document.activeElement as HTMLElement).blur());
    expect(c.querySelector(".history-search")).not.toBeNull();
    pause(3000); comes(what); pause(1400);
    expect(inDock()).toBe(false);
    press("Tab"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
  });
  it("and that follows another does not hand a tab's name to the message box", () => {
    const c = inTheBox();
    comes("question"); pause(1400);
    expect(inDock()).toBe(true);
    comes(what, "x2");
    const name = document.body.appendChild(document.createElement("input"));
    act(() => name.focus());
    settles("question"); pause(700);
    expect(document.activeElement).not.toBe(box(c));
    name.remove();
  });
  it("leaves the keys to a message of images alone, however long it was quiet", () => {
    const c = inTheBox();
    dispatch({ kind: "draft_attachments", tab: 1, generation: 0, imageInput: true,
      attachments: [{ attachmentId: "a".repeat(32), name: "shot.png", state: "ready", mediaType: "image/png", width: 4, height: 2, bytes: 120, thumbnail: "data:image/png;base64,AA==" }] });
    expect(c.querySelectorAll(".attachment-chip")).toHaveLength(1);
    pause(3000); comes(what); pause(1400);
    expect(inDock()).toBe(false);
    press("Enter"); pause(700);
    expect(decided()).toEqual([]);
    expect(messages.filter((m) => /send_message|queue_message/.test(String(m.type)))).toHaveLength(1);
  });
  it("leaves the keys to an open history search, however long it was quiet", () => {
    inTheBox();
    press("r", { ctrlKey: true }); pause(200);
    const search = document.activeElement as HTMLInputElement;
    expect(search.closest(".history-search")).not.toBeNull();
    fireEvent.change(search, { target: { value: "rep" } });
    pause(3000); comes(what); pause(1400);
    expect(document.activeElement).toBe(search);
    press("Tab"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
  });
});
it("a card after a word written with an input method is answered by its key", () => {
  const c = inTheBox();
  composeAndSend(c);
  pause(3000); cardComes(); pause(1400);
  press("n", { altKey: true }); pause(700); press("1"); pause(700);
  expect(decided()).toMatchObject([{ type: "permission_response", decision: "allow" }]);
});
describe("a card gone into by key", () => {
  const altN = () => { press("n", { altKey: true, code: "KeyN" }); pause(700); };
  it.each(["nah", "yeah", "say oh", "all well", " no", "?"])("gives a character it has no key for, and all that follows, to the message box: %j", (words) => {
    for (const text of ["", "half a "]) for (const from of ["the box", "BROWSE", "a question"]) {
      const c = inTheBox();
      write(text);
      if (from === "BROWSE") { press("Escape"); pause(1000); }
      if (from === "a question") comes("question");
      cardComes(); pause(1400);
      altN();
      expect(document.activeElement).not.toBe(box(c));
      write(words); pause(700);
      expect(document.activeElement, `${text} ${from}`).toBe(box(c));
      expect(box(c)!.value, `${text} ${from}`).toBe(text + words);
      press("Enter"); pause(700); press("Enter"); pause(700);
      expect(decided(), `${text} ${from}`).toEqual([]);
      expect(sent().map((m) => (m as string).trim()), `${text} ${from}`).toEqual([(text + words).trim()]);
      cleanup();
      messages.length = 0;
    }
  });
  it("answers nothing by them either while the draft is open in Neovim", () => {
    const c = inTheBox();
    dispatch({ kind: "scratch", tab: 1, editing: true });
    cardComes(); pause(1400);
    altN();
    write("nah"); pause(700); press("Enter"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
    expect(boxShown(c)).toBe(true);
  });
  it("does so from one of its buttons too, but not by Space, which would press it", () => {
    const c = inTheBox();
    cardComes(); pause(1400);
    altN();
    const button = c.querySelector<HTMLElement>(".permission-card button")!;
    expect(fireEvent.keyDown(button, { key: " ", code: "Space" })).toBe(false); pause(700);
    expect(c.querySelector(".permission-card-mode")).not.toBeNull();
    fireEvent.keyDown(button, { key: "n", code: "KeyN" }); pause(90);
    write("ah"); pause(700);
    expect(box(c)!.value).toBe("nah");
    press("Enter"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
    expect(sent()).toEqual(["nah"]);
  });
  it("types the letter that cancels an answer, and none with Super held", () => {
    const c = inTheBox();
    cardComes(); pause(1400);
    altN();
    press("n", { modifierSuper: true }); pause(700);
    expect(document.activeElement).not.toBe(box(c));
    write("1. do x"); pause(700);
    expect(decided()).toEqual([]);
    expect(box(c)!.value).toBe(". do x");
  });
  it("chooses by its own keys as before", () => {
    for (const [keys, decision] of [[["1"], "allow"], [["2"], "deny"], [["h", "Enter"], "allow"], [["l", "l", "Enter"], "deny"], [["ArrowRight", "$", "Enter"], "deny"]] as const) {
      const c = inTheBox();
      cardComes(); pause(1400);
      altN();
      for (const key of keys) { press(key); pause(700); }
      expect(decided(), keys.join(" ")).toMatchObject([{ type: "permission_response", decision }]);
      expect(box(c)?.value ?? "").toBe("");
      cleanup();
      messages.length = 0;
    }
  });
});
describe("a press in the conversation while something waits", () => {
  const click = (c: HTMLElement, at = ".message-list") => {
    const el = c.querySelector<HTMLElement>(at)!;
    fireEvent.pointerDown(el, { button: 0 });
    if (fireEvent.mouseDown(el, { button: 0 })) act(() => el.closest<HTMLElement>("[data-panel-mode]")!.focus());
    fireEvent.pointerUp(el, { button: 0 }); fireEvent.mouseUp(el, { button: 0 }); fireEvent.click(el, { detail: 1 });
  };
  it.each(["ok", "oh", "hello", "say oh", "test it", "all well", "it will", "do it", "fill"])("makes no letter lead to an answer, with one Enter or two: %s", (words) => {
    for (const what of ["question", "plan", "card"] as const) for (const gap of [90, 300]) for (const text of ["", "so "]) {
      const c = inTheBox();
      write(text);
      if (what === "card") cardComes(); else comes(what);
      pause(1400);
      if (what !== "card" && text === "") { dispatch({ kind: "nav_key", direction: "up" }); pause(700); }
      click(c); pause(400);
      for (const ch of words) press(ch, {}, gap);
      pause(700); press("Enter"); pause(700); press("Enter"); pause(700);
      expect(decided(), `${what} ${gap} ${text}`).toEqual([]);
      expect(c.querySelector(".permission-card-mode"), `${what} ${gap} ${text}`).toBeNull();
      expect(inDock(), `${what} ${gap} ${text}`).toBe(false);
      cleanup();
      messages.length = 0;
    }
  });
  it.each<[string, Record<string, unknown>?]>([["Backspace"], ["Dead"], ["PageDown"], ["ArrowDown"], ["c", { ctrlKey: true }]])("nor does a %s before or inside the sentence change that", (key, init) => {
    for (const what of ["question", "plan", "card"] as const) for (const words of [["all we", "ll"], ["", "all well"], ["", "roll"]]) for (const gap of [90, 300]) {
      const c = inTheBox();
      write("so ");
      if (what === "card") cardComes(); else comes(what);
      pause(1400);
      click(c); pause(400);
      for (const ch of words[0]) press(ch, {}, gap);
      press(key, init, gap);
      for (const ch of words[1]) press(ch, {}, gap);
      pause(700); press("Enter"); pause(700); press("Enter"); pause(700);
      expect(decided().filter((m) => m.type !== "interrupt"), `${what} ${words} ${gap}`).toEqual([]);
      expect(inDock() || c.querySelector(".permission-card-mode") !== null, `${what} ${words} ${gap}`).toBe(false);
      cleanup();
      messages.length = 0;
    }
  });
  it.each([".message-list", ".permission-card-tool"])("takes the card's letters away, on %s", (at) => {
    for (const words of ["l", "h", "ll"]) {
      const c = inTheBox();
      cardComes(); pause(500);
      press("n", { altKey: true, code: "KeyN" }); pause(400);
      expect(c.querySelector(".permission-card-mode")).not.toBeNull();
      click(c, at); pause(400);
      expect(c.querySelector(".permission-card-mode"), words).toBeNull();
      write(words); pause(700); press("Enter"); pause(700); press("Enter"); pause(700);
      expect(decided(), words).toEqual([]);
      cleanup();
      messages.length = 0;
    }
  });
  it.each<What>(["question", "plan"])("takes the card's letters away on a button of a waiting %s too, dragged off", (what) => {
    const c = inTheBox();
    write("so "); comes(what); cardComes(); pause(1400);
    press("n", { altKey: true, code: "KeyN" }); pause(700);
    expect(c.querySelector(".permission-card-mode")).not.toBeNull();
    const button = dock(c).querySelector<HTMLElement>("button")!;
    fireEvent.pointerDown(button, { button: 0 }); fireEvent.mouseDown(button, { button: 0 });
    fireEvent.pointerUp(c.querySelector(".message-list")!, { button: 0 }); pause(400);
    press("l"); pause(700); press("Enter"); pause(700);
    expect(decided()).toEqual([]);
  });
  it("keeps card mode on the card's own reason field", () => {
    const c = inTheBox();
    cardComes(); pause(1400);
    press("n", { altKey: true, code: "KeyN" }); pause(400);
    press("Tab"); pause(400);
    const field = document.activeElement as HTMLElement;
    expect(field.tagName).toBe("INPUT");
    fireEvent.pointerDown(field, { button: 0 }); pause(300);
    expect(c.querySelector(".permission-card-mode")).not.toBeNull();
  });
  it("the first digit after a HINT over a question the person was led to long ago counts", () => {
    const c = inTheBox();
    comes("question"); pause(1200);
    dispatch({ kind: "arrive" });
    act(() => dock(c).focus()); pause(5000);
    expect(inDock()).toBe(true);
    dispatch({ kind: "hint_collect", sessionId: 7 }); dispatch({ kind: "hint_show", sessionId: 7, labels: ["a"] }); pause(1500);
    dispatch({ kind: "hint_end", sessionId: 7 }); pause(100);
    act(() => dock(c).focus());
    expect(inDock()).toBe(true);
    press("2"); pause(500); press("Enter"); pause(500);
    expect(decided()).toMatchObject([{ answers: [{ option_indexes: [1] }] }]);
  });
  it.each<What>(["question", "plan"])("leaves the ways in by key, as the %s says them", (what) => {
    for (const way of ["Esc, i", "Ctrl+k, i", "Enter"]) {
      const c = inTheBox();
      write("so "); comes(what); pause(1400);
      dispatch({ kind: "nav_key", direction: "up" }); pause(700);
      expect(dock(c).querySelector(".way-in")!.textContent).toMatch(/^i to/);
      click(c); pause(700);
      expect(dock(c).querySelector(".way-in")!.textContent).toMatch(/^Esc, then i to/);
      expect(line(c)).toContain("— Esc, then i to");
      if (way === "Esc, i") press("Escape"); else if (way === "Ctrl+k, i") dispatch({ kind: "nav_key", direction: "up" });
      pause(700); press(way === "Enter" ? "Enter" : "i"); pause(700);
      expect(inDock(), way).toBe(true);
      press(what === "plan" ? "l" : "j"); pause(700); press("Enter");
      expect(decided(), way).toHaveLength(1);
      cleanup();
      messages.length = 0;
    }
  });
});
describe("a press into the message box while a card waits", () => {
  const into = (c: HTMLElement, at: string) => {
    const el = c.querySelector<HTMLElement>(at) ?? c.querySelector<HTMLElement>(".composer-browse-hint")!;
    fireEvent.pointerDown(el, { button: 0 });
    // Not prevented, the press gives the focus to what is under it, or to what holds the frame and can have it.
    if (fireEvent.mouseDown(el, { button: 0 })) act(() => (at === ".composer" ? el.closest<HTMLElement>("[data-panel-mode]")! : el).focus());
    fireEvent.pointerUp(el, { button: 0 }); fireEvent.mouseUp(el, { button: 0 }); fireEvent.click(el, { detail: 1 });
  };
  it.each([".composer textarea", ".composer"])("gives it the keys and puts the card out, on %s", (at) => {
    for (const from of ["the box", "BROWSE", "the card", "the card, a button marked"]) for (const text of ["", "half a "]) for (const words of ["1", "2", "nah"]) for (const wait of [100, 1000]) {
      const c = inTheBox();
      const what = `${from}, ${JSON.stringify(text)}, ${words}, ${wait}`;
      write(text);
      cardComes(); pause(1400);
      if (from === "BROWSE") { press("Escape"); pause(700); }
      if (from.startsWith("the card")) { press("n", { altKey: true, code: "KeyN" }); pause(700); }
      if (from.endsWith("marked")) { press("h"); pause(700); }
      into(c, at); pause(wait);
      expect(c.querySelector(".permission-card-mode"), what).toBeNull();
      expect(document.activeElement, what).toBe(box(c));
      write(words); pause(1000);
      expect(decided(), what).toEqual([]);
      expect(box(c)!.value, what).toBe(text + words);
      pause(3000); press("Enter"); pause(700); press("Enter"); pause(700);
      expect(decided(), what).toEqual([]);
      expect(sent(), what).toEqual([text + words]);
      // The way back is a key of its own.
      press("n", { altKey: true, code: "KeyN" }); pause(700); press("1"); pause(700);
      expect(decided(), what).toMatchObject([{ type: "permission_response", decision: "allow" }]);
      cleanup();
      messages.length = 0;
    }
  });
});
describe("a press on the message box's frame, beside its text", () => {
  it("is one on the open history search, whose match Enter takes", () => {
    const c = inTheBox();
    press("r", { ctrlKey: true }); pause(300);
    const line = c.querySelector<HTMLElement>(".history-search input")!;
    act(() => line.blur());
    expect(fireEvent.mouseDown(c.querySelector(".composer")!, { button: 0 })).toBe(false);
    expect(document.activeElement).toBe(line);
  });
  it.each(["the box", "BROWSE", "a question", "a plan", "a card"])("is one on the text, the keys having been with %s", (from) => {
    // Over an empty box a question or plan that takes the keys hides it.
    for (const text of from === "a question" || from === "a plan" ? ["half a "] : ["", "half a "]) {
      const c = inTheBox();
      write(text);
      if (from === "BROWSE") press("Escape");
      if (from === "a question" || from === "a plan") { comes(from === "a plan" ? "plan" : "question"); pause(1400); goesIn(); dispatch({ kind: "nav_key", direction: "up" }); }
      if (from === "a card") { cardComes(); pause(1400); press("n", { altKey: true, code: "KeyN" }); }
      pause(1000);
      messages.length = 0;
      const frame = c.querySelector<HTMLElement>(".composer")!;
      fireEvent.pointerDown(frame, { button: 0 });
      // Not prevented, the press gives the focus to what holds the frame and can have it.
      if (fireEvent.mouseDown(frame, { button: 0 })) act(() => frame.closest<HTMLElement>("[data-panel-mode]")!.focus());
      fireEvent.pointerUp(frame, { button: 0 }); fireEvent.mouseUp(frame, { button: 0 }); fireEvent.click(frame, { detail: 1 });
      pause(300);
      expect(document.activeElement, text).toBe(box(c));
      write("tell me all"); pause(1100); press("Enter"); pause(700);
      expect(decided(), text).toEqual([]);
      expect(sent(), text).toEqual([`${text}tell me all`]);
      cleanup();
      messages.length = 0;
    }
  });
});
