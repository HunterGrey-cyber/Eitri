/** Whether the pointer has moved since the answer under it came. The page moves under a resting pointer (a card is answered
 *  and the next one comes up, a page turns, the message box grows), and a press there would take an answer nobody has
 *  read. So an answer is live from the paint that shows it, enabled and in its place, and takes a press only when the
 *  pointer has moved since. What was pressed before is no matter of it. */

/** How far from where it rested the pointer has to be to have moved. An answer that has gone less stands where it stood. */
const AWAY_PX = 4;
/** How far it has to be while the answer has been live for less than `SETTLES_MS`: a hand that has just let a button go
 *  slips by a few px, and the way to another button is longer. What it has gone by the end of that time, and less than
 *  this, is no move, and the pointer rests where it is then. */
const SLIP_PX = 24;
const SETTLES_MS = 700;

type Point = { x: number; y: number };
/** While the pointer is not known to be anywhere: whatever comes down then has come there. */
const NOWHERE: Point = { x: Infinity, y: Infinity };

/** An answer that can be pressed: a name of its own, which begins with the prompt it is of, and where it stands; `under`
 *  and `shown`: what else makes it the same or not. One that nobody can see stands nowhere (`NaN`), and is never live. */
export type AnswerPlace = Point & { name: string; under: boolean; shown: boolean };
/** How a click began: on the answer `name`, which has been live since `liveAt`, or beside them all (`null`); `moved`:
 *  whether the pointer has moved since that answer came, or else since any of the prompt's did. `covered`: something lies
 *  over all of them that were meant, so no move helps. */
export type Press = { name: string | null; at: number; liveAt: number; moved: boolean; covered: boolean };

/** Follows the pointer. `answers` tells those that can be pressed as they are drawn now. */
export class Aim {
  /** Where the pointer was last seen, moving, hovering or touching. */
  private pointer = NOWHERE;
  /** The answers as they came: since when each is live, where the pointer rested then, and whether it has moved since. `settled`:
   *  `SETTLES_MS` are over, and `from` is where it rested then. */
  private live = new Map<string, AnswerPlace & { at: number; from: Point; moved: boolean; settled: boolean }>();

  constructor(private readonly answers: () => readonly AnswerPlace[]) {}

  /** What is known of an answer that stands where it became live. */
  private known(now: AnswerPlace) {
    const live = this.live.get(now.name);
    const same = live?.under === now.under && live.shown === now.shown;
    return same && Math.hypot(now.x - live.x, now.y - live.y) < AWAY_PX ? live : undefined;
  }

  /** The page was painted: an answer that is new, or stands elsewhere than before, is live from now. */
  look(at: number) {
    this.live = new Map(this.answers().map((now) => [now.name, this.known(now) ?? { ...now, at, from: this.pointer, moved: false, settled: false }]));
  }

  /** The pointer is at `p` since `at`. The browser tells a move also when only the page moved, so the distance decides, from where the
   *  pointer rested to where it is. `rests`: it is no move at all, where it is first seen or where a hand slips to with a
   *  button down, and from there on it rests there. `touches`: a finger or a pen
   *  that comes down slips from no button. */
  move(p: Point, at: number, rests = this.pointer === NOWHERE, touches = false) {
    for (const answer of this.live.values()) {
      const settled = touches || at - answer.at >= SETTLES_MS;
      if (settled && !answer.settled) Object.assign(answer, { settled, from: this.pointer });
      const far = Math.hypot(p.x - answer.from.x, p.y - answer.from.y) >= (settled ? AWAY_PX : SLIP_PX);
      if (!rests) answer.moved ||= far;
      // One that rested there still, or that slips farther, takes the place along: 4 px more are the hand's own again. Where
      // it had trembled first, the way is still counted from where it rested.
      else if (far || answer.from === this.pointer) answer.from = p;
    }
    this.pointer = p;
  }

  /** The pointer has left the page, or the page has changed under it, or it is another one: where it is seen next it
   *  rests, for all the page knows, since it may be the page that came to it. */
  leave() {
    this.pointer = NOWHERE;
    for (const answer of this.live.values()) Object.assign(answer, { from: NOWHERE, moved: false });
  }

  /** An answer that was given is refused: it is live again from the next paint, whether or not one has shown it gone. */
  forget() {
    this.live.clear();
  }

  /** A button went down at `p` in `prompt`, or what `touches` did: a finger or a pen comes there without a move before,
   *  where a mouse that is suddenly elsewhere has the page moved under it. An answer that no paint has shown where it
   *  stands now is not live yet; a prompt that takes no answer now hides none that a press could be meant for. */
  press(p: Point, prompt: string | null, name: string | null, at: number, touches: boolean): Press {
    this.move(p, at, !touches, touches);
    const own = this.answers().filter((a) => a.name.startsWith(`${prompt} `));
    const meant = own.filter((a) => name === null || a.name === name);
    const live = meant.flatMap((a) => this.known(a) ?? []);
    return {
      name, at, liveAt: live[0]?.at ?? at, moved: own.length === 0 || live.some((a) => a.moved),
      covered: meant.every((a) => Number.isNaN(a.x)),
    };
  }
}
