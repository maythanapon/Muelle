/** GLSL of the hero's meadow. Sizes are in scene units (see `scene.ts`). */

/** Light shared by every plant: a low warm sun on the right and the air between. */
const LIGHT_GLSL = /* glsl */ `
  vec3 lowSun(vec3 col, float x) {
    return col * mix(vec3(0.76, 0.84, 0.94), vec3(1.14, 1.05, 0.90), smoothstep(0.0, 1.0, x));
  }
  vec3 haze(vec3 col, float depth) {
    return mix(col, vec3(0.170, 0.265, 0.270), smoothstep(0.05, -0.95, depth) * 0.55);
  }
`;

const COMMON_VERT_GLSL = /* glsl */ `
  uniform float uTime;
  uniform float uAspect;
  uniform float uGeoScale;
  uniform float uWindAmp;

  vec3 computeWind(vec2 anchor, float height, float v, float phase, float stiffness) {
    // Gusts cross the meadow from left to right, with calm in between.
    float front = 0.5 + 0.5 * sin(uTime * 0.62 - anchor.x * 4.6 + 1.3 * sin(uTime * 0.17));
    float gust = front * front * front;
    float w1 = sin(uTime * 1.12 + anchor.x * 5.2 + phase * 0.35);
    float w2 = sin(uTime * 2.08 - anchor.x * 9.4 + anchor.y * 3.1 + phase) * 0.42;
    float w3 = sin(uTime * 3.65 + anchor.x * 17.5 + phase * 2.2) * 0.13;
    float windForce = ((w1 + w2 + w3) * (0.4 + 0.75 * gust) + 1.25 * gust) * uWindAmp;

    float bend = v * v;
    float flex = height / max(stiffness, 0.25);
    float dx = windForce * bend * flex * 0.042;
    float dy = -0.45 * (dx * dx) / max(height, 0.06);
    float slope = (windForce * 2.0 * v * flex * 0.042) / max(height, 0.08);
    return vec3(dx, dy, slope);
  }

  vec4 worldToClip(vec3 anchor, vec2 localOffset) {
    float cx = (anchor.x - 0.5) * 2.0 + localOffset.x * (2.0 / uAspect) * uGeoScale;
    float cy = -1.0 + (anchor.y * 2.0 + localOffset.y * 2.0) * uGeoScale;
    float cz = -clamp(anchor.z, -1.0, 1.0) * 0.92;
    return vec4(cx, cy, cz, 1.0);
  }
`;

export const GRASS_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec3 aBase;
  layout(location = 2) in vec4 aDim;
  layout(location = 3) in vec4 aStyle;

  out vec2 vUV;
  out float vDepth;
  out float vHue;
  out float vBright;
  out float vType;
  out float vCurveSlope;
  out float vWorldY;
  out float vSun;

  void main() {
    float v = aUV.y;
    float height = aDim.x;
    float width = aDim.y;
    float lean = aDim.z;
    float tipCurve = aDim.w;
    float bType = aStyle.z;
    float phase = aStyle.w;

    float stiffness = (bType > 0.5) ? 1.35 : 0.92;
    vec3 wind = computeWind(aBase.xy, height, v, phase, stiffness);

    float archX = lean * v + tipCurve * v * v * v + wind.x;
    float archY = height * v - 0.28 * abs(tipCurve) * v * v * v + wind.y;

    float dArchX = lean + 3.0 * tipCurve * v * v + wind.z * height * 0.5;
    float dArchY = max(height - 0.84 * abs(tipCurve) * v * v, 0.02);
    vec2 tang = normalize(vec2(dArchX, dArchY));
    vec2 norm = vec2(-tang.y, tang.x);

    float taper;
    if (bType < 0.5) {
      taper = pow(max(1.0 - v, 0.0), 0.72) * (1.0 - 0.22 * smoothstep(0.0, 0.18, v) + 0.12 * sin(v * 3.14159));
    } else {
      taper = mix(1.0, 0.42, v);
    }

    vec2 localPos = vec2(archX, archY) + norm * (aUV.x * width * 0.5 * taper);

    vUV = aUV;
    vDepth = aBase.z;
    vHue = aStyle.x;
    vBright = aStyle.y;
    vType = bType;
    vCurveSlope = tang.x;
    vWorldY = aBase.y + archY;
    vSun = aBase.x;

    gl_Position = worldToClip(aBase, localPos);
  }
