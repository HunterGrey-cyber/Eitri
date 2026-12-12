import { describe, expect, it } from "vitest";
import { HINT_ALPHABET } from "./nav";
import { noteKey } from "./heldSuper";
import { BROWSE_KEYS, CARD_KEYS, CARET_KEYS, FIXED_PAIRS, INPUT_KEYS, PLAN_KEYS, QUESTION_KEYS, REVIEW_KEYS, TASKS_KEYS, VISUAL_KEYS, cardModeDelta, isPlainAnswerKey, panelEntryKey, pluginKeysHelp, resolveKey } from "./keymap";
import { ANSWERS_WITH_RULE, cardKey, enterCardMode, notePaint } from "./cardMode";
import type { KeyContext, KeyLike, PanelBinding, PanelTable, PendingPrefix } from "./keymap";

const key = (
  k: string,
  over: Partial<{
    ctrlKey: boolean;
    shiftKey: boolean;
    isComposing: boolean;
    keyCode: number;
    altKey: boolean;
    metaKey: boolean;
    /** Shorthand for a `KeyLike` whose
     *  `getModifierState` reports Super/Hyper held, the only shape a real `KeyboardEvent` can put it
     *  in (see `keymap.ts`'s own `KeyLike` doc comment). */
    superKey: boolean;
    /** `superKey` above
     *  reports BOTH Super and Hyper at once (that is what `hasSuperOrHyper` checks), which cannot
     *  tell a Super-only regression from a Hyper-only one -- this isolates Hyper alone, the way a
     *  real Hyper-only keypress would actually report it. */
    hyperKey: boolean;
    /** Shorthand for a `KeyLike` whose
     *  `getModifierState` reports AltGraph held -- the level-3 shift some layouts use to type an
     *  ordinary character (`@`, `€`), the same shape a real `KeyboardEvent` reports it in. */
    altGraphKey: boolean;
  }> = {},
) => {
  const { superKey, hyperKey, altGraphKey, ...rest } = over;
  return {
    key: k,
    ctrlKey: false,
    shiftKey: false,
    isComposing: false,
    ...rest,
    ...(superKey ? { getModifierState: (m: string) => m === "Super" || m === "Hyper" } : {}),
    ...(hyperKey ? { getModifierState: (m: string) => m === "Hyper" } : {}),
    ...(altGraphKey ? { getModifierState: (m: string) => m === "AltGraph" } : {}),
  };
};
const ctx = { sessionEnded: false };

/** Turns one `BROWSE_KEYS[i].keys` TOKEN (after splitting on " / ") into what a person actually
 *  pressed, as a sequence: a two-key sequence (`gg`, `[[`, `]]`, and the `Ctrl+w` prefix's `Ctrl+w h`)
 *  is its second key with the first held as `pending`; `Ctrl+x` -> Ctrl held with `x`; `G`/`?` ->
 *  Shift held (that is how both arrive on a real keyboard); `1-9` -> a single representative digit;
 *  anything else is the key on its own.
 *  Shared by both directions of the table <-> `resolveKey` correspondence below, so the two can
 *  never silently parse a token two different ways. */
function parseKeyToken(token: string): { ev: KeyLike; pending?: PendingPrefix; operator?: KeyContext["operator"] } {
  if (token === "yy" || token === "y{object}" || token === "y{motion}") return { ev: key(token === "yy" ? "y" : token === "y{object}" ? "i" : "j"), operator: { op: "y", count: null, scope: null, prefix: null } };
  // `Ctrl+w h` is `h` with the `Ctrl+w` prefix waiting -- this must come ahead of the
  // `Ctrl+` branch below, which would otherwise read it as Ctrl held with a key named "w h".
  if (token === "F1") return { ev: key("F1") };
  const cw = /^Ctrl\+w ([hjkl])$/.exec(token);
  if (cw) return { ev: key(cw[1]), pending: "C-w" };
  if (/^[gz\[\]].$/.test(token)) return { ev: key(token[1]), pending: token[0] as PendingPrefix };
  if (token === "1-9") return { ev: key("3") };
  // `Alt-n` is the chord, Alt held with the letter (spelled with a dash, as the guide spells chords).
  const alt = /^Alt-(.)$/.exec(token);
  if (alt) return { ev: key(alt[1], { altKey: true }) };
  // The help row spells the arrow keys as their glyphs (`↓ / ↑`), the keyboard
  // reports them as `ArrowDown`/`ArrowUp`.
  if (token === "↓") return { ev: key("ArrowDown") };
  if (token === "↑") return { ev: key("ArrowUp") };
  if (token.startsWith("Ctrl+")) return { ev: key(token.slice("Ctrl+".length), { ctrlKey: true }) };
  // `:` too: Shift+; on most layouts (a shifted punctuation key).
  if (/^[A-Z?:]$/.test(token)) return { ev: key(token, { shiftKey: true }) };
  return { ev: key(token) };
}

