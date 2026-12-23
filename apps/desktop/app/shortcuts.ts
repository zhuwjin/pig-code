import { Storage, platform, signal, type KeyEvent } from "nsh";
import type { MessageKey } from "./i18n";

const STORAGE_KEY = "pig.shortcuts.v1";

export type ShortcutActionId =
  | "command_palette"
  | "quick_open"
  | "new_session"
  | "toggle_sidebar"
  | "toggle_right_panel"
  | "toggle_terminal"
  | "open_settings"
  | "thread_search"
  | "shortcut_cheatsheet"
  | "zoom_in"
  | "zoom_out"
  | "zoom_reset";

export type ShortcutGroupId = "navigation" | "session" | "view";

export interface ShortcutActionDef {
  readonly id: ShortcutActionId;
  readonly group: ShortcutGroupId;
  readonly labelKey: MessageKey;
  readonly defaultCombo: string;
}

export const SHORTCUT_ACTIONS: readonly ShortcutActionDef[] = [
  {
    id: "command_palette",
    group: "session",
    labelKey: "shortcuts.action.command_palette",
    defaultCombo: "mod+k",
  },
  {
    id: "quick_open",
    group: "session",
    labelKey: "shortcuts.action.quick_open",
    defaultCombo: "mod+p",
  },
  {
    id: "new_session",
    group: "session",
    labelKey: "shortcuts.action.new_session",
    defaultCombo: "mod+n",
  },
  {
    id: "thread_search",
    group: "session",
    labelKey: "shortcuts.action.thread_search",
    defaultCombo: "mod+f",
  },
  {
    id: "toggle_sidebar",
    group: "navigation",
    labelKey: "shortcuts.action.toggle_sidebar",
    defaultCombo: "mod+b",
  },
  {
    id: "toggle_right_panel",
    group: "navigation",
    labelKey: "shortcuts.action.toggle_right_panel",
    defaultCombo: "mod+j",
  },
  {
    id: "toggle_terminal",
    group: "navigation",
    labelKey: "shortcuts.action.toggle_terminal",
    defaultCombo: "ctrl+`",
  },
  {
    id: "open_settings",
    group: "navigation",
    labelKey: "shortcuts.action.open_settings",
    defaultCombo: "mod+,",
  },
  {
    id: "shortcut_cheatsheet",
    group: "navigation",
    labelKey: "shortcuts.action.shortcut_cheatsheet",
    defaultCombo: "mod+/",
  },
  {
    id: "zoom_in",
    group: "view",
    labelKey: "shortcuts.action.zoom_in",
    defaultCombo: "mod+=",
  },
  {
    id: "zoom_out",
    group: "view",
    labelKey: "shortcuts.action.zoom_out",
    defaultCombo: "mod+-",
  },
  {
    id: "zoom_reset",
    group: "view",
    labelKey: "shortcuts.action.zoom_reset",
    defaultCombo: "mod+0",
  },
];

const DEFAULT_MAP: Record<ShortcutActionId, string> = Object.fromEntries(
  SHORTCUT_ACTIONS.map((def) => [def.id, def.defaultCombo]),
) as Record<ShortcutActionId, string>;

const MODIFIER_ONLY_KEYS = new Set([
  "Shift",
  "Control",
  "Alt",
  "Meta",
  "Super",
  "AltGraph",
  "CapsLock",
  "NumLock",
  "ScrollLock",
  "Unidentified",
  "",
]);

/** Canonicalize a key combo string for comparison & NSH `keymap.bind`. */
export function normalizeCombo(raw: string): string {
  const parts = raw
    .trim()
    .toLowerCase()
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean);
  if (parts.length === 0) return "";
  const mods: string[] = [];
  let key = "";
  for (const part of parts) {
    if (part === "mod" || part === "cmd" || part === "meta" || part === "ctrl" || part === "alt" || part === "shift") {
      if (!mods.includes(part)) mods.push(part);
    } else {
      key = part;
    }
  }
  if (!key) return "";
  const order = ["mod", "ctrl", "alt", "shift", "cmd", "meta"];
  mods.sort((a, b) => order.indexOf(a) - order.indexOf(b));
  return [...mods, key].join("+");
}

function normalizeLogicalKey(e: KeyEvent): string | null {
  if (MODIFIER_ONLY_KEYS.has(e.key)) return null;
  if (e.key === " ") return "space";
  if (e.key === "Escape") return "escape";
  if (e.key === "Enter") return "enter";
  if (e.key === "Tab") return "tab";
  if (e.key === "Backspace") return "backspace";
  if (e.key === "Delete") return "delete";
  if (e.key.startsWith("Arrow")) return e.key.slice(5).toLowerCase();
  if (/^F\d{1,2}$/i.test(e.key)) return e.key.toLowerCase();
  if (e.code === "Backquote") return "`";
  if (e.code === "Slash") return "/";
  if (e.code === "Comma") return ",";
  if (e.code === "Period") return ".";
  if (e.code === "Minus") return "-";
  if (e.code === "Equal") return "=";
  if (/^Digit(\d)$/.test(e.code)) return e.code.slice(5);
  if (/^Key([A-Z])$/.test(e.code)) return e.code.slice(3).toLowerCase();
  if (e.key.length === 1) return e.key.toLowerCase();
  return e.key.toLowerCase();
}

