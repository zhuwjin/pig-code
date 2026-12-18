import {
  Canvas,
  type CanvasRenderingContext2D,
  Image,
  Path2D,
  Text,
  View,
  token,
} from "nsh";
import { Button, Dialog } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t, type MessageKey } from "../i18n";
import type { BotProfile } from "../protocol";
import { Icon } from "./icon";

export interface AvatarColorSwatch {
  id: string;
  labelKey: MessageKey;
  bg: string;
}

export const AVATAR_COLORS: AvatarColorSwatch[] = [
  { id: "sky", labelKey: "bot.avatar.color.sky", bg: "#bae0fb" },
  { id: "cloud", labelKey: "bot.avatar.color.cloud", bg: "#f8fafc" },
  { id: "lavender", labelKey: "bot.avatar.color.lavender", bg: "#d8c7f7" },
  { id: "blush", labelKey: "bot.avatar.color.blush", bg: "#f6c6d4" },
  { id: "peach", labelKey: "bot.avatar.color.peach", bg: "#f9cfa6" },
  { id: "butter", labelKey: "bot.avatar.color.butter", bg: "#fae39c" },
  { id: "sage", labelKey: "bot.avatar.color.sage", bg: "#c5e1b5" },
  { id: "mint", labelKey: "bot.avatar.color.mint", bg: "#b5e8dc" },
  { id: "slate", labelKey: "bot.avatar.color.slate", bg: "#9ab0c7" },
  { id: "charcoal", labelKey: "bot.avatar.color.charcoal", bg: "#444c5c" },
  { id: "obsidian", labelKey: "bot.avatar.color.obsidian", bg: "#262a33" },
];

export interface AvatarCharacter {
  id: string;
  labelKey: MessageKey;
  defaultColor: string;
}

export const AVATAR_CHARACTERS: AvatarCharacter[] = [
  { id: "piglet", labelKey: "bot.avatar.char.piglet", defaultColor: "sky" },
  { id: "owl", labelKey: "bot.avatar.char.owl", defaultColor: "lavender" },
  { id: "octo", labelKey: "bot.avatar.char.octo", defaultColor: "mint" },
  { id: "penguin", labelKey: "bot.avatar.char.penguin", defaultColor: "sky" },
  { id: "shiba", labelKey: "bot.avatar.char.shiba", defaultColor: "butter" },
  { id: "cat", labelKey: "bot.avatar.char.cat", defaultColor: "blush" },
  { id: "fox", labelKey: "bot.avatar.char.fox", defaultColor: "sage" },
  { id: "panda", labelKey: "bot.avatar.char.panda", defaultColor: "peach" },
  { id: "frog", labelKey: "bot.avatar.char.frog", defaultColor: "butter" },
  { id: "bunny", labelKey: "bot.avatar.char.bunny", defaultColor: "lavender" },
];

const BUILTIN_DEFAULTS: Record<string, { characterId: string; colorId: string }> = {
  "pig-coder": { characterId: "piglet", colorId: "sky" },
  "pig-architect": { characterId: "owl", colorId: "lavender" },
  "pig-orchestrator": { characterId: "octo", colorId: "mint" },
};

function hashBotId(botId: string): number {
  let hash = 0;
  for (let i = 0; i < botId.length; i += 1) {
    hash = ((hash << 5) - hash + botId.charCodeAt(i)) | 0;
  }
  return Math.abs(hash);
}

export function defaultPresetForBot(botId: string): { characterId: string; colorId: string } {
  const builtin = BUILTIN_DEFAULTS[botId];
  if (builtin) return builtin;
  const h = hashBotId(botId || "bot");
  const char = AVATAR_CHARACTERS[h % AVATAR_CHARACTERS.length] ?? AVATAR_CHARACTERS[0]!;
  // Prefer the first 9 soft pastel swatches for automatic assignments.
  const color = AVATAR_COLORS[(h >> 3) % 9] ?? AVATAR_COLORS[0]!;
  return { characterId: char.id, colorId: color.id };
}

export function encodePresetAvatar(characterId: string, colorId: string): string {
  return `preset:${characterId}:${colorId}`;
}

export type ParsedBotAvatar =
  | { kind: "preset"; characterId: string; colorId: string }
  | { kind: "image"; src: string };

