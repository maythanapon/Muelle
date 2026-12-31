/**
 * What grows in the hero's meadow and where. Lengths are in scene units, the
 * same across and up, measured from the canvas's bottom left corner. Plants the
 * mockup would hide are never made.
 */

export interface Hole {
  left: number;
  right: number;
  /** The mockup's lower edge; everything above it between the sides is hidden. */
  bottom: number;
}

export interface MeadowLayout {
  width: number;
  hole: Hole | null;
  /** 1 on a computer, less on a phone. */
  density: number;
}

/** Floats per instance of each kind. */
export const STRIDE = {
  grass: 11,
  spike: 12,
  leaf: 12,
  petal: 16,
  disc: 12,
  pollen: 4,
  wing: 6,
} as const;

export interface MeadowScene {
  farBlades: Float32Array;
  farDiscs: Float32Array;
  farGrass: Float32Array;
  grass: Float32Array;
  spikes: Float32Array;
  leaves: Float32Array;
  petals: Float32Array;
  discs: Float32Array;
  nearBlades: Float32Array;
  pollen: Float32Array;
  wings: Float32Array;
}

const TAU = Math.PI * 2;
const GOLDEN_ANGLE = 2.3999632;

/** `species` in the petal shader. */
const PETAL = {
  daisy: 0,
  dandelion: 1,
  clover: 2,
  sepal: 4,
  poppy: 5,
  cornflower: 6,
  lavender: 7,
} as const;
const BLADE = { grass: 0, stem: 1, culm: 2 } as const;
const SOFT = { far: 0, near: 1 } as const;