`;

export const GRASS_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  ${LIGHT_GLSL}

  in vec2 vUV;
  in float vDepth;
  in float vHue;
  in float vBright;
  in float vType;
  in float vCurveSlope;
  in float vWorldY;
  in float vSun;

  out vec4 fragColor;

  void main() {
    float u = vUV.x;
    float v = vUV.y;

    float edgeDist = 1.0 - abs(u);
    float fw = max(fwidth(edgeDist), 0.02);
    float alpha = smoothstep(0.0, fw * 1.4, edgeDist);
    if (alpha < 0.05) discard;

    float midrib = exp(-abs(u) * 9.0);
    float fibers = 0.5 + 0.5 * sin(u * 26.0 + vHue * 12.0) * 0.4 + 0.5 * sin(u * 52.0) * 0.25;

    vec3 deepShadow = vec3(0.031, 0.102, 0.012);
    vec3 midGreen   = vec3(0.165, 0.365, 0.085);
    vec3 lushGreen  = vec3(0.275, 0.490, 0.115);
    vec3 sunlitTip  = vec3(0.600, 0.735, 0.215);
    vec3 backlit    = vec3(0.850, 0.880, 0.380);
    // The odd dry blade.
    float dry = smoothstep(0.82, 0.98, vHue);
    lushGreen = mix(lushGreen, vec3(0.560, 0.520, 0.240), dry);
    sunlitTip = mix(sunlitTip, vec3(0.850, 0.760, 0.420), dry);

    if (vType > 1.5) {
      lushGreen = vec3(0.42, 0.56, 0.14);
      sunlitTip = vec3(0.76, 0.78, 0.36);
    }

    vec3 baseCol = mix(midGreen, lushGreen, clamp(0.5 + vHue * 0.5, 0.0, 1.0));
    baseCol = mix(baseCol, sunlitTip, smoothstep(0.32, 0.96, v) * (0.55 + 0.35 * vBright));

    float depthAO = smoothstep(-1.0, 0.65, vDepth);
    float rootAO = smoothstep(0.0, 0.42, v);
    float heightLight = smoothstep(0.06, 0.48, vWorldY);
    float ao = mix(0.14, 1.0, rootAO * (0.35 + 0.65 * depthAO) * (0.45 + 0.55 * heightLight));

    vec3 col = mix(deepShadow, baseCol, ao);

    col *= (0.88 + 0.18 * fibers);
    col += vec3(0.08, 0.14, 0.02) * midrib * ao * vBright;

    float edgeRim = pow(abs(u), 2.4) * smoothstep(0.25, 0.92, v);
    col = mix(col, backlit, edgeRim * 0.42 * vBright * depthAO);

    float spec = pow(clamp(1.0 - abs(vCurveSlope - 0.38) * 1.9, 0.0, 1.0), 6.0)
               * smoothstep(0.25, 0.85, v) * (0.4 + 0.6 * midrib) * depthAO;
    col += vec3(0.78, 0.95, 0.35) * spec * 0.38 * vBright;

    float tipHighlight = smoothstep(0.86, 1.0, v) * (0.3 + 0.4 * vBright);
    col = mix(col, vec3(0.86, 0.86, 0.40), tipHighlight * 0.35);
    col = lowSun(col, vSun);
    col = haze(col, vDepth);

    fragColor = vec4(col, 1.0);
  }
`;

/** Pollen in the light: each grain rises, drifts downwind and fades. */
export const POLLEN_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aGrain;

  out vec2 vUV;
  out float vGlow;

  void main() {
    float life = fract(uTime * 0.045 + aGrain.w);
    vec2 drift = vec2(life * 0.13 + 0.012 * sin(uTime * 0.8 + aGrain.w * 40.0), life * 0.2);
    vUV = aUV;
    vGlow = sin(life * 3.14159) * (0.7 + 0.3 * sin(uTime * 1.7 + aGrain.w * 60.0));
    gl_Position = worldToClip(vec3(aGrain.xy, 0.0), drift + aUV * aGrain.z);
  }
`;

export const POLLEN_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  in vec2 vUV;
  in float vGlow;
  out vec4 fragColor;

  void main() {
    float alpha = smoothstep(1.0, 0.0, length(vUV)) * vGlow * 0.75;
    fragColor = vec4(vec3(1.0, 0.92, 0.62) * alpha, alpha);
  }
`;

