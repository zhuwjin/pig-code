import { Storage, platform, signal } from "nsh";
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

/**
 * Expands platform-abstract `mod` into the active platform's concrete modifier
 * (`cmd` on macOS, `ctrl` elsewhere) so conflict detection matches equivalent
 * bindings such as `mod+k` and `ctrl+k` on Windows/Linux or `cmd+k` on macOS.
 */
export function effectiveCombo(raw: string, os: string = platform.os): string {
  const normalized = normalizeCombo(raw);
  if (!normalized) return "";
  const isMac = os === "macos";
  const parts = normalized.split("+");
  const key = parts[parts.length - 1] ?? "";
  const mods = parts.slice(0, -1).map((mod) => {
    if (mod === "mod") return isMac ? "cmd" : "ctrl";
    if (mod === "meta") return "cmd";
    return mod;
  });
  const uniqueMods = Array.from(new Set(mods));
  const order = ["ctrl", "alt", "shift", "cmd"];
  uniqueMods.sort((a, b) => order.indexOf(a) - order.indexOf(b));
  return [...uniqueMods, key].join("+");
}

/**
 * Returns whether a combo is safe to register as a global application shortcut
 * (requires Ctrl/Cmd/Alt/Mod, or a function key F1-F24 so bare letters do not
 * hijack text editing).
 */
export function isValidGlobalShortcut(raw: string): boolean {
  const normalized = normalizeCombo(raw);
  if (!normalized) return false;
  const parts = normalized.split("+");
  const key = parts[parts.length - 1] ?? "";
  if (!key || key === "escape") return false;
  const mods = parts.slice(0, -1);
  if (/^f([1-9]|1\d|2[0-4])$/.test(key)) return true;
  return mods.some((mod) => mod === "mod" || mod === "ctrl" || mod === "cmd" || mod === "meta" || mod === "alt");
}

/**
 * Normalizes a keystroke emitted by NSH `ShortcutInput` into our portable
 * storage representation (mapping the platform's primary modifier to `mod`).
 */
export function canonicalizeRecordedCombo(raw: string, os: string = platform.os): string | null {
  const normalized = normalizeCombo(raw);
  if (!normalized || !isValidGlobalShortcut(normalized)) return null;
  const isMac = os === "macos";
  const parts = normalized.split("+");
  const key = parts[parts.length - 1] ?? "";
  const mods = parts.slice(0, -1).map((mod) => {
    if (isMac && (mod === "cmd" || mod === "meta")) return "mod";
    if (!isMac && mod === "ctrl") return "mod";
    return mod;
  });
  return normalizeCombo([...mods, key].join("+"));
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
    const target = effectiveCombo(rawCombo);
    if (!target) return null;
    for (const def of SHORTCUT_ACTIONS) {
      if (def.id === actionId) continue;
      if (effectiveCombo(this.bindingFor(def.id)) === target) {
        return def;
      }
    }
    return null;
  }

  setBinding(
    actionId: ShortcutActionId,
    rawCombo: string,
  ): { ok: true } | { ok: false; reason: "conflict"; conflict: ShortcutActionDef } | { ok: false; reason: "invalid" } {
    const combo = canonicalizeRecordedCombo(rawCombo);
    if (!combo) {
      return { ok: false, reason: "invalid" };
    }
    const conflict = this.findConflict(actionId, combo);
    if (conflict) {
      return { ok: false, reason: "conflict", conflict };
    }
    const next = { ...this.overrides() };
    if (effectiveCombo(combo) === effectiveCombo(DEFAULT_MAP[actionId])) {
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
