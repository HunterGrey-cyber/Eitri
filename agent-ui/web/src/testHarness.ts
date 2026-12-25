import { act } from "@testing-library/react";
import { vi } from "vitest";
import type { Hello } from "./types";

/** Installs a WebKit message handler on `window` that parses and collects every message the page posts to Rust.
 *  `postToRust` reads this exact path on `window`, so installing a handler here exercises the real bridge module
 *  rather than a mocked one. */
export function installWebkitStub(): Array<Record<string, unknown>> {
  const posted: Array<Record<string, unknown>> = [];
  window.webkit = {
    messageHandlers: { eitriAgent: { postMessage: (msg: string) => posted.push(JSON.parse(msg)) } },
  };
  return posted;
}

/** Delivers one envelope the way the host's `PageSurface::send` does: a JSON string into
 *  the global the page installed on mount. */
export function dispatch(payload: unknown) {
  act(() => {
    window.__eitriDispatch!(JSON.stringify(payload));
  });
}

export const HELLO: Hello = {
  backend: "legacy",
  projectDir: "/project",
  permissionModes: ["manual", "auto", "bypass"],
  resumableSessions: [],
  account: null,
};

/** Tab 1, live, resumable false (legacy has no resume): the panel learns a tab is live from a `tabs`
 *  envelope rather than from `snapshot` alone. */
export const LIVE_TAB = {
  id: 1, number: 1, label: "1 new", name: null, state: "live", mode: "auto",
  marker: null, pending: 0, resumable: false, failure: null, title: null,
} as const;

/** `fakeClock`, and the animation frames too: card mode arms only once its paint has been seen (`afterPaint`), so a
 *  test that answers a card in card mode moves the frames with the rest of the clock. */
export function cardClock() {
  vi.useFakeTimers({
    toFake: [
      "setTimeout", "clearTimeout", "setInterval", "clearInterval", "setImmediate", "clearImmediate", "Date", "performance",
      "requestAnimationFrame", "cancelAnimationFrame",
    ],
  });
}

export const wait = (ms: number) => act(() => vi.advanceTimersByTime(ms));