export function parseBotAvatar(
  avatar: string | null | undefined,
  botId: string,
): ParsedBotAvatar {
  const trimmed = avatar?.trim() ?? "";
  if (trimmed.startsWith("data:image/") || trimmed.startsWith("file://") || trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
    return { kind: "image", src: trimmed };
  }
  if (trimmed.startsWith("preset:")) {
    const parts = trimmed.split(":");
    const charId = parts[1] ?? "";
    const colorId = parts[2] ?? "";
    const validChar = AVATAR_CHARACTERS.some((c) => c.id === charId);
    const validColor = AVATAR_COLORS.some((c) => c.id === colorId);
    if (validChar && validColor) {
      return { kind: "preset", characterId: charId, colorId };
    }
  }
  const fallback = defaultPresetForBot(botId);
  return { kind: "preset", ...fallback };
}

export function botIdentityColor(botId: string, avatar?: string | null): string {
  const parsed = parseBotAvatar(avatar, botId);
  if (parsed.kind === "preset") {
    return AVATAR_COLORS.find((c) => c.id === parsed.colorId)?.bg ?? "#bae0fb";
  }
  return "#bae0fb";
}

// ---------------------------------------------------------------------------
// Vector character renderer (100x100 logical viewBox)
// ---------------------------------------------------------------------------

const INK = "#24303c";
const CREAM = "#f6f3e8";
const CHEEK = "#f29ca8";
const WHITE = "#ffffff";

function fillAndStroke(
  cx: CanvasRenderingContext2D,
  path: Path2D,
  fill: string,
  lineWidth = 4.6,
  stroke = INK,
) {
  cx.fillStyle = fill;
  cx.fill(path);
  if (lineWidth > 0) {
    cx.strokeStyle = stroke;
    cx.lineWidth = lineWidth;
    cx.lineCap = "round";
    cx.lineJoin = "round";
    cx.stroke(path);
  }
}

function drawEye(cx: CanvasRenderingContext2D, x: number, y: number, r = 5.4) {
  cx.beginPath();
  cx.arc(x, y, r, 0, Math.PI * 2);
  cx.fillStyle = INK;
  cx.fill();
  cx.beginPath();
  cx.arc(x - r * 0.3, y - r * 0.3, r * 0.36, 0, Math.PI * 2);
  cx.fillStyle = WHITE;
  cx.fill();
}

function drawCheeks(
  cx: CanvasRenderingContext2D,
  lx: number,
  rx: number,
  y: number,
  rxSize = 5.8,
  rySize = 3.4,
  color = CHEEK,
) {
  cx.fillStyle = color;
  cx.globalAlpha = 0.65;
  cx.beginPath();
  cx.ellipse(lx, y, rxSize, rySize, 0, 0, Math.PI * 2);
  cx.fill();
  cx.beginPath();
  cx.ellipse(rx, y, rxSize, rySize, 0, 0, Math.PI * 2);
  cx.fill();
  cx.globalAlpha = 1;
}

function drawSmile(cx: CanvasRenderingContext2D, x: number, y: number, w = 8, h = 4.5, lw = 3.6) {
  const p = new Path2D(`M ${x - w / 2} ${y} Q ${x} ${y + h} ${x + w / 2} ${y}`);
  cx.strokeStyle = INK;
  cx.lineWidth = lw;
  cx.lineCap = "round";
  cx.stroke(p);
}

function drawWSmile(cx: CanvasRenderingContext2D, x: number, y: number, span = 6.5, drop = 4.2) {
  const p = new Path2D(
    `M ${x - span} ${y} Q ${x - span / 2} ${y + drop} ${x} ${y} Q ${x + span / 2} ${y + drop} ${x + span} ${y}`,
  );
  cx.strokeStyle = INK;
  cx.lineWidth = 3.2;
  cx.lineCap = "round";
  cx.lineJoin = "round";
  cx.stroke(p);
}