/** Mulberry32: the same meadow on every visit. */
function random(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

type Flower = "poppy" | "cornflower" | "lavender" | "daisy" | "clover" | "dandelion";

/** Each side has its own mix, so neither mirrors the other. */
const LEFT_MIX: Flower[] = [
  "poppy",
  "daisy",
  "cornflower",
  "poppy",
  "daisy",
  "dandelion",
  "poppy",
  "cornflower",
  "clover",
];
const RIGHT_MIX: Flower[] = [
  "lavender",
  "daisy",
  "poppy",
  "lavender",
  "clover",
  "cornflower",
  "lavender",
  "daisy",
  "poppy",
];
const LOW_MIX: Flower[] = [
  "daisy",
  "cornflower",
  "clover",
  "poppy",
  "daisy",
  "dandelion",
  "cornflower",
];

export function buildMeadow({ width, hole, density }: MeadowLayout): MeadowScene {
  const next = random(20260417);
  const range = (min: number, max: number) => min + (max - min) * next();
  const farBlades: number[] = [];
  const farDiscs: number[] = [];
  const farGrass: number[] = [];
  const grass: number[] = [];
  const spikes: number[] = [];
  const leaves: number[] = [];
  const petals: number[] = [];
  const discs: number[] = [];
  const nearBlades: number[] = [];
  const pollen: number[] = [];
  const wings: number[] = [];

  /** The top of the grass: higher towards the edges, never a straight line. */
  const crest = (x: number) => {
    const edge = Math.abs((x / width) * 2 - 1);
    return 0.4 + 0.13 * edge * edge + 0.02 * Math.sin(x * 10.6) + 0.013 * Math.sin(x * 20.8 - 1.2);
  };

  const blade = (
    into: number[],
    x: number,
    y: number,
    z: number,
    height: number,
    wide: number,
    lean: number,
    curve: number,
    hue: number,
    bright: number,
    kind: number,
    phase = next() * TAU,
  ) => into.push(x / width, y, z, height, wide, lean, curve, hue, bright, kind, phase);

  /* ------------------------------------------------------------- Grass */

  /** Full height between two points at a side of the mockup. */
  const tallGrass = (from: number, to: number) => {
    const count = Math.round((to - from) * 2900 * density);
    for (let i = 0; i < count; i++) {
      const x = range(from, to);
      const top = crest(x);
      const tier = next();
      if (tier < 0.34) {
        const y = range(-0.04, top * 0.4);
        blade(
          farGrass,
          x,
          y,
          range(-0.95, -0.35),
          range(0.2, top - y + 0.05),
          range(0.003, 0.0052),
          range(-0.055, 0.055),
          range(-0.05, 0.05),
          range(-0.7, 0.3),
          range(0.42, 0.78),
          BLADE.grass,
        );
      } else if (tier < 0.8) {
        const y = range(-0.05, top * 0.28);
        blade(
          grass,
          x,
          y,
          range(-0.35, 0.38),
          range(0.16, top - y + 0.05),
          range(0.0038, 0.0072),
          range(-0.085, 0.085),
          range(-0.075, 0.075),
          range(-0.6, 1),
          range(0.6, 1.12),
          BLADE.grass,
        );
      } else {
        blade(
          grass,
          x,
          range(-0.06, 0.08),
          range(0.38, 0.92),
          range(0.12, top * 0.72),
          range(0.0048, 0.0095),
          range(-0.12, 0.12),
          range(-0.1, 0.1),
          range(-0.5, 1),
          range(0.75, 1.22),
          BLADE.grass,
        );
      }
    }
  };

  /** Only as tall as shows under the mockup. */
  const shortGrass = ({ left, right, bottom }: Hole) => {
    const top = bottom + 0.02;
    const count = Math.round((right - left) * 1500 * density);
    for (let i = 0; i < count; i++) {
      const y = range(-0.05, top * 0.45);
      const z = range(-0.6, 0.85);
      const into = z < -0.2 ? farGrass : grass;
      blade(
        into,
        range(left, right),
        y,
        z,
        range(0.05, Math.max(0.07, top - y)),
        range(0.0036, 0.0078),
        range(-0.05, 0.05),
        range(-0.04, 0.04),
        range(-0.6, 1),
        range(0.6, 1.15),
        BLADE.grass,
      );
    }
  };

  /** Tall grass gone to seed. */
  const culm = (x: number, height: number, lean: number) => {
    const y = range(0.02, 0.07);
    const z = range(-0.3, 0.25);
    const curve = lean * 0.4;
    const phase = next() * TAU;
    blade(grass, x - lean, y, z, height, 0.0036, lean, curve, 0.4, 1.05, BLADE.culm, phase);
    const count = 16 + Math.floor(next() * 8);
    for (let i = 0; i < count; i++) {
      const t = i / (count - 1);
      spikes.push(
        (x - lean) / width,
        y,
        z + 0.002,
        height,
        lean,
        curve,
        phase,
        0.68 + t * 0.32,
        (i % 2 ? -1 : 1) * range(0.18, 0.42),
        range(0.01, 0.016) * (1 - 0.35 * t),
        range(0.0022, 0.0034),
        range(0.78, 1.15),
      );
    }
  };

  const leaf = (x: number, y: number, z: number) => {
    const phase = next() * TAU;
    const bright = range(0.62, 1.1);
    const hue = range(-0.3, 0.45);
    const tilt = range(0.58, 0.92);
    const turn = range(-0.8, 0.8);
    if (next() < 0.35) {
      const size = range(0.018, 0.032);
      leaves.push(x / width, y, z, size, size, turn, tilt, 1, bright, hue, phase, y + 0.05);
      return;
    }
    const size = range(0.013, 0.022);
    for (let k = -1; k <= 1; k++) {
      leaves.push(
        x / width,
        y,
        z + k * 0.003,
        size,
        size * 1.18,
        turn + k * 1.15 + range(-0.12, 0.12),
        tilt,
        0,
        bright * (0.92 + 0.08 * k),
        hue,
        phase,
        y + 0.05,
      );
    }
  };

  /* ----------------------------------------------------------- Flowers */

  /** The top of a stem, where the parts of a flower are put. */
  const stem = (
    x: number,
    y: number,
    z: number,
    thick: number,
    tiltX: number,
    tiltY: number,
    stiff = 1.4,
  ) => {
    const lean = range(-0.028, 0.028);
    const base = Math.max(-0.02, y - range(0.26, 0.5));
    const height = y - base;
    const phase = next() * TAU;
    const foot = x - lean;
    blade(
      grass,
      foot,
      base,
      z - 0.015,
      height,
      thick,
      lean,
      0,
      range(0, 0.25),
      0.88,
      BLADE.stem,
      phase,
    );
    return {
      petal(
        angle: number,
        length: number,
        wide: number,
        lift: number,
        species: number,
        shade: number,
        from: number,
        behind = 0,
      ) {
        petals.push(
          foot / width,
          base,
          z - behind,
          height,
          lean,
          phase,
          stiff,
          tiltX,
          angle,
          length,
          wide,
          lift,
          species,
          shade,
          tiltY,
          from,
        );
      },
      disc(radius: number, style: 0 | 1) {
        discs.push(
          foot / width,
          base,
          z,
          height,
          lean,
          phase,
          stiff,
          tiltX,
          radius,
          tiltY,
          range(0.92, 1.12),
          style,
        );
      },
      /** A petal lower down the stem, by a share of its height. */
      along(
        share: number,
        angle: number,
        length: number,
        wide: number,
        shade: number,
        aside: number,
      ) {
        petals.push(
          (foot + aside) / width,
          base,
          z + 0.002,
          height * share,
          lean * share,
          phase,
          stiff,
          0.3,
          angle,
          length,
          wide,
          0.15,
          PETAL.lavender,
          shade,
          0,
          0.001,
        );
      },
    };
  };

  const poppy = (x: number, y: number, z: number, s: number) => {
    // Seen from the side it is a cup; from the front, a bowl with its crown.
    const head = stem(x, y, z, 0.0042 * s, range(0.35, 0.95), range(-0.35, 0.35), 1.15);
    const turn = next() * TAU;
    for (let i = 0; i < 4; i++) {
      const angle = turn + (i / 4) * TAU + range(-0.12, 0.12);
      head.petal(
        angle,
        0.05 * s * range(0.92, 1.08),
        0.084 * s,
        0.1,
        PETAL.poppy,
        range(0.88, 1.04),
        0.002 * s,
        0.004,
      );
      head.petal(
        angle + Math.PI / 4,
        0.041 * s * range(0.92, 1.08),
        0.066 * s,
        0.35,
        PETAL.poppy,
        range(0.78, 0.94),
        0.002 * s,
      );
    }
    head.disc(0.0125 * s, 1);
  };

  /** A poppy still closed hangs from its stem. */
  const poppyBud = (x: number, y: number, z: number, s: number) => {
    const head = stem(x, y, z, 0.0034 * s, 0.1, 0, 1.1);
    head.petal(-Math.PI / 2, 0.03 * s, 0.013 * s, 0, PETAL.poppy, 0.9, 0, 0.004);
    for (let i = -2; i <= 2; i++) {
      head.petal(
        -Math.PI / 2 + i * 0.2,
        0.028 * s,
        0.011 * s,
        0.1,
        PETAL.sepal,
        range(0.6, 0.95),
        0,
      );
    }
  };

  const cornflower = (x: number, y: number, z: number, s: number) => {
    const head = stem(x, y, z, 0.0036 * s, range(0.45, 0.9), range(-0.3, 0.3));
    for (let i = 0; i < 7; i++) {
      head.petal(
        -Math.PI / 2 + (i - 3) * 0.3,
        0.017 * s,
        0.009 * s,
        -0.4,
        PETAL.sepal,
        range(0.6, 0.9),
        0.002 * s,
        0.006,
      );
    }
    const turn = next() * TAU;
    for (let i = 0; i < 11; i++) {
      head.petal(
        turn + (i / 11) * TAU + range(-0.1, 0.1),
        0.032 * s * range(0.88, 1.12),
        0.019 * s,
        range(0, 0.25),
        PETAL.cornflower,
        range(0.85, 1.05),
        0.006 * s,
      );
    }
    for (let i = 0; i < 16; i++) {
      head.petal(
        i * GOLDEN_ANGLE,
        0.012 * s * range(0.8, 1.2),
        0.004 * s,
        0.8,
        PETAL.lavender,
        range(0.45, 0.85),
        0.003 * s,
        -0.004,
      );
    }
  };

  const lavender = (x: number, y: number, z: number, s: number) => {
    const head = stem(x, y, z, 0.0028 * s, 0.3, 0, 1.2);
    const whorls = 10;
    for (let i = 0; i < whorls; i++) {
      const t = i / (whorls - 1);
      // The lowest one stands a little apart, as in the real plant.
      const share = 1 - (i === 0 ? 0.31 : 0.25 * (1 - t));
      const size = s * (1 - 0.45 * t);
      for (let k = 0; k < 7; k++) {
        const side = (k / 6) * 2 - 1;
        head.along(
          share,
          Math.PI / 2 - side * 1.5 + range(-0.2, 0.2),
          0.0145 * size * range(0.8, 1.15),
          0.0085 * size,
          range(0.6, 1.1),
          side * 0.0035 * size,
        );
      }
    }
  };

  const daisy = (x: number, y: number, z: number, s: number, withered = false) => {
    const head = stem(x, y, z, 0.0042 * s, withered ? 1.05 : range(0.3, 0.85), range(-0.2, 0.2));
    const count = withered ? 13 : 20 + Math.floor(next() * 4);
    for (let i = 0; i < count; i++) {
      const back = i % 2 === 1;
      const shade = withered ? range(0.58, 0.68) : back ? range(0.86, 0.95) : range(0.95, 1.04);
      head.petal(
        (i / count) * TAU + range(-0.06, 0.06),
        0.036 * s * range(0.86, 1.12),
        0.0095 * s * (withered ? 0.7 : 1),
        withered ? -0.5 : back ? -0.05 : 0.05,
        PETAL.daisy,
        shade,
        0.012 * s,
        back ? 0.004 : 0,
      );
    }
    head.disc(0.0155 * s, 0);
  };

  const clover = (x: number, y: number, z: number, s: number) => {
    const head = stem(x, y, z, 0.005 * s, 0.28, 0);
    const count = 58;
    for (let i = 0; i < count; i++) {
      const t = (i + 0.5) / count;
      const out = Math.sqrt(t);
      head.petal(
        i * GOLDEN_ANGLE + range(-0.15, 0.15),
        (0.026 + 0.012 * (1 - t * 0.4)) * s * range(0.85, 1.15),
        0.0066 * s,
        (1 - t) * 0.55 - 0.15,
        PETAL.clover,
        (0.72 + 0.38 * (1 - t * 0.55)) * range(0.88, 1.12),
        out * 0.014 * s,
        (out - 1) * 0.012,
      );
    }
  };

  const dandelion = (x: number, y: number, z: number, s: number) => {
    const head = stem(x, y, z, 0.005 * s, range(0.55, 0.85), range(-0.2, 0.2), 1.35);
    const rings = [
      { count: 24, length: 0.044, lift: -0.12, from: 0.008, shade: 1.08 },
      { count: 20, length: 0.038, lift: 0.14, from: 0.006, shade: 1 },
      { count: 16, length: 0.03, lift: 0.42, from: 0.004, shade: 0.86 },
      { count: 12, length: 0.021, lift: 0.72, from: 0.001, shade: 0.7 },
    ];
    for (const ring of rings) {
      for (let i = 0; i < ring.count; i++) {
        head.petal(
          (i / ring.count) * TAU + range(-0.09, 0.09),
          ring.length * s * range(0.88, 1.12),
          0.0056 * s,
          ring.lift + range(-0.08, 0.08),
          PETAL.dandelion,
          ring.shade * range(0.9, 1.08),
          ring.from * s,
        );
      }
    }
  };

  const flowers = { poppy, cornflower, lavender, daisy, clover, dandelion };

  /** A drift of flowers at a side, tall ones behind and none on top of another. */
  const drift = (from: number, to: number, mix: Flower[]) => {
    const room = to - from;
    const wanted = Math.min(20, Math.round(5 + room * 30));
    const placed: { x: number; y: number }[] = [];
    for (let tries = 0; placed.length < wanted && tries < wanted * 14; tries++) {
      const x = range(from, to);
      const top = crest(x);
      const y = range(0.1, top * 1.1);
      if (placed.some((other) => Math.hypot(other.x - x, other.y - y) < 0.082)) continue;
      const kind = mix[placed.length % mix.length];
      const height = y / top;
      const z = 0.72 - 0.6 * height + range(-0.05, 0.05);
      flowers[kind](x, y, z, (1.05 - 0.3 * height) * range(0.86, 1.1));
      placed.push({ x, y });
      // What is not yet open, or past it, beside what is.
      if (placed.length % 4 === 1)
        poppyBud(x + range(-0.05, 0.05), y + range(0.01, 0.06), z - 0.05, 0.9);
      if (placed.length % 7 === 5)
        daisy(x + range(-0.05, 0.05), Math.max(0.08, y - 0.07), z + 0.04, 0.7, true);
    }
  };

  const side = (from: number, to: number, mix: Flower[]) => {
    const room = to - from;
    if (room <= 0) return;
    tallGrass(from, to);
    for (let i = Math.round(room * 95 * density); i > 0; i--)
      leaf(range(from, to), range(0.04, 0.34), range(-0.15, 0.78));
    for (let i = Math.min(7, Math.round(2 + room * 9)); i > 0; i--) {
      const x = range(from, to);
      culm(x, crest(x) + range(0.02, 0.13), range(-0.04, 0.04));
    }
    drift(from, to, mix);
    blurred(from, to);
  };

  /** Beyond and before what is in focus. */
  const blurred = (from: number, to: number) => {
    const room = to - from;
    for (let i = Math.round(room * 170 * density); i > 0; i--) {
      const x = range(from, to);
      blade(
        farBlades,
        x,
        range(0, 0.2),
        -0.9,
        crest(x) * range(0.75, 1.12),
        range(0.009, 0.02),
        range(-0.08, 0.08),
        range(-0.05, 0.05),
        SOFT.far,
        range(0.14, 0.34),
        BLADE.grass,
      );
    }
    for (let i = Math.round(3 + room * 34); i > 0; i--) {
      const x = range(from, to);
      const height = crest(x) * range(0.72, 1.12);
      const colour = Math.floor(next() * 4);
      farDiscs.push(
        x / width,
        0,
        0,
        height,
        0,
        next() * TAU,
        1.4,
        0.2,
        range(0.007, 0.015),
        0,
        range(0.25, 0.5),
        colour,
      );
    }
    for (let i = Math.min(14, Math.round(3 + room * 20)); i > 0; i--) {
      const x = range(from, to);
      pollen.push(x / width, crest(x) * range(0.45, 0.95), range(0.004, 0.0075), next());
    }
    // At the outer corner, so they never cover what the page says.
    const outer = from <= 0 ? 0 : width;
    const inward = from <= 0 ? 1 : -1;
    const reach = Math.min(room, 0.24);
    for (let i = 0; i < 6; i++) {
      blade(
        nearBlades,
        outer + inward * range(-0.04, reach * 0.8),
        -0.06,
        0.95,
        range(0.2, 0.42),
        range(0.018, 0.034),
        inward * range(0.02, 0.16),
        inward * range(0, 0.12),
        SOFT.near,
        range(0.45, 0.72),
        BLADE.grass,
      );
    }
  };

  /* ------------------------------------------------------------- Meadow */

  /** One butterfly over the flowers on the right, where it has room to fly. */
  const butterfly = (from: number, to: number) => {
    const room = to - from;
    if (room < 0.16) return;
    const x = from + room / 2;
    const reach = Math.min(room / 2 - 0.03, 0.3);
    for (const side of [-1, 1]) wings.push(x / width, crest(x) + 0.02, 0.027, side, reach, 0.11);
  };

  const edge = 0.04;
  if (hole) {
    const tuck = 0.02;
    side(-edge, hole.left + tuck, LEFT_MIX);
    side(hole.right - tuck, width + edge, RIGHT_MIX);
    butterfly(hole.right, width);
    shortGrass(hole);
    // Along the foot of the mockup, each in its own stretch.
    const count = Math.round((hole.right - hole.left) / 0.1);
    for (let i = 0; i < count; i++) {
      const x = hole.left + ((i + range(0.2, 0.8)) / count) * (hole.right - hole.left);
      const y = hole.bottom - range(0.018, 0.05);
      flowers[LOW_MIX[i % LOW_MIX.length]](x, y, range(0.4, 0.8), range(0.42, 0.62));
    }
  } else {
    side(-edge, width / 2, LEFT_MIX);
    side(width / 2, width + edge, RIGHT_MIX);
    butterfly(width / 2, width);
  }

  return {
    farBlades: new Float32Array(farBlades),
    farDiscs: new Float32Array(farDiscs),
    farGrass: new Float32Array(farGrass),
    grass: new Float32Array(grass),
    spikes: new Float32Array(spikes),
    leaves: new Float32Array(leaves),
    petals: new Float32Array(petals),
    discs: new Float32Array(discs),
    nearBlades: new Float32Array(nearBlades),
    pollen: new Float32Array(pollen),
    wings: new Float32Array(wings),
  };
}
