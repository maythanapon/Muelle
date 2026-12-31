import {
  DISC_FRAG,
  DISC_VERT,
  GRASS_FRAG,
  GRASS_VERT,
  LEAF_FRAG,
  LEAF_VERT,
  PETAL_FRAG,
  PETAL_VERT,
  POLLEN_FRAG,
  POLLEN_VERT,
  SOFT_BLADE_FRAG,
  SOFT_DISC_FRAG,
  SPIKELET_FRAG,
  SPIKELET_VERT,
  WING_FRAG,
  WING_VERT,
} from "./shaders";
import { buildMeadow, type Hole, type MeadowScene, STRIDE } from "./scene";

/** The wind is slow: more frames than these look the same. */
const FRAME_MS = 1000 / 30;
const MAX_DPR = 1.5;

type Kind = keyof typeof STRIDE;

/** How the floats of each kind of instance are split, from location 1 on. */
const ATTRIBUTES: Record<Kind, number[]> = {
  grass: [3, 4, 4],
  spike: [4, 4, 4],
  leaf: [4, 4, 4],
  petal: [4, 4, 4, 4],
  disc: [4, 4, 4],
  pollen: [4],
  wing: [4, 2],
};

interface Layer {
  part: keyof MeadowScene;
  kind: Kind;
  vert: string;
  frag: string;
  /** Segments up and across; none is a plain square. */
  mesh?: [number, number];
  soft?: boolean;
}

/** In drawing order: what is out of focus goes behind and in front. */
const LAYERS: Layer[] = [
  {
    part: "farBlades",
    kind: "grass",
    vert: GRASS_VERT,
    frag: SOFT_BLADE_FRAG,
    mesh: [4, 1],
    soft: true,
  },
  { part: "farDiscs", kind: "disc", vert: DISC_VERT, frag: SOFT_DISC_FRAG, soft: true },
  { part: "grass", kind: "grass", vert: GRASS_VERT, frag: GRASS_FRAG, mesh: [7, 1] },
  { part: "farGrass", kind: "grass", vert: GRASS_VERT, frag: GRASS_FRAG, mesh: [3, 1] },
  { part: "spikes", kind: "spike", vert: SPIKELET_VERT, frag: SPIKELET_FRAG, mesh: [3, 1] },
  { part: "leaves", kind: "leaf", vert: LEAF_VERT, frag: LEAF_FRAG, mesh: [3, 2] },
  { part: "petals", kind: "petal", vert: PETAL_VERT, frag: PETAL_FRAG, mesh: [4, 2] },
  { part: "discs", kind: "disc", vert: DISC_VERT, frag: DISC_FRAG },
  { part: "pollen", kind: "pollen", vert: POLLEN_VERT, frag: POLLEN_FRAG, soft: true },
  { part: "wings", kind: "wing", vert: WING_VERT, frag: WING_FRAG, soft: true },
  {
    part: "nearBlades",
    kind: "grass",
    vert: GRASS_VERT,
    frag: SOFT_BLADE_FRAG,
    mesh: [8, 1],
    soft: true,
  },
];

interface Pipeline {
  layer: Layer;
  program: WebGLProgram;
  vao: WebGLVertexArrayObject;
  instances: WebGLBuffer;
  indexCount: number;
  instanceCount: number;
  time: WebGLUniformLocation | null;
  aspect: WebGLUniformLocation | null;
  geoScale: WebGLUniformLocation | null;
  windAmp: WebGLUniformLocation | null;
}

const clamp = (v: number, low: number, high: number) => Math.min(high, Math.max(low, v));

function mesh([up, across]: [number, number]) {
  const vertices: number[] = [];
  const indices: number[] = [];
  for (let iy = 0; iy <= up; iy++) {
    for (let ix = 0; ix <= across; ix++) vertices.push((ix / across) * 2 - 1, iy / up);
  }
  const row = across + 1;
  for (let iy = 0; iy < up; iy++) {
    for (let ix = 0; ix < across; ix++) {
      const a = iy * row + ix;
      indices.push(a, a + 1, a + row, a + 1, a + row + 1, a + row);
    }
  }
  return { vertices: new Float32Array(vertices), indices: new Uint16Array(indices) };
}

