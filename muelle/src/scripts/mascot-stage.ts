import { COLUMNS, type Design, type Face } from "@/lib/mascot.js";
import { ACT_MS, drawAct, type Act } from "./mascot-acts";
import { sprite } from "./mascot-sprite";

/** The stage, in the mascot's own pixels. */
export const STAGE = { columns: 40, rows: 34 };
const GROUND = 31;
const BEAT = 130;
const SHADOW = "rgb(43 20 18 / 0.16)";
const HEART = ["#.#", "###", ".#."];
const ZED = ["####", "..#.", ".#..", "####"];

type Beat =
  | { face: Face; step?: boolean; x?: number; y?: number; rise?: "heart" | "zed" }
  | { act: Act; time: number };

const hold = (beats: number, beat: Beat): Beat[] => Array.from({ length: beats }, () => beat);
const stand = (beats: number, x = 0) => hold(beats, { face: "neutral", x });
const blink = (x = 0): Beat[] => hold(1, { face: "sleep", x });
const walk = (from: number, to: number): Beat[] =>
  Array.from({ length: Math.abs(to - from) * 2 }, (_, at) => ({
    face: "neutral",
    x: from + Math.sign(to - from) * Math.ceil(at / 2),
    step: at % 4 < 2,
  }));
const hop = (x = 0): Beat[] => [0, 2, 3, 3, 2, 0].map((y) => ({ face: "happy", x, y }));
const wave = (x = 0): Beat[] =>
  Array.from({ length: 12 }, (_, at) => ({ face: "happy", x, step: at % 4 < 2 }));
const rise = (face: Face, what: "heart" | "zed", beats: number, x = 0) =>
  hold(beats, { face, x, rise: what });

const perform = (act: Act): Beat[] => {
  const beats = Math.round(ACT_MS[act] / BEAT);
  return Array.from({ length: beats }, (_, at) => ({ act, time: at / beats }));
};

/** What one does on its own, like the one on the Dock: quiet between acts. */
const ROUTINE: Beat[] = [
  ...stand(9),
  ...blink(),
  ...stand(6),
  ...perform("style"),
  ...stand(6),
  ...walk(0, 5),
  ...stand(5, 5),
  ...blink(5),
  ...stand(4, 5),
  ...hop(5),
  ...stand(6, 5),
  ...walk(5, -5),
  ...stand(5, -5),
  ...wave(-5),
  ...stand(5, -5),
  ...blink(-5),
  ...stand(5, -5),
  ...walk(-5, 0),
  ...rise("love", "heart", 14),
  ...stand(8),
  ...perform("weights"),
  ...stand(8),
  ...rise("sleep", "zed", 22),
  ...stand(6),
];
const GREETING: Beat[] = [...hop(), ...wave(), ...hop(), ...rise("love", "heart", 14)];
/** What it does when someone comes near: another thing each time. */
const WELCOMES = [GREETING, perform("style"), perform("weights")];

/** Copies a pose into a canvas of the page, at the sprite's own size. */
export function showPose(canvas: HTMLCanvasElement, design: Design, face: Face) {
  const pose = sprite(design, face);
  canvas.width = pose.width;
  canvas.height = pose.height;
  canvas.getContext("2d")?.drawImage(pose, 0, 0);
}

export interface Actor {
  /** The next beat. */
  act(): void;
  greet(): void;
  /** Keeps one face, or `null` to go back to its routine. */
  keep(face: Face | null): void;
}

export function createActor(canvas: HTMLCanvasElement, design: Design): Actor {
  canvas.width = STAGE.columns;
  canvas.height = STAGE.rows;
  const context = canvas.getContext("2d");
  let beats = ROUTINE;
  // Not all at once, as a crowd in step would look like one drawing.
  let at = Math.floor(Math.random() * ROUTINE.length);
  let kept: Face | null = null;
  let past = 0;
  let welcomes = 0;

  const draw = (beat: Beat) => {
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    const acting = "act" in beat;
    const {
      face,
      step = false,
      x = 0,
      y = 0,
      rise: mark,
    } = acting ? { face: "neutral" as Face } : beat;
    const pose = sprite(design, face, step);
    const left = (STAGE.columns - COLUMNS) / 2 + x;
    const narrow = 5 + y;
    context.fillStyle = SHADOW;
    context.fillRect(left + narrow, GROUND, COLUMNS - narrow * 2, 1);
    context.fillRect(left + narrow + 1, GROUND + 1, COLUMNS - narrow * 2 - 2, 1);
    if (acting) return drawAct(context, design, beat.act, beat.time, left, GROUND);
    context.drawImage(pose, left, GROUND - pose.height - y);
    if (!mark) return;
    const lift = past % 8;
    const top = Math.max(GROUND - pose.height - lift + 5, 0);
    context.fillStyle = mark === "heart" ? "#e2463c" : "#4a5560";
    (mark === "heart" ? HEART : ZED).forEach((row, rowAt) =>
      [...row].forEach((cell, columnAt) => {
        if (cell === "#") context.fillRect(left + COLUMNS - 2 + columnAt, top + rowAt, 1, 1);
      }),
    );
  };

  draw({ face: "neutral" });
  return {
    act() {
      past += 1;
      if (kept) return draw({ face: kept });
      at += 1;
      if (at >= beats.length) {
        beats = ROUTINE;
        at = 0;
      }
      draw(beats[at]);
    },
    greet() {
      if (kept || beats !== ROUTINE) return;
      beats = WELCOMES[welcomes % WELCOMES.length];
      welcomes += 1;
      at = -1;
    },
    keep(face) {
      kept = face;
      draw({ face: face ?? "neutral" });
    },
  };
}

/** One clock for the page: it stops when nothing that moves can be seen. */
export function createTheatre() {
  const actors = new Map<Element, Actor>();
  const onStage = new Set<Actor>();
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let paused = false;
  let clock = 0;
  const wind = () => {
    const wanted = onStage.size > 0 && !paused && !still.matches && !document.hidden;
    if (wanted && !clock)
      clock = window.setInterval(() => onStage.forEach((actor) => actor.act()), BEAT);
    if (!wanted && clock) {
      clearInterval(clock);
      clock = 0;
    }
  };
  const seen = new IntersectionObserver((entries) => {
    for (const { target, isIntersecting } of entries) {
      const actor = actors.get(target);
      if (!actor) continue;
      if (isIntersecting) onStage.add(actor);
      else onStage.delete(actor);
    }
    wind();
  });
  still.addEventListener("change", wind);
  document.addEventListener("visibilitychange", wind);
  return {
    enter(canvas: HTMLCanvasElement, design: Design): Actor {
      this.leave(canvas);
      const actor = createActor(canvas, design);
      actors.set(canvas, actor);
      seen.observe(canvas);
      return actor;
    },
    leave(canvas: Element) {
      const actor = actors.get(canvas);
      if (actor) onStage.delete(actor);
      actors.delete(canvas);
      seen.unobserve(canvas);
      wind();
    },
    pause(next: boolean) {
      paused = next;
      wind();
    },
  };
}
