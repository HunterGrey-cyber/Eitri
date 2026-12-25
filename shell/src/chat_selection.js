// Told to the shell from a chat page: what the person selected, once the pointer or a key goes up. The limit is put in
// by `page_primary::chat_selection_script`. Tests: `plugin-kit/keys/src/chat-selection.test.ts`.
(() => {
  let last = "";
  /** The keys that went down in this page and are not up yet. A key the window took goes up here without its press, and
   *  selected nothing. */
  const down = new Set();
  /** `typingGuard.ts` has the same list: a modifier alone selects nothing. */
  const alone = new Set(["Alt", "AltGraph", "CapsLock", "Control", "Fn", "FnLock", "Hyper", "Meta", "NumLock", "OS",
    "ScrollLock", "Shift", "Super", "Symbol", "SymbolLock"]);
  /** Shift let go before the arrow counts: the arrow's next repeat drops what the two selected. */
  const ends = (event) => down.delete(event.code) || (alone.has(event.key) && down.size > 0);
  let pointing = false;
  /** What was selected as the first of the keys or the button went down; `null` once a selection began anew since. */
  let before = null;
  const selected = () => {
    const field = document.activeElement;
    const typed = field && typeof field.selectionStart === "number";
    return (typed && field.value.slice(field.selectionStart, field.selectionEnd)) || String(getSelection());
  };
  const press = () => { if (!pointing && down.size === 0) before = selected(); };
  const tell = () => {
    const text = selected();
    if (text !== "" && text !== last && new TextEncoder().encode(text).length <= MAX_BYTES) {
      window.webkit.messageHandlers.eitriAgent.postMessage(JSON.stringify({ type: "copy_primary", text }));
    }
    last = text;
  };
  // The same words selected anew are told again; ones only still selected are not.
  addEventListener("selectstart", () => { last = ""; before = null; }, true);
  addEventListener("keydown", (event) => {
    if (!event.isTrusted || alone.has(event.key)) return;
    press();
    down.add(event.code);
  }, true);
  addEventListener("pointerdown", (event) => { if (event.isTrusted) { press(); pointing = true; } }, true);
  // A scroll by touch or a drag of the selected text took it over: no release comes.
  addEventListener("pointercancel", (event) => { if (event.isTrusted) pointing = false; }, true);
  // Told as the button or key goes up: the page may drop the selection right after.
  addEventListener("pointerup", (event) => { if (event.isTrusted) { pointing = false; tell(); } }, true);
  addEventListener("keyup", (event) => { if (event.isTrusted && ends(event)) tell(); }, true);
  // What is let go in another view never comes up here, so what it selected is told as the keys leave: not what stood
  // selected before it went down.
  addEventListener("blur", (event) => {
    if (event.isTrusted && (pointing || down.size > 0) && selected() !== before) tell();
    pointing = false;
    down.clear();
  });
})();