function drawCharacter(cx: CanvasRenderingContext2D, characterId: string) {
  switch (characterId) {
    case "piglet": {
      fillAndStroke(cx, new Path2D("M 26 42 C 14 26, 22 14, 37 22 C 41 25, 42 32, 37 38 Z"), "#f59fb4", 4.6);
      fillAndStroke(cx, new Path2D("M 74 42 C 86 26, 78 14, 63 22 C 59 25, 58 32, 63 38 Z"), "#f59fb4", 4.6);
      fillAndStroke(cx, new Path2D("M 27 36 C 22 27, 26 21, 34 26 Z"), "#e57695", 0);
      fillAndStroke(cx, new Path2D("M 73 36 C 78 27, 74 21, 66 26 Z"), "#e57695", 0);
      fillAndStroke(
        cx,
        new Path2D("M 16 104 C 15 80, 17 56, 24 44 C 31 32, 41 28, 50 28 C 59 28, 69 32, 76 44 C 83 56, 85 80, 84 104 Z"),
        "#f9b6c7",
        4.8,
      );
      fillAndStroke(cx, new Path2D("M 31 104 C 31 86, 39 78, 50 78 C 61 78, 69 86, 69 104 Z"), "#fde7ee", 0);
      fillAndStroke(cx, new Path2D("M 21 76 C 11 78, 10 90, 22 92"), "#f59fb4", 4.4);
      fillAndStroke(cx, new Path2D("M 79 76 C 89 78, 90 90, 78 92"), "#f59fb4", 4.4);
      drawCheeks(cx, 29, 71, 64, 5.5, 3.2, "#ef7b9a");
      drawEye(cx, 35, 53, 5.2);
      drawEye(cx, 65, 53, 5.2);
      fillAndStroke(cx, new Path2D("M 37 61 C 37 53, 63 53, 63 61 C 63 70, 37 70, 37 61 Z"), "#fce1e8", 4.0);
      cx.fillStyle = INK;
      cx.beginPath();
      cx.ellipse(45.5, 61.5, 2.3, 3.6, 0, 0, Math.PI * 2);
      cx.ellipse(54.5, 61.5, 2.3, 3.6, 0, 0, Math.PI * 2);
      cx.fill();
      drawSmile(cx, 50, 73, 9, 4.5, 3.2);
      break;
    }

    case "owl": {
      fillAndStroke(
        cx,
        new Path2D("M 18 104 C 16 74, 20 44, 25 32 L 22 18 L 38 28 C 45 25, 55 25, 62 28 L 78 18 L 75 32 C 80 44, 84 74, 82 104 Z"),
        "#536582",
        4.8,
      );
      fillAndStroke(
        cx,
        new Path2D("M 26 52 C 26 36, 42 34, 50 44 C 58 34, 74 36, 74 52 C 74 66, 63 72, 50 72 C 37 72, 26 66, 26 52 Z"),
        CREAM,
        3.6,
      );
      fillAndStroke(cx, new Path2D("M 30 104 C 30 82, 39 74, 50 74 C 61 74, 70 82, 70 104 Z"), "#e5decb", 3.2);
      cx.strokeStyle = "#8a9ab3";
      cx.lineWidth = 2.6;
      cx.lineCap = "round";
      cx.stroke(new Path2D("M 40 87 Q 45 91 50 87 M 50 87 Q 55 91 60 87 M 45 96 Q 50 100 55 96"));
      fillAndStroke(cx, new Path2D("M 21 68 C 11 76, 12 92, 24 96"), "#3f506b", 4.4);
      fillAndStroke(cx, new Path2D("M 79 68 C 89 76, 88 92, 76 96"), "#3f506b", 4.4);
      drawEye(cx, 38, 52, 5.8);
      drawEye(cx, 62, 52, 5.8);
      fillAndStroke(cx, new Path2D("M 50 55 L 56 61 L 50 67 L 44 61 Z"), "#f5b841", 3.6);
      break;
    }

    case "octo": {
      fillAndStroke(
        cx,
        new Path2D("M 16 86 C 8 92, 12 104, 24 102 C 30 100, 32 94, 36 102 C 42 106, 48 94, 50 96 C 52 94, 58 106, 64 102 C 68 94, 70 100, 76 102 C 88 104, 92 92, 84 86 Z"),
        "#7b6bb8",
        4.6,
      );
      fillAndStroke(
        cx,
        new Path2D("M 20 66 C 18 38, 30 18, 50 18 C 70 18, 82 38, 80 66 C 79 80, 68 88, 50 88 C 32 88, 21 80, 20 66 Z"),
        "#9283cf",
        4.8,
      );
      cx.fillStyle = "#bab0eb";
      cx.beginPath();
      cx.ellipse(36, 32, 8, 4.5, -0.45, 0, Math.PI * 2);
      cx.fill();
      fillAndStroke(cx, new Path2D("M 31 74 C 36 82, 64 82, 69 74 C 62 85, 38 85, 31 74 Z"), "#d8d1f7", 0);
      drawCheeks(cx, 28, 72, 66, 5.5, 3.2, "#f4a2bc");
      drawEye(cx, 37, 56, 5.4);
      drawEye(cx, 63, 56, 5.4);
      drawSmile(cx, 50, 65, 10, 5.5, 3.6);
      break;
    }

    case "penguin": {
      fillAndStroke(
        cx,
        new Path2D("M 16 104 C 16 74, 20 42, 30 30 C 37 22, 63 22, 70 30 C 80 42, 84 74, 84 104 Z"),
        "#2e4866",
        4.8,
      );
      fillAndStroke(cx, new Path2D("M 20 68 C 8 76, 10 92, 23 93"), "#243a54", 4.4);
      fillAndStroke(cx, new Path2D("M 80 68 C 92 76, 90 92, 77 93"), "#243a54", 4.4);
      fillAndStroke(
        cx,
        new Path2D("M 27 104 C 26 84, 29 70, 32 62 C 25 56, 26 40, 38 38 C 44 37, 48 41, 50 45 C 52 41, 56 37, 62 38 C 74 40, 75 56, 68 62 C 71 70, 74 84, 73 104 Z"),
        CREAM,
        0,
      );
      drawCheeks(cx, 31, 69, 60, 5.2, 3.0);
      drawEye(cx, 37, 51, 5.2);
      drawEye(cx, 63, 51, 5.2);
      fillAndStroke(cx, new Path2D("M 43 56 C 43 52, 57 52, 57 56 C 57 62, 50 65, 50 65 C 50 65, 43 62, 43 56 Z"), "#f7be4b", 3.6);
      break;
    }

    case "shiba": {
      fillAndStroke(cx, new Path2D("M 25 46 L 20 18 L 43 32 Z"), "#e6a15c", 4.6);
      fillAndStroke(cx, new Path2D("M 75 46 L 80 18 L 57 32 Z"), "#e6a15c", 4.6);
      fillAndStroke(cx, new Path2D("M 27 40 L 24 25 L 38 33 Z"), "#f7dfc2", 0);
      fillAndStroke(cx, new Path2D("M 73 40 L 76 25 L 62 33 Z"), "#f7dfc2", 0);
      fillAndStroke(
        cx,
        new Path2D("M 17 104 C 17 78, 18 54, 25 41 C 32 30, 68 30, 75 41 C 82 54, 83 78, 83 104 Z"),
        "#eba863",
        4.8,
      );
      fillAndStroke(
        cx,
        new Path2D("M 23 104 C 23 82, 24 68, 29 60 C 37 54, 43 58, 50 58 C 57 58, 63 54, 71 60 C 76 68, 77 82, 77 104 Z"),
        CREAM,
        0,
      );
      cx.fillStyle = CREAM;
      cx.beginPath();
      cx.ellipse(39, 43, 4.2, 2.6, -0.2, 0, Math.PI * 2);
      cx.ellipse(61, 43, 4.2, 2.6, 0.2, 0, Math.PI * 2);
      cx.fill();
      drawCheeks(cx, 30, 70, 64, 5.2, 3.0);
      drawEye(cx, 37, 52, 5.0);
      drawEye(cx, 63, 52, 5.0);
      cx.fillStyle = INK;
      cx.beginPath();
      cx.ellipse(50, 58.5, 4.2, 3.0, 0, 0, Math.PI * 2);
      cx.fill();
      drawWSmile(cx, 50, 63, 7, 4.5);
      break;
    }

    case "cat": {
      fillAndStroke(cx, new Path2D("M 24 48 L 20 18 L 44 33 Z"), "#5e6a7c", 4.6);
      fillAndStroke(cx, new Path2D("M 76 48 L 80 18 L 56 33 Z"), "#5e6a7c", 4.6);
      fillAndStroke(cx, new Path2D("M 27 42 L 24 26 L 38 35 Z"), "#f5b8c6", 0);
      fillAndStroke(cx, new Path2D("M 73 42 L 76 26 L 62 35 Z"), "#f5b8c6", 0);
      fillAndStroke(
        cx,
        new Path2D("M 17 104 C 17 78, 19 52, 26 40 C 33 30, 67 30, 74 40 C 81 52, 83 78, 83 104 Z"),
        "#6c798c",
        4.8,
      );
      fillAndStroke(
        cx,
        new Path2D("M 28 104 C 28 84, 34 72, 42 66 C 46 62, 54 62, 58 66 C 66 72, 72 84, 72 104 Z"),
        CREAM,
        0,
      );
      cx.strokeStyle = "#3f4959";
      cx.lineWidth = 3.2;
      cx.lineCap = "round";
      cx.stroke(new Path2D("M 50 32 L 50 40 M 43 34 L 44 40 M 57 34 L 56 40"));
      drawCheeks(cx, 29, 71, 63, 5.0, 2.8);
      drawEye(cx, 37, 53, 5.2);
      drawEye(cx, 63, 53, 5.2);
      fillAndStroke(cx, new Path2D("M 46.5 58 L 53.5 58 L 50 62 Z"), "#f291a8", 2.2);
      drawWSmile(cx, 50, 63.5, 6.5, 4.0);
      cx.strokeStyle = INK;
      cx.lineWidth = 2.6;
      cx.stroke(new Path2D("M 14 58 L 24 60 M 14 66 L 24 66 M 86 58 L 76 60 M 86 66 L 76 66"));
      break;
    }

    case "fox": {
      fillAndStroke(cx, new Path2D("M 26 46 L 17 14 L 44 31 Z"), "#e67b45", 4.6);
      fillAndStroke(cx, new Path2D("M 74 46 L 83 14 L 56 31 Z"), "#e67b45", 4.6);
      fillAndStroke(cx, new Path2D("M 21 28 L 17 14 L 30 22 Z"), "#3d333a", 0);
      fillAndStroke(cx, new Path2D("M 79 28 L 83 14 L 70 22 Z"), "#3d333a", 0);
      fillAndStroke(
        cx,
        new Path2D("M 18 104 C 18 78, 20 56, 25 42 C 32 30, 68 30, 75 42 C 80 56, 82 78, 82 104 Z"),
        "#ed864e",
        4.8,
      );
      fillAndStroke(
        cx,
        new Path2D("M 20 62 C 28 56, 40 62, 50 66 C 60 62, 72 56, 80 62 C 79 78, 76 92, 74 104 L 26 104 C 24 92, 21 78, 20 62 Z"),
        CREAM,
        0,
      );
      drawEye(cx, 37, 52, 5.0);
      drawEye(cx, 63, 52, 5.0);
      cx.fillStyle = INK;
      cx.beginPath();
      cx.ellipse(50, 61, 4.4, 3.0, 0, 0, Math.PI * 2);
      cx.fill();
      drawSmile(cx, 50, 67, 10, 4.5, 3.2);
      break;
    }

    case "panda": {
      cx.fillStyle = "#363d48";
      cx.strokeStyle = INK;
      cx.lineWidth = 4.4;
      cx.beginPath();
      cx.arc(26, 30, 12, 0, Math.PI * 2);
      cx.fill();
      cx.stroke();
      cx.beginPath();
      cx.arc(74, 30, 12, 0, Math.PI * 2);
      cx.fill();
      cx.stroke();
      fillAndStroke(
        cx,
        new Path2D("M 16 104 C 16 78, 19 48, 26 37 C 34 26, 66 26, 74 37 C 81 48, 84 78, 84 104 Z"),
        CREAM,
        4.8,
      );
      fillAndStroke(cx, new Path2D("M 17 82 C 30 76, 70 76, 83 82 L 84 104 L 16 104 Z"), "#363d48", 4.2);
      cx.fillStyle = "#363d48";
      cx.beginPath();
      cx.ellipse(36, 53, 10, 7.8, -0.35, 0, Math.PI * 2);
      cx.fill();
      cx.beginPath();
      cx.ellipse(64, 53, 10, 7.8, 0.35, 0, Math.PI * 2);
      cx.fill();
      cx.fillStyle = WHITE;
      cx.beginPath();
      cx.arc(37, 52, 3.2, 0, Math.PI * 2);
      cx.arc(63, 52, 3.2, 0, Math.PI * 2);
      cx.fill();
      drawCheeks(cx, 26, 74, 64, 4.8, 2.8);
      cx.fillStyle = INK;
      cx.beginPath();
      cx.ellipse(50, 60, 4.2, 2.9, 0, 0, Math.PI * 2);
      cx.fill();
      drawWSmile(cx, 50, 64.5, 6.2, 3.8);
      break;
    }

    case "frog": {
      cx.fillStyle = "#76bf79";
      cx.strokeStyle = INK;
      cx.lineWidth = 4.6;
      cx.beginPath();
      cx.arc(33, 35, 13.5, 0, Math.PI * 2);
      cx.fill();
      cx.stroke();
      cx.beginPath();
      cx.arc(67, 35, 13.5, 0, Math.PI * 2);
      cx.fill();
      cx.stroke();
      fillAndStroke(
        cx,
        new Path2D("M 14 104 C 14 78, 16 54, 24 44 C 34 36, 66 36, 76 44 C 84 54, 86 78, 86 104 Z"),
        "#82cc85",
        4.8,
      );
      fillAndStroke(cx, new Path2D("M 27 104 C 28 82, 38 74, 50 74 C 62 74, 72 82, 73 104 Z"), "#f5f4d8", 0);
      cx.fillStyle = WHITE;
      cx.beginPath();
      cx.arc(33, 35, 8.2, 0, Math.PI * 2);
      cx.arc(67, 35, 8.2, 0, Math.PI * 2);
      cx.fill();
      drawEye(cx, 34, 35, 4.8);
      drawEye(cx, 66, 35, 4.8);
      drawCheeks(cx, 27, 73, 57, 6.0, 3.4);
      drawSmile(cx, 50, 56, 22, 10, 3.8);
      break;
    }

    case "bunny":
    default: {
      fillAndStroke(cx, new Path2D("M 35 40 C 26 24, 28 8, 38 10 C 46 11, 46 28, 43 40 Z"), CREAM, 4.6);
      fillAndStroke(cx, new Path2D("M 62 36 C 72 18, 88 22, 86 36 C 85 45, 74 44, 65 42 Z"), CREAM, 4.6);
      fillAndStroke(cx, new Path2D("M 36 35 C 32 24, 34 15, 38 16 C 41 17, 41 26, 40 35 Z"), "#f7bfd0", 0);
      fillAndStroke(cx, new Path2D("M 66 37 C 72 28, 81 29, 80 35 C 79 40, 72 40, 67 39 Z"), "#f7bfd0", 0);
      fillAndStroke(
        cx,
        new Path2D("M 18 104 C 18 78, 20 52, 27 42 C 35 32, 65 32, 73 42 C 80 52, 82 78, 82 104 Z"),
        CREAM,
        4.8,
      );
      drawCheeks(cx, 29, 71, 64, 5.8, 3.2);
      drawEye(cx, 37, 54, 5.2);
      drawEye(cx, 63, 54, 5.2);
      cx.fillStyle = "#f28ca8";
      cx.beginPath();
      cx.ellipse(50, 60, 3.6, 2.5, 0, 0, Math.PI * 2);
      cx.fill();
      drawWSmile(cx, 50, 64, 6.2, 4.0);
      break;
    }
  }
}