/** A butterfly, one instance per wing: it wanders, flaps in bursts and glides. */
export const WING_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aWing;
  layout(location = 2) in vec2 aReach;

  out vec2 vWing;
  out float vLight;

  vec2 path(float t) {
    return aReach * vec2(
      0.72 * sin(t * 0.31) + 0.28 * sin(t * 0.83 + 1.0),
      0.60 * sin(t * 0.47 + 2.0) + 0.25 * sin(t * 1.31) + 0.15 * sin(t * 2.90)
    );
  }

  void main() {
    vec2 at = path(uTime);
    float tilt = clamp((path(uTime + 0.2).x - at.x) * -9.0, -0.6, 0.6);
    float effort = smoothstep(-0.5, 0.2, sin(uTime * 0.9));
    float lift = mix(0.35, 0.15 + 1.05 * (0.5 + 0.5 * sin(uTime * 27.0)), effort);

    vec2 wing = vec2(aUV.x * 0.5 + 0.5, aUV.y);
    vec2 p = vec2(wing.x * cos(lift) * aWing.w, wing.y * 0.85 + wing.x * sin(lift) * 0.55) * aWing.z;
    float c = cos(tilt);
    float s = sin(tilt);

    vWing = wing;
    vLight = 0.72 + 0.28 * cos(lift - 0.3 * aWing.w);
    gl_Position = worldToClip(vec3(aWing.xy, 0.0), at + vec2(p.x * c - p.y * s, p.x * s + p.y * c));
  }
`;

export const WING_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  in vec2 vWing;
  in float vLight;
  out vec4 fragColor;

  // How far inside an ellipse turned by "turn", from 1 at its middle to 0 at its edge.
  float inside(vec2 p, vec2 middle, vec2 radii, float turn) {
    p -= middle;
    p = vec2(p.x * cos(turn) + p.y * sin(turn), p.y * cos(turn) - p.x * sin(turn));
    return 1.0 - length(p / radii);
  }

  void main() {
    float fore = inside(vWing, vec2(0.48, 0.38), vec2(0.56, 0.34), 0.62);
    float hind = inside(vWing, vec2(0.36, -0.36), vec2(0.40, 0.32), -0.75);
    float wing = max(fore, hind);
    float body = 1.0 - length(vWing / vec2(0.055, 0.52));
    float shape = max(wing, body);
    float alpha = smoothstep(0.0, max(fwidth(shape) * 1.5, 0.02), shape);

    vec3 col = mix(vec3(0.910, 0.360, 0.060), vec3(1.000, 0.690, 0.220), smoothstep(0.75, 0.1, vWing.x));
    float veins = smoothstep(0.90, 1.0, abs(sin(atan(vWing.y, vWing.x + 0.05) * 7.0)));
    col = mix(col, vec3(0.120, 0.060, 0.040), veins * 0.55);
    col = mix(col, vec3(0.090, 0.050, 0.045), smoothstep(0.24, 0.12, wing));
    col = mix(col, vec3(0.070, 0.050, 0.045), step(0.0, body));
    fragColor = vec4(col * vLight * alpha, alpha);
  }
`;

export const SPIKELET_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aCulmBase;
  layout(location = 2) in vec4 aCulmCurve;
  layout(location = 3) in vec4 aSpike;

  out vec2 vUV;
  out float vShade;

  void main() {
    float vAttach = aCulmCurve.w;
    float h = aCulmBase.w;
    float lean = aCulmCurve.x;
    float tipCurve = aCulmCurve.y;
    float phase = aCulmCurve.z;

    vec3 wind = computeWind(aCulmBase.xy, h, vAttach, phase, 1.35);
    float ax = lean * vAttach + tipCurve * vAttach * vAttach * vAttach + wind.x;
    float ay = h * vAttach - 0.28 * abs(tipCurve) * vAttach * vAttach * vAttach + wind.y;

    float ang = aSpike.x + wind.z * 0.65;
    float c = cos(ang);
    float s = sin(ang);
    float taper = sin(aUV.y * 3.14159) * (1.0 - 0.25 * aUV.y);
    vec2 p = vec2(aUV.x * aSpike.z * taper, aUV.y * aSpike.y);
    vec2 rotP = vec2(p.x * c - p.y * s, p.x * s + p.y * c);

    vUV = aUV;
    vShade = aSpike.w;
    gl_Position = worldToClip(aCulmBase.xyz, vec2(ax, ay) + rotP);
  }