const square = {
  vertices: new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
  indices: new Uint16Array([0, 1, 2, 1, 3, 2]),
};

/** Where `element` is laid out inside `canvas`'s parent, whatever its entrance animation is doing. */
function placeOf(element: HTMLElement, ancestor: Element | null) {
  let left = 0;
  let top = 0;
  for (
    let at: HTMLElement | null = element;
    at && at !== ancestor;
    at = at.offsetParent as HTMLElement | null
  ) {
    left += at.offsetLeft;
    top += at.offsetTop;
  }
  return { left, top, width: element.offsetWidth, height: element.offsetHeight };
}

export class MeadowRenderer {
  private gl: WebGL2RenderingContext | null = null;
  private pipelines: Pipeline[] = [];
  private frame = 0;
  private lastFrame = 0;
  private elapsed = 0;
  private inView = true;
  private reducedMotion: boolean;
  private aspect = 1;
  private geoScale = 1;
  /** What the scene was built for. */
  private built = "";

  constructor(
    private readonly canvas: HTMLCanvasElement,
    /** What covers the meadow, so nothing is grown behind it. */
    private readonly cover: HTMLElement | null,
  ) {
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    this.reducedMotion = motion.matches;
    if (!this.init()) return;

    this.resize();
    canvas.dataset.meadowReady = "true";

    const sizes = new ResizeObserver(() => this.resize());
    sizes.observe(canvas);
    if (cover) sizes.observe(cover);
    new IntersectionObserver(([entry]) => {
      this.inView = entry.isIntersecting;
      this.sync();
    }).observe(canvas);
    document.addEventListener("visibilitychange", () => this.sync());
    motion.addEventListener("change", ({ matches }) => {
      this.reducedMotion = matches;
      this.draw();
      this.sync();
    });
    canvas.addEventListener("webglcontextlost", (event) => {
      event.preventDefault();
      this.pipelines = [];
      this.sync();
    });
    canvas.addEventListener("webglcontextrestored", () => {
      if (!this.init()) return;
      this.built = "";
      this.resize();
      this.sync();
    });
    this.sync();
  }

  private init(): boolean {
    const gl = this.canvas.getContext("webgl2", {
      alpha: true,
      antialias: true,
      powerPreference: "low-power",
    });
    if (!gl) return false;
    this.gl = gl;
    gl.clearColor(0, 0, 0, 0);
    gl.depthFunc(gl.LEQUAL);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

    const pipelines: Pipeline[] = [];
    for (const layer of LAYERS) {
      const pipeline = this.pipeline(gl, layer);
      if (!pipeline) return false;
      pipelines.push(pipeline);
    }
    this.pipelines = pipelines;
    return true;
  }

  private pipeline(gl: WebGL2RenderingContext, layer: Layer): Pipeline | null {
    const program = gl.createProgram();
    for (const [type, source] of [
      [gl.VERTEX_SHADER, layer.vert],
      [gl.FRAGMENT_SHADER, layer.frag],
    ] as const) {
      const shader = gl.createShader(type);
      if (!shader) return null;
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      gl.attachShader(program, shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS) && !gl.isContextLost()) {
        console.error(`Meadow shader (${layer.part}):`, gl.getShaderInfoLog(shader));
      }
      gl.deleteShader(shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;

    const { vertices, indices } = layer.mesh ? mesh(layer.mesh) : square;
    const vao = gl.createVertexArray();
    const instances = gl.createBuffer();
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER, instances);
    let offset = 0;
    ATTRIBUTES[layer.kind].forEach((size, index) => {
      gl.enableVertexAttribArray(index + 1);
      gl.vertexAttribPointer(index + 1, size, gl.FLOAT, false, STRIDE[layer.kind] * 4, offset * 4);
      gl.vertexAttribDivisor(index + 1, 1);
      offset += size;
    });
    gl.bindVertexArray(null);

    return {
      layer,
      program,
      vao,
      instances,
      indexCount: indices.length,
      instanceCount: 0,
      time: gl.getUniformLocation(program, "uTime"),
      aspect: gl.getUniformLocation(program, "uAspect"),
      geoScale: gl.getUniformLocation(program, "uGeoScale"),
      windAmp: gl.getUniformLocation(program, "uWindAmp"),
    };
  }