export function PresetVectorAvatar(props: {
  characterId: string;
  colorId: string;
  size: number;
  radius?: number;
}) {
  const swatch = () => AVATAR_COLORS.find((c) => c.id === props.colorId) ?? AVATAR_COLORS[0]!;
  const radius = () => props.radius ?? Math.round(props.size * 0.28);
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius: radius(),
        overflow: "hidden",
        backgroundColor: swatch().bg,
      }}
      class="shrink-0"
    >
      <Canvas
        style={{ width: props.size, height: props.size, pointerEvents: "none" }}
        draw={(cx, { width, height }) => {
          cx.clearRect(0, 0, width, height);
          cx.save();
          cx.scale(width / 100, height / 100);
          drawCharacter(cx, props.characterId);
          cx.restore();
        }}
      />
    </View>
  );
}

const SIZE_PX: Record<"xs" | "sm" | "md" | "lg", number> = {
  xs: 18,
  sm: 22,
  md: 34,
  lg: 48,
};

export function BotAvatar(props: {
  bot: Pick<BotProfile, "bot_id" | "name"> & { avatar?: string | null };
  size?: "xs" | "sm" | "md" | "lg";
  sizePx?: number;
  radius?: number;
}) {
  const px = () => props.sizePx ?? SIZE_PX[props.size ?? "md"];
  const radius = () => props.radius ?? Math.round(px() * 0.28);
  const parsed = () => parseBotAvatar(props.bot.avatar, props.bot.bot_id);

  return (
    <>
      <If when={parsed().kind === "image"}>
        <View
          style={{
            width: px(),
            height: px(),
            borderRadius: radius(),
            overflow: "hidden",
          }}
          class="shrink-0 border border-border/60"
        >
          <Image
            src={(parsed() as { kind: "image"; src: string }).src}
            style={{ objectFit: "cover", width: px(), height: px() }}
          />
        </View>
      </If>
      <If when={parsed().kind === "preset"}>
        <PresetVectorAvatar
          characterId={(parsed() as { kind: "preset"; characterId: string; colorId: string }).characterId}
          colorId={(parsed() as { kind: "preset"; characterId: string; colorId: string }).colorId}
          size={px()}
          radius={radius()}
        />
      </If>
    </>
  );
}

