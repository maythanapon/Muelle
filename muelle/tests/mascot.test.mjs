import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { checkDesign, drawGrid, FACES, readDesign } from "../src/lib/mascot.js";

const shared = new URL("../../crates/muelle-config/src/mascot_design/", import.meta.url);
const cat = () => JSON.parse(readFileSync(new URL("cat.json", shared), "utf8"));

test("the gallery draws a mascot cell by cell as the Dock does", () => {
  const design = checkDesign(cat());
  assert.ok(design);
  const drawn = FACES.flatMap((face) =>
    [false, true].map((step) => {
      const rows = drawGrid(design, face, step).map((row) => row.join(""));
      return `${face}${step ? " step" : ""}\n${rows.join("\n")}\n`;
    }),
  ).join("\n");
  assert.equal(drawn, readFileSync(new URL("cat.txt", shared), "utf8").replaceAll("\r\n", "\n"));
});

test("only a design that can be drawn is accepted, without anything else in it", () => {
  const edits = {
    "short row": (d) => {
      d.body[3] = "...OO";
    },
    "few rows": (d) => {
      d.body = d.body.slice(0, 5);
    },
    "unknown color": (d) => {
      d.body[3] = "....?OOOOOOO";
    },
    "not a color": (d) => {
      d.palette.O = "url(x)";
    },
    hole: (d) => {
      d.body[6] = "...OOccccc..";
    },
    "piece outside": (d) => {
      d.back[0].col = 24;
    },
    "huge row number": (d) => {
      d.back[0].row = 1e9;
    },
    eyes: (d) => {
      d.eyes.row = 0;
    },
    mouth: (d) => {
      d.mouth.row = 99;
    },
    style: (d) => {
      d.mouth.style = "<b>";
    },
    hand: (d) => {
      d.hand = "constructor";
    },
    "palette missing": (d) => {
      delete d.palette;
    },
  };
  for (const [name, edit] of Object.entries(edits)) {
    const design = cat();
    edit(design);
    assert.equal(checkDesign(design), null, name);
  }
  for (const value of [null, [], "x", 3, {}]) assert.equal(checkDesign(value), null);
  assert.equal("extra" in checkDesign({ ...cat(), extra: "x".repeat(5000) }), false);
});

test("gills or an arm may stand apart from the face", () => {
  const design = cat();
  design.body[6] = ".O.OOccccccc";
  assert.ok(checkDesign(design));
});

test("an answer is read with talk around it, and a wrong one says what to fix", () => {
  assert.equal(
    readDesign(`Here it is:\n\`\`\`json\n${JSON.stringify(cat())}\n\`\`\``).design.name,
    "Tabby",
  );
  const wrong = cat();
  wrong.body[3] = "...OO";
  assert.match(readDesign(JSON.stringify(wrong)).problem, /row 3 has 5/);
  for (const text of ["", "sorry", "} {", '{"name":']) assert.ok(readDesign(text).problem);
});

test("a name cannot carry a link or markup", () => {
  const named = (name) => checkDesign({ ...cat(), name }).name;
  assert.equal(named("Ñandú de Año Nuevo"), "Ñandú de Año Nuevo");
  assert.equal(named("ペンギン 🐧"), "ペンギン 🐧");
  assert.equal(named("<b>https://evil.example/x</b>"), "b https evil example x b");
  assert.equal(named("  \u202e\n "), "Mascot");
  assert.equal([...named("a".repeat(150))].length, 24);
});

test("miscounted cells are put right, as the app does", () => {
  const read = (edit) => {
    const design = cat();
    edit(design);
    return readDesign(JSON.stringify(design));
  };
  const whole = checkDesign(cat());
  assert.equal(readDesign(JSON.stringify(cat())).mended, false);
  for (const [y, row] of [
    [3, "...OOOOOSOSOO"],
    [6, "...OOccccc"],
    [6, "...OOccc.ccc"],
    [6, "...OOccccc.."],
  ]) {
    const { design, mended } = read((d) => {
      d.body[y] = row;
    });
    assert.deepEqual(design, whole, row);
    assert.equal(mended, true);
  }
  assert.equal(
    read((d) => {
      d.back[0].col = 24;
    }).design.back[0].rows[4],
    "OO",
  );
  assert.deepEqual(
    read((d) => {
      d.back[0].row = 1e9;
    }).design.back,
    [],
  );
  assert.match(
    read((d) => {
      d.body[2] = "..OOOOOOOO..";
    }).problem,
    /row 2 ends in "\."/,
  );
  assert.match(
    read((d) => {
      d.hand = "?";
    }).problem,
    /not in the palette: \?/,
  );
  assert.match(
    read((d) => {
      d.palette.O = "orange";
    }).problem,
    /O: orange/,
  );
  assert.match(
    read((d) => {
      d.mouth.row = 3;
    }).problem,
    /mouth\.row/,
  );
  assert.match(
    read((d) => {
      d.eyes = null;
    }).problem,
    /eyes\.row/,
  );
});

// What ChatGPT's copy button gives: its ears are `i`, its palette has `I`.
test("an answer copied as Markdown and short of colors is read", () => {
  const copied = readFileSync(new URL("copied.md", shared), "utf8");
  const { design } = readDesign(copied);
  assert.equal(design.name, "León");
  assert.equal(design.palette.i, design.palette.I);
  const short = readDesign(
    copied.replace('"L": "#fff0d6",', "").replace('"S": "#c9622b",', ""),
  ).design;
  assert.equal(short.palette.L, "#fff0d6");
  assert.equal(short.palette.S, "#b28c42");
  assert.match(readDesign(copied.replace('"D": "#8f3b27",', "")).problem, /not in the palette: D/);
});
