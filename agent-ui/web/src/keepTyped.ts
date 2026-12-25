import { mergeTaken } from "./composerKeys";

/** The draft a box keeps when the host hands its tab back with a draft of its own (a refused restore: the queued
 *  messages, then the host's copy of the box). The host's copy trails the box by the mirror's debounce, so the box
 *  wins. `held` lists what the host may have had of the box, newest first (the mirrors still in flight and the last
 *  one it answered): the first that ends the host's text, or stands ahead of the `!` lines the host put last
 *  (`join_draft`), is that copy, and it is replaced by `typed`, so a deletion made since stays deleted and text already
 *  queued is not kept twice. With none of them there, the box is added after the host's text. Never a `!` line ahead of
 *  words (`mergeTaken`). */
export function keepTyped(host: string, held: readonly string[], typed: string): string {
  for (const copy of held) {
    const at = copy === "" ? -1 : host.endsWith(copy) ? host.length - copy.length : partAt(host, copy);
    if (at === -1) continue;
    const around = [tidy(host.slice(0, at)), host.slice(at + copy.length).replace(/^\n+/, "")];
    return mergeTaken(around.filter((part) => part !== ""), tidy(typed));
  }
  return host.trim() === "" && typed.trim() !== "" ? typed : mergeTaken([host], typed);
}

/** Where `copy` stands in `host` as a part of its own with a `!` line after it, or -1. */
function partAt(host: string, copy: string): number {
  const at = host.lastIndexOf(`${copy}\n\n!`);
  return at <= 0 || host.endsWith("\n\n", at) ? at : -1;
}

/** No separator left dangling where the replaced copy was the last part. */
function tidy(text: string): string {
  return text.replace(/\n+$/, "");
}
