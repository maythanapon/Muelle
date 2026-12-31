import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { inflateSync } from "node:zlib";
import { checkDesign } from "../src/lib/mascot.js";
import { CARD, drawCard } from "../src/lib/mascot-card.js";
import { introduce } from "../src/lib/mascot-share.js";

const id = "f8090900-bbbc-4b90-bf3c-9a7bbfac18ee";
const page = `<title>Gallery</title><link rel="canonical" href="https://muelle.crafter.run/mascots">
<meta property="og:site_name" content="Muelle"><meta property="og:title" content="Gallery">
<meta property="og:url" content="https://muelle.crafter.run/mascots"/><meta name="twitter:image" content="/og.png">`;

test("a shared link says which mascot it is, and nothing it says is markup", () => {
  const html = introduce(page, { id, name: `"><script>$&`, author: null, postcard: false });
  assert.ok(!html.includes("<script>"));
  assert.match(html, /og:title" content="&#34;&#62;&#60;script&#62;\$&#38; · Muelle mascot"/);
  assert.ok(html.includes(`og:url" content="https://muelle.crafter.run/mascots?pet=${id}"`));
  assert.ok(
    html.includes(`twitter:image" content="https://muelle.crafter.run/api/mascot-image?id=${id}"`),
  );
  // What search engines read stays: every link is the same page to them.
  assert.ok(html.includes('rel="canonical" href="https://muelle.crafter.run/mascots"'));
  assert.ok(html.includes('og:site_name" content="Muelle"'));
  assert.match(
    introduce(page, { id, name: "Shiba", author: null, postcard: true }),
    /Shiba brought you a postcard/,
  );
});

test("the picture of a link is a whole PNG of its size", () => {
  const shared = new URL("../../crates/muelle-config/src/mascot_design/cat.json", import.meta.url);
  const image = drawCard(checkDesign(JSON.parse(readFileSync(shared, "utf8"))));
  assert.equal(image.toString("latin1", 1, 4), "PNG");
  assert.equal(image.readUInt32BE(16), CARD.width);
  assert.equal(image.readUInt32BE(20), CARD.height);
  const at = image.indexOf("IDAT");
  const data = inflateSync(image.subarray(at + 4, at + 4 + image.readUInt32BE(at - 4)));
  assert.equal(data.length, (CARD.width + 1) * CARD.height);
});
