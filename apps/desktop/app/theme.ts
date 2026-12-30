import { Storage, colorScheme, setColorScheme, setFontScale, signal } from "nsh";
import { Fonts } from "nsh-fonts";
import {
  isBorderBeamPreference,
  isOrbPreference,
  type BorderBeamPreference,
  type OrbPreference,
  type TurnFoldMode,
} from "./conversation";
import {
  BUILTIN_THEMES,
  DEFAULT_THEME_ID,
  PLUGIN_THEME_SLOTS,
  PluginThemeDefinition,
  ThemeBackground,
  ThemeDefinition,
  ThemeMode,
  serializedTheme,
} from "./themes";

const DISPLAY_PREFS_KEY = "pigcode.desktop.display.v1";

export const FONT_SCALE_PRESETS = [0.9, 1, 1.1, 1.2] as const;

interface DisplayPrefs {
  windowGlass?: boolean;
  fontScale?: number;
  turnFoldMode?: TurnFoldMode;
  orbStyle?: OrbPreference;
  borderBeam?: BorderBeamPreference;
  uiFont?: string | null;
  monoFont?: string | null;
}

export class ThemeStore {
  readonly catalog = signal<ThemeDefinition[]>([...BUILTIN_THEMES]);
  readonly activeId = signal(DEFAULT_THEME_ID);
  readonly mode = signal<ThemeMode>("system");
  readonly fonts = signal<{ ui?: string | null; mono?: string | null }>({});
  readonly fontFamilies = signal<string[]>([]);
  readonly windowGlass = signal<boolean>(true);
  readonly fontScalePref = signal<number>(1);
  readonly turnFoldMode = signal<TurnFoldMode>("compact");
  readonly orbStyle = signal<OrbPreference>("auto");
  readonly borderBeam = signal<BorderBeamPreference>("off");
  private hydrated = false;
  private userModified = false;
  private displayPrefsHydrated = false;
  private systemFontsLoaded = false;

  active(): ThemeDefinition {
    return (
      this.selectableThemes().find((theme) => theme.id === this.activeId()) ??
      this.selectableThemes()[0] ??
      BUILTIN_THEMES[0]
    );
  }

  resolvedMode(): "light" | "dark" {
    const fixed = this.active().mode;
    if (fixed === "light" || fixed === "dark") return fixed;
    const pref = this.mode();
    if (pref === "light" || pref === "dark") return pref;
    return colorScheme() === "dark" ? "dark" : "light";
  }

  foregroundColor(): string {
    const mode = this.resolvedMode();
    for (let i = this.activeLayers().length - 1; i >= 0; i -= 1) {
      const value = this.activeLayers()[i].cssVars?.[mode]?.foreground;
      if (typeof value === "string" && value.trim()) return value;
    }
    return mode === "dark" ? "#d4d4d4" : "#262626";
  }

  selectableThemes(): ThemeDefinition[] {
    return this.catalog().filter((theme) => theme.kind !== "style");
  }

  activeStylePacks(): ThemeDefinition[] {
    const activeId = this.active().id;
    return this.catalog().filter(
      (theme) =>
        theme.kind === "style" &&
        (theme.targetThemes?.includes("*") || theme.targetThemes?.includes(activeId)),
    );
  }

  serialized(): string {
    return serializedTheme(this.active(), this.activeStylePacks(), this.fonts());
  }

  classes(slot: string, base = ""): string {
    this.assertSlot(slot);
    return [
      base,
      ...this.activeLayers().map((theme) => theme.parts?.[slot]?.class ?? ""),
    ]
      .filter(Boolean)
      .join(" ");
  }

  styles(slot: string, base: Record<string, any> = {}): Record<string, any> {
    this.assertSlot(slot);
    return Object.assign(
      base,
      ...this.activeLayers().map((theme) => theme.parts?.[slot]?.style ?? {}),
    );
  }

  background(): ThemeBackground | null {
    let background: ThemeBackground | null = null;
    for (const theme of this.activeLayers()) {
      if (theme.background !== undefined) background = theme.background;
    }
    return background;
  }

