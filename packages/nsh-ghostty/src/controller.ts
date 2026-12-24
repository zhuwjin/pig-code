import { batch, signal, type Signal } from "nsh";
import type {
  CustomThemeConfig,
  GhosttyTerminalRef,
  TerminalContextMenuEvent,
  TerminalControllerOptions,
  TerminalNotification,
  TerminalProgress,
  TerminalRendererMode,
  TerminalSize,
  TerminalThemeName,
} from "./types";

const DEFAULT_FONT_SIZE = 13;
const DEFAULT_MIN_FONT_SIZE = 9;
const DEFAULT_MAX_FONT_SIZE = 28;

/** Computes a balanced line height in points for a given monospace font size. */
function computeLineHeight(fontSize: number): number {
  return Math.max(Math.round(fontSize * 1.385), fontSize + 3);
}

/** Normalizes a custom theme string or object to a JSON string (or `null`). */
export function serializeCustomTheme(
  theme: string | CustomThemeConfig | null | undefined,
): string | null {
  if (theme === null || theme === undefined) return null;
  if (typeof theme === "string") {
    return theme.trim().length > 0 ? theme : null;
  }
  return JSON.stringify(theme);
}

/**
 * Reactive controller and imperative handle for `<GhosttyTerminal>`.
 *
 * Exposes NSH signals for terminal metadata (`title()`, `pwd()`, `size()`,
 * `bellCount()`, `progress()`, `selection()`, `lastNotification()`, search
 * state, `theme()`, `renderer()`, `ligatures()`, `customTheme()`,
 * `postProcessShader()`, `contextMenu()`, and `fontSize()`) and forwards
 * imperative operations directly to the attached native `<GhosttyTerminal>` ref.
 */
export class TerminalController {
  private nativeRef: GhosttyTerminalRef | null = null;
  private pendingWrites: Array<string | Uint8Array> = [];

  private readonly initialFontSize: number;
  private readonly minFontSize: number;
  private readonly maxFontSize: number;

  private readonly _title: Signal<string>;
  private readonly _pwd: Signal<string>;
  private readonly _size: Signal<TerminalSize>;
  private readonly _bellCount: Signal<number>;
  private readonly _progress: Signal<TerminalProgress | null>;
  private readonly _selection: Signal<string>;
  private readonly _lastNotification: Signal<TerminalNotification | null>;
  private readonly _searchOpen: Signal<boolean>;
  private readonly _searchQuery: Signal<string>;
  private readonly _searchMatches: Signal<number>;
  private readonly _theme: Signal<TerminalThemeName>;
  private readonly _renderer: Signal<TerminalRendererMode>;
  private readonly _fontSize: Signal<number>;
  private readonly _ligatures: Signal<boolean>;
  private readonly _customTheme: Signal<string | null>;
  private readonly _postProcessShader: Signal<string | null>;
  private readonly _contextMenu: Signal<TerminalContextMenuEvent | null>;

  constructor(options: TerminalControllerOptions = {}) {
    this.minFontSize = options.minFontSize ?? DEFAULT_MIN_FONT_SIZE;
    this.maxFontSize = options.maxFontSize ?? DEFAULT_MAX_FONT_SIZE;
    this.initialFontSize = this.clampFontSize(options.fontSize ?? DEFAULT_FONT_SIZE);

    this._title = signal("");
    this._pwd = signal("");
    this._size = signal<TerminalSize>({ cols: 80, rows: 24 });
    this._bellCount = signal(0);
    this._progress = signal<TerminalProgress | null>(null);
    this._selection = signal("");
    this._lastNotification = signal<TerminalNotification | null>(null);
    this._searchOpen = signal(false);
    this._searchQuery = signal("");
    this._searchMatches = signal(0);
    this._theme = signal<TerminalThemeName>(options.theme ?? "auto");
    this._renderer = signal<TerminalRendererMode>(options.renderer ?? "auto");
    this._fontSize = signal(this.initialFontSize);
    this._ligatures = signal(options.ligatures ?? true);
    this._customTheme = signal<string | null>(serializeCustomTheme(options.customTheme));
    this._postProcessShader = signal<string | null>(options.postProcessShader ?? null);
    this._contextMenu = signal<TerminalContextMenuEvent | null>(null);
  }

  // ---- Reactive accessors --------------------------------------------------

  /** Current terminal title set via OSC 0 / OSC 2 (reactive). */
  title(): string {
    return this._title();
  }

  /** Current working directory reported via OSC 7 (reactive). */
  pwd(): string {
    return this._pwd();
  }

  /** Current terminal dimensions in cells (reactive). */
  size(): TerminalSize {
    return this._size();
  }

  /** Total number of BEL (`0x07`) events received since creation or reset (reactive). */
  bellCount(): number {
    return this._bellCount();
  }