export function GroupAvatarStack(props: {
  members: Array<Pick<BotProfile, "bot_id" | "name"> & { avatar?: string | null }>;
  size?: number;
}) {
  const box = () => props.size ?? 36;
  const list = () => props.members;
  const count = () => list().length;
  const first = () => list()[0] ?? { bot_id: "pig-architect", name: "Architect" };
  const second = () => list()[1] ?? first();
  const third = () => list()[2] ?? second();
  const extraCount = () => Math.max(0, count() - 3);
  const frontPx = () => Math.round(box() * 0.66);
  const backPx = () => Math.round(box() * 0.6);
  const triFront = () => Math.round(box() * 0.6);
  const triBack = () => Math.round(box() * 0.52);

  return (
    <View style={{ width: box(), height: box() }} class="relative shrink-0">
      <If when={count() <= 1}>
        <BotAvatar bot={first()} sizePx={box()} />
      </If>

      <If when={count() === 2}>
        <View
          style={{
            position: "absolute",
            top: 0,
            right: 0,
            borderRadius: 999,
            borderWidth: 1.5,
            borderColor: token("sidebar"),
            overflow: "hidden",
          }}
        >
          <BotAvatar bot={second()} sizePx={backPx()} radius={999} />
        </View>
        <View
          style={{
            position: "absolute",
            bottom: 0,
            left: 0,
            borderRadius: 999,
            borderWidth: 1.5,
            borderColor: token("sidebar"),
            overflow: "hidden",
          }}
        >
          <BotAvatar bot={first()} sizePx={frontPx()} radius={999} />
        </View>
      </If>

      <If when={count() >= 3}>
        <View
          style={{
            position: "absolute",
            top: 0,
            right: 1,
            borderRadius: 999,
            borderWidth: 1.5,
            borderColor: token("sidebar"),
            overflow: "hidden",
          }}
        >
          <BotAvatar bot={second()} sizePx={triBack()} radius={999} />
        </View>
        <View
          style={{
            position: "absolute",
            bottom: 0,
            right: 0,
            borderRadius: 999,
            borderWidth: 1.5,
            borderColor: token("sidebar"),
            overflow: "hidden",
          }}
        >
          <BotAvatar bot={third()} sizePx={triBack()} radius={999} />
        </View>
        <View
          style={{
            position: "absolute",
            top: Math.round((box() - triFront()) / 2),
            left: 0,
            borderRadius: 999,
            borderWidth: 1.5,
            borderColor: token("sidebar"),
            overflow: "hidden",
          }}
        >
          <BotAvatar bot={first()} sizePx={triFront()} radius={999} />
        </View>
        <If when={extraCount() > 0}>
          <View
            style={{
              position: "absolute",
              bottom: -1,
              right: -1,
              minWidth: 14,
              height: 14,
              borderRadius: 999,
              borderWidth: 1.5,
              borderColor: token("sidebar"),
              backgroundColor: token("muted"),
              paddingLeft: 2,
              paddingRight: 2,
            }}
            class="items-center justify-center"
          >
            <Text style={{ fontSize: 8, lineHeight: 10 }} class="font-semibold text-foreground">
              {`+${extraCount()}`}
            </Text>
          </View>
        </If>
      </If>
    </View>
  );
}

