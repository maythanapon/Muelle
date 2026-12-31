import { cellColor, COLUMNS, type Design } from "@/lib/mascot.js";
import { sprite } from "./mascot-sprite";

// The Dock's two longer acts, in the mascot's own pixels: what it holds and
// wears goes where the app puts it (`mascot/workout.rs` and `groove.rs`,
// `Character::Custom`), so a design looks the same here as on the Dock.

export type Act = "weights" | "style";
/** How long each takes, in milliseconds. */
export const ACT_MS: Record<Act, number> = { weights: 6600, style: 3600 };

const INK = "#2b1412";
const STEEL = "#4d5866";
const PLATE = "#2f3743";
const SHINE = "#8d9aab";
const GLASS = "#18161e";
/** The bar, from its middle: half of it, outwards. */
const REACH = 14;
const NOD = [-1, 0, 1, 0, -1, 0, 1, 0];
const LEAN = Math.tan((8 * Math.PI) / 180);

type Paint = CanvasRenderingContext2D;

function weights(context: Paint, design: Design, left: number, feet: number, time: number) {
  const phase = Math.min(Math.max((time - 0.08) / 0.8, 0), 1) * 3;
  const lift = 0.5 - 0.5 * Math.cos(phase * 2 * Math.PI);
  const holding = time > 0.03 && time < 0.95;
  const face = time > 0.9 ? "happy" : lift > 0.3 ? "sleep" : "neutral";
  const pose = sprite(design, face);
  const rows = pose.height;
  const top = feet - rows;
  // It bends its knees under the weight: all but its feet, one pixel down.
  const bend = holding && lift < 0.2 ? 1 : 0;
  context.drawImage(pose, 0, rows - 3, COLUMNS, 3, left, feet - 3, COLUMNS, 3);
  context.drawImage(pose, 0, 0, COLUMNS, rows - 3, left, top + bend, COLUMNS, rows - 3);
  if (!holding) return;

  const low = rows - 2.7;
  const chin = design.mouth.row + 4;
  const high = Math.max(low - 3.4, Math.min(chin + 1.5, low - 0.9));
  const shoulder = high - 1.8;
  const first = design.body[Math.floor(shoulder) - 1]?.search(/[^.]/) ?? -1;
  const side = Math.min(Math.max((first < 0 ? 11 : Math.max(first - 1, 0)) + 2, 4), 7);
  const bar = Math.round(top + low + (high - low) * lift);
  const box = (x: number, y: number, width: number, height: number, color: string) => {
    context.fillStyle = color;
    // The middle of the body falls between two columns: so does the bar's.
    context.fillRect(left + x, y, width, height);
    context.fillRect(left + 24 - x - width, y, width, height);
  };

  const skin = cellColor(design, design.hand) ?? "#ffffff";
  const from = Math.round(top + shoulder) + bend;
  const elbow = Math.round(top + low * 0.75 + high * 0.25);
  // Each arm: down from the shoulder, and in to the bar.
  box(side - 2, from, 3, Math.max(elbow - from + 1, 2), INK);
  box(side - 1, from, 1, Math.max(elbow - from, 1), skin);

  box(12 - REACH, bar, REACH, 1, STEEL);
  box(12 - REACH + 1, bar - 1, 1, 3, PLATE);
  box(12 - REACH + 2, bar - 2, 2, 5, PLATE);
  box(12 - REACH + 2, bar - 2, 1, 2, SHINE);
  box(6, bar - 1, 3, 3, INK);
  box(7, bar - 1, 1, 2, skin);
}

let scratch: HTMLCanvasElement | null = null;

function style(context: Paint, design: Design, left: number, feet: number, time: number) {
  const pose = sprite(design, time > 0.12 && time < 0.94 ? "happy" : "neutral");
  const room = 10;
  scratch ??= document.createElement("canvas");
  // Setting its size also clears it.
  scratch.width = COLUMNS;
  scratch.height = pose.height + room;
  const own = scratch.getContext("2d");
  if (!own) return;
  own.drawImage(pose, 0, room);

  // Falls on, bounces once, and is lifted off.
  let above = 0;
  if (time < 0.12) above = Math.round(9 * (1 - (time / 0.12) ** 2));
  else if (time > 0.14 && time < 0.17) above = 1;
  else if (time > 0.86) above = Math.round(((time - 0.86) / 0.1) * 5);
  if (time < 0.96) {
    own.globalAlpha = time > 0.92 ? 0.5 : 1;
    const row = room + design.eyes.row - above;
    const lens = design.eyes.col - 3;
    const other = 18 - lens;
    const box = (x: number, y: number, width: number, height: number, color: string) => {
      own.fillStyle = color;
      own.fillRect(x, y, width, height);
    };
    box(lens - 1, row, other + 8 - lens, 1, GLASS);
    const glint = (time > 0.2 && time < 0.27) || (time > 0.58 && time < 0.65);
    for (const x of [lens, other]) {
      box(x, row + 1, 6, 1, GLASS);
      box(x + 1, row + 2, 4, 1, GLASS);
      // The light: resting in a corner, or running across.
      if (glint) for (const at of [0, 1, 2]) box(x + 4 - at, row + at, 1, 1, "#ffffff");
      else box(x + 1, row + 1, 2, 1, "#ffffff");
    }
    own.globalAlpha = 1;
  }

  const beat = Math.floor(((time - 0.22) / 0.64) * NOD.length);
  const lean = (NOD[beat] ?? 0) * LEAN;
  const rows = scratch.height;
  // Leaning is each band of rows a whole pixel further: the pixels stay square.
  for (let start = 0; start < rows;) {
    const shift = Math.round(lean * (rows - start));
    let end = start + 1;
    while (end < rows && Math.round(lean * (rows - end)) === shift) end += 1;
    const height = end - start;
    const y = feet - rows + start;
    context.drawImage(scratch, 0, start, COLUMNS, height, left + shift, y, COLUMNS, height);
    start = end;
  }
}

/** The mascot in the middle of an act, `time` from 0 to 1: its left column at
 *  `left` and standing on row `feet`. */
export function drawAct(
  context: Paint,
  design: Design,
  act: Act,
  time: number,
  left: number,
  feet: number,
) {
  (act === "weights" ? weights : style)(context, design, left, feet, time);
}