  /** Active OSC 9;4 progress bar state, or `null` when hidden/removed (reactive). */
  progress(): TerminalProgress | null {
    return this._progress();
  }

  /** Latest selected text, or `""` when nothing is selected (reactive). */
  selection(): string {
    return this._selection();
  }

  /** Most recent OSC 9 / OSC 777 notification, or `null` (reactive). */
  lastNotification(): TerminalNotification | null {
    return this._lastNotification();
  }

  /** Whether the search bar overlay is currently open (reactive). */
  searchOpen(): boolean {
    return this._searchOpen();
  }

  /** Current search query string (reactive). */
  searchQuery(): string {
    return this._searchQuery();
  }

  /** Total match count for the current search query (reactive). */
  searchMatches(): number {
    return this._searchMatches();
  }

  /** Active terminal color theme name (reactive). */
  theme(): TerminalThemeName {
    return this._theme();
  }

  /** Active rendering backend mode (`"auto" | "gpu" | "canvas"`, reactive). */
  renderer(): TerminalRendererMode {
    return this._renderer();
  }

  /** Active font size in points (reactive). */
  fontSize(): number {
    return this._fontSize();
  }

  /** Recommended line height in points derived from `fontSize()` (reactive). */
  lineHeight(): number {
    return computeLineHeight(this._fontSize());
  }

  /** Whether OpenType programming ligatures are enabled (reactive). */
  ligatures(): boolean {
    return this._ligatures();
  }

  /** Active custom runtime theme JSON string, or `null` (reactive). */
  customTheme(): string | null {
    return this._customTheme();
  }

  /** Active custom WGSL post-process shader source, or `null` (reactive). */
  postProcessShader(): string | null {
    return this._postProcessShader();
  }

  /** Active right-click context menu event payload, or `null` when closed (reactive). */
  contextMenu(): TerminalContextMenuEvent | null {
    return this._contextMenu();
  }

  // ---- Internal lifecycle hooks (used by <GhosttyTerminal>) ----------------

  /** @internal Attaches the mounted native ref and flushes any buffered writes. */
  _attach(ref: GhosttyTerminalRef): void {
    this.nativeRef = ref;
    if (this.pendingWrites.length > 0) {
      const queued = this.pendingWrites;
      this.pendingWrites = [];
      for (const chunk of queued) {
        if (typeof chunk === "string") {
          ref.write(chunk);
        } else {
          ref.writeRaw(chunk);
        }
      }
    }
    const existingQuery = this._searchQuery();
    if (this._searchOpen() && existingQuery.length > 0) {
      void this.search(existingQuery);
    }
  }

  /** @internal Detaches the native ref on unmount. */
  _detach(ref: GhosttyTerminalRef | null): void {
    if (ref === null || this.nativeRef === ref) {
      this.nativeRef = null;
    }
  }

  /** @internal Updates reactive dimensions from `onResize`. */
  _onResize(cols: number, rows: number): void {
    const prev = this._size();
    if (prev.cols !== cols || prev.rows !== rows) {
      this._size.set({ cols, rows });
    }
  }

  /** @internal Updates reactive title from `onTitleChange`. */
  _onTitleChange(title: string): void {
    this._title.set(title);
  }

  /** @internal Updates reactive working directory from `onPwdChange`. */
  _onPwdChange(pwd: string): void {
    this._pwd.set(pwd);
  }

  /** @internal Increments bell counter from `onBell`. */
  _onBell(): void {
    this._bellCount.update((n) => n + 1);
  }

  /** @internal Updates reactive progress bar state from `onProgress`. */
  _onProgress(state: string, progress: number): void {
    const normalized = state.toLowerCase();
    if (
      normalized === "remove" ||
      normalized === "removed" ||
      normalized === "none" ||
      normalized === "hidden"
    ) {
      this._progress.set(null);
    } else {
      this._progress.set({ state, progress });
    }
  }

  /** @internal Updates reactive selection string from `onSelectionChange`. */
  _onSelectionChange(text: string): void {
    this._selection.set(text);
  }

  /** @internal Updates reactive last notification from `onNotification`. */
  _onNotification(title: string, body: string): void {
    this._lastNotification.set({ title, body });
  }

  /** @internal Stores active context menu trigger coordinates & selection. */
  _onContextMenu(event: TerminalContextMenuEvent): void {
    this._contextMenu.set(event);
  }

  // ---- Imperative terminal actions -----------------------------------------

  /** Writes UTF-8 output / VT sequences into the terminal. Buffers if called before mount. */
  write(data: string): void {
    if (!data) return;
    if (this.nativeRef) {
      this.nativeRef.write(data);
    } else {
      this.pendingWrites.push(data);
    }
  }

