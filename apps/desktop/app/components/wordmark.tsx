import {
  Animated,
  cleanup,
  colorScheme,
  createAnimatedValue,
  Easing,
  Image,
  reduceMotion,
  Shader,
  ShaderEffect,
  token,
  View,
} from "nsh";
import type { CompositeAnimation, Point } from "nsh";
import type { MessageKey } from "../i18n";
import type { HeroEffectId } from "../protocol";
import wordmarkSvg from "../../assets/pig-code-wordmark.svg";

export const HERO_EFFECT_OPTIONS: {
  id: HeroEffectId;
  labelKey: MessageKey;
  descriptionKey: MessageKey;
}[] = [
  {
    id: "chrome",
    labelKey: "settings.appearance.hero_effect.chrome",
    descriptionKey: "settings.appearance.hero_effect.chrome_description",
  },
  {
    id: "aurora",
    labelKey: "settings.appearance.hero_effect.aurora",
    descriptionKey: "settings.appearance.hero_effect.aurora_description",
  },
  {
    id: "glass",
    labelKey: "settings.appearance.hero_effect.glass",
    descriptionKey: "settings.appearance.hero_effect.glass_description",
  },
  {
    id: "matrix",
    labelKey: "settings.appearance.hero_effect.matrix",
    descriptionKey: "settings.appearance.hero_effect.matrix_description",
  },
  {
    id: "nebula",
    labelKey: "settings.appearance.hero_effect.nebula",
    descriptionKey: "settings.appearance.hero_effect.nebula_description",
  },
];

// Shared integer hash + value noise + FBM helpers for WGSL shaders.
const WGSL_NOISE = /* wgsl */ `
fn hash21(p: vec2f) -> f32 {
  let q = bitcast<vec2u>(vec2i(floor(p)));
  var h = (q.x * 1597334677u) ^ (q.y * 3812015801u);
  h = h * 1664525u + 1013904223u;
  h = (h ^ (h >> 16u)) * 2246822519u;
  h = h ^ (h >> 13u);
  return f32(h >> 8u) / 16777216.0;
}

fn vnoise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash21(i), hash21(i + vec2f(1.0, 0.0)), u.x),
    mix(hash21(i + vec2f(0.0, 1.0)), hash21(i + vec2f(1.0, 1.0)), u.x),
    u.y
  );
}

fn fbm(p0: vec2f) -> f32 {
  var p = p0;
  var v = 0.0;
  var a = 0.5;
  for (var i = 0; i < 4; i++) {
    v += a * vnoise(p);
    p = p * 2.02 + vec2f(1.7, 9.2);
    a *= 0.5;
  }
  return v;
}
`;

// 1. Liquid Chrome Sweep — brushed metallic specular sheen, hover key light, and soft bloom.
const SHADER_CHROME = /* wgsl */ `
struct Uniforms {
  base_top: vec4f,
  base_bottom: vec4f,
  sheen: vec4f,
  accent: vec4f,
  pointer: vec2f,
  hover: f32,
  pulse: f32,
}

fn shade(uv: vec2f) -> vec4f {
  let src = sample_content(uv);
  let px = 1.0 / max(nsh.size, vec2f(1.0));
  let aspect = vec2f(nsh.size.x / max(nsh.size.y, 1.0), 1.0);

  var halo = 0.0;
  for (var i = 0; i < 8; i++) {
    let ang = f32(i) * 0.78539816;
    let dir = vec2f(cos(ang), sin(ang));
    halo += sample_content(uv + dir * px * 4.5).a * 0.65;
    halo += sample_content(uv + dir * px * 9.5).a * 0.35;
  }
  halo = clamp(halo / 8.0, 0.0, 1.0);

  let grad = clamp((uv.y - 0.14) / 0.72, 0.0, 1.0);
  var ink = mix(uniforms.base_top.rgb, uniforms.base_bottom.rgb, grad);

  let phase = fract(nsh.time * 0.16);
  let sweep_pos = phase * 2.2 - 0.6;
  let diag = uv.x * 0.85 + uv.y * 0.28;
  let band = exp(-pow((diag - sweep_pos) * 7.5, 2.0));
  let fine = exp(-pow((diag - sweep_pos - 0.03) * 26.0, 2.0));
  ink = mix(ink, uniforms.sheen.rgb, clamp(band * 0.52 + fine * 0.48, 0.0, 1.0));

  let d_ptr = length((uv - uniforms.pointer) * aspect);
  let spot = exp(-d_ptr * d_ptr * 5.2) * uniforms.hover;
  ink = mix(ink, uniforms.sheen.rgb, clamp(spot * 0.65, 0.0, 1.0));
  ink += uniforms.accent.rgb * spot * 0.25;

  let ring = exp(-pow((d_ptr - uniforms.pulse * 1.45) * 14.0, 2.0)) * (1.0 - uniforms.pulse);
  ink = mix(ink, uniforms.sheen.rgb, clamp(ring * 0.9, 0.0, 1.0));

  let glow_strength = halo * (0.20 + band * 0.26 + spot * 0.35 + ring * 0.55);
  let glow_rgb = mix(uniforms.accent.rgb, uniforms.sheen.rgb, 0.45);
  let out_a = clamp(src.a + glow_strength * (1.0 - src.a), 0.0, 1.0);
  let premul = ink * src.a + glow_rgb * glow_strength * (1.0 - src.a);
  let out_rgb = premul / max(out_a, 0.0001);
  return vec4f(clamp(out_rgb, vec3f(0.0), vec3f(1.0)), out_a);
}
`;