`;

export const SPIKELET_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  in vec2 vUV;
  in float vShade;
  out vec4 fragColor;

  void main() {
    float edge = 1.0 - abs(vUV.x);
    if (edge < 0.05) discard;
    vec3 darkOlive = vec3(0.45, 0.52, 0.14);
    vec3 goldOlive = vec3(0.784, 0.800, 0.384);
    vec3 brightTip = vec3(0.878, 0.871, 0.525);
    vec3 col = mix(darkOlive, goldOlive, smoothstep(0.0, 0.7, vUV.y) * vShade);
    col = mix(col, brightTip, smoothstep(0.65, 1.0, vUV.y) * 0.75);
    col *= (0.78 + 0.28 * edge);
    fragColor = vec4(col, 1.0);
  }
`;

export const LEAF_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aPos;
  layout(location = 2) in vec4 aGeom;
  layout(location = 3) in vec4 aStyle;

  out vec2 vUV;
  out float vType;
  out float vBright;
  out float vHue;
  out float vDepth;
  out float vTilt;
  out float vSun;

  void main() {
    float h = aStyle.w;
    vec3 wind = computeWind(aPos.xy, h, 1.0, aStyle.z, 1.25);

    float ang = aGeom.y + wind.z * 0.45;
    float c = cos(ang);
    float s = sin(ang);

    vec2 local = vec2(aUV.x * aPos.w, (aUV.y - 0.15) * aGeom.x);
    local.y *= aGeom.z;
    vec2 rot = vec2(local.x * c - local.y * s, local.x * s + local.y * c);

    vUV = aUV;
    vType = aGeom.w;
    vBright = aStyle.x;
    vHue = aStyle.y;
    vDepth = aPos.z;
    vTilt = aGeom.z;
    vSun = aPos.x;

    gl_Position = worldToClip(aPos.xyz, rot + wind.xy);
  }
`;

export const LEAF_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  ${LIGHT_GLSL}

  in vec2 vUV;
  in float vType;
  in float vBright;
  in float vHue;
  in float vDepth;
  in float vTilt;
  in float vSun;

  out vec4 fragColor;

  void main() {
    vec2 p = vec2(vUV.x, vUV.y * 2.0 - 1.0);
    float r, mask, vein;

    if (vType < 0.5) {
      vec2 q = vec2(p.x * 1.08, p.y - 0.08 * p.x * p.x);
      r = length(q);
      float notch = smoothstep(0.65, 1.0, p.y) * exp(-abs(p.x) * 6.5) * 0.08;
      mask = 0.94 - notch - r;
      float midrib = exp(-abs(p.x) * 14.0) * smoothstep(-0.85, 0.75, p.y);
      float sideVeins = pow(0.5 + 0.5 * sin((p.y * 10.0 - abs(p.x) * 9.0)), 6.0) * 0.25;
      float chevron = exp(-pow(abs(p.y - 0.05 + abs(p.x) * 0.45) * 9.0, 2.0)) * 0.22;
      vein = midrib * 0.45 + sideVeins + chevron;
    } else {
      vec2 q = p;
      float ang = atan(q.x, q.y);
      float scollop = 0.032 * sin(ang * 14.0);
      float baseNotch = exp(-abs(q.x) * 4.5) * smoothstep(0.0, -0.95, q.y) * 0.42;
      r = length(vec2(q.x * 1.02, q.y * 1.05));
      mask = 0.92 + scollop - baseNotch - r;
      float radVein = pow(0.5 + 0.5 * cos(ang * 9.0), 10.0) * smoothstep(0.1, 0.85, r);
      float fineNet = 0.5 + 0.5 * sin(q.x * 28.0) * sin(q.y * 28.0);
      vein = radVein * 0.55 + fineNet * 0.08;
    }

    if (mask < 0.0) discard;

    vec3 darkLeaf   = vec3(0.06, 0.18, 0.05);
    vec3 midLeaf    = vec3(0.19, 0.42, 0.12);
    vec3 brightLeaf = vec3(0.47, 0.66, 0.22);
    vec3 rimGlow    = vec3(0.74, 0.84, 0.36);

    float depthLight = smoothstep(-0.9, 0.7, vDepth);
    float topLight = smoothstep(-0.7, 0.85, p.y) * 0.65 + 0.35;
    float grad = clamp(topLight * vBright * (0.45 + 0.55 * depthLight), 0.0, 1.0);

    vec3 col = mix(darkLeaf, midLeaf, smoothstep(0.0, 0.55, grad));
    col = mix(col, brightLeaf, smoothstep(0.45, 1.0, grad));

    col.r *= (1.0 + vHue * 0.12);
    col.g *= (1.0 + vHue * 0.06);

    col += vec3(0.14, 0.20, 0.04) * vein * (0.5 + 0.5 * grad);
    float margin = smoothstep(0.18, 0.0, mask);
    col = mix(col, rimGlow, margin * 0.48 * vBright * depthLight);

    float spec = exp(-length(p - vec2(0.22, 0.32)) * 2.4) * 0.24 * vBright * depthLight;
    col += vec3(0.75, 0.88, 0.55) * spec;
    col = haze(lowSun(col, vSun), vDepth);

    fragColor = vec4(col, 1.0);
  }
`;