  hydrate(themeId: string | null | undefined, mode: ThemeMode | null | undefined): void {
    if (this.hydrated || this.userModified) {
      this.hydrated = true;
      return;
    }
    this.hydrated = true;
    if (themeId) this.activeId.set(themeId);
    const activeMode = this.active().mode;
    this.setMode(activeMode ?? (mode === "light" || mode === "dark" ? mode : "system"));
  }

  loadSystemFonts(): void {
    if (this.systemFontsLoaded) return;
    this.systemFontsLoaded = true;
    try {
      this.fontFamilies.set(Fonts.available() ? Fonts.families() : []);
    } catch {
      this.fontFamilies.set([]);
    }
  }

  setFonts(ui: string | null | undefined, mono: string | null | undefined): void {
    const fonts = { ui: ui?.trim() || null, mono: mono?.trim() || null };
    const current = this.fonts();
    if (current.ui !== fonts.ui || current.mono !== fonts.mono) {
      this.fonts.set(fonts);
    }
    this.persistDisplayPrefs();
  }

  select(themeId: string): void {
    const theme = this.selectableThemes().find((item) => item.id === themeId);
    if (!theme) return;
    this.userModified = true;
    this.activeId.set(themeId);
    if (theme.mode) this.setMode(theme.mode);
  }

  setMode(mode: ThemeMode): void {
    this.userModified = true;
    this.mode.set(mode);
    setColorScheme(mode);
  }

  async hydrateDisplayPrefs(): Promise<void> {
    this.loadSystemFonts();
    if (this.displayPrefsHydrated) return;
    this.displayPrefsHydrated = true;
    try {
      const raw = await Storage.getItem(DISPLAY_PREFS_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw) as DisplayPrefs;
      if (typeof parsed.windowGlass === "boolean") {
        this.windowGlass.set(parsed.windowGlass);
      }
      if (parsed.turnFoldMode === "compact" || parsed.turnFoldMode === "timeline") {
        this.turnFoldMode.set(parsed.turnFoldMode);
      }
      if (isOrbPreference(parsed.orbStyle)) {
        this.orbStyle.set(parsed.orbStyle);
      }
      if (isBorderBeamPreference(parsed.borderBeam)) {
        this.borderBeam.set(parsed.borderBeam);
      }
      if (parsed.uiFont !== undefined || parsed.monoFont !== undefined) {
        this.fonts.set({
          ui: typeof parsed.uiFont === "string" ? parsed.uiFont.trim() || null : null,
          mono: typeof parsed.monoFont === "string" ? parsed.monoFont.trim() || null : null,
        });
      }
      if (typeof parsed.fontScale === "number" && Number.isFinite(parsed.fontScale) && parsed.fontScale >= 0.8 && parsed.fontScale <= 1.4) {
        const rounded = Math.round(parsed.fontScale * 100) / 100;
        this.fontScalePref.set(rounded);
        try {
          setFontScale(rounded === 1 ? "system" : rounded);
        } catch {
          // Ignore on hosts without custom font scale support.
        }
      }
    } catch {
      // Ignore storage read errors in restricted/headless hosts.
    }
  }

  setWindowGlass(enabled: boolean): void {
    this.windowGlass.set(enabled);
    this.persistDisplayPrefs();
  }

  setTurnFoldMode(mode: TurnFoldMode): void {
    this.turnFoldMode.set(mode);
    this.persistDisplayPrefs();
  }

  setOrbStyle(style: OrbPreference): void {
    this.orbStyle.set(style);
    this.persistDisplayPrefs();
  }

  setBorderBeam(beam: BorderBeamPreference): void {
    this.borderBeam.set(beam);
    this.persistDisplayPrefs();
  }

  setFontScalePref(scale: number): void {
    const clamped = Math.max(0.85, Math.min(1.3, Math.round(scale * 100) / 100));
    this.fontScalePref.set(clamped);
    try {
      setFontScale(clamped === 1 ? "system" : clamped);
    } catch {
      // Ignore on hosts without custom font scale support.
    }
    this.persistDisplayPrefs();
  }