export function BotAvatarPicker(props: {
  value: string | null | undefined;
  botId: string;
  onChange: (avatar: string) => void;
  compact?: boolean;
}) {
  const parsed = () => parseBotAvatar(props.value, props.botId);
  const currentPreset = () => {
    const p = parsed();
    return p.kind === "preset" ? p : defaultPresetForBot(props.botId);
  };
  const charIndex = () => {
    const idx = AVATAR_CHARACTERS.findIndex((c) => c.id === currentPreset().characterId);
    return idx >= 0 ? idx : 0;
  };
  const currentChar = () => AVATAR_CHARACTERS[charIndex()] ?? AVATAR_CHARACTERS[0]!;
  const prevChar = () =>
    AVATAR_CHARACTERS[(charIndex() - 1 + AVATAR_CHARACTERS.length) % AVATAR_CHARACTERS.length]!;
  const nextChar = () =>
    AVATAR_CHARACTERS[(charIndex() + 1) % AVATAR_CHARACTERS.length]!;
  const currentColorId = () => currentPreset().colorId;

  const stepChar = (delta: number) => {
    const next = AVATAR_CHARACTERS[(charIndex() + delta + AVATAR_CHARACTERS.length) % AVATAR_CHARACTERS.length]!;
    props.onChange(encodePresetAvatar(next.id, currentColorId()));
  };

  const selectColor = (colorId: string) => {
    props.onChange(encodePresetAvatar(currentChar().id, colorId));
  };

  const randomize = () => {
    const c = AVATAR_CHARACTERS[Math.floor(Math.random() * AVATAR_CHARACTERS.length)]!;
    const s = AVATAR_COLORS[Math.floor(Math.random() * AVATAR_COLORS.length)]!;
    props.onChange(encodePresetAvatar(c.id, s.id));
  };

  const mainSize = () => (props.compact ? 84 : 104);
  const sideSize = () => (props.compact ? 44 : 52);

  return (
    <View testID="bot-avatar-picker" class="items-center gap-3">
      <View class="flex-row items-center justify-center gap-3">
        <Button
          testID="bot-avatar-prev"
          accessibilityLabel={t("bot.avatar.prev")}
          class="h-7 w-7 items-center justify-center rounded-full border border-border bg-background hover:bg-accent"
          onPress={() => stepChar(-1)}
        >
          <Icon name="chevron-left" size={14} color={token("foreground")} />
        </Button>
        <Button style={{ opacity: 0.48 }} onPress={() => stepChar(-1)}>
          <PresetVectorAvatar
            characterId={prevChar().id}
            colorId={currentColorId()}
            size={sideSize()}
          />
        </Button>
        <View class="rounded-3xl border border-border/80 bg-background p-1">
          <PresetVectorAvatar
            characterId={currentChar().id}
            colorId={currentColorId()}
            size={mainSize()}
          />
        </View>
        <Button style={{ opacity: 0.48 }} onPress={() => stepChar(1)}>
          <PresetVectorAvatar
            characterId={nextChar().id}
            colorId={currentColorId()}
            size={sideSize()}
          />
        </Button>
        <Button
          testID="bot-avatar-next"
          accessibilityLabel={t("bot.avatar.next")}
          class="h-7 w-7 items-center justify-center rounded-full border border-border bg-background hover:bg-accent"
          onPress={() => stepChar(1)}
        >
          <Icon name="chevron-right" size={14} color={token("foreground")} />
        </Button>
      </View>

      <View class="flex-row items-center gap-2">
        <Text class="text-xs font-medium text-foreground">{t(currentChar().labelKey)}</Text>
        <Button
          testID="bot-avatar-shuffle"
          accessibilityLabel={t("bot.avatar.random")}
          class="flex-row items-center gap-1 rounded-full border border-border/70 px-2 py-0.5 hover:bg-accent"
          onPress={randomize}
        >
          <Icon name="shuffle" size={11} color={token("muted-foreground")} />
          <Text class="text-[11px] text-muted-foreground">{t("bot.avatar.random")}</Text>
        </Button>
      </View>

      <View class="flex-row flex-wrap items-center justify-center gap-1.5">
        <Each of={AVATAR_COLORS} key={(swatch) => swatch.id}>
          {(swatch) => {
            const active = () => currentColorId() === swatch().id;
            return (
              <Button
                testID={`bot-avatar-color-${swatch().id}`}
                accessibilityLabel={t(swatch().labelKey)}
                onPress={() => selectColor(swatch().id)}
                class="items-center justify-center rounded-full"
                style={{
                  width: 26,
                  height: 26,
                  padding: 2,
                  borderWidth: active() ? 2 : 1,
                  borderColor: active() ? token("foreground") : token("border"),
                }}
              >
                <View
                  style={{
                    width: 18,
                    height: 18,
                    borderRadius: 9,
                    backgroundColor: swatch().bg,
                  }}
                />
              </Button>
            );
          }}
        </Each>
      </View>
    </View>
  );
}

export function BotAvatarPickerDialog(props: {
  open: boolean;
  value: string | null | undefined;
  botId: string;
  onChange: (avatar: string) => void;
  onClose: () => void;
}) {
  return (
    <If when={props.open}>
      <Dialog
        open
        animation="fade"
        backdropClass="bg-popover/80"
        backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
        onOpenChange={({ open }) => { if (!open) props.onClose(); }}
        testID="bot-avatar-dialog"
        class="mx-auto mt-[110px] w-[420px] max-w-[92%] overflow-hidden rounded-2xl border border-border bg-popover/95 p-5 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="gap-4">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm font-semibold text-foreground">{t("bot.avatar.picker_title")}</Text>
            <Button
              testID="bot-avatar-dialog-close"
              accessibilityLabel={t("common.close")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
              onPress={props.onClose}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>
          <BotAvatarPicker
            value={props.value}
            botId={props.botId}
            onChange={props.onChange}
          />
          <View class="flex-row justify-end">
            <Button
              testID="bot-avatar-dialog-done"
              class="rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90"
              onPress={props.onClose}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("bot.avatar.done")}</Text>
            </Button>
          </View>
        </View>
      </Dialog>
    </If>
  );
}
