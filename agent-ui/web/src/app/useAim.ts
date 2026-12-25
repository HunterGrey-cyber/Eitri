import { useEffect, useRef, useState } from "react";
import { afterPaint } from "../afterPaint";
import { TYPING_GUARD_MS } from "../typingGuard";
import { Aim, type Press } from "./aim";
import { type ClickRefusal, refusedClickFlash } from "./flashes";

/** What waits for an answer (a card, a question's page, a plan), by a name that another asking of it does not have, and
 *  the buttons that answer it. */
const PROMPT = "[data-prompt]";
const ANSWERS = `${PROMPT} [data-answer]`;
/** What may lie over them, whole or in part. */
const FLOATING = ".keymap-overlay, .chooser, .review-overlay, .slash-picker, .trust-prompt, .tasks-overlay, .which-key-box, " +
  ".detail-popover, .slash-menu, .path-pick, .link-pick";

/** What the click rule asks of the page. */
export type AimPage = {
  root: () => HTMLElement | null;
  /** Something waits for an answer. */
  waits: boolean;
  /** The tab on screen: another one's prompts may have the same names. */
  tab: number | null;
  say: (flash: string) => void;
};

/** The one click rule (`./aim`) for everything that waits: which answers are drawn where, and what the pointer did. A
 *  press is judged for what was under the pointer as the button went down, and none on an answer is refused in silence. */
function clicksOn(page: () => AimPage) {
  const rects = (of: string) => Array.from(page().root()?.querySelectorAll(of) ?? [], (el) => el.getBoundingClientRect());
  const promptOf = (el: Element) => {
    const prompt = el.closest<HTMLElement>(PROMPT);
    return prompt && `${page().tab}:${prompt.dataset.prompt}`;
  };
  const nameOf = (b: HTMLElement) => `${promptOf(b)} ${b.dataset.answer}`;
  const aim = new Aim(() => {
    const { waits } = page();
    const root = page().root();
    // This runs after every commit, and the answers are looked for in the whole page.
    if (root === null || !waits) return [];
    const over = rects(FLOATING);
    const under = over.length > 0;
    const [list] = rects(".message-list");
    // The pinned prompt lies over the list's upper edge.
    const top = Math.max(list?.top ?? 0, ...rects(".prompt-header").map((r) => r.bottom));
    return Array.from(root.querySelectorAll<HTMLButtonElement>(ANSWERS)).filter((b) => !b.disabled).map((button) => {
      const at = button.getBoundingClientRect();
      const card = button.closest(".permission-card")?.getBoundingClientRect();
      const hidden = (list && card && (card.bottom < list.top || card.top > list.bottom)) ||
        over.some((o) => o.left < at.right && at.left < o.right && o.top < at.bottom && at.top < o.bottom);
      // An answer beyond the list's edge, of a card shown in part, is another once it comes over it, at the same place too.
      const shown = !list || !card || (at.bottom > top && at.top < list.bottom);
      return { name: nameOf(button), x: hidden ? NaN : at.left, y: at.top, under, shown };
    });
  });
  const now = () => performance.now();
  /** The press of the click that is told now; `null` for a click no press made (HINT, a screen reader). */
  let press: Press | null = null;
  let pressed = false;
  let again = false;
  /** The press goes to nothing: the pointer has not moved since what is under it came, or that has only just come. */
  let held = false;
  let asked = false;
  let kind = "";
  const look = () => {
    if (asked) return;
    asked = true;
    afterPaint(() => {
      asked = false;
      aim.look(now());
    });
  };
  const answerAt = (e: Event) => (e.target instanceof Element ? e.target.closest<HTMLElement>(ANSWERS) : null);
  /** Where the pointer is; a mouse, a finger and a pen are each in a place of its own. */
  const seen = (e: PointerEvent) => {
    if (e.pointerType !== kind) aim.leave();
    kind = e.pointerType;
    return { x: e.clientX, y: e.clientY };
  };
  const listeners = {
    pointermove: (e: PointerEvent) => aim.move(seen(e), now(), e.buttons !== 0 || undefined),
    pointerout: (e: PointerEvent) => { if (e.pointerType === "mouse" && e.relatedTarget === null) aim.leave(); },
    // A pane that is zoomed, or whose neighbour is closed, has another place under a mouse that rests. A finger that comes
    // down where it was last has not moved for that.
    resize: () => {
      if (kind === "mouse") aim.leave();
      look();
    },
    pointerdown: (e: PointerEvent) => {
      const button = answerAt(e);
      const prompt = e.target instanceof Element ? promptOf(e.target) : null;
      press = aim.press(seen(e), prompt, button && nameOf(button), now(), e.pointerType !== "mouse");
      pressed = true;
      // A prompt that came under a resting pointer is not gone to: no focus moves, into a text field of it neither.
      held = !press.moved && e.target !== document.activeElement;
      // A link, a file's path or a button there, and another button of the mouse, do their own all the same.
      if (held && button === null && e.button === 0 && !(e.target as Element).closest("a, button, .path-link")) {
        page().say(refusedClickFlash(press.covered ? "covered" : "unaimed"));
      }
      // One that comes too early takes nothing, and no focus either.
      held ||= button !== null && press.at - press.liveAt < TYPING_GUARD_MS;
    },
    mousedown: (e: MouseEvent) => { if (held || (e.detail > 1 && answerAt(e) !== null)) e.preventDefault(); },
    pointerup: (e: PointerEvent) => {
      // The answer pressed is not there any more, or is another one: its click goes nowhere, or takes nothing.
      const button = answerAt(e);
      if (press !== null && press.name !== null && (button === null || nameOf(button) !== press.name)) page().say(refusedClickFlash("gone"));
    },
    click: (e: MouseEvent) => {
      again = e.detail > 1;
      if (e.detail === 0 || !pressed || press === null) press = null;
      else {
        const button = answerAt(e);
        aim.move({ x: e.clientX, y: e.clientY }, now(), true);
        press = { ...press, moved: press.moved && (button === null || nameOf(button) === press.name) };
      }
      pressed = false;
      look();
    },
    // A touch became a scroll.
    pointercancel: () => { pressed = false; },
    scroll: look, input: look, keyup: look,
  };
  /** Why the click that is told now takes no answer, or `null`. `turns`: it only goes to the next page. */
  const refuses = (turns = false): ClickRefusal | null => {
    if (again) return "again";
    if (press === null) return null;
    if (!press.moved && !turns) return press.covered ? "covered" : "unaimed";
    return press.at - press.liveAt < TYPING_GUARD_MS ? "early" : null;
  };
  return { listeners, look, refuses, forget: () => aim.forget() };
}

export function useAim(page: AimPage) {
  const now = useRef(page);
  now.current = page;
  const [clicks] = useState(() => clicksOn(() => now.current));
  useEffect(() => {
    const all = Object.entries(clicks.listeners) as Array<[string, (e: Event) => void]>;
    for (const [type, on] of all) window.addEventListener(type, on, true);
    return () => { for (const [type, on] of all) window.removeEventListener(type, on, true); };
  }, [clicks]);
  useEffect(() => clicks.look());
  return clicks;
}