// 2. Aurora Fluid Fill — domain-warped FBM aurora flowing inside the vector letterforms.
const SHADER_AURORA = /* wgsl */ `${WGSL_NOISE}
struct Uniforms {
  c1: vec4f,
  c2: vec4f,
  c3: vec4f,
  c4: vec4f,
  pointer: vec2f,
  hover: f32,
  pulse: f32,
}

fn shade(uv: vec2f) -> vec4f {
  let src = sample_content(uv);
  let px = 1.0 / max(nsh.size, vec2f(1.0));
  let aspect = vec2f(nsh.size.x / max(nsh.size.y, 1.0), 1.0);
  let t = nsh.time * 0.28;

  let p = uv * aspect * 2.1;
  let m = uniforms.pointer * aspect * 2.1;
  let pull = (p - m) * exp(-dot(p - m, p - m) * 0.9) * 0.32 * uniforms.hover;
  let q = vec2f(
    fbm(p + pull + vec2f(t * 0.6, -t * 0.35)),
    fbm(p + pull + vec2f(-t * 0.45 + 5.2, t * 0.5 + 1.3))
  );
  let f = fbm(p + q * 1.45 + vec2f(t * 0.25, t * 0.15));

  var col = mix(uniforms.c1.rgb, uniforms.c2.rgb, smoothstep(0.18, 0.58, f));
  col = mix(col, uniforms.c3.rgb, smoothstep(0.45, 0.85, q.x));
  col = mix(col, uniforms.c4.rgb, smoothstep(0.62, 0.95, f * 0.7 + q.y * 0.45));

  let d_ptr = length((uv - uniforms.pointer) * aspect);
  let lift = exp(-d_ptr * d_ptr * 4.5) * uniforms.hover * 0.28;
  let ring = exp(-pow((d_ptr - uniforms.pulse * 1.4) * 10.0, 2.0)) * (1.0 - uniforms.pulse);
  col += vec3f(lift + ring * 0.42);

  var halo = 0.0;
  for (var i = 0; i < 8; i++) {
    let ang = f32(i) * 0.78539816;
    let dir = vec2f(cos(ang), sin(ang));
    halo += sample_content(uv + dir * px * 7.0).a;
  }
  halo = clamp(halo / 8.0, 0.0, 1.0);

  let halo_a = halo * (0.30 + lift * 0.7 + ring * 0.4);
  let out_a = clamp(src.a + halo_a * (1.0 - src.a), 0.0, 1.0);
  let premul = col * src.a + col * halo_a * (1.0 - src.a);
  let out_rgb = premul / max(out_a, 0.0001);
  return vec4f(clamp(out_rgb, vec3f(0.0), vec3f(1.0)), out_a);
}
`;

