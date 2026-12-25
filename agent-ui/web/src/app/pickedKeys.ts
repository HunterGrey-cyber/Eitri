/** Keys the page dispatches itself on a click (a which-key box entry picked with the mouse) rather than ones the
 *  person typed. They take the same route a typed key does, but a listener that answers a question nobody is
 *  looking at -- a remote device's enrolment -- must not count a click elsewhere as that answer. */
const picked = new WeakSet<Event>();

/** A `keydown` for `key`, marked as picked rather than typed. */
export function pickedKeyEvent(key: string): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  picked.add(event);
  return event;
}

/** Presses `key` on `el` as picked, and lets it go: a key never let go would count as held for good. */
export function pressPickedKey(el: HTMLElement, key: string): void {
  el.dispatchEvent(pickedKeyEvent(key));
  el.dispatchEvent(new KeyboardEvent("keyup", { key, bubbles: true }));
}

/** Whether `event` came from [`pickedKeyEvent`]. */
export function isPickedKey(event: Event): boolean {
  return picked.has(event);
}
