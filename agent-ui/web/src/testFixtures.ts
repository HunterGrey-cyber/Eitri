import { vi } from "vitest";
import type { PanelBinding, PanelTable } from "./keymap";

/** One binding, defaulting its `desc` to the action name and its `source` to "default" -- shared
 *  by every test that needs a `PanelTable` (`leader.test.ts`, `App.test.tsx` and
 *  `KeymapOverlay.test.tsx` build on the same fixture rather than each keeping its own copy). */
export const binding = (keys: string[], action: PanelBinding["action"], desc: string = action): PanelBinding => ({
  keys,
  action,
  desc,
  source: "default",
});

/** A small panel table covering a one-key leaf (`H`/`L`), a two-key binding through one of
 *  `resolveKey`'s own reserved prefixes (`[ b`), three leader sequences (two of them sharing a
 *  group label), and the two group labels themselves -- exactly what `leader.test.ts` and
 *  `App.test.tsx`/`KeymapOverlay.test.tsx` exercise. */
export const TABLE: PanelTable = {
  leader: " ",
  leaderLabel: "Space",
  leaderSource: "default",
  timeoutlen: 300,
  timeout: true,
  bindings: [
    binding(["H"], "tab.prev"),
    binding(["L"], "tab.next"),
    binding(["[", "b"], "tab.prev"),
    binding(["<leader>", "b", "d"], "tab.close", "close tab"),
    binding(["<leader>", "b", "b"], "tab.last", "last tab"),
    binding(["<leader>", "f", "n"], "tab.new", "new tab"),
    binding(["<leader>", "m"], "mode.cycle", "mode"),
  ],
  groups: [
    { keys: ["<leader>", "b"], label: "+tab" },
    { keys: ["<leader>", "f"], label: "+new" },
  ],
};

/** The hint line draws words only once it has a width, which jsdom never gives it: call this before the
 *  render, and what it returns after it. Undone by `vi.unstubAllGlobals()`. */
export function stubBandWidth(): (container: HTMLElement) => void {
  type Rec = { callback: ResizeObserverCallback; observed: Element[] };
  const observers: Rec[] = [];
  class FakeResizeObserver {
    private record: Rec;
    constructor(callback: ResizeObserverCallback) {
      this.record = { callback, observed: [] };
      observers.push(this.record);
    }
    observe(el: Element) {
      this.record.observed.push(el);
    }
    unobserve() {}
    disconnect() {}
  }
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
  return (container: HTMLElement) => {
    const band = container.querySelector(".status-band");
    const measure = container.querySelector(".band-measure");
    for (const o of observers) {
      for (const el of o.observed) {
        if (el === band) o.callback([{ target: el, contentRect: { width: 1400 } } as unknown as ResizeObserverEntry], {} as ResizeObserver);
        if (el === measure) o.callback([{ target: el, contentRect: { width: 7.2 } } as unknown as ResizeObserverEntry], {} as ResizeObserver);
      }
    }
  };
}
