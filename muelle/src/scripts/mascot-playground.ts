import type { Face } from "@/lib/mascot.js";
import { ACT_MS, drawAct, type Act } from "./mascot-acts";
import type { Mascot } from "./mascot-api";
import { sprite } from "./mascot-sprite";

/** The room each mascot needs along the Dock, in its own pixels. */
const ROOM = 34;
const FRAME_MS = 1000 / 30;
/** In pixels of the art per second, and per second again. */
const PACE = 14;
const GRAVITY = 270;
const JUMP = 64;
const DEFAULT_HINT =
  "Click to pet, drag across the Dock, or drop by the mailbox to send a postcard";
const HEART = [".#.#.", "#####", "#####", ".###.", "..#.."];
const MAILBOX = [
  "......kkkkkkkkkkkk......",
  "....kkrrrrrrrrrrrrkk....",
  "...krrllllllllrrrrrrk...",
  "..krrlrrrrrrrrrrrrrrdk..",
  "..krlrrrrrrrrrrrrrrrdk..",
  ".kkkkkkkkkkkkkkkkkkkkkk.",
  ".krrrrrrrrrrrrrrrrrrrdk.",
  ".kkkkkkkkkkkkkkkkkkkkkk.",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrkkkkkkkkkkkkkkrdk..",
  "..krrknnnnnnnnnnnnkrdk..",
  "..krrkkkkkkkkkkkkkkrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrwwwwwwwwwwwwwwrdk..",
  "..krrwgwwwwwwwwwwgwrdk..",
  "..krrwwgwwwwwwwwgwwrdk..",
  "..krrwwwggwwwwggwwwrdk..",
  "..krrwwwwwggggwwwwwrdk..",
  "..krrwwwwwwwwwwwwwwrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..krrrrrrrrrrrrrrrrrdk..",
  "..kdddddddddddddddddkk..",
  ".kkkkkkkkkkkkkkkkkkkkkk.",
  ".kddddddddddddddddddddk.",
  ".kddddddddddddddddddddk.",
  ".kkkkkkkkkkkkkkkkkkkkkk.",
];
const MAILBOX_COLORS: Record<string, string> = {
  k: "#4a1218",
  r: "#e0483e",
  l: "#ff8a78",
  d: "#b32f33",
  n: "#22090c",
  w: "#fbf3e2",
  g: "#c9a06a",
};

type SkyTime = "morning" | "evening" | "night";

interface Pet {
  mascot: Mascot;
  /** Its middle, and how high its feet are above the Dock's rim. */
  x: number;
  y: number;
  vx: number;
  fall: number;
  /** Where it lives along the Dock, and where it is walking to. */
  home: number;
  goal: number;
  mood: Face;
  /** Until when it stays as it is. */
  until: number;
  heart: number;
  /** What it is in the middle of, and since when. */
  act: { what: Act; since: number } | null;
}

function paint(canvas: HTMLCanvasElement, rows: string[], colors: Record<string, string>) {
  const context = canvas.getContext("2d");
  rows.forEach((row, y) =>
    [...row].forEach((cell, x) => {
      if (!context || !colors[cell]) return;
      context.fillStyle = colors[cell];
      context.fillRect(x, y, 1, 1);
    }),
  );
}

export interface Playground {
  fill(mascots: Mascot[]): void;
  pause(paused: boolean): void;
}