  /** Writes raw bytes (arbitrary chunk boundaries) into the terminal. Buffers if called before mount. */
  writeBytes(bytes: Uint8Array): void {
    if (bytes.byteLength === 0) return;
    if (this.nativeRef) {
      this.nativeRef.writeRaw(bytes);
    } else {
      this.pendingWrites.push(bytes);
    }
  }

  /** Resets the terminal emulator and clears transient reactive state. */
  reset(): void {
    this.pendingWrites = [];
    this.nativeRef?.reset();
    batch(() => {
      this._title.set("");
      this._pwd.set("");
      this._bellCount.set(0);
      this._progress.set(null);
      this._selection.set("");
      this._lastNotification.set(null);
      this._searchMatches.set(0);
      this._contextMenu.set(null);
    });
  }

  /** Clears scrollback history while keeping the active screen. */
  clearScrollback(): void {
    this.nativeRef?.clearScrollback();
  }

  /** Focuses the terminal input sink. */
  focus(): void {
    this.nativeRef?.focus();
  }

  /** Blurs the terminal input sink. */
  blur(): void {
    this.nativeRef?.blur();
  }

  /** Pastes text into the terminal (respecting bracketed paste mode). */
  paste(text: string): void {
    this.nativeRef?.paste(text);
  }

  /** Replies to an OSC 52 clipboard read request with `text`. */
  replyClipboardRead(text: string): void {
    this.nativeRef?.replyClipboardRead(text);
  }

  /** Scrolls viewport by `delta` lines (negative = up, positive = down). */
  scrollLines(delta: number): void {
    this.nativeRef?.scrollLines(delta);
  }

  /** Scrolls viewport to the earliest line in scrollback. */
  scrollToTop(): void {
    this.nativeRef?.scrollToTop();
  }

  /** Scrolls viewport to the live bottom screen. */
  scrollToBottom(): void {
    this.nativeRef?.scrollToBottom();
  }

  // ---- OSC 133 Semantic Prompts & Auto-Detected Links ----------------------

  /** Jumps viewport to the previous OSC 133 semantic prompt. */
  async jumpToPrevPrompt(): Promise<boolean> {
    if (!this.nativeRef) return false;
    return this.nativeRef.jumpToPrevPrompt();
  }

  /** Jumps viewport to the next OSC 133 semantic prompt. */
  async jumpToNextPrompt(): Promise<boolean> {
    if (!this.nativeRef) return false;
    return this.nativeRef.jumpToNextPrompt();
  }

  /** Selects the OSC 133 command output block containing `(col, row)`. */
  async selectCommandOutput(col: number, row: number): Promise<string> {
    if (!this.nativeRef) return "";
    const text = await this.nativeRef.selectCommandOutput(col, row);
    if (text) {
      this._selection.set(text);
    }
    return text;
  }

  /** Resolves with the OSC 8 or auto-detected URL/file-path link at `(col, row)`. */
  async linkAt(col: number, row: number): Promise<string | null> {
    if (!this.nativeRef) return null;
    return this.nativeRef.linkAt(col, row);
  }

  // ---- Context Menu --------------------------------------------------------

  /** Opens the built-in `<TerminalContextMenu>` overlay at `(event.x, event.y)`. */
  openContextMenu(event?: Partial<TerminalContextMenuEvent>): void {
    this._contextMenu.set({
      x: event?.x ?? 24,
      y: event?.y ?? 24,
      selection: event?.selection ?? this._selection(),
    });
  }

  /** Closes the built-in `<TerminalContextMenu>` overlay. */
  closeContextMenu(): void {
    this._contextMenu.set(null);
  }

  // ---- Search --------------------------------------------------------------

  /** Opens the search bar overlay, optionally seeding a query. */
  openSearch(initialQuery?: string): void {
    this._searchOpen.set(true);
    if (initialQuery !== undefined) {
      void this.search(initialQuery);
    }
  }

  /** Closes the search bar overlay, clears highlights, and returns focus to the terminal. */
  closeSearch(): void {
    batch(() => {
      this._searchOpen.set(false);
      this._searchQuery.set("");
      this._searchMatches.set(0);
    });
    this.nativeRef?.clearSearch();
    this.nativeRef?.focus();
  }

  /** Searches scrollback + screen for `query` and updates `searchQuery()` / `searchMatches()`. */
  async search(query: string): Promise<number> {
    this._searchQuery.set(query);
    if (!query) {
      this._searchMatches.set(0);
      this.nativeRef?.clearSearch();
      return 0;
    }
    if (!this.nativeRef) {
      this._searchMatches.set(0);
      return 0;
    }
    const count = await this.nativeRef.search(query);
    this._searchMatches.set(count);
    return count;
  }

  /** Jumps to the next search match. */
  async findNext(): Promise<boolean> {
    if (!this.nativeRef) return false;
    return this.nativeRef.findNext();
  }

