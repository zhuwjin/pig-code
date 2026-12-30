import type { JSX } from "nsh";

/**
 * Host UI Extension API version declared in `apps/desktop/nsh.json` and
 * `apps/mobile/nsh.json` under `"extensions": { "api": "1.1" }`.
 */
export const PIG_UI_EXTENSION_API_VERSION = "1.1" as const;

export type PigUiExtensionHost = "desktop" | "mobile";
export type Disposer = () => void;
export type LocalizedLabel = string | Record<string, string>;

export function resolveLocalizedLabel(label: LocalizedLabel, locale: string): string {
  if (typeof label === "string") return label;
  return (
    label[locale]
    ?? label[locale.split("-")[0] ?? ""]
    ?? label.en
    ?? label["zh-CN"]
    ?? Object.values(label)[0]
    ?? ""
  );
}

export interface UiExtensionSessionSnapshot {
  readonly id: string;
  readonly title: string;
  readonly cwd: string;
  readonly running: boolean;
  readonly remoteDeviceId: string | null;
}

export interface UiExtensionInstalledPlugin {
  readonly id: string;
  readonly name: string;
  readonly version: string;
  readonly enabled: boolean;
}

export interface UiExtensionActiveProvider {
  readonly id: string;
  readonly name: string;
  readonly baseUrl: string;
  readonly billingMode: "api" | "plan" | "free";
  readonly planName?: string | null;
  readonly modelId: string | null;
}

export interface UiTurnUsageStats {
  readonly input: number;
  readonly cache_read: number;
  readonly output: number;
  readonly duration_ms: number;
  readonly api_ms: number;
  readonly ttft_ms: number;
  readonly ttft_steps: number;
  readonly api_steps: number;
  readonly tool_ms: number;
  readonly user_wait_ms?: number;
  readonly tool_exec_ms?: number;
  readonly tool_wall_ms?: number;
  readonly compact_ms?: number;
  readonly hook_ms?: number;
  readonly review_ms?: number;
  readonly overhead_ms?: number;
  readonly ended_at_ms: number;
}

export interface UiTurnFooterSnapshot {
  readonly id: string;
  readonly status: "running" | "done" | "stopped" | "aborted" | "error";
  readonly durationMs?: number;
  readonly stats?: UiTurnUsageStats | null;
}

export interface UiSessionTotals {
  readonly turns: number;
  readonly steps: number;
  readonly output: number;
  readonly decodeMs: number;
  readonly apiMs: number;
  readonly toolMs: number;
  readonly toolExecMs: number;
  readonly toolWallMs: number;
  readonly userWaitMs: number;
  readonly compactMs: number;
  readonly hookMs: number;
  readonly reviewMs: number;
  readonly overheadMs: number;
  readonly ttftMs: number;
  readonly ttftSteps: number;
}

export interface UiContextUsage {
  readonly used: number;
  readonly total: number;
  readonly input: number;
  readonly cacheRead: number;
  readonly output?: number;
  readonly steps?: number;
  readonly decodeMs?: number;
  readonly recentOutput?: number;
  readonly recentDecodeMs?: number;
  readonly recentTtftMs?: number;
}

export interface UiContextBreakdown {
  readonly system: number;
  readonly tools: number;
  readonly messages: number;
}

export interface UiSessionStatsSnapshot {
  readonly totals: UiSessionTotals;
  readonly usage: UiContextUsage | null;
  readonly breakdown: UiContextBreakdown | null;
}

export interface UiSlotRenderContext {
  readonly api: PigUiApi;
  readonly extensionId: string;
}

export interface UiBackgroundRenderContext extends UiSlotRenderContext {
  readonly themeMode: "light" | "dark";
  readonly reducedMotion: boolean;
}

export interface UiHeroRenderContext extends UiSlotRenderContext {
  readonly compact: boolean;
  readonly themeMode: "light" | "dark";
}

export interface UiToolRenderItem {
  readonly id: string;
  readonly tool: string;
  readonly summary: string;
  readonly detail: string;
  readonly output: string;
  readonly status: "input" | "running" | "done" | "error" | "stopped";
  readonly approvalPending: boolean;
  readonly liveNote?: string | null;
}

export interface UiToolRenderProps extends UiSlotRenderContext {
  readonly item: () => UiToolRenderItem;
}