  stepFontScale(delta: -1 | 1): void {
    const current = this.fontScalePref();
    if (delta > 0) {
      const next = FONT_SCALE_PRESETS.find((v) => v > current + 0.001) ?? FONT_SCALE_PRESETS[FONT_SCALE_PRESETS.length - 1];
      this.setFontScalePref(next);
    } else {
      const reversed = [...FONT_SCALE_PRESETS].reverse();
      const next = reversed.find((v) => v < current - 0.001) ?? FONT_SCALE_PRESETS[0];
      this.setFontScalePref(next);
    }
  }

  private persistDisplayPrefs(): void {
    const fonts = this.fonts();
    const payload: DisplayPrefs = {
      windowGlass: this.windowGlass(),
      fontScale: this.fontScalePref(),
      turnFoldMode: this.turnFoldMode(),
      orbStyle: this.orbStyle(),
      borderBeam: this.borderBeam(),
      uiFont: fonts.ui ?? null,
      monoFont: fonts.mono ?? null,
    };
    void Storage.setItem(DISPLAY_PREFS_KEY, JSON.stringify(payload)).catch(() => {});
  }

  register(definitions: PluginThemeDefinition[]): void {
    this.assertDefinitions(definitions);
    this.catalog.update((current) => {
      const themes = new Map(current.map((theme) => [theme.id, theme]));
      for (const definition of definitions) {
        themes.set(definition.id, { ...definition, source: "plugin" });
      }
      return [...themes.values()];
    });
  }

  syncPlugins(definitions: PluginThemeDefinition[]): void {
    this.assertDefinitions(definitions);
    this.catalog.update((current) => [
      ...current.filter((theme) => theme.source !== "plugin"),
      ...definitions.map((definition) => ({ ...definition, source: "plugin" as const })),
    ]);
  }

  syncSkins(definitions: ThemeDefinition[]): void {
    const sanitized: ThemeDefinition[] = [];
    for (const definition of definitions) {
      if (!definition.id.trim() || !definition.name.trim()) continue;
      if (BUILTIN_THEMES.some((theme) => theme.id === definition.id)) continue;
      const validParts: Record<string, { class?: string; style?: Record<string, any> }> = {};
      for (const [slot, part] of Object.entries(definition.parts ?? {})) {
        if (PLUGIN_THEME_SLOTS.has(slot)) {
          validParts[slot] = part;
        }
      }
      sanitized.push({
        ...definition,
        source: "skin",
        parts: Object.keys(validParts).length > 0 ? validParts : undefined,
      });
    }
    this.catalog.update((current) => [
      ...current.filter((theme) => theme.source !== "skin"),
      ...sanitized,
    ]);
    const activeSkin = sanitized.find((theme) => theme.id === this.activeId());
    if (activeSkin?.mode && this.mode() !== activeSkin.mode) {
      this.mode.set(activeSkin.mode);
      setColorScheme(activeSkin.mode);
    }
  }

  private activeLayers(): ThemeDefinition[] {
    return [this.active(), ...this.activeStylePacks()];
  }

  private assertSlot(slot: string): void {
    if (!PLUGIN_THEME_SLOTS.has(slot)) throw new Error(`Unknown theme slot: ${slot}`);
  }

  private assertDefinitions(definitions: PluginThemeDefinition[]): void {
    for (const definition of definitions) {
      if (!definition.id.trim() || !definition.name.trim()) {
        throw new Error("Theme id and name must not be empty");
      }
      if (BUILTIN_THEMES.some((theme) => theme.id === definition.id)) {
        throw new Error(`Plugin theme id conflicts with a built-in theme: ${definition.id}`);
      }
      if (definition.kind === "style" && !definition.targetThemes?.length) {
        throw new Error(`Style pack ${definition.id} must declare targetThemes`);
      }
      if (definition.kind !== "style" && definition.targetThemes?.length) {
        throw new Error(`Selectable theme ${definition.id} cannot declare targetThemes`);
      }
      for (const slot of Object.keys(definition.parts ?? {})) this.assertSlot(slot);
      const background = definition.background;
      if (background?.opacity !== undefined && (background.opacity < 0 || background.opacity > 1)) {
        throw new Error(`Theme ${definition.id} background opacity must be between 0 and 1`);
      }
      if (background?.blur !== undefined && (background.blur < 0 || background.blur > 64)) {
        throw new Error(`Theme ${definition.id} background blur must be between 0 and 64`);
      }
    }
  }
}