// 3. Liquid Glass Refraction — optical hover lens + click ripple + delicate RGB dispersion.
const SHADER_GLASS = /* wgsl */ `
struct Uniforms {
  tint: vec4f,
  rim: vec4f,
  pointer: vec2f,
  hover: f32,
  pulse: f32,
}

fn shade(uv: vec2f) -> vec4f {
  let aspect = vec2f(nsh.size.x / max(nsh.size.y, 1.0), 1.0);
  let delta = (uv - uniforms.pointer) * aspect;
  let dist = max(length(delta), 0.0001);
  let dir = delta / dist;

  let lens_env = exp(-dist * dist * 8.0) * uniforms.hover;
  let lens_off = -dir * lens_env * 0.018;

  let wave_front = uniforms.pulse * 1.35;
  let wave_env = exp(-pow((dist - wave_front) * 11.0, 2.0)) * (1.0 - uniforms.pulse);
  let wave_osc = sin((dist - wave_front) * 34.0) * wave_env;
  let wave_off = dir * wave_osc * 0.022;

  let breathe = vec2f(0.0, sin(uv.x * 9.0 - nsh.time * 1.4) * 0.0012);
  let disp = (lens_off + wave_off) / aspect + breathe;

  let chroma = (lens_env * 0.0042 + abs(wave_osc) * 0.0065) / aspect.x;
  let r_s = sample_content(uv + disp + vec2f(chroma, 0.0));
  let g_s = sample_content(uv + disp);
  let b_s = sample_content(uv + disp - vec2f(chroma, 0.0));

  let alpha = clamp(max(g_s.a, max(r_s.a, b_s.a)), 0.0, 1.0);
  var rgb = vec3f(r_s.r * r_s.a, g_s.g * g_s.a, b_s.b * b_s.a) / max(alpha, 0.0001);

  let spec = clamp(lens_env * 0.35 + wave_env * 0.65, 0.0, 1.0);
  rgb = mix(rgb, uniforms.rim.rgb, spec * 0.45);
  rgb += uniforms.tint.rgb * wave_env * 0.25;

  return vec4f(clamp(rgb, vec3f(0.0), vec3f(1.0)), alpha);
}
`;

// 4. Precision Dot Matrix Spotlight — micro-dot grid with drifting spotlight & click radar pulse.
const SHADER_MATRIX = /* wgsl */ `
struct Uniforms {
  dot_idle: vec4f,
  dot_lit: vec4f,
  glow: vec4f,
  pointer: vec2f,
  hover: f32,
  pulse: f32,
}

fn shade(uv: vec2f) -> vec4f {
  let pt = uv * nsh.size;
  let spacing = 14.0;
  let cell_uv = fract(pt / spacing) - 0.5;
  let dot_mask = smoothstep(0.16, 0.07, length(cell_uv));

  let centered = (uv - 0.5) * vec2f(2.05, 2.35);
  let vignette = smoothstep(1.0, 0.18, length(centered));

  let aspect = vec2f(nsh.size.x / max(nsh.size.y, 1.0), 1.0);
  let t = nsh.time * 0.35;
  let auto_center = vec2f(0.5 + 0.26 * sin(t), 0.5 + 0.12 * cos(t * 0.7));
  let focus = mix(auto_center, uniforms.pointer, uniforms.hover);
  let d = length((uv - focus) * aspect);
  let beam = exp(-d * d * 4.5);

  let d_click = length((uv - uniforms.pointer) * aspect);
  let ring = exp(-pow((d_click - uniforms.pulse * 1.45) * 16.0, 2.0)) * (1.0 - uniforms.pulse);

  let dot_a = dot_mask * vignette * (0.22 + beam * 0.68 + ring * 0.85);
  let dot_col = mix(uniforms.dot_idle.rgb, uniforms.dot_lit.rgb, clamp(beam * 0.85 + ring, 0.0, 1.0));
  let bg_glow_a = vignette * (beam * 0.12 + ring * 0.16);

  let out_a = clamp(dot_a + bg_glow_a * (1.0 - dot_a), 0.0, 1.0);
  let premul = dot_col * dot_a + uniforms.glow.rgb * bg_glow_a * (1.0 - dot_a);
  let out_rgb = premul / max(out_a, 0.0001);
  return vec4f(clamp(out_rgb, vec3f(0.0), vec3f(1.0)), out_a);
}
`;