export const PETAL_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aStemAnchor;
  layout(location = 2) in vec4 aStemCurve;
  layout(location = 3) in vec4 aPetalLocal;
  layout(location = 4) in vec4 aPetalStyle;

  out vec2 vUV;
  out float vSpecies;
  out float vShade;
  out float vRadialSin;
  out float vRadialCos;
  out float vElev;
  out float vSun;

  void main() {
    float u = aUV.x;
    float v = aUV.y;
    float h = aStemAnchor.w;
    float lean = aStemCurve.x;
    float phase = aStemCurve.y;
    float stiff = aStemCurve.z;

    vec3 wind = computeWind(aStemAnchor.xy, h, 1.0, phase, stiff);
    vec2 tipOffset = vec2(lean + wind.x, h + wind.y);

    float ang = aPetalLocal.x + wind.z * 0.45;
    float len = aPetalLocal.y;
    float wid = aPetalLocal.z;
    float elev = aPetalLocal.w;
    float species = aPetalStyle.x;
    float baseR = aPetalStyle.w;

    float r = baseR + v * len;
    float droop = 0.0;
    float widthProfile = 1.0;

    if (species < 0.5) {
      droop = -0.18 * v * v * len + sin(v * 3.14159) * 0.06 * len;
      widthProfile = sin(pow(v, 0.65) * 3.14159) * (0.85 + 0.15 * (1.0 - v));
    } else if (species < 1.5) {
      droop = (elev * v - 0.25 * v * v) * len;
      widthProfile = mix(0.65, 1.0, smoothstep(0.0, 0.35, v)) * (1.0 - 0.25 * smoothstep(0.8, 1.0, v));
    } else if (species < 2.5) {
      droop = (elev * v + 0.12 * v * v) * len;
      widthProfile = mix(0.55, 1.05, sin(v * 2.5)) * (1.0 - 0.55 * smoothstep(0.65, 1.0, v));
    } else if (species < 3.5) {
      droop = (elev * v - 0.12 * v * v) * len;
      widthProfile = sin(pow(v, 0.55) * 3.14159);
    } else if (species < 4.5) {
      droop = (elev * v - 0.32 * v * v) * len;
      widthProfile = (1.0 - v * 0.82) * mix(0.3, 1.0, sqrt(smoothstep(0.0, 0.35, v)));
    } else if (species < 5.5) {
      // Poppy: a broad cup with a wavy rim.
      droop = (elev * v + 0.30 * v * v + 0.05 * sin(u * 7.0 + phase) * v) * len;
      widthProfile = pow(sin((v * 0.62 + 0.07) * 3.14159), 0.75);
    } else if (species < 6.5) {
      // Cornflower: florets that open like trumpets.
      droop = (elev * v - 0.10 * v * v) * len;
      widthProfile = mix(0.22, 1.0, smoothstep(0.25, 0.92, v));
    } else {
      droop = elev * v * len;
      widthProfile = sin(pow(v, 0.7) * 3.0) + 0.12;
    }

    float ca = cos(ang);
    float sa = sin(ang);

    vec3 p3 = vec3(
      ca * r - sa * (u * wid * 0.5 * widthProfile),
      sa * r + ca * (u * wid * 0.5 * widthProfile),
      droop + (1.0 - u * u) * 0.004
    );

    float tx = aStemCurve.w;
    float ty = aPetalStyle.z;
    float ctx = cos(tx), stx = sin(tx);
    vec3 pPitch = vec3(p3.x, p3.y * ctx - p3.z * stx, p3.y * stx + p3.z * ctx);
    float cty = cos(ty), sty = sin(ty);
    vec3 pRot = vec3(pPitch.x * cty + pPitch.z * sty, pPitch.y, -pPitch.x * sty + pPitch.z * cty);

    vec3 anchorWithZ = vec3(aStemAnchor.x, aStemAnchor.y, clamp(aStemAnchor.z + pRot.z * 0.45, -0.99, 0.99));

    vUV = aUV;
    vSpecies = species;
    vShade = aPetalStyle.y;
    vRadialSin = sa;
    vRadialCos = ca;
    vElev = elev;
    vSun = aStemAnchor.x;

    gl_Position = worldToClip(anchorWithZ, tipOffset + pRot.xy);
  }