export function initPlayground(
  root: HTMLElement,
  /** Dropped by the mailbox, or whoever is about when it is pressed. */
  onPost: (mascot: Mascot) => void,
): Playground {
  const place = root.querySelector<HTMLElement>("[data-playground]") as HTMLElement;
  const find = <T extends HTMLElement>(name: string) =>
    place.querySelector<T>(`[data-${name}]`) as T;
  const canvas = find<HTMLCanvasElement>("play-stage");
  const context = canvas.getContext("2d");
  const dockEl = find("play-dock");
  const mailDock = find("mail-dock");
  const name = find("play-name");
  const hint = find("play-hint");
  const box = find<HTMLButtonElement>("mailbox");
  const clockEl = find("play-clock");
  const skyEl = find("sky");
  const still = matchMedia("(prefers-reduced-motion: reduce)");

  let everyone: Mascot[] = [];
  let pets: Pet[] = [];
  let scale = 4;
  /** Dock walking range and floor height, measured in art pixels. */
  let dockLeft = 16;
  let dockRight = 220;
  let floorOffset = 20;
  let mailZoneLeft = 230;
  let held: {
    pet: Pet;
    fromX: number;
    fromY: number;
    lastX: number;
    lastY: number;
    lastT: number;
    vx: number;
    vy: number;
    moved: boolean;
    at: number;
  } | null = null;
  let hovered: Pet | null = null;
  let paused = false;
  let seen = false;
  let frame = 0;
  let last = 0;

  const setSky = (time: SkyTime) => {
    place.dataset.time = time;
    skyEl.style.backgroundImage = `url(${place.dataset[time] ?? ""})`;
  };
  const syncSky = () => {
    const hour = new Date().getHours();
    setSky(hour >= 7 && hour < 16 ? "morning" : hour >= 16 && hour < 20 ? "evening" : "night");
  };
  syncSky();

  const updateClock = () => {
    const now = new Date();
    clockEl.textContent = now.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    syncSky();
  };
  updateClock();
  window.setInterval(() => {
    if (!document.hidden) updateClock();
  }, 30_000);

  const mailbox = box.querySelector("canvas");
  if (mailbox) paint(mailbox, MAILBOX, MAILBOX_COLORS);

  const setHint = (text: string, active = false) => {
    hint.textContent = text;
    hint.toggleAttribute("data-active", active);
  };

  const dockSpan = () => Math.max(40, dockRight - dockLeft);
  const clampDockX = (x: number) => Math.min(dockRight - 11, Math.max(dockLeft + 11, x));
  const poseOf = (pet: Pet, step = false) => sprite(pet.mascot.design, pet.mood, step);

  /** Gives each pet its stretch of the real Dock rim, in left-to-right order. */
  const settle = () => {
    pets.sort((a, b) => a.x - b.x);
    const pad = 12;
    const usable = Math.max(20, dockSpan() - pad * 2);
    const room = usable / Math.max(1, pets.length);
    pets.forEach((pet, index) => {
      pet.home = Math.round(dockLeft + pad + room * (index + 0.5));
      pet.goal = pet.home;
    });
  };

  const draw = (now: number) => {
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    const floor = canvas.height - floorOffset;
    // Whoever is higher in the air renders in front.
    for (const pet of [...pets].sort((a, b) => a.y - b.y)) {
      const walking = pet.y === 0 && Math.abs(pet.goal - pet.x) > 1;
      const pose = poseOf(pet, (walking || held?.pet === pet) && Math.floor(now / 160) % 2 === 0);
      const left = Math.round(pet.x - pose.width / 2);
      const near = Math.max(4, 17 - Math.round(pet.y / 5));
      // Grounded shadow on the Dock's glass surface + tiny active Dock dot underneath.
      context.fillStyle = "rgb(8 10 14 / 0.34)";
      context.fillRect(Math.round(pet.x - near / 2), floor, near, 1);
      context.fillRect(Math.round(pet.x - near / 2) + 1, floor + 1, near - 2, 1);
      if (pet.y < 14) {
        context.fillStyle = `rgb(255 255 255 / ${(0.82 * (1 - pet.y / 14)).toFixed(2)})`;
        context.fillRect(Math.round(pet.x) - 1, floor + 3, 2, 1);
      }
      if (pet.act) {
        const { what, since } = pet.act;
        drawAct(context, pet.mascot.design, what, (now - since) / ACT_MS[what], left, floor);
        continue;
      }
      context.drawImage(pose, left, Math.round(floor - pet.y - pose.height));
      if (now < pet.heart) {
        const gone = 1 - (pet.heart - now) / 1400;
        context.globalAlpha = Math.min(1, (1 - gone) * 2);
        context.fillStyle = "#ff5b57";
        HEART.forEach((row, y) =>
          [...row].forEach((cell, x) => {
            if (cell === "#")
              context.fillRect(
                left + 21 + x,
                Math.round(floor - pet.y - pose.height - gone * 10 + y),
                1,
                1,
              );
          }),
        );
        context.globalAlpha = 1;
      }
    }
    const shown = held?.pet ?? hovered;
    name.hidden = !shown;
    if (shown) {
      name.textContent = shown.mascot.design.name;
      const top = floor - shown.y - poseOf(shown).height - 4;
      name.style.translate = `calc(${Math.round(shown.x * scale)}px - 50%) calc(${Math.round(top * scale)}px - 100%)`;
    }
  };

  const live = (pet: Pet, now: number, passed: number) => {
    if (held?.pet === pet) return;
    if (pet.y > 0 || pet.fall > 0 || Math.abs(pet.vx) > 2) {
      pet.x = clampDockX(pet.x + pet.vx * passed);
      if (pet.x <= dockLeft + 11 || pet.x >= dockRight - 11) pet.vx *= -0.45;
      pet.y += pet.fall * passed;
      pet.fall -= GRAVITY * passed;
      if (pet.y > 0) return;
      // Soft landing bounce and friction on the Dock's glass.
      pet.fall = pet.fall < -85 ? -pet.fall * 0.34 : 0;
      pet.vx *= 0.45;
      if (Math.abs(pet.vx) < 4) pet.vx = 0;
      pet.y = 0;
      pet.goal = clampDockX(pet.x);
      return;
    }
    const left = pet.goal - pet.x;
    if (Math.abs(left) > 1) {
      if (pet.mood === "sleep") pet.mood = "neutral";
      pet.x += Math.sign(left) * Math.min(Math.abs(left), PACE * passed);
      return;
    }
    if (now < pet.until) return;
    const chance = Math.random();
    pet.act = null;
    pet.mood = "neutral";
    pet.until = now + 1200 + Math.random() * 3200;
    if (chance < 0.45) {
      const spare = Math.max(0, dockSpan() / Math.max(1, pets.length) / 2 - 12);
      pet.goal = clampDockX(pet.home + Math.round((Math.random() * 2 - 1) * spare));
    } else if (chance < 0.6) {
      pet.mood = "happy";
      pet.fall = JUMP * 0.72;
    } else if (chance < 0.68) {
      pet.mood = "sleep";
      pet.until = now + 6000;
    } else if (chance < 0.84) {
      const what = chance < 0.76 ? "weights" : "style";
      pet.act = { what, since: now };
      pet.until = now + ACT_MS[what];
    }
  };

  const tick = (now: number) => {
    frame = requestAnimationFrame(tick);
    const passed = now - last;
    if (passed < FRAME_MS - 4) return;
    last = now;
    pets.forEach((pet) => live(pet, now, Math.min(passed, 60) / 1000));
    draw(now);
  };

  /** Runs only while visible, or while someone holds a pet. */
  const wind = () => {
    const wanted =
      pets.length > 0 && seen && !document.hidden && (held !== null || (!paused && !still.matches));
    if (wanted && !frame) {
      last = performance.now();
      frame = requestAnimationFrame(tick);
    } else if (!wanted && frame) {
      cancelAnimationFrame(frame);
      frame = 0;
      pets.forEach((pet) => {
        pet.y = pet.fall = pet.vx = 0;
        pet.act = null;
        pet.x = clampDockX(pet.goal);
      });
      draw(performance.now());
    }
  };

  const gather = (fresh = false) => {
    const most = Math.max(1, Math.min(6, Math.floor((dockSpan() - 16) / ROOM)));
    const kept = fresh ? [] : pets.slice(0, most);
    for (const mascot of everyone) {
      if (kept.length >= most) break;
      if (kept.some((pet) => pet.mascot.id === mascot.id)) continue;
      kept.push({
        mascot,
        x: dockLeft + 14 + Math.random() * Math.max(10, dockSpan() - 28),
        y: still.matches ? 0 : 48 + kept.length * 18,
        vx: 0,
        fall: 0,
        home: 0,
        goal: 0,
        mood: "happy",
        until: 0,
        heart: 0,
        act: null,
      });
    }
    pets = kept;
    settle();
    if (still.matches) pets.forEach((pet) => (pet.x = pet.home));
  };

  const measure = () => {
    scale = canvas.clientWidth < 640 ? 3 : 4;
    const [across, up] = [canvas.clientWidth, canvas.clientHeight].map((side) =>
      Math.max(1, Math.round(side / scale)),
    );
    const stageRect = canvas.getBoundingClientRect();
    const dockRect = dockEl.getBoundingClientRect();
    const mailRect = mailDock.getBoundingClientRect();
    if (stageRect.width > 0 && dockRect.width > 0) {
      // Pets stand inside the Dock's Liquid Glass strip, as living Dock items.
      const feetFromBottomPx = stageRect.bottom - dockRect.bottom + 20;
      floorOffset = Math.max(7, Math.round(feetFromBottomPx / scale));
      dockLeft = Math.max(8, Math.round((dockRect.left - stageRect.left) / scale) + 6);
      dockRight = Math.min(across - 12, Math.round((dockRect.right - stageRect.left) / scale) - 6);
      mailZoneLeft =
        mailRect.width > 0
          ? Math.round((mailRect.left - stageRect.left) / scale) - 10
          : dockRight + 6;
    }
    if (across !== canvas.width || up !== canvas.height) {
      const before = Math.max(1, canvas.width);
      canvas.width = across;
      canvas.height = up;
      pets.forEach((pet) => (pet.x = clampDockX(pet.x * (across / before))));
      if (everyone.length) gather();
    } else if (pets.length) {
      settle();
      pets.forEach((pet) => (pet.x = clampDockX(pet.x)));
    }
    draw(performance.now());
    wind();
  };

  new ResizeObserver(measure).observe(place);
  new IntersectionObserver(([entry]) => {
    seen = entry.isIntersecting;
    wind();
  }).observe(place);
  document.addEventListener("visibilitychange", wind);
  still.addEventListener("change", wind);

  const spot = (event: PointerEvent) => {
    const area = canvas.getBoundingClientRect();
    return {
      x: (event.clientX - area.left) / scale,
      y: (area.bottom - event.clientY) / scale - floorOffset,
    };
  };
  const petAt = (event: PointerEvent) => {
    const { x, y } = spot(event);
    return (
      pets.findLast(
        (pet) => Math.abs(pet.x - x) < 13 && y > pet.y - 3 && y < pet.y + poseOf(pet).height + 3,
      ) ?? null
    );
  };
  const greet = (pet: Pet, now: number) => {
    pet.act = null;
    pet.mood = "love";
    pet.heart = now + 1400;
    pet.until = now + 1500;
    pet.goal = clampDockX(pet.x);
    if (!still.matches && !paused) pet.fall = JUMP;
  };
  const overMailbox = (x: number) => x >= mailZoneLeft;

  canvas.addEventListener("pointerdown", (event) => {
    const pet = petAt(event);
    if (!pet || event.button !== 0) return;
    canvas.setPointerCapture(event.pointerId);
    const now = performance.now();
    held = {
      pet,
      fromX: event.clientX,
      fromY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      lastT: now,
      vx: 0,
      vy: 0,
      moved: false,
      at: pet.x,
    };
    pet.act = null;
    pet.vx = 0;
    pet.fall = 0;
    pet.mood = "happy";
    canvas.dataset.holding = "";
    mailDock.dataset.armed = "";
    setHint(`Drag ${pet.mascot.design.name} to the mailbox to send a postcard`, true);
    wind();
  });

  canvas.addEventListener("pointermove", (event) => {
    if (!held) {
      const over = petAt(event);
      if (over === hovered) return;
      hovered = over;
      canvas.toggleAttribute("data-over", over !== null);
      if (over && over.y === 0 && !over.act && over.mood !== "love") {
        over.mood = "happy";
        over.goal = over.x;
        over.until = performance.now() + 1600;
      }
      if (!frame) draw(performance.now());
      return;
    }
    if (Math.hypot(event.clientX - held.fromX, event.clientY - held.fromY) > 6) held.moved = true;
    if (!held.moved) return;
    const now = performance.now();
    const dt = Math.max(0.012, (now - held.lastT) / 1000);
    held.vx = ((event.clientX - held.lastX) / scale / dt) * 0.45;
    held.vy = ((held.lastY - event.clientY) / scale / dt) * 0.45;
    held.lastX = event.clientX;
    held.lastY = event.clientY;
    held.lastT = now;

    const { pet } = held;
    const { x, y } = spot(event);
    pet.x = Math.min(canvas.width - 10, Math.max(10, x));
    pet.y = Math.max(0, Math.min(canvas.height - floorOffset - 18, y - poseOf(pet).height / 2));
    pet.fall = 0;
    const ready = overMailbox(pet.x);
    box.toggleAttribute("data-open", ready);
    mailDock.toggleAttribute("data-open", ready);
    setHint(
      ready
        ? `Release to write a postcard with ${pet.mascot.design.name}!`
        : `Drag ${pet.mascot.design.name} to the mailbox to send a postcard`,
      true,
    );
  });

  const release = (event: PointerEvent) => {
    if (!held) return;
    const { pet, moved, at, vx, vy } = held;
    held = null;
    delete canvas.dataset.holding;
    delete mailDock.dataset.armed;
    const posted = event.type === "pointerup" && moved && overMailbox(pet.x);
    box.removeAttribute("data-open");
    mailDock.removeAttribute("data-open");
    setHint(DEFAULT_HINT, false);
    if (!moved) {
      greet(pet, performance.now());
    } else if (posted) {
      pet.x = clampDockX(at);
      pet.y = 0;
      pet.vx = 0;
      pet.fall = 0;
      settle();
      onPost(pet.mascot);
    } else {
      pet.x = clampDockX(pet.x);
      pet.vx = still.matches ? 0 : Math.max(-95, Math.min(95, vx));
      pet.fall = still.matches ? 0 : Math.max(-40, Math.min(85, vy));
      pet.goal = pet.x;
      settle();
    }
    wind();
    if (!frame) draw(performance.now());
  };

  canvas.addEventListener("pointerup", release);
  canvas.addEventListener("pointercancel", release);
  canvas.addEventListener("pointerleave", () => {
    hovered = null;
    canvas.removeAttribute("data-over");
    if (!frame) draw(performance.now());
  });

  box.addEventListener("click", () => {
    const one = pets[Math.floor(Math.random() * pets.length)];
    if (one) onPost(one.mascot);
  });

  measure();
  return {
    fill(mascots) {
      if (everyone.length || !mascots.length) return;
      everyone = [...mascots].sort(() => Math.random() - 0.5);
      gather(true);
      draw(performance.now());
      wind();
    },
    pause(next) {
      paused = next;
      wind();
    },
  };
}