/** Additive slot: custom tab inside the desktop right-hand panel. */
export interface UiRightPanelTabContribution {
  readonly id: string;
  readonly title: LocalizedLabel;
  /** Optional Lucide icon name (defaults to `blocks`). */
  readonly icon?: string;
  readonly order?: number;
  readonly render: (ctx: UiSlotRenderContext) => JSX.Element;
}

/** Additive slot: custom native renderer for one or more Agent tool cards. */
export interface UiToolRendererContribution {
  readonly id: string;
  /** Exact tool name(s) or `"*"` wildcard. */
  readonly tools: string | readonly string[];
  /** Higher priority wins when multiple renderers match (default `0`). */
  readonly priority?: number;
  /** Return `null` to fall back to the built-in tool card. */
  readonly render: (props: UiToolRenderProps) => JSX.Element | null;
}

/** Additive slot: compact widget rendered in the desktop sidebar. */
export interface UiSidebarSectionContribution {
  readonly id: string;
  readonly title: LocalizedLabel;
  readonly order?: number;
  readonly render: (ctx: UiSlotRenderContext) => JSX.Element;
}

/** Additive slot: compact indicator rendered in the desktop session status bar. */
export interface UiStatusWidgetContribution {
  readonly id: string;
  readonly order?: number;
  readonly render: (ctx: UiSlotRenderContext) => JSX.Element | null;
}

export interface UiTurnFooterRenderContext extends UiSlotRenderContext {
  readonly turn: () => UiTurnFooterSnapshot;
}

/** Additive slot: compact widget rendered in each completed turn's footer action row. */
export interface UiTurnFooterWidgetContribution {
  readonly id: string;
  readonly order?: number;
  readonly render: (ctx: UiTurnFooterRenderContext) => JSX.Element | null;
}

/** Additive slot: custom configuration block inside Settings. */
export interface UiSettingsSectionContribution {
  readonly id: string;
  readonly target: "appearance" | "plugins";
  readonly title: LocalizedLabel;
  readonly description?: LocalizedLabel;
  readonly order?: number;
  readonly render: (ctx: UiSlotRenderContext) => JSX.Element;
}

/** Controlled override slot: dynamic native background (e.g. WGSL `<Shader>` or `<Canvas>`). */
export interface UiBackgroundContribution {
  readonly id: string;
  readonly name: LocalizedLabel;
  readonly description?: LocalizedLabel;
  readonly render: (ctx: UiBackgroundRenderContext) => JSX.Element;
}

/** Controlled override slot: custom empty-workspace hero/wordmark. */
export interface UiHeroContribution {
  readonly id: string;
  readonly name: LocalizedLabel;
  readonly description?: LocalizedLabel;
  readonly render: (ctx: UiHeroRenderContext) => JSX.Element;
}

/** Additive slot: compact widget rendered in the desktop title bar (left of window controls). */
export interface UiTitleBarWidgetContribution {
  readonly id: string;
  readonly order?: number;
  readonly render: (ctx: UiSlotRenderContext) => JSX.Element | null;
}

export type UiSkinTokenValue = string | number;

export interface UiSkinCssVars {
  readonly theme?: Record<string, UiSkinTokenValue>;
  readonly light?: Record<string, UiSkinTokenValue>;
  readonly dark?: Record<string, UiSkinTokenValue>;
}

export interface UiSkinPart {
  readonly class?: string;
  readonly style?: Record<string, any>;
}

export type UiSkinSurfaceTarget =
  | "sidebar"
  | "title-bar"
  | "chat.assistant"
  | "chat.user"
  | "composer"
  | "composer.suggestion";

export interface UiSkinRenderContext extends UiSlotRenderContext {
  readonly themeMode: "light" | "dark";
  readonly reducedMotion: boolean;
}

export interface UiSurfaceDecoratorContext extends UiSkinRenderContext {
  readonly target: UiSkinSurfaceTarget;
  readonly focused?: boolean;
  readonly streaming?: boolean;
  readonly active?: boolean;
}

export interface UiSurfaceDecorator {
  /** Rendered behind surface content (e.g. frosted/refraction glass layer). Host enforces pointer-events-none. */
  readonly behind?: (ctx: UiSurfaceDecoratorContext) => JSX.Element | null;
  /** Rendered above surface edges with overflow allowed (e.g. corner decals). Host enforces pointer-events-none. */
  readonly above?: (ctx: UiSurfaceDecoratorContext) => JSX.Element | null;
}

export interface UiSkinSendButtonProps extends UiSkinRenderContext {
  readonly disabled: boolean;
  readonly running: boolean;
  readonly onPress: () => void;
}