  private resize() {
    const { gl, canvas } = this;
    if (!gl || !this.pipelines.length) return;
    const width = Math.max(1, canvas.clientWidth);
    const height = Math.max(1, canvas.clientHeight);
    const dpr = Math.min(window.devicePixelRatio || 1, MAX_DPR);
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    gl.viewport(0, 0, canvas.width, canvas.height);

    this.aspect = width / height;
    this.geoScale = clamp(this.aspect / (16 / 9), 0.5, 0.92);
    this.grow(width, height);
    this.draw();
  }

  /** Builds the plants for this size, unless they are already there. */
  private grow(width: number, height: number) {
    const gl = this.gl;
    if (!gl) return;
    // A scene unit, in pixels.
    const unit = height * this.geoScale;
    let hole: Hole | null = null;
    if (this.cover) {
      const area = placeOf(this.cover, this.canvas.offsetParent);
      const left = area.left - this.canvas.offsetLeft;
      const bottom = area.top - this.canvas.offsetTop + area.height;
      hole = {
        left: left / unit,
        right: (left + area.width) / unit,
        bottom: Math.max(0, height - bottom) / unit,
      };
    }
    const layout = { width: width / unit, hole, density: width < 640 ? 0.75 : 1 };
    const key = JSON.stringify(layout, (_, value) =>
      typeof value === "number" ? Math.round(value * 200) : value,
    );
    if (key === this.built) return;
    this.built = key;

    const scene = buildMeadow(layout);
    for (const pipeline of this.pipelines) {
      const data = scene[pipeline.layer.part];
      gl.bindBuffer(gl.ARRAY_BUFFER, pipeline.instances);
      gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      pipeline.instanceCount = data.length / STRIDE[pipeline.layer.kind];
    }
  }

  private draw() {
    const gl = this.gl;
    if (!gl || gl.isContextLost()) return;
    gl.depthMask(true);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    for (const { layer, ...pipeline } of this.pipelines) {
      if (!pipeline.instanceCount) continue;
      if (layer.soft) {
        gl.enable(gl.BLEND);
        gl.disable(gl.DEPTH_TEST);
      } else {
        gl.disable(gl.BLEND);
        gl.enable(gl.DEPTH_TEST);
      }
      gl.useProgram(pipeline.program);
      gl.uniform1f(pipeline.time, this.elapsed);
      gl.uniform1f(pipeline.aspect, this.aspect);
      gl.uniform1f(pipeline.geoScale, this.geoScale);
      gl.uniform1f(pipeline.windAmp, this.reducedMotion ? 0 : 1);
      gl.bindVertexArray(pipeline.vao);
      gl.drawElementsInstanced(
        gl.TRIANGLES,
        pipeline.indexCount,
        gl.UNSIGNED_SHORT,
        0,
        pipeline.instanceCount,
      );
    }
  }

  private readonly tick = (now: number) => {
    this.frame = requestAnimationFrame(this.tick);
    const passed = now - this.lastFrame;
    // A little early is on time: screens do not refresh in exact steps.
    if (passed < FRAME_MS - 4) return;
    this.elapsed += Math.min(passed, 50) / 1000;
    this.lastFrame = now;
    this.draw();
  };

  /** Moves only while someone can see it. */
  private sync() {
    const run = this.inView && !document.hidden && !this.reducedMotion && this.pipelines.length > 0;
    if (run && !this.frame) {
      this.lastFrame = performance.now();
      this.frame = requestAnimationFrame(this.tick);
    } else if (!run && this.frame) {
      cancelAnimationFrame(this.frame);
      this.frame = 0;
    }
  }
}