  /** Jumps to the previous search match. */
  async findPrev(): Promise<boolean> {
    if (!this.nativeRef) return false;
    return this.nativeRef.findPrev();
  }

  /** Clears search query and highlights without closing the bar. */
  clearSearch(): void {
    batch(() => {
      this._searchQuery.set("");
      this._searchMatches.set(0);
    });
    this.nativeRef?.clearSearch();
  }

  // ---- Selection & Text extraction -----------------------------------------

  /** Selects all text in the terminal. */
  selectAll(): void {
    this.nativeRef?.selectAll();
  }

  /** Clears active text selection. */
  clearSelection(): void {
    this._selection.set("");
    this.nativeRef?.clearSelection();
  }

  /** Resolves with the currently selected text. */
  async selectionText(): Promise<string> {
    if (!this.nativeRef) return "";
    return this.nativeRef.selectionText();
  }

  /** Resolves with the visible screen text. */
  async screenText(): Promise<string> {
    if (!this.nativeRef) return "";
    return this.nativeRef.screenText();
  }

  /** Resolves with the full scrollback + screen text. */
  async text(): Promise<string> {
    if (!this.nativeRef) return "";
    return this.nativeRef.text();
  }

  // ---- Snapshots -----------------------------------------------------------

  /** Captures a binary VT state snapshot of the attached terminal. */
  async snapshot(): Promise<Uint8Array> {
    if (!this.nativeRef) return new Uint8Array(0);
    return this.nativeRef.snapshot();
  }

  /** Restores a binary VT state snapshot into the attached terminal. */
  async restoreSnapshot(data: Uint8Array): Promise<boolean> {
    if (!this.nativeRef) return false;
    return this.nativeRef.restoreSnapshot(data);
  }

  // ---- GPU surface & packet bridge -----------------------------------------

  /** Encodes the attached terminal's current frame as a binary `GHFR` GPU frame packet. */
  async gpuPacket(): Promise<Uint8Array> {
    if (!this.nativeRef) return new Uint8Array(0);
    return this.nativeRef.gpuPacket();
  }

  /** Resolves with the `SurfaceRegistry` session ID bound to the attached terminal (`0` if unmounted). */
  async sessionId(): Promise<number> {
    if (!this.nativeRef) return 0;
    return this.nativeRef.sessionId();
  }

  /** Resolves with the active renderer backend label of the attached terminal. */
  async rendererBackend(): Promise<string> {
    if (!this.nativeRef) return "unmounted";
    return this.nativeRef.rendererBackend();
  }

  // ---- Visual preferences --------------------------------------------------

  /** Switches the active terminal theme preset (clears any active custom theme override). */
  setTheme(theme: TerminalThemeName): void {
    batch(() => {
      this._customTheme.set(null);
      this._theme.set(theme);
    });
  }

  /** Applies (or clears with `null`) a custom runtime theme JSON patch on the terminal. */
  async setCustomTheme(
    theme: string | CustomThemeConfig | null,
  ): Promise<boolean> {
    const serialized = serializeCustomTheme(theme);
    this._customTheme.set(serialized);
    if (!serialized) return true;
    if (!this.nativeRef) return true;
    return this.nativeRef.setCustomTheme(serialized);
  }

  /** Switches the rendering backend mode (`"auto" | "gpu" | "canvas"`). */
  setRenderer(mode: TerminalRendererMode): void {
    this._renderer.set(mode);
  }

  /** Toggles OpenType programming ligatures (`->`, `=>`, `!=`, `===`). */
  setLigatures(enabled: boolean): void {
    this._ligatures.set(enabled);
  }

  /** Sets or clears the custom WGSL post-process fragment shader (`null` disables). */
  setPostProcessShader(wgsl: string | null): void {
    this._postProcessShader.set(wgsl && wgsl.trim().length > 0 ? wgsl : null);
  }

  /** Sets an explicit font size (clamped to `[minFontSize, maxFontSize]`). */
  setFontSize(size: number): void {
    this._fontSize.set(this.clampFontSize(size));
  }

  /** Increases font size by `step` points (default `1`). */
  zoomIn(step = 1): void {
    this._fontSize.update((size) => this.clampFontSize(size + step));
  }

  /** Decreases font size by `step` points (default `1`). */
  zoomOut(step = 1): void {
    this._fontSize.update((size) => this.clampFontSize(size - step));
  }

  /** Restores the initial font size. */
  resetZoom(): void {
    this._fontSize.set(this.initialFontSize);
  }

  private clampFontSize(size: number): number {
    return Math.min(this.maxFontSize, Math.max(this.minFontSize, Math.round(size)));
  }
}

/** Creates a reactive `TerminalController` for `<GhosttyTerminal>`. */
export function createTerminalController(
  options?: TerminalControllerOptions,
): TerminalController {
  return new TerminalController(options);
}