`;

export const PETAL_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  ${LIGHT_GLSL}

  in vec2 vUV;
  in float vSpecies;
  in float vShade;
  in float vRadialSin;
  in float vRadialCos;
  in float vElev;
  in float vSun;

  out vec4 fragColor;

  void main() {
    float u = vUV.x;
    float v = vUV.y;

    float sunDir = 0.55 + 0.45 * (vRadialCos * 0.45 + vRadialSin * 0.89);
    vec3 col;

    if (vSpecies < 0.5) {
      float notch = smoothstep(0.86, 1.0, v) * exp(-abs(u) * 5.5) * 0.14;
      if (v > 1.0 - notch) discard;
      float crease = 0.5 + 0.5 * cos(u * 6.28318);
      vec3 pureWhite  = vec3(0.99, 0.995, 1.0);
      vec3 coolShadow = vec3(0.76, 0.81, 0.86);
      vec3 baseTint   = vec3(0.84, 0.86, 0.78);
      col = mix(coolShadow, pureWhite, smoothstep(0.05, 0.55, v) * (0.65 + 0.35 * sunDir) * vShade);
      col = mix(baseTint, col, smoothstep(0.0, 0.22, v));
      col *= (0.94 + 0.06 * crease);
      // One past its best.
      col = mix(col, vec3(0.56, 0.44, 0.27), smoothstep(0.74, 0.62, vShade) * (0.45 + 0.45 * v));
    } else if (vSpecies < 1.5) {
      float teeth = smoothstep(0.88, 1.0, v) * (0.06 * abs(sin(u * 9.42)));
      if (v > 1.0 - teeth) discard;
      vec3 amberCore  = vec3(0.812, 0.463, 0.0);
      vec3 goldenMid  = vec3(1.0, 0.706, 0.0);
      vec3 sunlitGold = vec3(1.0, 0.847, 0.055);
      float lit = clamp(smoothstep(0.05, 0.85, v) * vShade * (0.7 + 0.3 * sunDir), 0.0, 1.0);
      col = mix(amberCore, goldenMid, smoothstep(0.0, 0.55, lit));
      col = mix(col, sunlitGold, smoothstep(0.45, 1.0, lit));
      col *= (0.92 + 0.10 * (1.0 - abs(u)));
    } else if (vSpecies < 2.5) {
      vec3 wineCore    = vec3(0.275, 0.059, 0.180);
      vec3 magentaMid  = vec3(0.831, 0.239, 0.576);
      vec3 lavenderTip = vec3(0.973, 0.714, 0.894);
      float grad = clamp(v * 0.92 + 0.08 * sunDir, 0.0, 1.0);
      col = mix(wineCore, magentaMid, smoothstep(0.05, 0.62, grad) * vShade);
      col = mix(col, lavenderTip, smoothstep(0.58, 0.98, grad) * (0.65 + 0.35 * vShade));
      float tube = sqrt(max(1.0 - u * u * 0.75, 0.15));
      col *= (0.72 + 0.34 * tube);
    } else if (vSpecies < 3.5) {
      vec3 deepViolet  = vec3(0.196, 0.310, 0.816);
      vec3 cornflower  = vec3(0.345, 0.502, 1.0);
      vec3 periwinkle  = vec3(0.557, 0.690, 1.0);
      vec3 whiteEye    = vec3(0.94, 0.96, 1.0);
      col = mix(deepViolet, cornflower, smoothstep(0.15, 0.65, v) * vShade);
      col = mix(col, periwinkle, smoothstep(0.60, 1.0, v) * (0.6 + 0.4 * sunDir));
      float eye = smoothstep(0.30, 0.0, v) * exp(-abs(u) * 2.5);
      col = mix(col, whiteEye, eye * 0.85);
    } else if (vSpecies < 4.5) {
      vec3 darkCalyx  = vec3(0.12, 0.28, 0.05);
      vec3 lightCalyx = vec3(0.38, 0.60, 0.13);
      col = mix(darkCalyx, lightCalyx, smoothstep(0.1, 0.9, v) * vShade);
    } else if (vSpecies < 5.5) {
      float ripple = 0.03 * sin(u * 11.0) + 0.02 * sin(u * 23.0 + 1.0);
      if (length(vec2(u * 0.86, max(v - 0.52 + ripple, 0.0) / 0.48)) > 1.0) discard;
      vec3 wine    = vec3(0.420, 0.020, 0.020);
      vec3 scarlet = vec3(0.830, 0.085, 0.035);
      vec3 rim     = vec3(0.985, 0.300, 0.130);
      float folds = 0.5 + 0.5 * sin(u * 17.0 + sin(v * 6.0) * 1.4);
      col = mix(wine, scarlet, smoothstep(0.02, 0.60, v) * vShade);
      col = mix(col, rim, smoothstep(0.55, 1.0, v) * (0.30 + 0.35 * sunDir));
      col *= 0.84 + 0.20 * folds * smoothstep(0.15, 0.7, v);
      float blotch = smoothstep(0.30, 0.16, v + abs(u) * 0.10);
      col = mix(col, vec3(0.045, 0.015, 0.030), blotch * 0.92);
    } else if (vSpecies < 6.5) {
      float teeth = 0.24 * abs(fract(u * 2.0 + 0.5) - 0.5) * 2.0;
      if (v > 1.0 - teeth) discard;
      vec3 indigo = vec3(0.130, 0.140, 0.560);
      vec3 blue   = vec3(0.215, 0.330, 0.900);
      vec3 pale   = vec3(0.500, 0.640, 1.000);
      col = mix(indigo, blue, smoothstep(0.05, 0.55, v) * vShade);
      col = mix(col, pale, smoothstep(0.60, 1.0, v) * (0.35 + 0.4 * sunDir));
      col *= 0.88 + 0.14 * (1.0 - abs(u));
    } else {
      vec3 plum  = vec3(0.200, 0.095, 0.370);
      vec3 lilac = vec3(0.610, 0.480, 0.900);
      col = mix(plum, lilac, smoothstep(0.0, 0.9, v) * vShade * (0.65 + 0.35 * sunDir));
    }

    // The low sun comes from the upper right: the petals on that side let it
    // through and glow with their own colour, the others shade each other.
    float facing = vRadialCos * 0.6 + vRadialSin * 0.8;
    float through = smoothstep(0.25, 1.0, v) * max(facing, 0.0) * (0.45 + 0.55 * vSun);
    col *= mix(0.74, 1.0, smoothstep(-1.0, 0.35, facing));
    col *= mix(0.76, 1.0, smoothstep(0.0, 0.32, v));
    col += col * col * vec3(0.42, 0.36, 0.26) * through;
    col = lowSun(col, vSun);

    fragColor = vec4(col, 1.0);
  }
`;

