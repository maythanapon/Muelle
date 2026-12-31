import { cellColor, COLUMNS, drawGrid, type Design, type Face } from "@/lib/mascot.js";

const sprites = new WeakMap<Design, Map<string, HTMLCanvasElement>>();

/** One pose, drawn once however many times it is shown. */
export function sprite(design: Design, face: Face, step = false): HTMLCanvasElement {
  let poses = sprites.get(design);
  if (!poses) sprites.set(design, (poses = new Map()));
  const key = `${face}${step}`;
  let canvas = poses.get(key);
  if (canvas) return canvas;
  canvas = document.createElement("canvas");
  const grid = drawGrid(design, face, step);
  canvas.width = COLUMNS;
  canvas.height = grid.length;
  const context = canvas.getContext("2d");
  grid.forEach((row, y) =>
    row.forEach((cell, x) => {
      const color = cellColor(design, cell);
      if (!color || !context) return;
      context.fillStyle = color;
      context.fillRect(x, y, 1, 1);
    }),
  );
  poses.set(key, canvas);
  return canvas;
}
