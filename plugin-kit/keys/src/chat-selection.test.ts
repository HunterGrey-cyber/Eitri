import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import { afterEach, expect, it } from "vitest";

/** The host's script in a chat page (`page_primary::chat_selection_script`), with the shell's limit put in. */
const script = readFileSync(new URL("../../../shell/src/chat_selection.js", import.meta.url), "utf8")
  .replace("<= MAX_BYTES", "<= 16");
const windows: JSDOM[] = [];
afterEach(() => { windows.splice(0).forEach((dom) => dom.window.close()); });

/** jsdom's own events are never trusted, so the script's listeners are called with ones that say they are. */
function chat() {
  const dom = new JSDOM('<input value="a name">', { runScripts: "outside-only" });
  windows.push(dom);
  const win = dom.window;
  const heard: Record<string, ((event: object) => void)[]> = {};
  const told: string[] = [];
  let selected = "";
  win.addEventListener = ((type: string, run: (event: object) => void) => { (heard[type] ??= []).push(run); }) as never;
  win.getSelection = (() => selected) as never;
  win.TextEncoder = TextEncoder;
  win.webkit = { messageHandlers: { eitriAgent: { postMessage: (text: string) => told.push(JSON.parse(text).text) } } };
  win.eval(script);
  const fire = (type: string, more: object = {}) =>
    (heard[type] ?? []).forEach((run) => run({ type, isTrusted: true, ...more }));
  return {
    told,
    fire,
    field: win.document.querySelector("input")!,
    select: (text: string) => { selected = text; },
    down: (key: string, code = key) => fire("keydown", { key, code }),
    up: (key: string, code = key) => fire("keyup", { key, code }),
  };
}

it("tells what the pointer selected, the same words again only when they are selected anew", () => {
  const { told, fire, select } = chat();
  select("words");
  fire("pointerup");
  fire("pointerup");
  expect(told).toEqual(["words"]);
  fire("selectstart");
  fire("pointerup");
  expect(told).toEqual(["words", "words"]);
});

it("tells what keys selected, whichever of them goes up first, in the page and in a field", () => {
  const { told, select, down, up, field } = chat();
  down("Shift", "ShiftLeft");
  down("ArrowLeft");
  select("a");
  up("Shift", "ShiftLeft");
  up("ArrowLeft");
  expect(told).toEqual(["a"]);
  field.focus();
  down("Control", "ControlLeft");
  down("a", "KeyA");
  field.select();
  up("a", "KeyA");
  up("Control", "ControlLeft");
  expect(told).toEqual(["a", "a name"]);
});

it("tells what Shift and an arrow selected before the arrow's next repeat drops it", () => {
  const { told, select, down, up } = chat();
  down("Shift", "ShiftLeft");
  down("ArrowLeft");
  select("abc");
  up("Shift", "ShiftLeft");
  select("");
  down("ArrowLeft");
  up("ArrowLeft");
  expect(told).toEqual(["abc"]);
});

it("tells nothing for a key that only came up here, though another is down", () => {
  const { told, select, down, up } = chat();
  down("j", "KeyJ");
  select("words");
  up("r", "KeyR");
  expect(told).toEqual([]);
  up("j", "KeyJ");
  expect(told).toEqual(["words"]);
});

it("tells nothing for a modifier alone, a key pressed elsewhere or a script's event", () => {
  const { told, select, down, up, fire } = chat();
  select("still selected");
  for (const key of ["Shift", "Control", "Alt", "AltGraph", "Meta", "Super", "Hyper", "CapsLock", "NumLock"]) {
    down(key);
    up(key);
  }
  up("r", "KeyR");
  fire("pointerup", { isTrusted: false });
  expect(told).toEqual([]);
});

it("tells what was selected by a key or button still down as the keys leave the page", () => {
  const { told, select, down, fire } = chat();
  down("Shift", "ShiftLeft");
  down("Home");
  select("NEW");
  fire("blur");
  expect(told).toEqual(["NEW"]);
  fire("pointerdown");
  select("dragged");
  fire("blur");
  expect(told).toEqual(["NEW", "dragged"]);
  select("found by a script");
  fire("blur");
  expect(told).toEqual(["NEW", "dragged"]);
});

it("tells nothing as the keys leave that a key or button still down did not select", () => {
  const { told, select, down, fire } = chat();
  select("the page's name");
  down("F8");
  fire("blur");
  expect(told).toEqual([]);
  select("");
  fire("pointerdown");
  fire("pointercancel");
  select("the page's name");
  fire("blur");
  expect(told).toEqual([]);
  // The same words dragged over anew are the person's.
  fire("pointerdown");
  fire("selectstart");
  fire("blur");
  expect(told).toEqual(["the page's name"]);
});

it("forgets a key that was let go in another view", () => {
  const { told, select, down, up, fire } = chat();
  down("j", "KeyJ");
  fire("blur");
  select("still selected");
  up("j", "KeyJ");
  down("Shift", "ShiftLeft");
  up("Shift", "ShiftLeft");
  expect(told).toEqual([]);
});

it("leaves out a text over the shell's limit, counted in bytes", () => {
  const { told, select, fire } = chat();
  select("é".repeat(9));
  fire("pointerup");
  fire("selectstart");
  select("é".repeat(8));
  fire("pointerup");
  expect(told).toEqual(["é".repeat(8)]);
});