// 5. Ambient Nebula Orb — floating atmospheric orbs with film-grain dithering & seamless edge fade.
const SHADER_NEBULA = /* wgsl */ `${WGSL_NOISE}
struct Uniforms {
  orb_a: vec4f,
  orb_b: vec4f,
  orb_c: vec4f,
  pointer: vec2f,
  hover: f32,
  pulse: f32,
  intensity: f32,
}

fn orb(p: vec2f, c: vec2f, r: f32) -> f32 {
  let d = p - c;
  return exp(-dot(d, d) / (r * r));
}

fn shade(uv: vec2f) -> vec4f {
  let aspect = vec2f(nsh.size.x / max(nsh.size.y, 1.0), 1.0);
  let p = uv * aspect;
  let t = nsh.time * 0.30;

  let c1 = vec2f(0.36 + 0.10 * sin(t * 0.9), 0.48 + 0.14 * cos(t * 0.7)) * aspect;
  let c2 = vec2f(0.64 + 0.11 * cos(t * 0.65), 0.54 + 0.13 * sin(t * 0.85 + 1.2)) * aspect;
  let c3 = mix(
    vec2f(0.50 + 0.14 * sin(t * 0.5 + 2.4), 0.42 + 0.10 * cos(t * 0.6)),
    uniforms.pointer,
    uniforms.hover
  ) * aspect;

  let w1 = orb(p, c1, 0.46) * 0.95;
  let w2 = orb(p, c2, 0.52) * 0.90;
  let w3 = orb(p, c3, 0.34) * (0.75 + uniforms.hover * 0.45);

  let d_ptr = length(p - uniforms.pointer * aspect);
  let ring = exp(-pow((d_ptr - uniforms.pulse * 1.1) * 9.0, 2.0)) * (1.0 - uniforms.pulse);

  var light = uniforms.orb_a.rgb * w1 + uniforms.orb_b.rgb * w2 + uniforms.orb_c.rgb * (w3 + ring * 0.85);
  let energy = clamp(w1 + w2 + w3 + ring * 0.7, 0.0, 1.8);

  let centered = (uv - 0.5) * vec2f(2.05, 2.15);
  let mask = smoothstep(1.0, 0.10, length(centered));

  let grain = (hash21(uv * nsh.size * nsh.scale) - 0.5) * 0.03;
  let rgb = (vec3f(1.0) - exp(-light * 1.15)) + vec3f(grain);
  let alpha = clamp((1.0 - exp(-energy * 0.85)) * mask * uniforms.intensity, 0.0, 0.92);
  return vec4f(clamp(rgb, vec3f(0.0), vec3f(1.0)), alpha);
}
`;