export const DISC_VERT = /* glsl */ `#version 300 es
  precision highp float;
  ${COMMON_VERT_GLSL}

  layout(location = 0) in vec2 aUV;
  layout(location = 1) in vec4 aStemAnchor;
  layout(location = 2) in vec4 aStemCurve;
  layout(location = 3) in vec4 aDiscGeom;

  out vec2 vUV;
  out float vBright;
  out float vStyle;

  void main() {
    float h = aStemAnchor.w;
    vec3 wind = computeWind(aStemAnchor.xy, h, 1.0, aStemCurve.y, aStemCurve.z);
    vec2 tipOffset = vec2(aStemCurve.x + wind.x, h + wind.y);

    float r = aDiscGeom.x;
    float tx = aStemCurve.w;
    float ty = aDiscGeom.y;

    vec3 p3 = vec3(aUV.x * r, aUV.y * r, 0.008);
    float ctx = cos(tx), stx = sin(tx);
    vec3 pPitch = vec3(p3.x, p3.y * ctx - p3.z * stx, p3.y * stx + p3.z * ctx);
    float cty = cos(ty), sty = sin(ty);
    vec3 pRot = vec3(pPitch.x * cty + pPitch.z * sty, pPitch.y, -pPitch.x * sty + pPitch.z * cty);

    vec3 anchorZ = vec3(aStemAnchor.x, aStemAnchor.y, clamp(aStemAnchor.z + 0.015 + pRot.z * 0.45, -0.99, 0.99));

    vUV = aUV;
    vBright = aDiscGeom.z;
    vStyle = aDiscGeom.w;

    gl_Position = worldToClip(anchorZ, tipOffset + pRot.xy);
  }
`;

