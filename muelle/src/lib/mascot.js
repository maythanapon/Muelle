// @ts-check
/**
 * The mascots users create, for the gallery and its API: what is accepted and
 * how it is drawn. A port of `crates/muelle-config/src/mascot_design.rs`; both
 * are tested against the same drawings, so change them together. Plain
 * JavaScript, because the browser, Vercel and Node load this same file.
 */

/**
 * @typedef {{ row: number, col: number, rows: string[] }} Piece
 * @typedef {{
 *   name: string, palette: Record<string, string>, body: string[],
 *   back: Piece[], front: Piece[], eyes: { row: number, col: number },
 *   mouth: { row: number, style: "cat" | "smile" | "none" },
 *   feet: [number, number], hand: string,
 * }} Design
 * @typedef {"neutral" | "happy" | "love" | "sad" | "sleep"} Face
 */

const HALF = 12;
const MIRROR = 23;
export const COLUMNS = 26;
const MAX_NAME = 24;
/** A row of the body this long was miscounted; any other is another thing. */
const SLIP = [8, 16];
const MAX_PIECES = 6;
const MAX_COLORS = 16;

/** @type {Record<string, string>} */
const SHARED = {
  k: "#2b1412",
  e: "#2b1412",
  p: "#f48c8c",
  m: "#e2463c",
  b: "#46a0eb",
  w: "#ffffff",
};

/** @type {Face[]} */
export const FACES = ["neutral", "happy", "love", "sad", "sleep"];

/** Rows and columns from the eye's centre, mirrored onto the other.
 *  @type {Record<Face, [number, number][]>} */
const EYES = {
  neutral: [
    [0, 2],
    [1, 2],
    [2, 2],
  ],
  happy: [
    [1, 0],
    [0, 1],
    [0, 2],
    [1, 3],
  ],
  love: [
    [0, 1],
    [0, 2],
    [1, 3],
    [2, 1],
    [2, 2],
  ],
  sad: [
    [1, 0],
    [2, 1],
    [2, 2],
    [1, 3],
  ],
  sleep: [
    [1, 1],
    [1, 2],
    [1, 3],
  ],
};
const OPEN = ["eeee", "emme", ".ee."];

/** @param {unknown} value @returns {value is Record<string, unknown>} */
const isRecord = (value) => typeof value === "object" && value !== null && !Array.isArray(value);
/** @param {unknown} value @returns {value is number} */
const isPlace = (value) =>
  typeof value === "number" && Number.isInteger(value) && value >= 0 && value < 64;
/** @param {unknown} value @returns {value is string[]} */
const isRows = (value) =>
  Array.isArray(value) &&
  value.length <= 25 &&
  value.every((row) => typeof row === "string" && row.length <= COLUMNS);

/** Letters, numbers and simple signs: a name cannot carry a link or markup.
 *  @param {string} name */
