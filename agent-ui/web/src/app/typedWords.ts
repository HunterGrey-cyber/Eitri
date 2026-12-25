import { isPlainAnswerKey } from "../keymap";
import type { KeyLike } from "../keymap";
import { TYPING_GUARD_MS } from "../typingGuard";

/** Words typed at a question or plan box. The box knows a few letters, digits and the space, so a sentence would move
 *  its mark, pick an option and, at its Enter, answer. The first printable key that means nothing there shows that the
 *  keys are words: they belong to the message box, the ones the box already took included. */

/** A longer pause than this between two keys ends the sentence: what came before was meant for the box. */
export const SENTENCE_PAUSE_MS = 1000;

/** What the box does with a key: nothing, something of its own, or it opens the field for a typed answer. */
export type Meaning = "none" | "key" | "answer";
export type Typed =
  /** The box's; `first` when a sentence could begin with it. */
  | { to: "box"; first: boolean }
  /** Its own field for a typed answer is meant, and gets these. */
  | { to: "field"; words: string }
  /** `words` are the message box's. `lone`: an `i` on its own, the way into the message box and not a word. `first`: no
   *  key before it was the box's, so there is nothing to undo. */
  | { to: "composer"; words: string; lone: boolean; first: boolean }
  /** The rest of a sentence nothing could take, its Enter included: nobody's. */
  | { to: "nothing" };

/** A key that types something other than a digit or the space. A box that took the keys by itself knows none of these:
 *  `k` and Enter there is a reply to Claude as often as a move. */
export const isLetter = (key: string) => /^[^\d ]$/u.test(key);

/** Whether a key writes a character. One of a layout's third level (`@`, `{`) does as any other. */
export const writes = (event: KeyLike) => [...event.key].length === 1 &&
  isPlainAnswerKey({ ...keyOf(event), getModifierState: (m) => m !== "AltGraph" && event.getModifierState?.(m) === true });

const MODIFIERS = ["Shift", "Control", "Alt", "AltGraph", "Meta", "CapsLock", "Dead"];

export class TypedWords {
  private told = "";
  private at = -Infinity;
  private gap = Infinity;
  private dropping = false;
  private begun = false;
  private onAnswerRow = false;

  /** `digitsChoose`: a digit picks something here, so an `i` after it is the way on to the message box. */
  constructor(private readonly digitsChoose = false) {}

  /** The box is about to read this key, with the mark on the row whose letters are a typed answer or not. */
  key(event: KeyLike & { repeat?: boolean }, meaning: Meaning, onAnswerRow: boolean, now: number): Typed {
    if (MODIFIERS.includes(event.key)) return { to: "box", first: false };
    const since = now - this.at;
    this.gap = since;
    if (since >= SENTENCE_PAUSE_MS) this.reset();
    if (event.key === "Backspace" && this.begun) {
      // Of the words, were they told to a text field.
      this.told = this.told.slice(0, -1);
      this.at = now;
      return { to: "box", first: false };
    }
    if (event.key.length !== 1) {
      this.told = "";
      this.begun = false;
      return this.dropping && event.key === "Enter" ? { to: "nothing" } : { to: "box", first: false };
    }
    if (event.repeat || !writes(event)) return { to: "box", first: false };
    this.at = now;
    if (this.dropping) return { to: "nothing" };
    // No word begins with two or more j or k: they were a walk. One that ended on the answer row ends there, and what
    // is typed now begins the answer. A row only crossed (`3 more tests`, `just do it`, `jj status`) is none.
    const walked = /^[hl]*[jk]{2,}$/.test(this.told);
    if (walked && onAnswerRow && event.key !== " " && !/[jk]/.test(event.key)) this.begin();
    const before = this.told;
    this.told += event.key;
    const first = !this.begun;
    if (first) this.onAnswerRow = onAnswerRow;
    this.begun = true;
    if (meaning === "key") return { to: "box", first };
    const words = this.told;
    this.begin();
    if (this.onAnswerRow && !/^[hl]*[jk]{2,}/.test(before)) return { to: "field", words: words.trimStart() };
    const chosen = /^[jk]{2,}$/.test(before) || (this.digitsChoose && /^\d$/.test(before));
    return { to: "composer", words, first, lone: event.key === "i" && (first || (since >= TYPING_GUARD_MS && chosen)) };
  }

  /** Whether the number of the answer's row, just pressed, opens its field, and is not the middle of a sentence: only
   *  moves and other numbers came before it, and a space only where it picked a row: first, or anywhere if several can
   *  be ticked (`ticks`). Two digits at once are one number (`13 more tests`), but where several rows can be ticked.
   *  Pressed first with the mark on that row already (`here`) a number begins the answer (`30 seconds`), unless the
   *  person goes `back` to a field that has text or that this number opened before. */
  choseByNumber({ ticks, here, back }: { ticks: boolean; here: boolean; back: boolean }): boolean {
    if (here && this.told.length === 1) return back;
    const longer = /\d\d$/.test(this.told) && this.gap < TYPING_GUARD_MS;
    if (longer && (!ticks || (this.onAnswerRow && /^\d+$/.test(this.told)))) return false;
    return (ticks ? /^[hjkl\d ]*$/ : /^ ?[hjkl\d]*$/).test(this.told);
  }

  /** The words found no taker. */
  drop() { this.dropping = true; }

  /** The person did something else here: what was typed before it is no part of a sentence. */
  reset() { this.begin(); this.dropping = false; }

  private begin() { this.told = ""; this.begun = false; }
}

const keyOf = ({ key, ctrlKey, shiftKey, altKey, metaKey, isComposing, keyCode }: KeyLike): KeyLike =>
  ({ key, ctrlKey, shiftKey, altKey, metaKey, isComposing, keyCode });