/**
 * Converts an NSH `KeyEvent` into a canonical `keymap.bind` combo string, or
 * `null` if the press is modifier-only or lacks a modifier (except F-keys).
 */
export function keyEventToCombo(e: KeyEvent): string | null {
  const key = normalizeLogicalKey(e);
  if (!key || key === "escape") return null;
  const isMac = platform.os === "macos";
  const hasPrimaryMod = isMac ? e.modifiers.platform : e.modifiers.control;
  const hasExplicitCtrl = isMac && e.modifiers.control;
  const hasAlt = e.modifiers.alt;
  const hasShift = e.modifiers.shift;
  const isFunctionKey = /^f\d{1,2}$/.test(key);
  if (!hasPrimaryMod && !hasExplicitCtrl && !hasAlt && !isFunctionKey) {
    return null;
  }
  const parts: string[] = [];
  if (hasPrimaryMod) parts.push("mod");
  if (hasExplicitCtrl) parts.push("ctrl");
  if (hasAlt) parts.push("alt");
  if (hasShift) parts.push("shift");
  parts.push(key);
  return normalizeCombo(parts.join("+"));
}

/** Formats a combo string into platform-appropriate display key tokens (e.g. `["Ctrl", "K"]` or `["⌘", "K"]`). */
export function formatShortcutTokens(combo: string): string[] {
  const isMac = platform.os === "macos";
  const parts = combo
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean);
  return parts.map((part) => {
    const lower = part.toLowerCase();
    if (lower === "mod") return isMac ? "⌘" : "Ctrl";
    if (lower === "ctrl") return isMac ? "⌃" : "Ctrl";
    if (lower === "alt") return isMac ? "⌥" : "Alt";
    if (lower === "shift") return isMac ? "⇧" : "Shift";
    if (lower === "cmd" || lower === "meta") return isMac ? "⌘" : "Win";
    if (lower === "escape") return "Esc";
    if (lower === "space") return "Space";
    if (lower.length === 1) return lower.toUpperCase();
    return part.charAt(0).toUpperCase() + part.slice(1);
  });
}

export class ShortcutStore {
  readonly overrides = signal<Partial<Record<ShortcutActionId, string>>>({});
  readonly recording = signal<ShortcutActionId | null>(null);
  private hydrated = false;

  async hydrate(): Promise<void> {
    if (this.hydrated) return;
    this.hydrated = true;
    try {
      const raw = await Storage.getItem(STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
      const next: Partial<Record<ShortcutActionId, string>> = {};
      for (const def of SHORTCUT_ACTIONS) {
        const value = (parsed as Record<string, unknown>)[def.id];
        if (typeof value === "string") {
          const normalized = normalizeCombo(value);
          if (normalized && normalized !== def.defaultCombo) {
            next[def.id] = normalized;
          }
        }
      }
      this.overrides.set(next);
    } catch {
      // Ignore storage errors in headless tests or restricted hosts.
    }
  }

  private persist(next: Partial<Record<ShortcutActionId, string>>): void {
    try {
      void Storage.setItem(STORAGE_KEY, JSON.stringify(next)).catch(() => {});
    } catch {
      // Ignore storage errors.
    }
  }

  bindingFor(id: ShortcutActionId): string {
    return this.overrides()[id] ?? DEFAULT_MAP[id];
  }

  isCustomized(id: ShortcutActionId): boolean {
    return Boolean(this.overrides()[id] && this.overrides()[id] !== DEFAULT_MAP[id]);
  }

  hasAnyCustom(): boolean {
    return Object.keys(this.overrides()).length > 0;
  }

  findConflict(actionId: ShortcutActionId, rawCombo: string): ShortcutActionDef | null {
    const combo = normalizeCombo(rawCombo);
    if (!combo) return null;
    for (const def of SHORTCUT_ACTIONS) {
      if (def.id === actionId) continue;
      if (normalizeCombo(this.bindingFor(def.id)) === combo) {
        return def;
      }
    }
    return null;
  }

  setBinding(actionId: ShortcutActionId, rawCombo: string): { ok: true } | { ok: false; conflict: ShortcutActionDef } {
    const combo = normalizeCombo(rawCombo);
    if (!combo) return { ok: true };
    const conflict = this.findConflict(actionId, combo);
    if (conflict) {
      return { ok: false, conflict };
    }
    const next = { ...this.overrides() };
    if (combo === DEFAULT_MAP[actionId]) {
      delete next[actionId];
    } else {
      next[actionId] = combo;
    }
    this.overrides.set(next);
    this.persist(next);
    return { ok: true };
  }

  resetBinding(actionId: ShortcutActionId): void {
    const next = { ...this.overrides() };
    delete next[actionId];
    this.overrides.set(next);
    this.persist(next);
  }

  resetAll(): void {
    this.overrides.set({});
    this.persist({});
  }
}

export const appShortcuts = new ShortcutStore();