export const DISC_FRAG = /* glsl */ `#version 300 es
  precision highp float;

  in vec2 vUV;
  in float vBright;
  in float vStyle;

  out vec4 fragColor;

  void main() {
    float r2 = dot(vUV, vUV);
    if (r2 > 1.0) discard;

    float r = sqrt(r2);
    float nz = sqrt(max(1.0 - r2, 0.0));
    vec3 N = normalize(vec3(vUV.x * 0.85, vUV.y * 0.85, nz));
    vec3 L = normalize(vec3(0.35, 0.65, 0.68));
    float diff = max(dot(N, L), 0.0);

    float ang = atan(vUV.y, vUV.x);
    float spiral1 = sin(r * 42.0 - ang * 13.0);
    float spiral2 = sin(r * 42.0 + ang * 21.0);
    float florets = smoothstep(-0.3, 0.85, spiral1 * spiral2);

    vec3 ochreRim   = vec3(0.769, 0.478, 0.0);
    vec3 brightGold = vec3(0.969, 0.761, 0.043);
    vec3 sunlitPeak = vec3(1.0, 0.90, 0.30);
    vec3 centerTint = vec3(0.68, 0.56, 0.06);

    vec3 col = mix(ochreRim, brightGold, smoothstep(0.0, 0.75, diff) * (0.75 + 0.25 * (1.0 - r)));
    col = mix(col, centerTint, smoothstep(0.28, 0.0, r) * 0.35);
    col *= (0.82 + 0.26 * florets);
    col = mix(col, sunlitPeak, pow(diff, 4.0) * florets * 0.45 * vBright);
    col = mix(col, ochreRim * 0.75, smoothstep(0.78, 1.0, r) * 0.55);

    // A poppy's: the pale green crown and its ring of dark stamens.
    if (vStyle > 0.5) {
      float rays = smoothstep(0.55, 0.95, 0.5 + 0.5 * cos(ang * 9.0));
      vec3 crown = mix(vec3(0.33, 0.42, 0.17), vec3(0.12, 0.13, 0.08), rays * 0.8) * (0.55 + 0.6 * diff);
      float grain = 0.5 + 0.5 * sin(ang * 31.0 + r * 40.0);
      vec3 stamens = mix(vec3(0.03, 0.02, 0.04), vec3(0.22, 0.18, 0.20), grain * 0.6);
      col = mix(crown, stamens, smoothstep(0.46, 0.56, r));
    }

    fragColor = vec4(col, 1.0);
  }
`;

/** Plants out of focus: far ones melt into the air, near ones frame the scene.
    `vHue` picks the colour and `vBright` how solid it is. */
export const SOFT_BLADE_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  in vec2 vUV;
  in float vHue;
  in float vBright;
  in float vSun;
  out vec4 fragColor;

  void main() {
    float across = 1.0 - vUV.x * vUV.x;
    float alpha = across * across * smoothstep(1.0, 0.55, vUV.y) * vBright;
    vec3 far = mix(vec3(0.090, 0.165, 0.130), vec3(0.330, 0.430, 0.270), vUV.y);
    vec3 near = mix(vec3(0.035, 0.090, 0.025), vec3(0.300, 0.440, 0.120), vUV.y);
    vec3 col = mix(far, near, step(0.5, vHue)) * mix(0.8, 1.2, vSun);
    fragColor = vec4(col * alpha, alpha);
  }
`;

export const SOFT_DISC_FRAG = /* glsl */ `#version 300 es
  precision highp float;
  in vec2 vUV;
  in float vBright;
  in float vStyle;
  out vec4 fragColor;

  void main() {
    float alpha = smoothstep(1.0, 0.45, length(vUV)) * vBright;
    vec3 col = vStyle < 0.5 ? vec3(0.830, 0.150, 0.080)
             : vStyle < 1.5 ? vec3(0.330, 0.400, 0.880)
             : vStyle < 2.5 ? vec3(0.540, 0.420, 0.800)
             : vec3(0.880, 0.880, 0.800);
    fragColor = vec4(col * alpha, alpha);
  }
`;