describe("resolveKey", () => {
  it("enters INPUT on i and leaves it on Esc", () => {
    expect(resolveKey("browse", key("i"), ctx)).toEqual({ kind: "mode", to: "input", caret: "kept" });
    expect(resolveKey("input", key("Escape"), ctx)).toEqual({ kind: "mode", to: "browse" });
  });

  /* `o` is an exact alias of `i` -- same caret, same refusal -- and `A` is `i`'s
     shifted sibling with the caret forced to the end (`:h A`). Neither reaches `O`/`I`, which stay
     unbound (additive later): the blanket Shift refusal still catches them. */
  it("adds o as an exact alias of i, and A at the end of the draft", () => {
    expect(resolveKey("browse", key("o"), ctx)).toEqual({ kind: "mode", to: "input", caret: "kept" });
    expect(resolveKey("browse", key("A", { shiftKey: true }), ctx)).toEqual({ kind: "mode", to: "input", caret: "end" });
    expect(resolveKey("browse", key("o"), { sessionEnded: true })).toBeNull();
    expect(resolveKey("browse", key("A", { shiftKey: true }), { sessionEnded: true })).toBeNull();
    expect(resolveKey("browse", key("O", { shiftKey: true }), ctx), "O stays unbound").toBeNull();
    expect(resolveKey("browse", key("I", { shiftKey: true }), ctx), "I stays unbound").toBeNull();
  });

  it("gives Esc back to the input method while composing", () => {
    expect(resolveKey("input", key("Escape", { isComposing: true }), ctx)).toBeNull();
  });

  it("moves between stops with j and k, and between a stop's controls with h and l", () => {
    // Which stop or control that is depends on the document, so the table only names a direction.
    // The clamping at both ends lives in `./nav` and is tested there.
    expect(resolveKey("browse", key("j"), ctx)).toEqual({ kind: "move", delta: 1 });
    expect(resolveKey("browse", key("k"), ctx)).toEqual({ kind: "move", delta: -1 });
    expect(resolveKey("browse", key("l"), ctx)).toEqual({ kind: "control", delta: 1 });
    expect(resolveKey("browse", key("h"), ctx)).toEqual({ kind: "control", delta: -1 });
  });

  it("claims a and d as keys that answer no card, on a live session or an ended one", () => {
    expect(resolveKey("browse", key("a"), ctx)).toEqual({ kind: "card-key-gone", key: "a" });
    expect(resolveKey("browse", key("d"), ctx)).toEqual({ kind: "card-key-gone", key: "d" });
    expect(resolveKey("browse", key("a"), { sessionEnded: true })).toEqual({ kind: "card-key-gone", key: "a" });
    expect(resolveKey("browse", key("d"), { sessionEnded: true })).toEqual({ kind: "card-key-gone", key: "d" });
    // Typing an `a` into the composer is typing an `a`.
    expect(resolveKey("input", key("a"), ctx)).toBeNull();
  });

  /* Alt/Meta held alongside `a`/`d` is some other chord (Alt+A and Cmd/Meta+A are common OS-level chords), left
     unclaimed; bare `a`/`d` (the control) are claimed as the refused card keys. Super is its own, separate case just
     below: it is a THIRD GDK modifier, not a spelling of Meta. */
  it("leaves Alt or Meta on a/d unclaimed, and claims bare a/d", () => {
    expect(resolveKey("browse", key("a", { altKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("a", { metaKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("d", { altKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("d", { metaKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("a"), ctx)).toEqual({ kind: "card-key-gone", key: "a" });
    expect(resolveKey("browse", key("d"), ctx)).toEqual({ kind: "card-key-gone", key: "d" });
  });

  /* Super (or Hyper) held is some other chord too. `getModifierState("Super"/"Hyper")` is the only signal this pure
     layer can read it through (see `keymap.ts`'s `KeyLike` doc comment for the caveat on whether WebKitGTK ever
     actually sets it). */
  it("leaves Super (or Hyper) on a/d unclaimed, and claims bare a/d", () => {
    expect(resolveKey("browse", key("a", { superKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("d", { superKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("a"), ctx)).toEqual({ kind: "card-key-gone", key: "a" });
    expect(resolveKey("browse", key("d"), ctx)).toEqual({ kind: "card-key-gone", key: "d" });
  });

  /* WebKitGTK 2.52.6 sets no modifier on `a` while Super is
     held -- only Super's own keydown/keyup arrive, which `heldSuper.ts` tracks. */
  it("leaves a/d unclaimed while Super is held by its own keydown, with no modifier on the key itself", () => {
    noteKey("keydown", { key: "Super", code: "OSLeft" });
    try {
      expect(resolveKey("browse", key("a"), ctx)).toBeNull();
      expect(resolveKey("browse", key("d"), ctx)).toBeNull();
    } finally {
      noteKey("keyup", { key: "Super", code: "OSLeft" });
    }
    expect(resolveKey("browse", key("a"), ctx)).toEqual({ kind: "card-key-gone", key: "a" });
  });

  it("offers restart only on a session that ended", () => {
    expect(resolveKey("browse", key("r"), ctx)).toBeNull();
    expect(resolveKey("browse", key("r"), { sessionEnded: true })).toEqual({ kind: "restart" });
  });

  /* The other direction of the same flag, and the reason it is one flag: INPUT on a dead session
     was a one-way trap. The composer's textarea is `disabled` there, so `autoFocus` cannot take
     focus and keys keep arriving at the panel root -- where the "input" branch resolves nothing but
     `Escape`, dropping `r`/`j`/`k`/`y` while the lost-session row kept printing "Press r to return
     to the start screen." Entering a mode that drops the key the screen promises is what this
     refuses; `Composer` stops showing its focusable placeholder on the same condition, so nothing on
     screen promises `i` either. */
  it("refuses i on a session that ended, because INPUT there has no box and drops r", () => {
    expect(resolveKey("browse", key("i"), ctx)).toEqual({ kind: "mode", to: "input", caret: "kept" });
    expect(resolveKey("browse", key("i"), { sessionEnded: true })).toBeNull();
    // Still nothing but Escape once in INPUT -- which is why the entrance is what had to close.
    expect(resolveKey("input", key("r"), { sessionEnded: true })).toBeNull();
  });

  it("ignores browse keys while typing", () => {
    expect(resolveKey("input", key("j"), ctx)).toBeNull();
    expect(resolveKey("input", key("y"), ctx)).toBeNull();
  });

  /* `KeyLike` has always declared `ctrlKey`/`shiftKey`; nothing read them,
     which is indistinguishable from a modifier check that silently does not exist. A held Ctrl or
     Shift now means "not this table's key" across every row, not just the ones it happens to name. */
  it("does not claim a key carrying a modifier this table does not name", () => {
    expect(resolveKey("browse", key("i", { ctrlKey: true }), ctx)).toEqual({ kind: "jump-newer" });
    expect(resolveKey("browse", key("j", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("y", { shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("r", { ctrlKey: true }), { sessionEnded: true })).toBeNull();
    expect(resolveKey("input", key("Escape", { shiftKey: true }), ctx)).toBeNull();
    // The chords it DOES name (below, and Ctrl+e/Ctrl+y -- their own test just below this one) are
    // named exactly: every other modifier set on the same letters, and every other Ctrl/Shift
    // letter a vim user might reach for, is still refused.
    expect(resolveKey("browse", key("d", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    // `a`/`d` name no Ctrl chord of their own (unlike `d`'s Ctrl+d/
    // half-page just below), so Ctrl+a already falls to the blanket refusal above the switch before
    // `isPlainAnswerKey` is ever consulted -- recorded directly rather than left implicit, since
    // `resolveKey("browse", key("a", { altKey: true }), ...)` above tests the same card only for
    // Alt/Meta/Super, never Ctrl.
    expect(resolveKey("browse", key("a", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("U", { shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("G", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    // Ctrl+f was pinned unclaimed here; it is a page now (its own
    // test below), so what stays refused is the same letter with any other modifier set. `Ctrl+b` is
    // the tmux prefix, and stays unclaimed with it.
    expect(resolveKey("browse", key("f", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("b", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("p", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("J", { shiftKey: true }), ctx)).toBeNull();
    // Ctrl+e/Ctrl+y take Shift too, the same way Ctrl+d/Ctrl+u's own Ctrl+Shift+d
    // check above does: Ctrl+Shift+e/y are refused, unlike the bare chords their own test names.
    expect(resolveKey("browse", key("e", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("y", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    // And the named ones belong to BROWSE only: in the composer they are the text box's own.
    expect(resolveKey("input", key("d", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("input", key("u", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("input", key("G", { shiftKey: true }), ctx)).toBeNull();
  });

  /* Checked ahead of the plain-key switch: a browser reports `key === "d"` for Ctrl+d, so a Ctrl+d
     that reached `case "d"` would DENY a pending permission. */
  it("names Ctrl+d, Ctrl+u and Shift+G, and a Ctrl+d is never the d key", () => {
    expect(resolveKey("browse", key("d", { ctrlKey: true }), ctx)).toEqual({ kind: "half-page", delta: 1 });
    expect(resolveKey("browse", key("u", { ctrlKey: true }), ctx)).toEqual({ kind: "half-page", delta: -1 });
    expect(resolveKey("browse", key("G", { shiftKey: true }), ctx)).toEqual({ kind: "jump", to: "last" });
    expect(resolveKey("browse", key("d"), ctx)).toEqual({ kind: "card-key-gone", key: "d" });
    // Scrolling a dead session's transcript is still reading it.
    expect(resolveKey("browse", key("d", { ctrlKey: true }), { sessionEnded: true })).toEqual({ kind: "half-page", delta: 1 });
  });

  /* Checked ahead of the plain-key switch
     for the same reason Ctrl+d/Ctrl+u are -- a browser reports `key === "y"` for Ctrl+y the same as
     bare `y`, and bare `y` (below) copies the current row. */
  it("names Ctrl+e and Ctrl+y as one-line scrolls, and a Ctrl+y is never a copy", () => {
    expect(resolveKey("browse", key("e", { ctrlKey: true }), ctx)).toEqual({ kind: "scroll-line", delta: 1 });
    expect(resolveKey("browse", key("y", { ctrlKey: true }), ctx)).toEqual({ kind: "scroll-line", delta: -1 });
    expect(resolveKey("browse", key("y"), ctx)).toEqual({ kind: "operator", op: { op: "y", count: null, scope: null, prefix: null } });
    // Scrolling a dead session's transcript is still reading it, the same as Ctrl+d/Ctrl+u.
    expect(resolveKey("browse", key("e", { ctrlKey: true }), { sessionEnded: true })).toEqual({ kind: "scroll-line", delta: 1 });
    // BROWSE only: INPUT's own Ctrl+e (end of line) is the composer's. INPUT's Ctrl+y is claimed and answers
    // nothing -- never a scroll (its own describe block below).
    expect(resolveKey("input", key("e", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("input", key("y", { ctrlKey: true }), ctx)).not.toEqual({ kind: "scroll-line", delta: -1 });
  });

  /* INPUT's Ctrl+y answers no card: the table names the chord `ctrl-y-gone`, which `App.tsx` claims and only
     flashes where cards are answered. Exactly Ctrl+y: Shift, Alt, AltGraph, Meta, Super/Hyper, or an input
     method composing, and it is nothing. BROWSE's Ctrl+y stays the one-line scroll above. */
  describe("INPUT Ctrl+y", () => {
    it("is ctrl-y-gone in INPUT, and still the one-line scroll in BROWSE", () => {
      expect(resolveKey("input", key("y", { ctrlKey: true }), ctx)).toEqual({ kind: "ctrl-y-gone" });
      expect(resolveKey("browse", key("y", { ctrlKey: true }), ctx)).toEqual({ kind: "scroll-line", delta: -1 });
    });

    it.each([
      ["Shift (as Y)", key("Y", { ctrlKey: true, shiftKey: true })],
      ["Shift (as y)", key("y", { ctrlKey: true, shiftKey: true })],
      ["Alt", key("y", { ctrlKey: true, altKey: true })],
      ["Meta", key("y", { ctrlKey: true, metaKey: true })],
      ["Super", key("y", { ctrlKey: true, superKey: true })],
      ["Hyper", key("y", { ctrlKey: true, hyperKey: true })],
      ["AltGraph", key("y", { ctrlKey: true, altGraphKey: true })],
      ["an input method composing", key("y", { ctrlKey: true, isComposing: true })],
      ["keyCode 229", key("y", { ctrlKey: true, keyCode: 229 })],
      ["no Ctrl at all", key("y")],
    ])("Ctrl+y with %s is not ctrl-y-gone in INPUT", (_name, ev) => {
      expect(resolveKey("input", ev, ctx)).toBeNull();
    });

    it("is refused while Super is held by its own keydown (WebKitGTK's shape)", () => {
      noteKey("keydown", { key: "Super", code: "OSLeft" });
      try {
        expect(resolveKey("input", key("y", { ctrlKey: true }), ctx)).toBeNull();
      } finally {
        noteKey("keyup", { key: "Super", code: "OSLeft" });
      }
      expect(resolveKey("input", key("y", { ctrlKey: true }), ctx)).toEqual({ kind: "ctrl-y-gone" });
    });

    /* Under Caps Lock GTK/WebKitGTK report Ctrl+y as key "Y" with Shift not
       held. BROWSE's own Ctrl+y is left as it was on this branch. */
    it("accepts Caps Lock's Ctrl+Y (no Shift) in INPUT, and still refuses Ctrl+Shift+Y", () => {
      expect(resolveKey("input", key("Y", { ctrlKey: true }), ctx)).toEqual({ kind: "ctrl-y-gone" });
      expect(resolveKey("input", key("Y", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    });

    it("has its own row in INPUT_KEYS", () => {
      const row = INPUT_KEYS.find((r) => r.keys === "Ctrl+y");
      expect(row).toBeDefined();
      expect(row!.what).toBe("nothing (cards are answered in card mode: Alt-n)");
    });
  });

  /* Vim's `Ctrl+f` and the keyboard's own PageDown/PageUp
     scroll a view, and the arrow keys are `j`/`k`. `Ctrl+f` is checked ahead of the plain-key switch for
     the reason Ctrl+d/Ctrl+e are -- a browser reports `key === "f"` for it as for the bare `f`, and a
     bare `f` starts a HINT. `Ctrl+b` is the tmux prefix, so PageUp is the only way back a page. */
  it("names Ctrl+f and PageDown as a page down, PageUp as a page up, and the arrows as j and k", () => {
    const cases: Array<[string, KeyLike, unknown]> = [
      ["Ctrl+f", key("f", { ctrlKey: true }), { kind: "page", delta: 1 }],
      ["PageDown", key("PageDown"), { kind: "page", delta: 1 }],
      ["PageUp", key("PageUp"), { kind: "page", delta: -1 }],
      ["ArrowDown", key("ArrowDown"), { kind: "move", delta: 1 }],
      ["ArrowUp", key("ArrowUp"), { kind: "move", delta: -1 }],
    ];
    for (const [name, ev, want] of cases) {
      expect(resolveKey("browse", ev, ctx), name).toEqual(want);
      // Reading a dead session's transcript is still reading it, as Ctrl+d/Ctrl+e are.
      expect(resolveKey("browse", ev, { sessionEnded: true }), `${name}, session ended`).toEqual(want);
      // BROWSE only: in the composer they are the text box's own (a caret line, a history walk).
      expect(resolveKey("input", ev, ctx), `${name} in INPUT`).toBeNull();
      // An input method composing owns the key: its candidate list pages with these very keys.
      expect(resolveKey("browse", { ...ev, isComposing: true }, ctx), `${name} composing`).toBeNull();
      expect(resolveKey("browse", { ...ev, keyCode: 229 }, ctx), `${name} keyCode 229`).toBeNull();
    }
    // The arrows are exactly `j`/`k`: the same action, so the same tall-row scroll and the same count.
    expect(resolveKey("browse", key("ArrowDown"), ctx)).toEqual(resolveKey("browse", key("j"), ctx));
    expect(resolveKey("browse", key("ArrowUp"), ctx)).toEqual(resolveKey("browse", key("k"), ctx));
    expect(resolveKey("browse", key("ArrowDown"), { ...ctx, count: 3 })).toEqual({ kind: "move", delta: 1 });
    expect(resolveKey("browse", key("PageDown"), { ...ctx, count: 3 })).toEqual({ kind: "page", delta: 1 });
    // And the bare `f` is still HINT.
    expect(resolveKey("browse", key("f"), ctx)).toEqual({ kind: "hint" });
  });

  it("leaves the page and arrow keys unclaimed under Shift or Ctrl, and Ctrl+Shift+f, as before", () => {
    for (const over of [{ shiftKey: true }, { ctrlKey: true }, { ctrlKey: true, shiftKey: true }]) {
      for (const k of ["PageDown", "PageUp", "ArrowDown", "ArrowUp"]) {
        expect(resolveKey("browse", key(k, over), ctx), `${k} ${JSON.stringify(over)}`).toBeNull();
      }
    }
    expect(resolveKey("browse", key("f", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    // `Ctrl+b` is the prefix, so nothing here pages back with it.
    expect(resolveKey("browse", key("b", { ctrlKey: true }), ctx)).toBeNull();
  });

  it("names Shift+Y and Shift+D ahead of the modifier refusal", () => {
    expect(resolveKey("browse", key("Y", { shiftKey: true }), ctx)).toEqual({ kind: "yank", what: "rows", count: 1 });
    expect(resolveKey("browse", key("D", { shiftKey: true }), ctx)).toEqual({ kind: "card-key-gone", key: "D" });
    expect(resolveKey("browse", key("D", { shiftKey: true }), { sessionEnded: true })).toEqual({ kind: "card-key-gone", key: "D" });
  });

  /* Shift+D is checked ahead of the blanket modifier refusal (the test
     above), which is exactly why Alt or Meta held alongside it needs its own guard here -- that
     refusal never runs for this chord at all. */
  it("refuses Alt or Meta on Shift+D", () => {
    expect(resolveKey("browse", key("D", { shiftKey: true, altKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("D", { shiftKey: true, metaKey: true }), ctx)).toBeNull();
  });

  /* Same gap as the a/d test above, on the
     Shift+D chord's own separate guard. */
  it("refuses Super (or Hyper) on Shift+D", () => {
    expect(resolveKey("browse", key("D", { shiftKey: true, superKey: true }), ctx)).toBeNull();
  });

  /* The card-answer checks and App.tsx's bypass-confirm `y` (fixed separately for the same class of
     bug) share one modifier predicate, `isPlainAnswerKey`. Checking this side of that: a/d/D already
     refused a composing key before the two were joined, by way of `resolveKey`'s own top-of-function
     composing check (the `if (event.isComposing || event.keyCode === 229) return null;` guarded ahead
     of every chord and switch below it; no line number is given for it, since one given earlier had
     already drifted) rather than anything specific to the answer switch -- this pins that so the
     claim is proven, not merely believed, now that both
     paths are read as making one promise. `keyCode === 229` is the same legacy-WebKit signal
     `composerKeys.ts`'s `isImeKey` treats as composing too. */
  it("refuses a/d/D while an input method is composing", () => {
    expect(resolveKey("browse", key("a", { isComposing: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("d", { isComposing: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("D", { shiftKey: true, isComposing: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("a", { keyCode: 229 }), ctx)).toBeNull();
    expect(resolveKey("browse", key("d", { keyCode: 229 }), ctx)).toBeNull();
    expect(resolveKey("browse", key("D", { shiftKey: true, keyCode: 229 }), ctx)).toBeNull();
  });

  /* The table keeps no memory: whether a `g` is the second of `gg` is the caller's fact, passed in. */
  it("reads gg from a pending g the caller holds, and a lone g does nothing but ask to be remembered", () => {
    expect(resolveKey("browse", key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey("browse", key("g"), { ...ctx, pending: null })).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey("browse", key("g"), { ...ctx, pending: "g" })).toEqual({ kind: "jump", to: "first" });
    // This used to pin the prefix leak (`g`, then `j` moved as a bare `j`); a pending
    // g's next key now completes one of its pairs or cancels, as vim's `nv_g_cmd` does.
    expect(resolveKey("browse", key("j"), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("input", key("g"), { ...ctx, pending: "g" })).toBeNull();
  });

  it("starts a global HINT on f in BROWSE, and does not in INPUT", () => {
    expect(resolveKey("browse", key("f"), ctx)).toEqual({ kind: "hint" });
    expect(resolveKey("input", key("f"), ctx)).toBeNull();
    // Ctrl+Shift+F is shell's app-level accelerator (GTK takes it first); a Ctrl+Shift+f that does
    // reach the page is not claimed here, and neither is a Shift+F.
    // A plain Ctrl+f is vim's page down and never a HINT.
    expect(resolveKey("browse", key("f", { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("f", { ctrlKey: true }), ctx)).toEqual({ kind: "page", delta: 1 });
    expect(resolveKey("browse", key("F", { shiftKey: true }), ctx)).toBeNull();
  });

  /* `?` almost always arrives as Shift+/, so it has to be named ahead of the blanket
     modifier refusal the same way `G` is -- checked with Shift both ways so a regression that moved
     it below that refusal, or that started requiring Shift, is caught either direction. */
  it("searches backward in BROWSE with or without Shift, and leaves INPUT to the box", () => {
    expect(resolveKey("browse", key("?", { shiftKey: true }), ctx)).toEqual({ kind: "search", dir: -1 });
    expect(resolveKey("browse", key("?", { shiftKey: false }), ctx)).toEqual({ kind: "search", dir: -1 });
    expect(resolveKey("input", key("?", { shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("input", key("?", { shiftKey: false }), ctx)).toBeNull();
  });

  it("opens the row's path on gf and views the row in nvim on Ctrl+g", () => {
    expect(resolveKey("browse", key("f"), { ...ctx, pending: "g" })).toEqual({ kind: "open-path" });
    expect(resolveKey("browse", key("f"), ctx), "a lone f is still HINT").toEqual({ kind: "hint" });
    expect(resolveKey("browse", key("g", { ctrlKey: true }), ctx)).toEqual({ kind: "view-in-editor" });
    expect(resolveKey("input", key("g", { ctrlKey: true }), ctx), "INPUT's Ctrl+g is the composer's").toBeNull();
  });
});

describe("resolveKey: sequences, counts, search and the command line", () => {
  it("reads two-key sequences from the prefix the caller holds", () => {
    expect(resolveKey("browse", key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey("browse", key("g"), { ...ctx, pending: "g" })).toEqual({ kind: "jump", to: "first" });
    expect(resolveKey("browse", key("["), ctx)).toEqual({ kind: "pending", prefix: "[" });
    expect(resolveKey("browse", key("["), { ...ctx, pending: "[" })).toEqual({ kind: "prompt-jump", delta: -1 });
    expect(resolveKey("browse", key("]"), { ...ctx, pending: "]" })).toEqual({ kind: "prompt-jump", delta: 1 });
    expect(resolveKey("browse", key("]"), { ...ctx, pending: "[" }), "a mismatched pair is nothing").toBeNull();
    // This used to pin the leak (`[` then `j` moved); any other key now cancels, swallowed.
    expect(resolveKey("browse", key("j"), { ...ctx, pending: "[" }), "any other key cancels the prefix").toEqual({ kind: "cancel", why: "unbound" });
  });

  it("collects a count from 1-9, then 0-9", () => {
    expect(resolveKey("browse", key("3"), ctx)).toEqual({ kind: "count", digit: 3 });
    expect(resolveKey("browse", key("0"), ctx), "0 starts no count").toBeNull();
    expect(resolveKey("browse", key("0"), { ...ctx, count: 1 })).toEqual({ kind: "count", digit: 0 });
    expect(resolveKey("input", key("3"), ctx)).toBeNull();
  });

  it("interrupts on Ctrl+c only while a turn runs, and never exits", () => {
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, turnRunning: true })).toEqual({ kind: "interrupt" });
    expect(resolveKey("browse", key("c", { ctrlKey: true }), ctx), "idle: native copy").toBeNull();
    expect(resolveKey("browse", key("d", { ctrlKey: true }), ctx), "Ctrl+d is still half a page, never exit").toEqual({ kind: "half-page", delta: 1 });
  });

  it("never interrupts or denies on Esc, and flashes rather than acting while a turn runs", () => {
    expect(resolveKey("browse", key("Escape"), { ...ctx, turnRunning: true })).toEqual({ kind: "esc-blocked" });
    expect(resolveKey("browse", key("Escape"), ctx), "idle: unclaimed, exactly as before").toBeNull();
  });

  it("opens a search on / and repeats it with n and Shift+N", () => {
    expect(resolveKey("browse", key("/"), ctx)).toEqual({ kind: "search", dir: 1 });
    expect(resolveKey("browse", key("n"), ctx)).toEqual({ kind: "search-next", delta: 1 });
    expect(resolveKey("browse", key("N", { shiftKey: true }), ctx)).toEqual({ kind: "search-next", delta: -1 });
    expect(resolveKey("input", key("/"), ctx)).toBeNull();
  });

  /* `:` opens a vim-style command line that runs only `:trust` and `:untrust`, so `:ls⏎`,
     `:l⏎` and `:d⏎` can never reach a card. Matched on `key`, with or without Shift (AZERTY types it
     unshifted); held with Ctrl, Alt or Meta it is not `:`. After a pending prefix it cancels,
     INPUT types it, and CARET/VISUAL still end on it. */
  it("opens the : command line in BROWSE with or without Shift, and nowhere else", () => {
    expect(resolveKey("browse", key(":", { shiftKey: true }), ctx)).toEqual({ kind: "ex-line" });
    expect(resolveKey("browse", key(":"), ctx)).toEqual({ kind: "ex-line" });
    for (const over of [{ ctrlKey: true }, { altKey: true }, { metaKey: true }]) {
      expect(resolveKey("browse", key(":", { shiftKey: true, ...over }), ctx), JSON.stringify(over)).toBeNull();
      expect(resolveKey("browse", key(":", over), ctx), JSON.stringify(over)).toBeNull();
    }
    expect(resolveKey("input", key(":", { shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("input", key(":"), ctx)).toBeNull();
    // An input method's own key is never a command, by either signal.
    expect(resolveKey("browse", key(":", { shiftKey: true, isComposing: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key(":", { shiftKey: true, keyCode: 229 }), ctx)).toBeNull();
    expect(resolveKey("browse", key(":", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("caret", key(":", { shiftKey: true }), ctx)).toEqual({ kind: "vend", key: ":" });
    expect(resolveKey("visual", key(":", { shiftKey: true }), ctx)).toEqual({ kind: "vend", key: ":" });
  });

  it("lists the : command line's commands in the help", () => {
    expect(BROWSE_KEYS.find((row) => row.keys === ":")?.what).toBe("A command line, as in vim: :tabnew, :trust, :untrust, :scratch, :%scratch, :history older and :history latest");
  });

  it("walks jumps on BROWSE Ctrl+o, toggles details in INPUT, and scrolls a table on zh / zl", () => {
    expect(resolveKey("browse", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "jump-older" });
    expect(resolveKey("input", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "detailed" });
    expect(resolveKey("browse", key("z"), ctx)).toEqual({ kind: "pending", prefix: "z" });
    expect(resolveKey("browse", key("h"), { ...ctx, pending: "z" })).toEqual({ kind: "table-scroll", delta: -1 });
    expect(resolveKey("browse", key("l"), { ...ctx, pending: "z" })).toEqual({ kind: "table-scroll", delta: 1 });
  });

  /* Six more pairs `z` completes,
     each one row of `FIXED_PAIRS` -- so the reserved-prefix rule holds for them without a line of its own: after
     `z` the key completes a pair or cancels, and none of these ever falls through to its own
     meaning (`za`/`zo` are not an answer key and a new session, `zc`/`zb` not a copy or a move). */
  it("zt / zz / zb put the cursor's row at the top / middle / bottom, and za / zo / zc fold", () => {
    const z = { ...ctx, pending: "z" as const };
    expect(resolveKey("browse", key("t"), z)).toEqual({ kind: "scroll-row", where: "top" });
    expect(resolveKey("browse", key("z"), z)).toEqual({ kind: "scroll-row", where: "center" });
    expect(resolveKey("browse", key("b"), z)).toEqual({ kind: "scroll-row", where: "bottom" });
    expect(resolveKey("browse", key("a"), z)).toEqual({ kind: "toggle-expand" });
    expect(resolveKey("browse", key("o"), z)).toEqual({ kind: "fold", open: true });
    expect(resolveKey("browse", key("c"), z)).toEqual({ kind: "fold", open: false });
  });

  /* A pair's key completes it bare, never under Ctrl or Shift (vim's `zA`/`zO`/`zC` are the recursive
     variants, not built), so those cancel the `z` instead of running the pair -- and Shift+`a` is never
     `za`. Alt and Meta are read as `z` itself is read, which arms with them held, so
     they complete the pair as the bare key does (the "reads Alt and Meta" tests). */
  it("does not complete zt / zz / zb / za / zo / zc with Ctrl or Shift held: it cancels; Alt or Meta complete them", () => {
    const z = { ...ctx, pending: "z" as const };
    for (const k of ["t", "z", "b", "a", "o", "c"]) {
      for (const over of [{ ctrlKey: true }, { shiftKey: true }]) {
        // Ctrl+c alone keeps its interrupt meaning after a prefix (idle: unclaimed), as the prefix tests pin.
        const idleCtrlC = k === "c" && over.ctrlKey === true;
        expect(resolveKey("browse", key(k, over), z), `z ${k} with ${JSON.stringify(over)}`).toEqual(
          idleCtrlC ? null : { kind: "cancel", why: "unbound" },
        );
      }
      for (const over of [{ altKey: true }, { metaKey: true }])
        expect(resolveKey("browse", key(k, over), z), `z ${k} with ${JSON.stringify(over)}`).toEqual(resolveKey("browse", key(k), z));
    }
  });

  /* The six pairs are BROWSE-only: CARET/VISUAL never read a pending BROWSE prefix, and INPUT ignores
     it, so a `z` typed there stays exactly what it was. */
  it("leaves zt / zb / za / zo / zc alone in INPUT, where the pending prefix is never read", () => {
    for (const k of ["t", "b", "a", "o", "c"]) {
      expect(resolveKey("input", key(k), { ...ctx, pending: "z" }), k).toBeNull();
    }
  });

  it("gives every key to the input method while it composes, in BROWSE too", () => {
    for (const k of ["a", "d", "j", "Enter", "3"]) {
      expect(resolveKey("browse", key(k, { isComposing: true }), ctx), k).toBeNull();
      expect(resolveKey("browse", key(k, { keyCode: 229 }), ctx), k).toBeNull();
    }
  });
});

/** Just enough of a `PanelTable` to exercise `resolveKey`'s
 *  second-key-of-a-pending-prefix lookup: one binding, `[b`, that shares its first key with the
 *  fixed `[[` prompt-jump pair. */
const TABLE: PanelTable = {
  leader: " ",
  leaderLabel: "Space",
  leaderSource: "default",
  timeoutlen: 1000,
  timeout: true,
  bindings: [{ keys: ["[", "b"], action: "tab.prev", desc: "previous tab", source: "default" }],
  groups: [],
};

describe("resolveKey with a panel table", () => {
  it("resolves a second key the fixed pairs don't own to the table's binding", () => {
    const binding: PanelBinding = TABLE.bindings[0];
    expect(resolveKey("browse", key("b"), { ...ctx, pending: "[", table: TABLE })).toEqual({ kind: "panel", binding });
  });
  it("still runs the fixed [[ prompt-jump even with a table present", () => {
    expect(resolveKey("browse", key("["), { ...ctx, pending: "[", table: TABLE })).toEqual({ kind: "prompt-jump", delta: -1 });
  });
  /** `gT` (`:help gT`) is typed with Shift held; the pair lookup runs ahead of the
   *  blanket modifier refusal, but a Ctrl chord never completes a pair. */
  it("resolves g then Shift+T to the table's gT, but not g then Ctrl+T", () => {
    const gT: PanelBinding = { keys: ["g", "T"], action: "tab.prev", desc: "previous tab", source: "default" };
    const table: PanelTable = { ...TABLE, bindings: [...TABLE.bindings, gT] };
    expect(resolveKey("browse", key("T", { shiftKey: true }), { ...ctx, pending: "g", table })).toEqual({ kind: "panel", binding: gT });
    // This used to pin the leak as `null` (unclaimed, so the chord reached whatever took it
    // next); a Ctrl chord still never completes a pair, and now cancels the pending `g` instead.
    expect(resolveKey("browse", key("T", { ctrlKey: true, shiftKey: true }), { ...ctx, pending: "g", table })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("input", key("T", { shiftKey: true }), { ...ctx, pending: "g", table })).toBeNull();
  });
  /* This used to pin the leak -- `[b` with no table resolved to `null`, unclaimed. With no pair
     for `b` under `[`, the key now cancels the prefix, swallowed, like any other non-pair key. */
  it("cancels [b without a table rather than leaking the b", () => {
    expect(resolveKey("browse", key("b"), { ...ctx, pending: "[" })).toEqual({ kind: "cancel", why: "unbound" });
  });
});

/* `g`, a pause, then `d` denied the card under the cursor -- a
   reserved prefix's second key fell through to its own meaning whenever it completed no pair. vim
   waits for a prefix's second key with no timeout and ends the command on a key it does not know
   (`nv_g_cmd`, `nv_zet`, `nv_brackets`: `clearopbeep`); so does this table now. */
describe("a pending prefix's second key", () => {
  it("completes gg and cancels shifted letters without falling through", () => {
    expect(resolveKey("browse", key("g"), { ...ctx, pending: "g" })).toEqual({ kind: "jump", to: "first" });
    for (const k of ["G", "f"])
      expect(resolveKey("browse", key(k, { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
  });
  it("swallows mismatched brackets only without Shift", () => {
    expect(resolveKey("browse", key("]", { shiftKey: true }), { ...ctx, pending: "[" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("]"), { ...ctx, pending: "[" })).toBeNull();
  });
  it("cancels a shifted question mark when the prefix has no question-mark pair", () => {
    expect(resolveKey("browse", key("?", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "keymap" });
  });
  // The page and arrow keys are keys of their own now, and a prefix's next key
  // never runs as itself -- `g`, a pause, PageDown pages nothing.
  // `p` too -- `gp`, `zp` and `Ctrl+w p` cancel, while `[p`/`]p` are pairs (skipped below).
  // And `x` -- `zx`, `[x`, `]x` and `Ctrl+w x` cancel, while `gx` is a pair.
  const OTHER = ["a", "d", "j", "k", "i", "o", "y", "r", "n", "p", "x", "Enter", " ", "Escape", "3", "0", "/", "ArrowDown", "ArrowUp", "PageDown", "PageUp"];
  it("never falls through to the key's own meaning", () => {
    // `Ctrl+w` is the fifth reserved prefix, and follows the same rule.
    for (const prefix of ["g", "z", "[", "]", "C-w"] as const)
      for (const k of OTHER) {
        if (FIXED_PAIRS[prefix][k] !== undefined) continue;
        expect(resolveKey("browse", key(k), { ...ctx, pending: prefix }), `${prefix} ${JSON.stringify(k)}`).toEqual({ kind: "cancel", why: "unbound" });
      }
  });
  it("cancels Shift and Alt keys too: g D is never the reason box, g G never the last row", () => {
    expect(resolveKey("browse", key("D", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("G", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("a", { altKey: true }), { ...ctx, pending: "]" })).toEqual({ kind: "cancel", why: "unbound" });
  });
  it("keeps every pair, gv's reservation, [] and Ctrl+c's own meaning, and waits through a bare modifier", () => {
    expect(resolveKey("browse", key("g"), { ...ctx, pending: "g" })).toEqual({ kind: "jump", to: "first" });
    expect(resolveKey("browse", key("f"), { ...ctx, pending: "g" })).toEqual({ kind: "open-path" });
    expect(resolveKey("browse", key("v"), { ...ctx, pending: "g" })).toBeNull();
    expect(resolveKey("browse", key("]"), { ...ctx, pending: "[" })).toBeNull();
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, pending: "g", turnRunning: true })).toEqual({ kind: "interrupt" });
    expect(resolveKey("browse", key("Shift", { shiftKey: true }), { ...ctx, pending: "g" })).toBeNull();
  });
  it("claims a, d and D after a count as the refused card keys, and leaves j a counted move", () => {
    for (const ev of [key("a"), key("d"), key("D", { shiftKey: true })])
      expect(resolveKey("browse", ev, { ...ctx, count: 3 })).toEqual({ kind: "card-key-gone", key: ev.key });
    expect(resolveKey("browse", key("j"), { ...ctx, count: 3 })).toEqual({ kind: "move", delta: 1 });
  });
  /* `Ctrl+o` was matched ahead of the pending-prefix check, so `g` then
     Ctrl+o toggled the detailed view. Every chord but Ctrl+c cancels a waiting prefix; INPUT
     never reads one, so its own Ctrl+o is untouched. */
  it("cancels every chord but Ctrl+c: g Ctrl+o never toggles the detailed view", () => {
    // `Ctrl+w` is a chord now (so `g Ctrl+w` cancels the `g` and arms nothing), and
    // a prefix of its own (`Ctrl+w Ctrl+w` cancels, as `Ctrl+w Ctrl+o` does).
    for (const prefix of ["g", "z", "[", "]", "C-w"] as const)
      for (const k of ["o", "d", "u", "e", "y", "g", "f", "w"])
        expect(resolveKey("browse", key(k, { ctrlKey: true }), { ...ctx, pending: prefix }), `${prefix} Ctrl+${k}`).toEqual({
          kind: "cancel",
          why: "unbound",
        });
    expect(resolveKey("browse", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "jump-older" });
    expect(resolveKey("input", key("o", { ctrlKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "detailed" });
  });
  /* The
     first key armed a prefix with Alt or Meta held (the blanket refusal
     reads only Ctrl and Shift), but the second key completed a pair only with neither held. So a
     pair typed with either on both keys cancelled where it had always completed. On a layout that
     types a bracket with Option (macOS German, French, Swiss), that is how `[[` and `]]` are typed.
     The two halves now read Alt and Meta the same way: not at all. A key that completes no pair
     still cancels, whatever it holds, and Ctrl or Shift still never complete a fixed pair. */
  it("reads Alt and Meta on a pair's second key as its first key does: [[ typed with Option still jumps", () => {
    for (const over of [{ altKey: true }, { metaKey: true }]) {
      const held = JSON.stringify(over);
      for (const prefix of ["g", "z", "[", "]"] as const) {
        // Only a bracket arms with Alt or Meta held (the next test); a pair typed
        // after a prefix that armed plainly still completes with either held, as here.
        for (const [k, pair] of Object.entries(FIXED_PAIRS[prefix]))
          // Alt+p is card mode's own chord, ahead of every pending prefix (the card-mode tests below).
          expect(resolveKey("browse", key(k, over), { ...ctx, pending: prefix }), `${prefix} then ${held} ${k}`).toEqual(
            "altKey" in over && k === "p" ? { kind: "card-mode", delta: -1 } : pair,
          );
      }
      // gv's reservation and a mismatched bracket pair stay nothing, as they were with the old prefix routing.
      expect(resolveKey("browse", key("v", over), { ...ctx, pending: "g" }), `g then ${held} v`).toBeNull();
      expect(resolveKey("browse", key("]", over), { ...ctx, pending: "[" }), `[ then ${held} ]`).toBeNull();
      expect(resolveKey("browse", key("[", over), { ...ctx, pending: "]" }), `] then ${held} [`).toBeNull();
      for (const [prefix, k] of [["]", "a"], ["g", "u"], ["[", "j"], ["z", "q"]] as const)
        expect(resolveKey("browse", key(k, over), { ...ctx, pending: prefix }), `${prefix} then ${held} ${k}`).toEqual({
          kind: "cancel",
          why: "unbound",
        });
    }
    for (const over of [{ ctrlKey: true }, { shiftKey: true }])
      expect(resolveKey("browse", key("[", over), { ...ctx, pending: "[" }), JSON.stringify(over)).toEqual({ kind: "cancel", why: "unbound" });
  });
  /* The FIRST key. `g` and `z` are letters no layout types with Alt or Meta held, so a
     modified one is a chord meant for something else (the window manager, GTK, a future binding) and
     arming a prefix from it swallowed the next plain key -- Alt+g, then `i`, never opened the
     composer. BROWSE reads them as the region modes and `v`/`:`/`Ctrl+w` already do. A bracket is
     the exception, because `event.key` being `[` or `]` with Option held IS how a macOS German,
     French or Swiss layout types one (`[[`/`]]` above). Unclaimed, not cancelled: nothing is
     pending, so nothing is there to cancel. */
  it("arms g and z only unmodified, and a bracket even typed with Option", () => {
    for (const over of [{ altKey: true }, { metaKey: true }, { altKey: true, metaKey: true }]) {
      const held = JSON.stringify(over);
      for (const prefix of ["g", "z"] as const)
        expect(resolveKey("browse", key(prefix, over), ctx), `${held} ${prefix}`).toBeNull();
      for (const prefix of ["[", "]"] as const)
        expect(resolveKey("browse", key(prefix, over), ctx), `${held} ${prefix}`).toEqual({ kind: "pending", prefix });
    }
    // Plain still arms, and a count in flight does not change that.
    for (const prefix of ["g", "z", "[", "]"] as const) {
      expect(resolveKey("browse", key(prefix), ctx), prefix).toEqual({ kind: "pending", prefix });
      expect(resolveKey("browse", key(prefix), { ...ctx, count: 3 }), `3${prefix}`).toEqual({ kind: "pending", prefix });
    }
    // The key after a modified g is then its own key, not the second half of a `g` that was never armed.
    expect(resolveKey("browse", key("i"), ctx)).toEqual({ kind: "mode", to: "input", caret: "kept" });
  });
});

/* Vim's `CTRL-W h/j/k/l` -- the window that way -- as the module that way.
   `Ctrl+w` is a reserved prefix like `g`/`z`/`[`/`]`: it waits for its next key with no timeout, and
   that key completes one of the four pairs or cancels, so `Ctrl+w`, a pause, `d` can
   never deny a card. A pair is one action, `pane`, which `App.tsx` posts to shell as `pane_nav`;
   `resolveKey` only names the direction. BROWSE only: the composer's `Ctrl+w` (delete a word) and
   CARET/VISUAL's swallowing of every chord are untouched. */
describe("Ctrl+w h/j/k/l: the module that way", () => {
  const ctrlW = key("w", { ctrlKey: true });
  const PAIRS = [
    ["h", "left"],
    ["j", "down"],
    ["k", "up"],
    ["l", "right"],
  ] as const;

  it("arms a prefix on a plain Ctrl+w, on a live session and on one that ended", () => {
    expect(resolveKey("browse", ctrlW, ctx)).toEqual({ kind: "pending", prefix: "C-w" });
    // A dead session's transcript is still a BROWSE panel with modules around it, as for Ctrl+d.
    expect(resolveKey("browse", ctrlW, { sessionEnded: true })).toEqual({ kind: "pending", prefix: "C-w" });
    // A count typed before it is the caller's to carry to the second key (`case "pending"`).
    expect(resolveKey("browse", ctrlW, { ...ctx, count: 3 })).toEqual({ kind: "pending", prefix: "C-w" });
  });

  it("does not arm on any other Ctrl+w chord, nor on w alone", () => {
    for (const over of [
      { ctrlKey: true, shiftKey: true },
      { ctrlKey: true, altKey: true },
      { ctrlKey: true, metaKey: true },
      { ctrlKey: true, superKey: true },
      { ctrlKey: true, hyperKey: true },
      { ctrlKey: true, altGraphKey: true },
    ])
      expect(resolveKey("browse", key("w", over), ctx), JSON.stringify(over)).toBeNull();
    expect(resolveKey("browse", key("w"), ctx), "bare w is not a BROWSE key").toBeNull();
    expect(resolveKey("browse", key("W", { shiftKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("w", { altKey: true }), ctx)).toBeNull();
  });

  it("completes h, j, k and l to a pane move: left, down, up, right", () => {
    for (const [k, direction] of PAIRS) {
      expect(resolveKey("browse", key(k), { ...ctx, pending: "C-w" }), `Ctrl+w ${k}`).toEqual({ kind: "pane", direction });
      // The move does not need a live session either, and a count typed before the prefix is ignored.
      expect(resolveKey("browse", key(k), { sessionEnded: true, pending: "C-w" }), `Ctrl+w ${k}, ended`).toEqual({ kind: "pane", direction });
      expect(resolveKey("browse", key(k), { ...ctx, pending: "C-w", count: 3 }), `3 Ctrl+w ${k}`).toEqual({ kind: "pane", direction });
    }
  });

  it("knows exactly those four pairs", () => {
    expect(Object.keys(FIXED_PAIRS["C-w"]).sort()).toEqual(["h", "j", "k", "l"]);
  });

  /* Any other key -- the card-answer keys above all -- is swallowed, and runs
     nothing as itself. Ctrl held on the second key (Ctrl+w Ctrl+l) is a chord, which cancels as every
     chord does: shell claims Ctrl+l itself, before the page (`nav_key`), and drops the prefix. */
  it("cancels every other key, so Ctrl+w then d is never a deny", () => {
    for (const k of ["a", "d", "i", "o", "y", "r", "n", "f", "g", "w", "Enter", " ", "Escape", "3", "/", "ArrowDown", "PageDown"])
      expect(resolveKey("browse", key(k), { ...ctx, pending: "C-w" }), `Ctrl+w ${JSON.stringify(k)}`).toEqual({ kind: "cancel", why: "unbound" });
    for (const [k, over] of [
      ["D", { shiftKey: true }],
      ["H", { shiftKey: true }],
      ["L", { shiftKey: true }],
      ["l", { ctrlKey: true }],
      ["h", { ctrlKey: true }],
      ["j", { ctrlKey: true, shiftKey: true }],
    ] as const)
      expect(resolveKey("browse", key(k, over), { ...ctx, pending: "C-w" }), `Ctrl+w ${k} ${JSON.stringify(over)}`).toEqual({ kind: "cancel", why: "unbound" });
    // A count typed after the prefix is not a pair either.
    expect(resolveKey("browse", key("3"), { ...ctx, pending: "C-w" })).toEqual({ kind: "cancel", why: "unbound" });
  });

  it("waits through a bare modifier, and keeps Ctrl+c's own meaning after it", () => {
    for (const k of ["Control", "Shift", "Alt", "Meta"])
      expect(resolveKey("browse", key(k, { ctrlKey: k === "Control" }), { ...ctx, pending: "C-w" }), k).toBeNull();
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, pending: "C-w", turnRunning: true })).toEqual({ kind: "interrupt" });
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, pending: "C-w" })).toBeNull();
  });

  it("gives the key to an input method that is composing, after the prefix too", () => {
    expect(resolveKey("browse", key("w", { ctrlKey: true, isComposing: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("w", { ctrlKey: true, keyCode: 229 }), ctx)).toBeNull();
    for (const [k] of PAIRS) {
      expect(resolveKey("browse", key(k, { isComposing: true }), { ...ctx, pending: "C-w" }), k).toBeNull();
      expect(resolveKey("browse", key(k, { keyCode: 229 }), { ...ctx, pending: "C-w" }), k).toBeNull();
    }
  });

  it("leaves INPUT and the selecting modes alone: Ctrl+w is the composer's, and CARET/VISUAL swallow it", () => {
    expect(resolveKey("input", ctrlW, ctx), "the composer deletes a word").toBeNull();
    for (const [k] of PAIRS) expect(resolveKey("input", key(k), { ...ctx, pending: "C-w" }), `INPUT never reads a prefix: ${k}`).toBeNull();
    for (const mode of ["caret", "visual", "vline"] as const)
      expect(resolveKey(mode, ctrlW, ctx), mode).toEqual({ kind: "vswallow" });
  });

  it("names the four pairs in one help row, tied to resolveKey by the round trip below", () => {
    expect(BROWSE_KEYS).toContainEqual({
      keys: "Ctrl+w h / Ctrl+w j / Ctrl+w k / Ctrl+w l",
      what: "The keys to the module that way, as Ctrl+h/j/k/l; Ctrl+w j is the module below, never the box",
    });
  });
});

/* `]p` / `[p` once walked the waiting cards; card mode's `Alt-n` / `Alt-p` do now. The pair stays reserved (a habit
   reaches nothing else) and resolves to `{ kind: "card-key-gone" }`, which `App.tsx` answers with a pointer to the
   chords. */
describe("]p / [p: reserved, pointing to Alt-n / Alt-p", () => {
  it("completes ] p and [ p to the refused card keys", () => {
    expect(resolveKey("browse", key("p"), { ...ctx, pending: "]" })).toEqual({ kind: "card-key-gone", key: "]p" });
    expect(resolveKey("browse", key("p"), { ...ctx, pending: "[" })).toEqual({ kind: "card-key-gone", key: "[p" });
  });

  it("is the same whatever the session or a count", () => {
    for (const prefix of ["]", "["] as const) {
      const gone = { kind: "card-key-gone", key: `${prefix}p` };
      expect(resolveKey("browse", key("p"), { sessionEnded: true, pending: prefix }), `${prefix}p, ended`).toEqual(gone);
      expect(resolveKey("browse", key("p"), { ...ctx, pending: prefix, count: 3 }), `3${prefix}p`).toEqual(gone);
      expect(resolveKey("browse", key("p"), { ...ctx, pending: prefix, turnRunning: true }), `${prefix}p, running`).toEqual(gone);
    }
  });

  it("reads Meta on the p as the other pairs do (a bracket typed with Option), Alt+p is card mode, and Ctrl or Shift never", () => {
    expect(resolveKey("browse", key("p", { metaKey: true }), { ...ctx, pending: "]" })).toEqual({ kind: "card-key-gone", key: "]p" });
    expect(resolveKey("browse", key("p", { altKey: true }), { ...ctx, pending: "]" })).toEqual({ kind: "card-mode", delta: -1 });
    expect(resolveKey("browse", key("p", { ctrlKey: true }), { ...ctx, pending: "]" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("P", { shiftKey: true }), { ...ctx, pending: "]" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("P", { shiftKey: true }), { ...ctx, pending: "[" })).toEqual({ kind: "cancel", why: "unbound" });
  });

  it("gives the p to an input method that is composing, on either bracket", () => {
    for (const pending of ["[", "]"] as const) {
      expect(resolveKey("browse", key("p", { isComposing: true }), { ...ctx, pending }), pending).toBeNull();
      expect(resolveKey("browse", key("p", { keyCode: 229 }), { ...ctx, pending }), pending).toBeNull();
    }
  });

  it("is BROWSE's: INPUT never reads a prefix, and CARET/VISUAL end at the bracket", () => {
    expect(resolveKey("input", key("p"), { ...ctx, pending: "]" })).toBeNull();
    expect(resolveKey("input", key("p"), { ...ctx, pending: "[" })).toBeNull();
    for (const mode of ["caret", "visual", "vline"] as const) {
      expect(resolveKey(mode, key("]"), ctx), `${mode} ]`).toEqual({ kind: "vend", key: "]" });
      expect(resolveKey(mode, key("["), ctx), `${mode} [`).toEqual({ kind: "vend", key: "[" });
    }
  });

  it("is the pair of two brackets only: gp, zp and Ctrl+w p cancel, and a bare p is not a BROWSE key", () => {
    for (const prefix of ["g", "z", "C-w"] as const)
      expect(resolveKey("browse", key("p"), { ...ctx, pending: prefix }), `${prefix} p`).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("p"), ctx)).toBeNull();
    expect(Object.keys(FIXED_PAIRS["["]).sort()).toEqual(["[", "c", "d", "m", "p", "t"]);
    expect(Object.keys(FIXED_PAIRS["]"]).sort()).toEqual(["]", "c", "d", "m", "p", "t"]);
    // The mismatched bracket pair stays nothing, as before.
    expect(resolveKey("browse", key("]"), { ...ctx, pending: "[" })).toBeNull();
  });

  it("leaves a table pair under the same bracket alone: [b still reaches the panel table, and [p its pointer", () => {
    expect(resolveKey("browse", key("b"), { ...ctx, pending: "[", table: TABLE })).toEqual({ kind: "panel", binding: TABLE.bindings[0] });
    expect(resolveKey("browse", key("p"), { ...ctx, pending: "[", table: TABLE })).toEqual({ kind: "card-key-gone", key: "[p" });
    expect(resolveKey("browse", key("p"), { ...ctx, pending: "]", table: TABLE })).toEqual({ kind: "card-key-gone", key: "]p" });
  });

  it("names both keys in one help row, tied to resolveKey by the round trips below", () => {
    expect(BROWSE_KEYS).toContainEqual({ keys: "]p / [p", what: "Nothing: cards are on Alt-n / Alt-p now (the band says so)" });
    expect(BROWSE_KEYS).toContainEqual({
      keys: "a / d / D",
      what: "Nothing: cards are answered in card mode (Enter on the card, or Alt-n, then 1-3)",
    });
  });
});

/* `gx` -- vim's "open the link under the cursor", here the web link(s) of the
   row under the cursor. `resolveKey` only names the action, `{ kind: "open-link" }`; which links the row
   holds, and whether one opens at once or waits for a letter, is `App.tsx`'s (it has the DOM). It is a
   pair of the `g` prefix like `gf`, so the reserved-prefix rule holds for it without a line of its own. */
describe("gx: open this row's web link", () => {
  it("completes g x to the open-link action, whatever the session or a count", () => {
    expect(resolveKey("browse", key("x"), { ...ctx, pending: "g" })).toEqual({ kind: "open-link" });
    // Like `gf`: an ended session still has links to open, and a count is ignored by App, not refused here.
    expect(resolveKey("browse", key("x"), { sessionEnded: true, pending: "g" })).toEqual({ kind: "open-link" });
    expect(resolveKey("browse", key("x"), { ...ctx, pending: "g", count: 3 })).toEqual({ kind: "open-link" });
    expect(resolveKey("browse", key("x"), { ...ctx, pending: "g", turnRunning: true })).toEqual({ kind: "open-link" });
  });

  it("reads Alt and Meta on the x as the other pairs do, and Ctrl or Shift never", () => {
    for (const over of [{ altKey: true }, { metaKey: true }])
      expect(resolveKey("browse", key("x", over), { ...ctx, pending: "g" }), JSON.stringify(over)).toEqual({ kind: "open-link" });
    expect(resolveKey("browse", key("x", { ctrlKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("X", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "cancel", why: "unbound" });
  });

  it("gives the x to an input method that is composing", () => {
    expect(resolveKey("browse", key("x", { isComposing: true }), { ...ctx, pending: "g" })).toBeNull();
    expect(resolveKey("browse", key("x", { keyCode: 229 }), { ...ctx, pending: "g" })).toBeNull();
  });

  it("is a pair of g alone: zx, [x, ]x and Ctrl+w x cancel, and a bare x is not a BROWSE key", () => {
    for (const prefix of ["z", "[", "]", "C-w"] as const)
      expect(resolveKey("browse", key("x"), { ...ctx, pending: prefix }), `${prefix} x`).toEqual({ kind: "cancel", why: "unbound" });
    expect(resolveKey("browse", key("x"), ctx)).toBeNull();
    expect(Object.keys(FIXED_PAIRS.g).sort()).toEqual(["?", "d", "f", "g", "x", "y"]);
  });

  it("is BROWSE's: INPUT never reads a prefix, and CARET/VISUAL end the region on the x", () => {
    expect(resolveKey("input", key("x"), { ...ctx, pending: "g" })).toBeNull();
    for (const mode of ["caret", "visual", "vline"] as const) {
      // A region has no `gx`: its own `g` arms its own marker (`gg`), and any key it does not bind ends it.
      expect(resolveKey(mode, key("x"), { ...ctx, pending: "g" }), `${mode} g x`).toEqual({ kind: "vend", key: "x" });
      expect(resolveKey(mode, key("x"), ctx), `${mode} x`).toEqual({ kind: "vend", key: "x" });
    }
  });

  it("names the key in a help row after gf's, and reads the HINT row as reaching links too", () => {
    const keys = BROWSE_KEYS.map((row) => row.keys);
    expect(keys.indexOf("gx")).toBe(keys.indexOf("gf") + 1);
    expect(BROWSE_KEYS).toContainEqual({
      keys: "gx",
      what: "Open this row's web link (several, or a titled one: pick by letter, each shown in full)",
    });
    expect(BROWSE_KEYS).toContainEqual({ keys: "f", what: "HINT: jump anywhere in the window (links too; Enter opens one)" });
  });
});

/* `BROWSE_KEYS` may neither promise a key `resolveKey` does
   nothing with, nor leave out a key that does something. Each half is its own `it` so a failure
   names which direction broke. */
describe("the key tables' text is written for the person reading it", () => {
  it("says o does the same as i in plain words", () => {
    expect(BROWSE_KEYS).toContainEqual({ keys: "i / o", what: "Start typing, caret where you left it (o does the same as i)" });
  });

  it("carries no id of a plan step", () => {
    // A capital, a number and a small letter (`C1a`) is how a plan names its steps; no key or sentence is that.
    const tables = { BROWSE_KEYS, CARET_KEYS, VISUAL_KEYS, CARD_KEYS, REVIEW_KEYS, TASKS_KEYS, QUESTION_KEYS, PLAN_KEYS, INPUT_KEYS };
    for (const [name, table] of Object.entries(tables)) {
      for (const row of table) expect(`${row.keys} ${row.what}`, name).not.toMatch(/\b[A-Z]\d+[a-z]\b/);
    }
  });
});

describe("BROWSE_KEYS <-> resolveKey", () => {
  it("every key BROWSE_KEYS lists actually does something in resolveKey", () => {
    for (const { keys } of BROWSE_KEYS) {
      for (const token of keys.split(" / ")) {
        const { ev, pending, operator } = parseKeyToken(token);
        // `turnRunning: true` so `Ctrl+c`'s own row -- idle it resolves to nothing at all -- still
        // proves it does something, the same reason `sessionEnded` is set for `r`'s row below.
        const localCtx: KeyContext = { sessionEnded: token === "r", pending, operator, turnRunning: true };
        const result = resolveKey("browse", ev, localCtx);
        expect(result, `"${token}" (from "${keys}")`).not.toBeNull();
        // A key after a pending prefix that completes no pair resolves to `cancel` -- claimed, so
        // not `null`, yet it does nothing. A row for such a key would promise what the table refuses.
        expect(result?.kind, `"${token}" (from "${keys}") only cancels the prefix`).not.toBe("cancel");
      }
    }
  });

  /* Every candidate a person could plausibly press, checked under both endings of a session (some
     rows, like `a`/`d`/`i`, only resolve on one side of that flag). A lone `g`/digit is excluded on
     purpose: it is the first half of `gg`, or the start of a count the table spells `1-9`/`gg`, not
     as itself -- see `PanelAction`'s `pending`/`count` cases. Deleting the `y` row (the way to see
     this test fail) makes "y" resolve to `{kind:"copy"}` here with no row to match it against. */
  it("every key that does something in resolveKey is listed somewhere in BROWSE_KEYS", () => {
    const known = new Set(BROWSE_KEYS.flatMap((row) => row.keys.split(" / ")));
    const candidates: { token: string; ev: KeyLike; pending?: PendingPrefix; table?: PanelTable }[] = [
      ...("abcdefghijklmnopqrstuvwxyz".split("").map((letter) => ({ token: letter, ev: key(letter) }))),
      { token: "Enter", ev: key("Enter") },
      { token: "Escape", ev: key("Escape") },
      { token: "?", ev: key("?", { shiftKey: true }) },
      { token: "G", ev: key("G", { shiftKey: true }) },
      { token: "Y", ev: key("Y", { shiftKey: true }) },
      { token: "D", ev: key("D", { shiftKey: true }) },
      { token: "A", ev: key("A", { shiftKey: true }) },
      { token: "Ctrl+d", ev: key("d", { ctrlKey: true }) },
      { token: "Ctrl+u", ev: key("u", { ctrlKey: true }) },
      { token: "Ctrl+e", ev: key("e", { ctrlKey: true }) },
      { token: "Ctrl+y", ev: key("y", { ctrlKey: true }) },
      // A page, and the arrow keys as `j`/`k` -- each must be spelled by a row.
      { token: "Ctrl+f", ev: key("f", { ctrlKey: true }) },
      { token: "PageDown", ev: key("PageDown") },
      { token: "PageUp", ev: key("PageUp") },
      { token: "↓", ev: key("ArrowDown") },
      { token: "↑", ev: key("ArrowUp") },
      { token: "gg", ev: key("g"), pending: "g" },
      { token: "1-9", ev: key("3") },
      { token: "[[", ev: key("["), pending: "[" },
      { token: "]]", ev: key("]"), pending: "]" },
      // The next / previous waiting card -- one row, two tokens.
      { token: "]p", ev: key("p"), pending: "]" },
      { token: "[p", ev: key("p"), pending: "[" },
      { token: "Ctrl+c", ev: key("c", { ctrlKey: true }) },
      { token: "/", ev: key("/") },
      { token: ":", ev: key(":", { shiftKey: true }) },
      { token: "N", ev: key("N", { shiftKey: true }) },
      { token: "F1", ev: key("F1") },
      { token: "g?", ev: key("?", { shiftKey: true }), pending: "g" },
      { token: "zi", ev: key("i"), pending: "z" },
      { token: "Ctrl+i", ev: key("i", { ctrlKey: true }) },
      { token: "Ctrl+o", ev: key("o", { ctrlKey: true }) },
      { token: "zh", ev: key("h"), pending: "z" },
      { token: "zl", ev: key("l"), pending: "z" },
      // The six pairs beyond `zh`/`zl` -- each a row of `FIXED_PAIRS`, so each must
      // be spelled by a BROWSE_KEYS row (`zt / zz / zb`, `za / zo / zc`).
      { token: "zt", ev: key("t"), pending: "z" },
      { token: "zz", ev: key("z"), pending: "z" },
      { token: "zb", ev: key("b"), pending: "z" },
      { token: "za", ev: key("a"), pending: "z" },
      { token: "zo", ev: key("o"), pending: "z" },
      { token: "zc", ev: key("c"), pending: "z" },
      { token: "gf", ev: key("f"), pending: "g" },
      // Open this row's web link -- a row of `BROWSE_KEYS`, beside `gf`'s.
      { token: "gx", ev: key("x"), pending: "g" },
      // The four pairs `Ctrl+w` completes -- each spelled by the one row's tokens.
      { token: "Ctrl+w h", ev: key("h"), pending: "C-w" },
      { token: "Ctrl+w j", ev: key("j"), pending: "C-w" },
      { token: "Ctrl+w k", ev: key("k"), pending: "C-w" },
      { token: "Ctrl+w l", ev: key("l"), pending: "C-w" },
      { token: "Ctrl+g", ev: key("g", { ctrlKey: true }) },
      // Card mode's way in.
      { token: "Alt-n", ev: key("n", { altKey: true }) },
      { token: "Alt-p", ev: key("p", { altKey: true }) },
      // A key named only by the panel's own which-key table: the overlay's new section
      // names it, not BROWSE_KEYS, so it must resolve without needing a row here.
      { token: "[b", ev: key("b"), pending: "[", table: TABLE },
    ];
    for (const sessionEnded of [false, true]) {
      for (const { token, ev, pending, table } of candidates) {
        const result = resolveKey("browse", ev, { sessionEnded, pending, table, turnRunning: true });
        if (result === null) continue;
        // `pending`/`count` are intermediate results -- claimed, but not yet the thing the key does.
        // A candidate the table spells explicitly (`1-9`, `[[`, `]]`) is checked like everything
        // else; a bare letter or digit that merely STARTS one of those (a lone `g`, `[`, `]`, `3`)
        // is skipped, the same as `gg`'s own first `g` always was.
        if ((result.kind === "pending" || result.kind === "operator" || result.kind === "count") && !known.has(token)) continue;
        // A table-resolved key is listed by the overlay's own panel section, never here.
        if (result.kind === "panel") continue;
        // `Esc` while a turn runs is a transient reminder, not a discoverable key -- the ?
        // overlay promises "these keys do this", and Esc genuinely does nothing except flash
        // while a reply is in flight (`turnRunning: true` here is what surfaces it at all).
        if (result.kind === "esc-blocked") continue;
        expect(known.has(token), `"${token}" (sessionEnded=${sessionEnded}) resolves to ${JSON.stringify(result)} but no BROWSE_KEYS row spells it`).toBe(true);
      }
    }
  });
});

/** VISUAL/V-LINE's own token parser, mirroring `parseKeyToken` above but for the shape `VISUAL_KEYS`
 *  rows actually take: region-local g pairs, `"1-9"` a representative digit, `"Esc"` the display
 *  spelling of the real `key: "Escape"`, `"Ctrl+x"` -> Ctrl held with `x` (the
 *  CARET_KEYS/VISUAL_KEYS "Ctrl+e / Ctrl+y" row needs the modifier, unlike the
 *  plain-letter rows), and every bare uppercase letter or `?` carries Shift, the same reason
 *  `parseKeyToken` does. */
function parseVisualToken(token: string): KeyLike {
  if (token === "Esc") return key("Escape");
  if (token === "1-9") return key("3");
  // `gg` is a two-key sequence (two presses); the round-trip tests below only need the FIRST
  // press here (which arms the region-local pending marker, a non-null result) -- `gg`'s own full
  // resolution is checked directly, by name, alongside `G`.
  if (token === "gg" || token === "gf") return key("g");
  if (token.startsWith("Ctrl+")) return key(token.slice("Ctrl+".length), { ctrlKey: true });
  if (/^[A-Z?]$/.test(token)) return key(token, { shiftKey: true });
  return key(token);
}

describe("VISUAL_KEYS <-> resolveKey", () => {
  it("every key VISUAL_KEYS lists actually does something in either VISUAL or V-LINE", () => {
    for (const { keys } of VISUAL_KEYS) {
      for (const token of keys.split(" / ")) {
        const ev = parseVisualToken(token);
        expect(resolveKey("visual", ev, ctx), `"${token}" (from "${keys}") in visual`).not.toBeNull();
        expect(resolveKey("vline", ev, ctx), `"${token}" (from "${keys}") in vline`).not.toBeNull();
      }
    }
  });

  /* Every candidate a person could plausibly press in VISUAL. Unlike BROWSE, an unbound plain key
     is not "nothing" here -- `resolveVisualKey`'s own `default` branch claims it as `vend` (since
     ANY key not in this table's own set ends the region) -- so this direction is checked
     differently: every letter that VISUAL_KEYS does NOT list must still come back as `vend`, never
     as one of the table's own named actions, and every key the table DOES list must come back as
     something else. `g` is excluded from the loop: it is not itself a VISUAL_KEYS row (only `gg`,
     the two-key sequence, is), and a lone `g` arms the region-local pending marker (`{kind:
     "pending", prefix: "g"}`) rather than ending the region -- checked on its own, below. */
  it("every other plain letter ends VISUAL (vend) rather than doing one of VISUAL_KEYS's own things", () => {
    const known = new Set(VISUAL_KEYS.flatMap((row) => row.keys.split(" / ")));
    for (const letter of "abcdefhijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ".split("")) {
      if (known.has(letter)) continue;
      const ev = /[A-Z]/.test(letter) ? key(letter, { shiftKey: true }) : key(letter);
      const result = resolveKey("visual", ev, ctx);
      expect(result, `"${letter}"`).toEqual({ kind: "vend", key: letter });
    }
  });

  it("a lone g arms the region-local pending marker rather than ending the region", () => {
    expect(resolveKey("visual", key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey("vline", key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
  });

  it("gg places the caret at the list's first selectable character", () => {
    expect(resolveKey("visual", key("g"), { ...ctx, pending: "g" })).toEqual({ kind: "vmove", motion: "gg" });
    expect(resolveKey("visual", key("G", { shiftKey: true }), ctx)).toEqual({ kind: "vmove", motion: "G" });
  });

  it("gv is reserved: does nothing, dropping the pending g rather than starting VISUAL", () => {
    expect(resolveKey("visual", key("v"), { ...ctx, pending: "g" })).toBeNull();
  });

  it("> quotes the selection into the draft", () => {
    expect(resolveKey("visual", key(">", { shiftKey: true }), ctx)).toEqual({ kind: "vquote" });
    expect(resolveKey("vline", key(">", { shiftKey: true }), ctx)).toEqual({ kind: "vquote" });
  });

  it("VISUAL's own key or Esc goes back to CARET (vback); the other key switches (vtoggle)", () => {
    expect(resolveKey("visual", key("v"), ctx)).toEqual({ kind: "vback" });
    expect(resolveKey("visual", key("V", { shiftKey: true }), ctx)).toEqual({ kind: "vtoggle", line: true });
    expect(resolveKey("visual", key("Escape"), ctx)).toEqual({ kind: "vback" });
    expect(resolveKey("vline", key("V", { shiftKey: true }), ctx)).toEqual({ kind: "vback" });
    expect(resolveKey("vline", key("v"), ctx)).toEqual({ kind: "vtoggle", line: false });
    expect(resolveKey("vline", key("Escape"), ctx)).toEqual({ kind: "vback" });
  });
});

describe("CARET_KEYS <-> resolveKey", () => {
  it("every key CARET_KEYS lists actually does something in CARET", () => {
    for (const { keys } of CARET_KEYS) {
      for (const token of keys.split(" / ")) {
        const ev = parseVisualToken(token);
        expect(resolveKey("caret", ev, ctx), `"${token}" (from "${keys}") in caret`).not.toBeNull();
      }
    }
  });

  it("every other plain letter ends CARET (vend), g arms the pending gg marker instead", () => {
    const known = new Set(CARET_KEYS.flatMap((row) => row.keys.split(" / ")));
    for (const letter of "abcdefhijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ".split("")) {
      if (known.has(letter)) continue;
      const ev = /[A-Z]/.test(letter) ? key(letter, { shiftKey: true }) : key(letter);
      const result = resolveKey("caret", ev, ctx);
      expect(result, `"${letter}"`).toEqual({ kind: "vend", key: letter });
    }
    expect(resolveKey("caret", key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
  });

  it("v/V from CARET always start a selection mode (vtoggle), never vback", () => {
    expect(resolveKey("caret", key("v"), ctx)).toEqual({ kind: "vtoggle", line: false });
    expect(resolveKey("caret", key("V", { shiftKey: true }), ctx)).toEqual({ kind: "vtoggle", line: true });
  });

  it("Esc ends CARET (vend), back to BROWSE -- not vback", () => {
    expect(resolveKey("caret", key("Escape"), ctx)).toEqual({ kind: "vend", key: "Escape" });
  });

  it("idle Ctrl+c in CARET is claimed (vswallow), not left to the engine's native copy", () => {
    expect(resolveKey("caret", key("c", { ctrlKey: true }), ctx)).toEqual({ kind: "vswallow" });
    expect(resolveKey("caret", key("c", { ctrlKey: true }), { ...ctx, turnRunning: true })).toEqual({ kind: "interrupt" });
  });

  it("o and y are VISUAL-only, not bound in CARET", () => {
    expect(resolveKey("caret", key("o"), ctx)).toEqual({ kind: "vend", key: "o" });
    expect(resolveKey("caret", key("y"), ctx)).toEqual({ kind: "vend", key: "y" });
  });
});

/* CARET/VISUAL/V-LINE handle Ctrl+e/Ctrl+y through `resolveRegionModifierKey`.
   These keys scroll by one line using BROWSE's `scroll-line` action. Region modes return
   before BROWSE's chord handling, so they need their own path to that action. */
describe("Ctrl+e/Ctrl+y scroll the region instead of vswallow", () => {
  it.each([
    ["caret", "e", 1],
    ["caret", "y", -1],
    ["visual", "e", 1],
    ["visual", "y", -1],
    ["vline", "e", 1],
    ["vline", "y", -1],
  ] as const)("%s: Ctrl+%s resolves to scroll-line (delta=%d), not vswallow", (mode, letter, delta) => {
    expect(resolveKey(mode, key(letter, { ctrlKey: true }), ctx)).toEqual({ kind: "scroll-line", delta });
  });

  it("every other Ctrl/Alt/Meta/Super/Hyper/AltGraph chord in the region is still vswallow", () => {
    expect(resolveKey("caret", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "vswallow" });
    expect(resolveKey("visual", key("d", { ctrlKey: true }), ctx)).toEqual({ kind: "vswallow" });
    expect(resolveKey("vline", key("e", { ctrlKey: true, shiftKey: true }), ctx)).toEqual({ kind: "vswallow" });
  });

  it("idle Ctrl+c in CARET is still claimed (vswallow), not mistaken for the new Ctrl+e/Ctrl+y rule", () => {
    expect(resolveKey("caret", key("c", { ctrlKey: true }), ctx)).toEqual({ kind: "vswallow" });
  });

  it("CARET_KEYS and VISUAL_KEYS both list Ctrl+e / Ctrl+y now, and the search row ends the selection", () => {
    const caretRow = CARET_KEYS.find((row) => row.keys === "Ctrl+e / Ctrl+y");
    const visualRow = VISUAL_KEYS.find((row) => row.keys === "Ctrl+e / Ctrl+y");
    expect(caretRow, "CARET_KEYS should list Ctrl+e / Ctrl+y").toBeDefined();
    expect(visualRow, "VISUAL_KEYS should list Ctrl+e / Ctrl+y").toBeDefined();
    const caretHelp = CARET_KEYS.find((row) => row.keys === "/ / ?")!.what;
    const visualHelp = VISUAL_KEYS.find((row) => row.keys === "/ / ?")!.what;
    expect(caretHelp).toContain("search forward / backward");
    expect(visualHelp).toContain("search forward / backward");
  });
});

/* The rule "a key with Ctrl/Alt/Meta/Super/AltGraph is swallowed
   and VISUAL stays" had no test -- `vswallow` replaced by `null` passed the whole suite, and `null`
   lets the key through unprevented to whatever the engine does with it by default. Each chord comes
   back as `vswallow` in both modes, never a motion (`Alt+j` must not move the caret as `j` would)
   and never its BROWSE meaning (`Ctrl+o` must not toggle the detailed view, which re-renders rows
   under the selection). `Ctrl+c` is the one exception and is pinned in the freeze fixture. */
describe("a modified key in VISUAL is swallowed, VISUAL stays", () => {
  it.each([
    ["Ctrl+o", key("o", { ctrlKey: true })],
    ["Ctrl+g", key("g", { ctrlKey: true })],
    ["Ctrl+d", key("d", { ctrlKey: true })],
    ["Alt+j", key("j", { altKey: true })],
    ["Alt+y", key("y", { altKey: true })],
    ["Meta+l", key("l", { metaKey: true })],
    ["Super+a", key("a", { superKey: true })],
    ["Hyper+d", key("d", { hyperKey: true })],
    ["AltGraph+e", key("e", { altGraphKey: true })],
    ["Ctrl+Shift+V", key("V", { ctrlKey: true, shiftKey: true })],
  ] as const)("%s in VISUAL and in V-LINE is vswallow", (_name, ev) => {
    expect(resolveKey("visual", ev, ctx)).toEqual({ kind: "vswallow" });
    expect(resolveKey("vline", ev, ctx)).toEqual({ kind: "vswallow" });
  });

  it("Ctrl+c stays an exception: interrupt while a turn runs, unclaimed idle -- never vswallow", () => {
    const ctrlC = key("c", { ctrlKey: true });
    expect(resolveKey("visual", ctrlC, { ...ctx, turnRunning: true })).toEqual({ kind: "interrupt" });
    expect(resolveKey("visual", ctrlC, ctx)).toBeNull();
    // With any other modifier as well it is an ordinary modified key again.
    expect(resolveKey("visual", key("c", { ctrlKey: true, altKey: true }), ctx)).toEqual({ kind: "vswallow" });
  });
});

describe("v / V entry reads isPlainAnswerKey", () => {
  it("a plain v starts CARET, Shift+V starts V-LINE directly", () => {
    expect(resolveKey("browse", key("v"), ctx)).toEqual({ kind: "caret" });
    expect(resolveKey("browse", key("V", { shiftKey: true }), ctx)).toEqual({ kind: "visual", line: true });
  });

  /* The entry rows checked only `ctrlKey`, so Alt+v (reproduced: data-mode
     "visual") and every other modified chord started a mode. Each must come back exactly as it did
     before VISUAL existed: unclaimed. */
  it.each([
    ["Alt", { altKey: true }],
    ["Meta", { metaKey: true }],
    ["Super", { superKey: true }],
    ["Hyper", { hyperKey: true }],
    ["AltGraph", { altGraphKey: true }],
    ["Ctrl", { ctrlKey: true }],
  ] as const)("%s+v, and Shift+V with the same modifier, start nothing", (_name, over) => {
    expect(resolveKey("browse", key("v", over), ctx)).toBeNull();
    expect(resolveKey("browse", key("V", { ...over, shiftKey: true }), ctx)).toBeNull();
  });
});

describe("the ? keymap tables", () => {
  it("are each non-empty and free of duplicate keys", () => {
    for (const table of [BROWSE_KEYS, INPUT_KEYS, CARET_KEYS, VISUAL_KEYS]) {
      expect(table.length).toBeGreaterThan(0);
      expect(new Set(table.map((row) => row.keys)).size).toBe(table.length);
    }
  });
});

/* `isPlainAnswerKey` is the one predicate this switch's a/d/D cases and
   `App.tsx`'s bypass-confirm `y` now both call, so the card-answer modifier rule and App.tsx's own
   fix for the same class of bug on the bypass `y` read one definition. Tested directly, not just
   through `resolveKey`, so a future caller of either
   side can trust the contract without re-deriving it from the switch statements above. */
describe("panelEntryKey: the key that brings the keyboard into the panel, from the window keys the ? sheet lists", () => {
  const FULL_WINDOW = [
    { keys: "Ctrl+h / Ctrl+l", what: "Module left / right" },
    { keys: "Ctrl+k", what: "Module above" },
  ];
  it("is the right-hand key of the module-move row", () => {
    expect(panelEntryKey(FULL_WINDOW, false)).toBe("Ctrl+l");
    expect(panelEntryKey([{ keys: "Alt+h / Alt+l", what: "Module left / right" }], false)).toBe("Alt+l");
  });
  it("is null in a companion window, where the window manager decides, whatever its one root row says", () => {
    expect(panelEntryKey(FULL_WINDOW, true)).toBeNull();
    expect(panelEntryKey([{ keys: "Ctrl+h / Ctrl+l", what: "leave the panel (your window manager moves focus)" }], false)).toBeNull();
  });
  it("is null before the keymap arrives, and for a row it cannot read", () => {
    expect(panelEntryKey([], false)).toBeNull();
    expect(panelEntryKey([{ keys: "Ctrl+l", what: "Module left / right" }], false)).toBeNull();
  });
});

describe("isPlainAnswerKey", () => {
  it("is true for a bare key, and Shift alone does not disqualify it", () => {
    expect(isPlainAnswerKey(key("a"))).toBe(true);
    expect(isPlainAnswerKey(key("D", { shiftKey: true }))).toBe(true);
  });

  it("is false with Ctrl, Alt, or Meta held", () => {
    expect(isPlainAnswerKey(key("a", { ctrlKey: true }))).toBe(false);
    expect(isPlainAnswerKey(key("a", { altKey: true }))).toBe(false);
    expect(isPlainAnswerKey(key("a", { metaKey: true }))).toBe(false);
  });

  it("is false with Super or Hyper held", () => {
    expect(isPlainAnswerKey(key("a", { superKey: true }))).toBe(false);
  });

  /* `superKey` above reports Super and Hyper together (that is what
     `hasSuperOrHyper` itself checks for), so it alone cannot catch `hasSuperOrHyper` narrowing to
     "Super only" -- confirmed by mutation: that exact change leaves the test above green. This is a
     direct, independent oracle on `isPlainAnswerKey` (not routed through `resolveKey`, which would
     just call the same broken `hasSuperOrHyper` to compute its own "expected" value and agree with
     the bug), for Hyper alone. */
  it("is false with Hyper held alone, not only together with Super", () => {
    expect(isPlainAnswerKey(key("a", { hyperKey: true }))).toBe(false);
  });

  /* AltGr is a level-3 shift key, not one of
     the four modifiers that refuse an answer (Alt, Meta, Super, Hyper) -- `getModifierState("Super"/
     "Hyper")` is the only signal read for Super/Hyper, and AltGraph once had no analogous check at
     all, so a key typed while
     holding AltGr (rather than composed by it -- see `typingGuard.ts`'s own `MODIFIER_KEYS`, which
     already treats a BARE AltGraph press as a modifier, not a typed key) answered a card or
     confirmed bypass like a bare key. Not verified against real WebKitGTK, the same caveat every
     other `getModifierState` read here carries. */
  it("is false with AltGraph held", () => {
    expect(isPlainAnswerKey(key("a", { altGraphKey: true }))).toBe(false);
  });

  it("is false while an input method is composing, by either signal", () => {
    expect(isPlainAnswerKey(key("a", { isComposing: true }))).toBe(false);
    expect(isPlainAnswerKey(key("a", { keyCode: 229 }))).toBe(false);
  });
});

/** Nothing so far
 *  actually held `resolveKey`'s own `case "a"/"d":` and the `Shift+D` arm to routing their decision
 *  through `isPlainAnswerKey`, clause by clause, rather than a same-shaped hand-written check --
 *  three mutations at those two call sites (reverting `case "a"/"d":` to its earlier form,
 *  `if (event.altKey || event.metaKey || hasSuperOrHyper(event)) return null;`; reverting the
 *  `Shift+D` arm to its earlier hand-written list; or dropping just the Ctrl clause from the
 *  `Shift+D` arm) each left every test above, and `App.test.tsx`'s h3/h3b, green. This computes
 *  `isPlainAnswerKey` on the exact event `resolveKey` is given and checks the two never disagree,
 *  modifier by modifier -- Super and Hyper each alone (the `superKey` shorthand above reports BOTH
 *  at once, so it alone cannot tell a Super-only regression from a Hyper-only one), and a real
 *  Ctrl+Shift+D (`key: "D"`, `ctrlKey: true` -- not the existing `key("d", { ctrlKey: true, shiftKey:
 *  true })` case above, whose lowercase `key` never reaches the `Shift+D` arm's own `event.key ===
 *  "D"` check at all, so it never exercised this). `d`'s own `Ctrl` case is left out of its list on
 *  purpose: Ctrl+d is a different, deliberate chord (half-page scroll, pinned above) claimed before
 *  the switch is ever reached, not a modifier the switch itself refuses.
 *
 *  What this matrix cannot catch, confirmed by mutation: it derives its own "expected" value from
 *  calling the real `isPlainAnswerKey`, so a bug inside `isPlainAnswerKey` itself (e.g.
 *  `hasSuperOrHyper` narrowed to check only "Super") computes the same wrong answer on both sides and
 *  the row still agrees with itself. `isPlainAnswerKey`'s own describe block above pins that directly
 *  with a hardcoded `false`, not derived from anything under test; `App.test.tsx`'s h3 table pins it a
 *  third way, against a hardcoded absence of `confirm_bypass`. */
type ModifierCase = [
  string,
  Partial<{
    ctrlKey: boolean;
    altKey: boolean;
    metaKey: boolean;
    superKey: boolean;
    hyperKey: boolean;
    altGraphKey: boolean;
    isComposing: boolean;
    keyCode: number;
  }>,
];
const MODIFIER_CASES: ModifierCase[] = [
  ["bare", {}],
  ["Ctrl", { ctrlKey: true }],
  ["Alt", { altKey: true }],
  ["Meta", { metaKey: true }],
  ["Super alone", { superKey: true }],
  ["Hyper alone", { hyperKey: true }],
  ["AltGraph", { altGraphKey: true }],
  ["composing", { isComposing: true }],
  ["keyCode 229", { keyCode: 229 }],
];

describe("resolveKey's a/d/Shift+D agree with isPlainAnswerKey on every modifier it reads", () => {
  it.each(MODIFIER_CASES)("a: %s", (_name, mod) => {
    const ev = key("a", mod);
    const expected = isPlainAnswerKey(ev) ? { kind: "card-key-gone", key: "a" } : null;
    expect(resolveKey("browse", ev, ctx)).toEqual(expected);
  });

  it.each(MODIFIER_CASES.filter(([name]) => name !== "Ctrl"))("d: %s", (_name, mod) => {
    const ev = key("d", mod);
    const expected = isPlainAnswerKey(ev) ? { kind: "card-key-gone", key: "d" } : null;
    expect(resolveKey("browse", ev, ctx)).toEqual(expected);
  });

  it.each(MODIFIER_CASES)("Shift+D: %s", (_name, mod) => {
    const ev = key("D", { ...mod, shiftKey: true });
    const expected = isPlainAnswerKey(ev) ? { kind: "card-key-gone", key: "D" } : null;
    expect(resolveKey("browse", ev, ctx)).toEqual(expected);
  });
});

describe("pluginKeysHelp: open_keymap's plugin section", () => {
  it("keeps whether the page declared", () => {
    expect(pluginKeysHelp({ title: "Snotra", declared: true, rows: [] })).toEqual({ title: "Snotra", declared: true, rows: [] });
    expect(pluginKeysHelp({ title: "Snotra", declared: false, rows: [] })).toEqual({ title: "Snotra", declared: false, rows: [] });
  });

  it("reads a missing declared as not declared, and refuses one that is not a boolean", () => {
    expect(pluginKeysHelp({ title: "Snotra", rows: [] })).toEqual({ title: "Snotra", declared: false, rows: [] });
    expect(pluginKeysHelp({ title: "Snotra", declared: "yes", rows: [] })).toBeNull();
  });
});


describe("gf in the region modes", () => {
  it.each(["caret", "visual", "vline"] as const)("resolves gf and gg in %s, leaving f alone unbound", (mode) => {
    const context = { sessionEnded: false, turnRunning: false };
    expect(resolveKey(mode, key("g"), context)).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey(mode, key("f"), { ...context, pending: "g" })).toEqual({ kind: "vopen-path" });
    expect(resolveKey(mode, key("g"), { ...context, pending: "g" })).toEqual({ kind: "vmove", motion: "gg" });
    expect(resolveKey(mode, key("f"), context)?.kind).toBe("vend");
  });
});


it("keeps the path choice alphabet in sync with Rust", () => {
  // panel/src/path_lookup.rs PATH_PICK_MAX bounds the same letter picker.
  expect(HINT_ALPHABET.length).toBe(14);
});

/* Card mode's way in: `Alt+n` / `Alt+p`, with Alt alone held, in BROWSE and INPUT and from CARET and VISUAL, ahead of
   every pending prefix and count (the page drops those and says so) and of the regions' modifier swallow (the page
   ends the region first). Which card, and whether one waits, is the page's. */
describe("Alt-n / Alt-p: card mode", () => {
  const modes = ["browse", "input", "caret", "visual", "vline"] as const;
  it("is card-mode +1 / -1 in every mode the panel has keys in", () => {
    for (const mode of modes) {
      expect(resolveKey(mode, key("n", { altKey: true }), ctx), `${mode} Alt+n`).toEqual({ kind: "card-mode", delta: 1 });
      expect(resolveKey(mode, key("p", { altKey: true }), ctx), `${mode} Alt+p`).toEqual({ kind: "card-mode", delta: -1 });
    }
  });

  it("comes ahead of a pending prefix and a count", () => {
    for (const pending of ["g", "z", "[", "]", "C-w"] as const) {
      expect(resolveKey("browse", key("n", { altKey: true }), { ...ctx, pending }), `${pending} Alt+n`).toEqual({ kind: "card-mode", delta: 1 });
      expect(resolveKey("browse", key("p", { altKey: true }), { ...ctx, pending }), `${pending} Alt+p`).toEqual({ kind: "card-mode", delta: -1 });
    }
    expect(resolveKey("browse", key("n", { altKey: true }), { ...ctx, count: 3 })).toEqual({ kind: "card-mode", delta: 1 });
    expect(resolveKey("visual", key("n", { altKey: true }), { ...ctx, pending: "g", count: 3 })).toEqual({ kind: "card-mode", delta: 1 });
    // On an ended session too: the page says no card waits.
    expect(resolveKey("browse", key("n", { altKey: true }), { sessionEnded: true })).toEqual({ kind: "card-mode", delta: 1 });
  });

  it("reads the letter case-blind (Caps Lock), and nothing else held", () => {
    expect(resolveKey("input", key("N", { altKey: true }), ctx)).toEqual({ kind: "card-mode", delta: 1 });
    expect(resolveKey("browse", key("P", { altKey: true }), ctx)).toEqual({ kind: "card-mode", delta: -1 });
    const others = [
      { shiftKey: true },
      { ctrlKey: true },
      { metaKey: true },
      { superKey: true },
      { hyperKey: true },
      { altGraphKey: true },
      { isComposing: true },
      { keyCode: 229 },
    ];
    for (const over of others) {
      const ev = key(over.shiftKey ? "N" : "n", { altKey: true, ...over });
      expect(cardModeDelta(ev), JSON.stringify(over)).toBeNull();
      for (const mode of modes) expect(resolveKey(mode, ev, ctx)?.kind, `${mode} ${JSON.stringify(over)}`).not.toBe("card-mode");
    }
    // Without Alt it is the plain letter.
    expect(cardModeDelta(key("n"))).toBeNull();
    expect(resolveKey("browse", key("n"), ctx)).toEqual({ kind: "search-next", delta: 1 });
    expect(resolveKey("input", key("n"), ctx)).toBeNull();
  });

  it("names the chord in BROWSE_KEYS and INPUT_KEYS", () => {
    const row = { keys: "Alt-n / Alt-p", what: "The next / previous waiting card, in card mode (then 1-3 answers it)" };
    expect(BROWSE_KEYS).toContainEqual(row);
    expect(INPUT_KEYS).toContainEqual(row);
  });
});

/* `CARD_KEYS` (the sheet's "Answering a card") may promise only keys card mode acts on: each token, pressed in card
   mode armed on a card with a saved-rule offer, comes back as something other than a refusal. */
describe("CARD_KEYS <-> cardKey", () => {
  const armed = () =>
    notePaint(
      enterCardMode(
        { permissionId: "p1", tab: 1 },
        { mode: "browse", cursorKey: null, caret: null },
        { answers: ANSWERS_WITH_RULE, approvable: true, takesReason: true, noReasonFlash: "" },
        0,
      ),
      0,
    );
  const press = (token: string) => {
    const at = 10_000;
    const base = { repeat: false, replayed: false, pressedAt: at };
    if (token === "←") return { ...key("ArrowLeft"), ...base };
    if (token === "→") return { ...key("ArrowRight"), ...base };
    if (token === "↓") return { ...key("ArrowDown"), ...base };
    if (token === "↑") return { ...key("ArrowUp"), ...base };
    if (token === "Esc") return { ...key("Escape"), ...base };
    const alt = /^Alt-(.)$/.exec(token);
    if (alt) return { ...key(alt[1], { altKey: true }), ...base };
    if (token.startsWith("Ctrl+")) return { ...key(token.slice(5), { ctrlKey: true }), ...base };
    if (token === "^" || token === "$") return { ...key(token, { shiftKey: true }), ...base };
    return { ...key(token), ...base };
  };
  it("every key CARD_KEYS lists is one card mode acts on", () => {
    for (const { keys, what } of CARD_KEYS) {
      const tokens = keys.split(" / ");
      // The arrows a row names in its words are its keys too.
      for (const extra of ["←", "→", "↓", "↑"]) if (what.includes(extra)) tokens.push(extra);
      for (const token of tokens) {
        // Enter answers the highlighted button: highlight one first, as a person would.
        const s = token === "Enter" ? cardKey(armed(), { ...press("l"), pressedAt: 0 }).state : armed();
        const { intent } = cardKey(s, press(token));
        expect(intent.kind, `"${token}" (from "${keys}")`).not.toBe("refuse");
        expect(intent.kind, `"${token}" (from "${keys}")`).not.toBe("type");
      }
    }
  });
});

describe("gd", () => {
  it("opens the BROWSE row, including Alt+d after g", () => {
    for (const altKey of [false, true]) {
      expect(resolveKey("browse", key("d", { altKey }), { ...ctx, pending: "g" })).toEqual({ kind: "go-definition" });
    }
  });
  it.each(["caret", "visual", "vline"] as const)("looks up the %s target", (mode) => {
    expect(resolveKey(mode, key("g"), ctx)).toEqual({ kind: "pending", prefix: "g" });
    expect(resolveKey(mode, key("d"), { ...ctx, pending: "g" })).toEqual({ kind: "vgo-definition" });
  });
});

describe("directional search, help and jump keys", () => {
  const ctx = { sessionEnded: false };
  it.each(["browse", "input", "caret", "visual", "vline"] as const)("F1 opens help in %s", (mode) => {
    expect(resolveKey(mode, key("F1"), ctx)).toEqual({ kind: "keymap" });
    for (const over of [{ ctrlKey: true }, { shiftKey: true }, { altKey: true }, { metaKey: true }, { superKey: true }, { isComposing: true }, { keyCode: 229 }]) {
      expect(resolveKey(mode, key("F1", over), ctx)?.kind).not.toBe("keymap");
    }
  });
  it.each(["browse", "caret", "visual", "vline"] as const)("/ and ? search in %s", (mode) => {
    const kind = mode === "browse" ? "search" : "vsearch";
    expect(resolveKey(mode, key("/"), ctx)).toEqual({ kind, dir: 1 });
    expect(resolveKey(mode, key("?", { shiftKey: true }), ctx)).toEqual({ kind, dir: -1 });
  });
  it("reserves Ctrl+o/i for BROWSE jumps and keeps INPUT Ctrl+o detailed", () => {
    expect(resolveKey("browse", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "jump-older" });
    expect(resolveKey("browse", key("i", { ctrlKey: true }), ctx)).toEqual({ kind: "jump-newer" });
    expect(resolveKey("input", key("o", { ctrlKey: true }), ctx)).toEqual({ kind: "detailed" });
    expect(resolveKey("input", key("i", { ctrlKey: true }), ctx)).toBeNull();
    expect(resolveKey("browse", key("Tab", { ctrlKey: true }), ctx)).toBeNull();
    for (const k of ["o", "i"]) expect(resolveKey("browse", key(k, { ctrlKey: true, shiftKey: true }), ctx)).toBeNull();
  });
  it("g? accepts Shift and zi opens detailed", () => {
    expect(resolveKey("browse", key("?", { shiftKey: true }), { ...ctx, pending: "g" })).toEqual({ kind: "keymap" });
    expect(resolveKey("browse", key("i"), { ...ctx, pending: "z" })).toEqual({ kind: "detailed" });
    expect(resolveKey("browse", key("i", { altKey: true }), { ...ctx, pending: "z" })).toEqual({ kind: "detailed" });
  });
});


describe("the yank operator grammar", () => {
  function sequence(keys: string) {
    let context: KeyContext = { sessionEnded: false };
    let action: ReturnType<typeof resolveKey> = null;
    for (const letter of keys) {
      action = resolveKey("browse", key(letter, { shiftKey: /[A-Z{}]/.test(letter) }), context);
      context = { sessionEnded: false, operator: action?.kind === "operator" ? action.op : null,
        pending: action?.kind === "pending" ? action.prefix : null,
        count: action?.kind === "count" ? (context.count ?? 0) * 10 + action.digit : null };
    }
    return action;
  }
  it("arms y without copying", () => expect(sequence("y")).toEqual({ kind: "operator", op: { op: "y", count: null, scope: null, prefix: null } }));
  it.each([["yy", 1], ["3yy", 3], ["y3y", 3], ["Y", 1]] as const)("%s copies rows", (keys, count) => expect(sequence(keys)).toEqual({ kind: "yank", what: "rows", count }));
  it.each([["y3j", "j", 3], ["ygg", "gg", null], ["y[[", "[[", null], ["y]]", "]]", null], ["yG", "G", null], ["y}", "}", null], ["yk", "k", null]] as const)("%s copies through its motion", (keys, motion, count) => expect(sequence(keys)).toEqual({ kind: "yank", what: "motion", motion, count }));
  it.each([["2y3j", "j", 6], ["y10j", "j", 10], ["3y2k", "k", 6], ["2y3G", "G", 6], ["2yG", "G", 2], ["2y3gg", "gg", 6]] as const)(
    "%s multiplies the counts before and after y", (keys, motion, count) => expect(sequence(keys)).toEqual({ kind: "yank", what: "motion", motion, count }));
  it("2y3y copies six rows, and 2y0 cancels", () => {
    expect(sequence("2y3y")).toEqual({ kind: "yank", what: "rows", count: 6 });
    expect(sequence("2y0")).toEqual({ kind: "cancel", why: "unbound" });
  });
  it.each([["yio", "i", "o"], ["ya`", "a", "`"], ["gy", "i", "`"]] as const)("%s copies an object", (keys, scope, object) => expect(sequence(keys)).toEqual({ kind: "yank", what: "object", scope, object }));
  it.each(["w", "W", "s", "p"])("yi%s requires the caret", (object) => expect(sequence(`yi${object}`)).toEqual({ kind: "yank-refused", flash: `i${object}: needs the caret — v, then move, then y` }));
  it("an unknown key cancels silently", () => expect(sequence("yx")).toEqual({ kind: "cancel", why: "unbound" }));
  it.each([null, "i"] as const)("Ctrl+c keeps interrupting with y pending (scope %s)", (scope) => {
    const operator = { op: "y" as const, count: null, scope, prefix: null };
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, operator, turnRunning: true })).toEqual({ kind: "interrupt" });
    expect(resolveKey("browse", key("c", { ctrlKey: true }), { ...ctx, operator, turnRunning: false })).toEqual({ kind: "cancel", why: "unbound" });
  });
  it.each([{ altKey: true }, { metaKey: true }, { altKey: true, ctrlKey: true, getModifierState: (name: string) => name === "AltGraph" }])("layout brackets complete y motions with %j", (modifiers) => {
    for (const bracket of ["[", "]"] as const) {
      const op = { op: "y" as const, count: 2, scope: null, prefix: null };
      expect(resolveKey("browse", { ...key(bracket), ...modifiers }, { ...ctx, operator: op })).toEqual({ kind: "operator", op: { ...op, prefix: bracket } });
      expect(resolveKey("browse", { ...key(bracket), ...modifiers }, { ...ctx, operator: { ...op, prefix: bracket } })).toEqual({ kind: "yank", what: "motion", motion: bracket + bracket, count: 2 });
    }
    for (const brace of ["{", "}"]) expect(resolveKey("browse", { ...key(brace, { shiftKey: true }), ...modifiers }, { ...ctx, operator: { op: "y", count: null, scope: null, prefix: null } })).toEqual({ kind: "yank", what: "motion", motion: brace, count: null });
  });
  it.each([key("Escape"), key("Tab", { shiftKey: true }), key("Enter"), key(" "), key("a", { ctrlKey: true })])("cancels on %j", (ev) => {
    expect(resolveKey("browse", ev, { sessionEnded: false, operator: { op: "y", count: null, scope: null, prefix: null } })).toEqual({ kind: "cancel", why: "unbound" });
  });
  it.each(["n", "p"])("Alt+%s drops the operator and resolves as idle", (letter) => {
    const ev = key(letter, { altKey: true });
    expect(resolveKey("browse", ev, { sessionEnded: false, operator: { op: "y", count: null, scope: null, prefix: null } })).toEqual(resolveKey("browse", ev, { sessionEnded: false }));
  });
});


describe("structural jumps and item motions", () => {
  for (const [prefix, delta] of [["]", 1], ["[", -1]] as const) {
    it.each([["t", "tool"], ["c", "hunk"], ["d", "error"], ["m", "edit"]])(
      `${prefix}%s resolves with and without a count`, (letter, what) => {
        for (const count of [null, 3]) {
          expect(resolveKey("browse", key(prefix), { ...ctx, count })).toEqual({ kind: "pending", prefix });
          expect(resolveKey("browse", key(letter), { ...ctx, pending: prefix, count })).toEqual({ kind: "structure-jump", what, delta });
        }
        expect(resolveKey("browse", key(letter, { ctrlKey: true }), { ...ctx, pending: prefix })).toEqual(letter === "c" ? null : { kind: "cancel", why: "unbound" });
        expect(resolveKey("browse", key(letter.toUpperCase(), { shiftKey: true }), { ...ctx, pending: prefix })).toEqual({ kind: "cancel", why: "unbound" });
      },
    );
  }
  it.each([["}", 1], ["{", -1]] as const)("%s moves to a row start, including Shift and counts", (letter, delta) => {
    for (const shiftKey of [false, true]) for (const count of [null, 3]) {
      expect(resolveKey("browse", key(letter, { shiftKey }), { ...ctx, count })).toEqual({ kind: "item-move", delta });
      expect(resolveKey("input", key(letter, { shiftKey }), ctx)).toBeNull();
    }
    for (const mods of [{ altKey: true }, { metaKey: true }, { getModifierState: (name: string) => name === "AltGraph" }]) {
      expect(resolveKey("browse", { ...key(letter), ...mods }, ctx)).toEqual({ kind: "item-move", delta });
    }
    for (const mods of [{ ctrlKey: true }, { isComposing: true }, { keyCode: 229 },
      { getModifierState: (name: string) => name === "Super" }, { getModifierState: (name: string) => name === "Hyper" },
      { ctrlKey: true, altKey: true, getModifierState: (name: string) => name === "AltGraph" }]) {
      expect(resolveKey("browse", { ...key(letter), ...mods }, ctx)).toBeNull();
    }
  });
});

describe("named motion bindings", () => {
  const table: PanelTable = {
    leader: " ", leaderLabel: "Space", leaderSource: "default", timeout: true, timeoutlen: 1000, groups: [],
    bindings: [
      { keys: ["j"], action: "line.down", desc: "one line down", source: "init.lua" },
      { keys: ["]", "t"], action: "tool.prev", desc: "previous tool", source: "init.lua" },
      { keys: ["}"], action: "row.down", desc: "next row", source: "init.lua" },
      { keys: ["G"], action: "top", desc: "first row", source: "init.lua" },
    ],
  };
  it("replaces built-in plain, shifted and pair keys with the built-in action shape", () => {
    for (const count of [null, 3]) {
      expect(resolveKey("browse", key("j"), { ...ctx, table, count })).toEqual({ kind: "scroll-line", delta: 1 });
      expect(resolveKey("browse", key("]"), { ...ctx, table, count })).toEqual({ kind: "pending", prefix: "]" });
      expect(resolveKey("browse", key("t"), { ...ctx, table, count, pending: "]" })).toEqual({ kind: "structure-jump", what: "tool", delta: -1 });
      expect(resolveKey("browse", key("}", { shiftKey: true }), { ...ctx, table, count })).toEqual({ kind: "move", delta: 1 });
      expect(resolveKey("browse", key("G", { shiftKey: true }), { ...ctx, table, count })).toEqual({ kind: "jump", to: "first" });
    }
  });
  it("keeps chords, composition and other modes ahead of motion bindings", () => {
    expect(resolveKey("browse", key("j", { ctrlKey: true }), { ...ctx, table })).toBeNull();
    expect(resolveKey("browse", key("j", { isComposing: true }), { ...ctx, table })).toBeNull();
    expect(resolveKey("input", key("j"), { ...ctx, table })).toBeNull();
    expect(resolveKey("caret", key("j"), { ...ctx, table })).not.toEqual({ kind: "scroll-line", delta: 1 });
  });
  it.each([
    ["N", "row.down", true, { kind: "move", delta: 1 }],
    ["?", "row.down", true, { kind: "move", delta: 1 }],
    ["D", "top", true, { kind: "jump", to: "first" }],
    ["V", "row.up", true, { kind: "move", delta: -1 }],
    ["v", "row.up", false, { kind: "move", delta: -1 }],
  ] as const)("%s takes precedence over its built-in action", (pressed, action, shiftKey, expected) => {
    const custom: PanelTable = { ...table, bindings: [{ keys: [pressed], action, desc: "motion", source: "init.lua" }] };
    expect(resolveKey("browse", key(pressed, { shiftKey }), { ...ctx, table: custom })).toEqual(expected);
  });
  it("uses the produced motion key with Alt/Option held", () => {
    expect(resolveKey("browse", key("j", { altKey: true }), { ...ctx, table })).toEqual({ kind: "scroll-line", delta: 1 });
  });
  it("every tagged motion has the same action as its original key", () => {
    const named = new Set<string>();
    for (const row of BROWSE_KEYS) {
      if (!row.motion) continue;
      named.add(row.motion);
      const { ev, pending } = parseKeyToken(row.keys.split(" / ")[0]);
      const custom: PanelTable = { ...table, bindings: [{ keys: ["q"], action: row.motion, desc: row.what, source: "init.lua" }] };
      expect(resolveKey("browse", key("q"), { ...ctx, table: custom }), row.motion)
        .toEqual(resolveKey("browse", ev, { ...ctx, pending }));
    }
    expect(named.size).toBe(26);
  });
});