export function HeroWordmark(props: {
  effect: () => HeroEffectId;
  compact?: boolean;
  testID?: string | null;
}) {
  const stageWidth = props.compact ? 360 : 460;
  const stageHeight = props.compact ? 104 : 132;
  const svgWidth = props.compact ? 258 : 344;
  const svgHeight = props.compact ? 75 : 100;

  const px = createAnimatedValue(0.5);
  const py = createAnimatedValue(0.5);
  const hover = createAnimatedValue(0);
  const pulse = createAnimatedValue(1);

  let stageSize = { width: stageWidth, height: stageHeight };
  let hovering = false;
  let hoverAnim: CompositeAnimation | undefined;
  let pulseAnim: CompositeAnimation | undefined;

  cleanup(() => {
    hoverAnim?.stop();
    pulseAnim?.stop();
  });

  function updatePointer(point: Point) {
    if (reduceMotion()) return;
    const nx = Math.max(0, Math.min(1, point.x / Math.max(stageSize.width, 1)));
    const ny = Math.max(0, Math.min(1, point.y / Math.max(stageSize.height, 1)));
    px.set(nx);
    py.set(ny);
    if (!hovering) {
      hovering = true;
      hoverAnim?.stop();
      hoverAnim = Animated.timing(hover, { toValue: 1, duration: 180, easing: Easing.out(Easing.quad) });
      hoverAnim.start();
    }
  }

  function leavePointer() {
    hovering = false;
    hoverAnim?.stop();
    hoverAnim = Animated.timing(hover, { toValue: 0, duration: 420, easing: Easing.out(Easing.cubic) });
    hoverAnim.start();
  }

  function triggerPulse() {
    if (reduceMotion()) return;
    pulseAnim?.stop();
    pulse.set(0);
    pulseAnim = Animated.timing(pulse, { toValue: 1, duration: 1150, easing: Easing.out(Easing.cubic) });
    pulseAnim.start();
  }

  const isDark = () => colorScheme() === "dark";
  const paused = () => reduceMotion();

  const svgBrand = () => (
    <View style={{ alignItems: "center", justifyContent: "center" }}>
      <Image
        src={wordmarkSvg}
        style={{
          width: svgWidth,
          height: svgHeight,
          objectFit: "contain",
          tintColor: token("foreground"),
        }}
      />
    </View>
  );

  return (
    <View
      testID={props.testID === undefined ? "hero-pig-code-wordmark" : (props.testID || undefined)}
      accessibilityLabel="Pig Code"
      role="image"
      style={{
        width: stageWidth,
        height: stageHeight,
        maxWidth: "100%",
        alignItems: "center",
        justifyContent: "center",
      }}
      onLayout={({ bounds }) => {
        stageSize = bounds.size;
      }}
      onMouseMove={(e) => updatePointer(e.position)}
      onMouseLeave={leavePointer}
      onPress={triggerPulse}
    >
      <If when={props.effect() === "chrome"}>
        <ShaderEffect
          source={SHADER_CHROME}
          paused={paused()}
          maxSampleOffset={14}
          uniforms={{
            base_top: isDark() ? "#ffffff" : "#18181f",
            base_bottom: isDark() ? "#8c8ca0" : "#5a5a6e",
            sheen: isDark() ? "#ffffff" : "#7c8cff",
            accent: isDark() ? "#ff7a90" : "#e11d48",
            pointer: [px, py],
            hover,
            pulse,
          }}
          style={{ width: stageWidth, height: stageHeight, alignItems: "center", justifyContent: "center" }}
        >
          {svgBrand()}
        </ShaderEffect>
      </If>

      <If when={props.effect() === "aurora"}>
        <ShaderEffect
          source={SHADER_AURORA}
          paused={paused()}
          maxSampleOffset={14}
          uniforms={{
            c1: isDark() ? "#ff6b8b" : "#db2777",
            c2: isDark() ? "#a78bfa" : "#7c3aed",
            c3: isDark() ? "#38bdf8" : "#0284c7",
            c4: isDark() ? "#fef08a" : "#f59e0b",
            pointer: [px, py],
            hover,
            pulse,
          }}
          style={{ width: stageWidth, height: stageHeight, alignItems: "center", justifyContent: "center" }}
        >
          {svgBrand()}
        </ShaderEffect>
      </If>

      <If when={props.effect() === "glass"}>
        <ShaderEffect
          source={SHADER_GLASS}
          paused={paused()}
          maxSampleOffset={18}
          uniforms={{
            tint: isDark() ? "#60a5fa" : "#2563eb",
            rim: isDark() ? "#ffffff" : "#818cf8",
            pointer: [px, py],
            hover,
            pulse,
          }}
          style={{ width: stageWidth, height: stageHeight, alignItems: "center", justifyContent: "center" }}
        >
          {svgBrand()}
        </ShaderEffect>
      </If>

      <If when={props.effect() === "matrix"}>
        <Shader
          source={SHADER_MATRIX}
          paused={paused()}
          uniforms={{
            dot_idle: isDark() ? "#3a3a46" : "#b4b4c4",
            dot_lit: isDark() ? "#ff8fa3" : "#e11d48",
            glow: isDark() ? "#ff6b8b" : "#f43f5e",
            pointer: [px, py],
            hover,
            pulse,
          }}
          style={{ width: stageWidth, height: stageHeight, alignItems: "center", justifyContent: "center" }}
        >
          {svgBrand()}
        </Shader>
      </If>

      <If when={props.effect() === "nebula"}>
        <Shader
          source={SHADER_NEBULA}
          paused={paused()}
          uniforms={{
            orb_a: isDark() ? "#f43f5e" : "#fb7185",
            orb_b: isDark() ? "#7c3aed" : "#a78bfa",
            orb_c: isDark() ? "#38bdf8" : "#60a5fa",
            pointer: [px, py],
            hover,
            pulse,
            intensity: isDark() ? 0.58 : 0.34,
          }}
          style={{ width: stageWidth, height: stageHeight, alignItems: "center", justifyContent: "center" }}
        >
          {svgBrand()}
        </Shader>
      </If>
    </View>
  );
}