export function tidyName(name) {
  const plain = name
    .normalize("NFC")
    .replace(/[^\p{L}\p{M}\p{N}\p{Extended_Pictographic} '’&!-]/gu, " ");
  return [...plain.replace(/\s+/g, " ").trim()].slice(0, MAX_NAME).join("").trim();
}

/**
 * The design with only the fields it needs, or `null` if it cannot be drawn.
 * @param {unknown} value
 * @returns {Design | null}
 */
export function checkDesign(value) {
  if (
    !isRecord(value) ||
    !isRecord(value.palette) ||
    !isRecord(value.eyes) ||
    !isRecord(value.mouth)
  )
    return null;
  const { name, body, back = [], front = [], eyes, mouth, feet, hand } = value;

  /** @type {Record<string, string>} */
  const palette = {};
  for (const key of Object.keys(value.palette).sort()) {
    const color = value.palette[key];
    if (key in SHARED) continue;
    if (!/^[A-Za-z0-9]$/.test(key) || typeof color !== "string" || !/^#[0-9a-f]{6}$/i.test(color))
      return null;
    palette[key] = color.toLowerCase();
  }
  const colors = Object.keys(palette).length;
  if (typeof name !== "string" || name.length > 200 || colors < 1 || colors > MAX_COLORS)
    return null;
  /** @param {string} key */
  const known = (key) => key in SHARED || Object.hasOwn(palette, key);
  /** @param {string} row */
  const drawable = (row) => [...row].every((key) => key === "." || known(key));

  if (
    !isRows(body) ||
    body.length < 14 ||
    !body.every((row) => row.length === HALF && row[0] === "." && drawable(row))
  )
    return null;
  /** @param {unknown} pieces @returns {Piece[] | null} */
  const checkPieces = (pieces) => {
    if (!Array.isArray(pieces) || pieces.length > MAX_PIECES) return null;
    const checked = [];
    for (const piece of pieces) {
      if (!isRecord(piece) || !isPlace(piece.row) || !isPlace(piece.col) || !isRows(piece.rows))
        return null;
      const { row, col, rows } = piece;
      if (row + rows.length > body.length) return null;
      if (!rows.every((line) => col + line.length <= COLUMNS && drawable(line))) return null;
      checked.push({ row, col, rows: [...rows] });
    }
    return checked;
  };
  const behind = checkPieces(back);
  const over = checkPieces(front);
  if (!behind || !over) return null;

  if (!isPlace(eyes.row) || !isPlace(eyes.col) || eyes.col < 6 || eyes.col > 8) return null;
  if (eyes.row < 2 || eyes.row + 5 > body.length) return null;
  if (!isPlace(mouth.row) || mouth.row <= eyes.row || mouth.row + 3 > body.length) return null;
  const { style } = mouth;
  if (style !== "cat" && style !== "smile" && style !== "none") return null;
  // Mirrored, a hole in the head or the belly would split it in two. Further
  // out than the face, gills or an arm may stand apart.
  const solid = body.slice(Math.max(eyes.row - 3, 0), Math.min(mouth.row + 3, body.length - 2));
  if (!solid.every((row) => /^\.*[^.]+$/.test(row.slice(HALF / 2)))) return null;
  if (!body.some((row) => /^\.{0,3}[^.]/.test(row))) return null;
  if (!Array.isArray(feet) || feet.length !== 2 || !isPlace(feet[0]) || !isPlace(feet[1]))
    return null;
  if (
    feet[0] >= HALF ||
    feet[1] >= HALF ||
    typeof hand !== "string" ||
    hand.length !== 1 ||
    !known(hand)
  )
    return null;

  return {
    name: tidyName(name) || "Mascot",
    palette,
    body: [...body],
    back: behind,
    front: over,
    eyes: { row: eyes.row, col: eyes.col },
    mouth: { row: mouth.row, style },
    feet: [feet[0], feet[1]],
    hand,
  };
}

/**
 * An answer as it was before a chat's copy button wrote it as Markdown, with a
 * backslash at the end of each line and its spaces as entities.
 * @param {string} text
 */
const unescape = (text) =>
  text
    .replace(/&#x20;|&nbsp;|\u00a0/g, " ")
    .replace(/&quot;|[\u201c\u201d]/g, '"')
    .replaceAll("\u2026", "...")
    // What JSON never escapes.
    .replace(/\\(?!["\\/bfnrtu])/g, "");

/** The colours of the prompt's animal base, for the letters AIs forget.
 *  @type {Record<string, string>} */
const BASE = { I: "#f29a94", L: "#fff0d6", N: "#7a3b30" };

/**
 * Gives a colour to the letters of the drawing that have none: the one of the
 * same letter in the other case, or the base's.
 * @param {Record<string, unknown>} value
 */
function mendPalette({ palette, body, back, front, hand }) {
  if (!isRecord(palette)) return;
  const pieces = [back, front].flatMap((side) => (Array.isArray(side) ? side : []));
  const drawn = [body, ...pieces.map((piece) => piece?.rows), hand].flat().join("");
  for (const key of new Set(drawn)) {
    if (!/[A-Za-z]/.test(key) || key in SHARED || Object.hasOwn(palette, key)) continue;
    const upper = key.toUpperCase();
    const twin = key === upper ? key.toLowerCase() : upper;
    let color = Object.hasOwn(palette, twin) ? palette[twin] : BASE[upper];
    if (upper === "S" && !color && /^#[0-9a-f]{6}$/i.test(String(palette.A)))
      // The shade of the main colour.
      color = `#${[1, 3, 5]
        .map((at) =>
          Math.floor((Number.parseInt(String(palette.A).slice(at, at + 2), 16) * 7) / 10),
        )
        .map((part) => part.toString(16).padStart(2, "0"))
        .join("")}`;
    if (color) palette[key] = color;
  }
}

/**
 * Puts right the slips AIs make when they count cells, as `mend` does in the
 * app: a row of the body too long or too short, a hole in the face or belly, a
 * piece that sticks out of the grid. The silhouette is counted from its outer
 * edge, so a row is cut or filled at the centre.
 * @param {Record<string, unknown>} value
 */
function mend(value) {
  mendPalette(value);
  const { body, eyes, mouth } = value;
  if (!Array.isArray(body)) return;
  const rows = body.map((row) => {
    if (typeof row !== "string" || row.length < SLIP[0] || row.length > SLIP[1]) return row;
    const cut = row.slice(0, HALF);
    return cut.padEnd(HALF, cut.at(-1));
  });
  if (isRecord(eyes) && isRecord(mouth) && isPlace(eyes.row) && isPlace(mouth.row)) {
    const end = Math.min(mouth.row + 3, rows.length - 2);
    for (let y = Math.max(eyes.row - 3, 0); y < end; y += 1) {
      if (typeof rows[y] !== "string") continue;
      let near = ".";
      rows[y] = [...rows[y]]
        .map((key, x) => {
          if (x < HALF / 2) return key;
          if (key !== ".") near = key;
          return near;
        })
        .join("");
    }
  }
  value.body = rows;
  for (const side of ["back", "front"]) {
    const pieces = value[side];
    if (!Array.isArray(pieces)) continue;
    value[side] = pieces.flatMap((piece) => {
      if (!isRecord(piece) || !Array.isArray(piece.rows)) return [piece];
      if (typeof piece.row !== "number" || typeof piece.col !== "number") return [piece];
      const room = Math.max(COLUMNS - piece.col, 0);
      const kept = piece.rows
        .slice(0, Math.max(rows.length - piece.row, 0))
        .map((row) => (typeof row === "string" ? row.slice(0, room) : row));
      return kept.some((row) => row !== "") ? [{ ...piece, rows: kept }] : [];
    });
  }
}

/**
 * The first row over the face that is wide and open at the centre: a head
 * drawn inside out, which mirrored is two peaks. -1 without one. As
 * `MascotDesign::split_head` in the app; one already published is still drawn.
 * @param {Design} design
 */
function splitHead({ body, eyes }) {
  return body
    .slice(0, Math.max(eyes.row - 3, 0))
    .findIndex((row) => row.endsWith(".") && row.replaceAll(".", "").length > 5);
}

/** What to tell the AI about a drawing that `checkDesign` refuses.
 *  @param {Record<string, unknown>} value */
function explain({ palette, body, back, front, eyes, mouth, hand }) {
  const colors = isRecord(palette) ? Object.keys(palette) : [];
  if (!colors.some((key) => !(key in SHARED))) return "The palette has no colors.";
  if (isRecord(palette))
    for (const [key, color] of Object.entries(palette))
      if (
        !(key in SHARED) &&
        (!/^[A-Za-z0-9]$/.test(key) || !/^#[0-9a-f]{6}$/i.test(String(color)))
      )
        return `The palette entry ${key}: ${color} is not one letter and a #rrggbb color.`;
  if (colors.length > MAX_COLORS) return `The palette has more than ${MAX_COLORS} colors.`;
  const pieces = [back, front].flatMap((side) => (Array.isArray(side) ? side : []));
  const drawn = [body, ...pieces.map((piece) => piece?.rows)].flat().join("") + String(hand ?? "");
  const unknown = [...new Set(drawn)].filter((key) => key !== "." && !(key in SHARED));
  const missing = unknown.filter((key) => !colors.includes(key));
  if (missing.length) return `These characters are not in the palette: ${missing.join(" ")}.`;
  const height = Array.isArray(body) ? body.length : 0;
  if (!isRecord(eyes) || !isPlace(eyes.row) || eyes.row < 2 || eyes.row + 5 > height)
    return "eyes.row leaves no room for the eyes.";
  if (!isRecord(mouth) || !isPlace(mouth.row) || mouth.row <= eyes.row || mouth.row + 3 > height)
    return "mouth.row has to be 2 or 3 rows under eyes.row, on the face.";
  return "The drawing breaks one of the rules: check the body, the feet and the hand against them.";
}

/**
 * The design in an AI's answer, whatever surrounds it, or what to tell the AI.
 * `mended` says that some cells had to be put right.
 * @param {string} answer
 * @returns {{ design: Design, mended: boolean, problem?: undefined }
 *   | { design?: undefined, mended?: undefined, problem: string }}
 */
export function readDesign(answer) {
  const text = unescape(answer);
  const from = text.indexOf("{");
  const to = text.lastIndexOf("}");
  if (from < 0 || to < from) return { problem: "There is no JSON object in the answer." };
  let value;
  try {
    value = JSON.parse(text.slice(from, to + 1));
  } catch {
    return { problem: "The JSON is cut or broken. Answer with the whole object." };
  }
  if (!isRecord(value)) return { problem: "There is no JSON object in the answer." };
  const given = JSON.stringify(value);
  mend(value);
  const mended = JSON.stringify(value) !== given;
  if (Array.isArray(value.body)) {
    const rows = value.body;
    const wrong = rows.findIndex((row) => typeof row !== "string" || row.length !== HALF);
    if (wrong >= 0)
      return {
        problem: `Body row ${wrong} has ${String(rows[wrong]).length} characters; every row needs ${HALF}.`,
      };
    if (rows.length < 14 || rows.length > 25)
      return { problem: `The body has ${rows.length} rows; it needs 14 to 25.` };
    // As the app does: the outline's column, and eyes within reach.
    value.body = rows.map((row) => `.${row.slice(1)}`);
    if (isRecord(value.eyes) && isPlace(value.eyes.col))
      value.eyes.col = Math.min(Math.max(value.eyes.col, 6), 8);
  }
  const design = checkDesign(value);
  if (design) {
    const row = splitHead(design);
    if (row >= 0)
      return {
        problem: `Body row ${row} ends in ".", and mirrored it splits the head in two peaks. The last character of a row is the centre of the head: draw the top of the head there, and only ears of 5 cells or less apart from it.`,
      };
  }
  return design ? { design, mended } : { problem: explain(value) };
}

/** A dark cell on every free side of what is drawn. @param {string[][]} grid */
function outline(grid) {
  const drawn = grid.map((row) => row.map((cell) => cell !== "."));
  grid.forEach((row, y) =>
    row.forEach((_, x) => {
      if (
        !drawn[y][x] &&
        (drawn[y + 1]?.[x] || drawn[y][x + 1] || drawn[y - 1]?.[x] || drawn[y][x - 1])
      )
        row[x] = "k";
    }),
  );
}

/**
 * The mascot with `face`, standing or mid-step, cell by cell.
 * @param {Design} design @param {Face} face @param {boolean} step
 */
export function drawGrid(design, face, step) {
  const height = design.body.length + 2;
  const blank = () => Array.from({ length: height }, () => Array(COLUMNS).fill("."));
  /** @param {string[][]} grid @param {number} row @param {number} column @param {string} cell */
  const put = (grid, row, column, cell) => {
    if (grid[row]?.[column] !== undefined) grid[row][column] = cell;
  };
  /** @param {string[][]} grid @param {Piece} piece */
  const stamp = (grid, piece) =>
    piece.rows.forEach((row, y) =>
      [...row].forEach((cell, x) => {
        if (cell !== ".") put(grid, piece.row + 1 + y, piece.col + x, cell);
      }),
    );

  const grid = blank();
  design.body.forEach((row, y) =>
    [...row].forEach((cell, x) => {
      if (cell === ".") return;
      put(grid, y + 1, x, cell);
      put(grid, y + 1, MIRROR - x, cell);
    }),
  );
  const behind = blank();
  design.back.forEach((piece) => stamp(behind, piece));
  // Each with its own outline, so a tail stands out from the body.
  outline(grid);
  outline(behind);
  grid.forEach((row, y) =>
    row.forEach((cell, x) => {
      if (cell === ".") row[x] = behind[y][x];
    }),
  );
  design.front.forEach((piece) => stamp(grid, piece));

  if (step) {
    const from = Math.max(Math.min(...design.feet) - 1, 0);
    for (let x = from; x <= Math.max(...design.feet) + 1; x += 1) {
      if (grid[height - 1][x] === ".") continue;
      grid[height - 2][x] = "k";
      grid[height - 1][x] = ".";
    }
  }

  const top = design.eyes.row;
  const left = design.eyes.col - 2;
  for (const [y, x] of EYES[face]) {
    put(grid, top + y, left + x, "e");
    put(grid, top + y, MIRROR - left - x, "e");
  }
  for (const x of [0, 1]) {
    put(grid, top + 3, left + x, "p");
    put(grid, top + 3, MIRROR - left - x, "p");
  }
  /** @type {[number, string[]]} */
  let mouth = [0, []];
  if (design.mouth.style !== "none") {
    if (face === "happy" || face === "love") mouth = [10, OPEN];
    else if (face === "sad") mouth = [10, [".ee.", "e..e"]];
    else if (face === "sleep") mouth = [10, [".ee.", "eppe", ".ee."]];
    else mouth = design.mouth.style === "cat" ? [9, ["e.ee.e", ".e..e."]] : [10, ["e..e", ".ee."]];
  }
  mouth[1].forEach((line, y) =>
    [...line].forEach((cell, x) => {
      if (cell !== ".") put(grid, design.mouth.row + 1 + y, mouth[0] + x, cell);
    }),
  );
  if (face === "sad") for (const y of [3, 4]) put(grid, top + y, MIRROR - left - 1, "b");
  return grid;
}

/** @param {Design} design @param {string} cell */
export const cellColor = (design, cell) => SHARED[cell] ?? design.palette[cell];

/** The colour there is most of in its body: its card takes a little of it.
 *  @param {Design} design */
export function mainColor({ body, palette }) {
  const cells = body.join("");
  /** @param {string} key */
  const count = (key) => cells.split(key).length;
  return palette[Object.keys(palette).reduce((a, b) => (count(b) > count(a) ? b : a))];
}
