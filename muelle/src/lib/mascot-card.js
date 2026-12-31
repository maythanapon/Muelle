import { deflateSync } from "node:zlib";
import { cellColor, COLUMNS, drawGrid, mainColor } from "./mascot.js";

/** @typedef {import("./mascot.js").Design} Design */

// The picture of a shared link: the mascot on a Dock, drawn in its own pixels
// and written as a PNG with a palette, so it needs no image library.

/** A cell of the drawing, in pixels. */
const CELL = 15;
const ACROSS = 80;
const DOWN = 42;
export const CARD = { width: ACROSS * CELL, height: DOWN * CELL };
const FLOOR = 32;
const TILES = ["#343a46", "#3f8cff", "#ffb52e", "#ef5da8", "#8a63f0", "#36c275", "#ff6b4a"];
const HEART = [".#.#.", "#####", "#####", ".###.", "..#.."];

/** @param {string} color */
const channels = (color) => [1, 3, 5].map((at) => Number.parseInt(color.slice(at, at + 2), 16));
/** @param {string} from @param {string} to @param {number} share */
const mix = (from, to, share) => {
  const [a, b] = [channels(from), channels(to)];
  return `#${a
    .map((value, at) =>
      Math.round(value + (b[at] - value) * share)
        .toString(16)
        .padStart(2, "0"),
    )
    .join("")}`;
};

/** @param {string} type @param {Buffer} data */
function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  let crc = ~0;
  for (const byte of body) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const check = Buffer.alloc(4);
  check.writeUInt32BE(~crc >>> 0);
  return Buffer.concat([length, body, check]);
}

/** @param {string[][]} cells one colour each */
function png(cells) {
  const palette = [...new Set(cells.flat())];
  const index = new Map(palette.map((color, at) => [color, at]));
  const header = Buffer.alloc(13);
  header.writeUInt32BE(cells[0].length * CELL, 0);
  header.writeUInt32BE(cells.length * CELL, 4);
  // Eight bits for each pixel, which are places in the palette.
  header.set([8, 3, 0, 0, 0], 8);
  const lines = cells.flatMap((row) => {
    const line = Buffer.from([0, ...row.flatMap((color) => Array(CELL).fill(index.get(color)))]);
    return Array(CELL).fill(line);
  });
  return Buffer.concat([
    Buffer.from("\x89PNG\r\n\x1a\n", "latin1"),
    chunk("IHDR", header),
    chunk("PLTE", Buffer.from(palette.flatMap(channels))),
    chunk("IDAT", deflateSync(Buffer.concat(lines), { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** @param {Design} design */
export function drawCard(design) {
  const own = mainColor(design);
  const sky = mix("#f6f3ea", own, 0.34);
  const paper = mix(sky, "#2b1412", 0.045);
  const glass = mix(sky, "#ffffff", 0.62);
  const cells = Array.from({ length: DOWN }, (_, y) =>
    Array.from({ length: ACROSS }, (_, x) => (x % 4 === 0 || y % 4 === 0 ? paper : sky)),
  );
  /** @param {number} left @param {number} top @param {number} width @param {number} height
   *  @param {string} color @param {number} [corner] */
  const box = (left, top, width, height, color, corner = 0) => {
    for (let y = 0; y < height; y += 1)
      for (let x = 0; x < width; x += 1) {
        const fromSide = Math.min(x, width - 1 - x) + Math.min(y, height - 1 - y);
        if (fromSide >= corner) cells[top + y][left + x] = color;
      }
  };

  box(11, FLOOR + 1, 58, 8, mix(sky, "#2b1412", 0.16), 2);
  box(11, FLOOR, 58, 8, glass, 2);
  TILES.forEach((color, at) => {
    box(13 + at * 8, FLOOR + 1, 6, 6, color, 1);
    box(14 + at * 8, FLOOR + 1, 4, 1, mix(color, "#ffffff", 0.45));
  });

  const pose = drawGrid(design, "happy", false);
  const left = (ACROSS - COLUMNS) / 2;
  const top = FLOOR - pose.length;
  box(left + 4, FLOOR, COLUMNS - 8, 1, mix(glass, "#2b1412", 0.3), 1);
  pose.forEach((row, y) =>
    row.forEach((cell, x) => {
      const color = cellColor(design, cell);
      if (color && cells[top + y]) cells[top + y][left + x] = color.toLowerCase();
    }),
  );
  HEART.forEach((row, y) =>
    [...row].forEach((cell, x) => {
      if (cell === "#") cells[Math.max(1, top - 1) + y][left + COLUMNS + 3 + x] = "#e2463c";
    }),
  );
  return png(cells);
}