export interface UiSkinChromeOverrides {
  /** Replaces the sidebar brand mark icon inside a bounded host slot. */
  readonly brandIcon?: (ctx: UiSkinRenderContext) => JSX.Element | null;
  /** Replaces the composer send button visual while keeping host press/disabled behavior. */
  readonly sendButton?: (props: UiSkinSendButtonProps) => JSX.Element | null;
  /** Renders a skin-owned compact widget in the title bar (e.g. ambient mode toggle). */
  readonly titleBarWidget?: (ctx: UiSkinRenderContext) => JSX.Element | null;
}

/**
 * Full-window visual skin packaged inside a pure-UI extension (`.nshpkg`).
 * Appears alongside built-in themes in Appearance and activates/deactivates atomically.
 */
export interface UiSkinContribution {
  readonly id: string;
  readonly name: LocalizedLabel;
  readonly description?: LocalizedLabel;
  readonly mode?: "light" | "dark";
  readonly cssVars?: UiSkinCssVars;
  readonly parts?: Record<string, UiSkinPart>;
  /** Optional 2-4 hex colors shown in the Appearance theme card preview. */
  readonly previewColors?: readonly string[];
  /** Z1 full-window bottom background layer (`<Image>`, `<Canvas>`, `<Shader>`). */
  readonly background?: (ctx: UiSkinRenderContext) => JSX.Element | null;
  /** Z3 full-window top foreground decorative overlay (host enforces pointer-events-none). */
  readonly windowOverlay?: (ctx: UiSkinRenderContext) => JSX.Element | null;
  /** Surface-attached decorative overlays (host enforces pointer-events-none). */
  readonly decorators?: Partial<Record<UiSkinSurfaceTarget, UiSurfaceDecorator>>;
  /** Scoped visual replacements for non-security chrome elements. */
  readonly chrome?: UiSkinChromeOverrides;
}

/**
 * Minimal, versioned Host API passed to an NSH UI extension's default export
 * (`export default function activate(api: PigUiApi)`).
 *
 * Security-critical UI (dangerous command approvals, LAN/Relay pairing
 * confirmation dialogs, and workspace trust prompts) is intentionally NOT
 * exposed and cannot be overridden by UI extensions.
 */
export interface PigUiApi {
  readonly apiVersion: typeof PIG_UI_EXTENSION_API_VERSION;
  readonly host: PigUiExtensionHost;
  /** Read-only reactive accessors into safe host state. */
  readonly locale: () => string;
  readonly themeMode: () => "light" | "dark";
  readonly activeThemeId: () => string;
  readonly currentSession: () => UiExtensionSessionSnapshot | null;
  readonly activeWorkspace: () => string | null;
  readonly installedPlugins: () => readonly UiExtensionInstalledPlugin[];
  readonly activeProvider?: () => UiExtensionActiveProvider | null;
  readonly sessionStats: () => UiSessionStatsSnapshot;

  // Additive UI slots
  registerRightPanelTab(tab: UiRightPanelTabContribution): Disposer;
  registerToolRenderer(renderer: UiToolRendererContribution): Disposer;
  registerSidebarSection(section: UiSidebarSectionContribution): Disposer;
  registerStatusWidget(widget: UiStatusWidgetContribution): Disposer;
  registerTurnFooterWidget(widget: UiTurnFooterWidgetContribution): Disposer;
  registerSettingsSection(section: UiSettingsSectionContribution): Disposer;
  registerTitleBarWidget(widget: UiTitleBarWidgetContribution): Disposer;

  // Controlled UI override slots
  registerBackground(background: UiBackgroundContribution): Disposer;
  registerHero(hero: UiHeroContribution): Disposer;
  registerSkin(skin: UiSkinContribution): Disposer;

  // Actions & backend bridge
  invokeBackend<T = unknown>(pluginId: string, method: string, params?: unknown): Promise<T>;
  openRightPanelTab(tabId: string): void;
  setDraft(text: string): void;
  /** Sends a user message into the active session (e.g. from an interactive Generative UI action). */
  sendMessage?(text: string): boolean;
  showNotice(message: string, kind?: "info" | "success" | "error"): void;
}

export type PigUiExtensionActivate = (api: PigUiApi) => void | Disposer | Promise<void | Disposer>;

/** Identity helper providing type inference for `export default defineUiExtension(...)`. */
export function defineUiExtension(activate: PigUiExtensionActivate): PigUiExtensionActivate {
  return activate;
}
