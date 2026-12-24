import type { ComponentHostProps, JSX, StyleProp, ViewRef, ViewStyle } from "nsh";
import type { TerminalController } from "./controller";
import type { TerminalRendererMode } from "./gpu/packet";

export type { TerminalRendererMode };

/** Built-in Ghostty terminal color theme presets. */
export type TerminalThemeName =
  | "auto"
  | "ghostty-dark"
  | "ghostty-light"
  | "tokyo-night"
  | "catppuccin-mocha"
  | "solarized-dark"
  | "solarized-light"
  | "gruvbox-dark";

/** Concrete (non-auto) terminal theme preset identifier. */
export type ResolvedTerminalThemeName = Exclude<TerminalThemeName, "auto">;

/** Terminal cursor shape. */
export type CursorStyle = "block" | "bar" | "underline" | "hollow";

/** How the macOS Option key behaves as Alt/Meta. */
export type OptionAsAltMode = "false" | "true" | "left" | "right";

/** Terminal grid dimensions in character cells. */
export interface TerminalSize {
  cols: number;
  rows: number;
}

/** Progress bar state reported via OSC 9;4 (ConEmu / Ghostty progress sequences). */
export interface TerminalProgress {
  /** Progress state string (e.g. `"normal"`, `"error"`, `"indeterminate"`, `"paused"`, `"remove"`). */
  state: string;
  /** Progress percentage `0..100`, or `-1` when omitted / indeterminate. */
  progress: number;
}

/** Desktop / terminal notification payload reported via OSC 9 / OSC 777. */
export interface TerminalNotification {
  title: string;
  body: string;
}

/**
 * Runtime custom theme patch JSON object accepted by `customTheme` / `setCustomTheme()`.
 * Colors support `#RGB`, `#RRGGBB`, X11 `rgb:r/g/b`, and named CSS colors.
 */
export interface CustomThemeConfig {
  background?: string;
  foreground?: string;
  cursor?: string;
  selectionBackground?: string;
  selectionForeground?: string;
  searchMatchBackground?: string;
  searchActiveBackground?: string;
  /** Either an array of hex strings (indices `0..N`) or a map `{ "0": "#...", "15": "#..." }`. */
  palette?: readonly string[] | Record<string, string>;
}

/** Runtime capability matrix reported by `Ghostty.capabilities()`. */
export interface GhosttyCapabilities {
  vtBackend: string;
  vtVersion: string;
  gpuBackend: string;
  kittyGraphics: boolean;
  colorEmoji: boolean;
  ligatures: boolean;
  osc133Prompts: boolean;
  autoLinks: boolean;
  postProcessShader: boolean;
  clipboardRead: boolean;
  pty: boolean;
}

/** UI chrome color tokens matching a native terminal canvas theme. */
export interface TerminalThemePreset {
  id: ResolvedTerminalThemeName;
  name: string;
  mode: "dark" | "light";
  background: string;
  foreground: string;
  surface: string;
  surfaceElevated: string;
  border: string;
  muted: string;
  accent: string;
  accentText: string;
  cursor: string;
  selection: string;
  searchMatch: string;
  searchActive: string;
  danger: string;
  warning: string;
  success: string;
}

/** Payload for `onData`: bytes encoded as UTF-8 text to write to the PTY / remote session. */
export interface TerminalDataEvent {
  data: string;
}

/** Payload for `onResize`: updated grid dimensions in columns and rows. */
export interface TerminalResizeEvent {
  cols: number;
  rows: number;
}

/** Payload for `onTitleChange`: terminal window title set via OSC 0 / OSC 2. */
export interface TerminalTitleEvent {
  title: string;
}

/** Payload for `onPwdChange`: working directory set via OSC 7. */
export interface TerminalPwdEvent {
  pwd: string;
}

/** Payload for `onClipboardWrite`: text written via OSC 52. */
export interface TerminalClipboardWriteEvent {
  text: string;
}

/** Payload for `onClipboardRead`: program requested clipboard contents via OSC 52 `?`. */
export interface TerminalClipboardReadEvent {
  location: string;
}

/** Payload for `onNotification`: notification emitted via OSC 9 / OSC 777. */
export interface TerminalNotificationEvent {
  title: string;
  body: string;
}

/** Payload for `onProgress`: progress bar update emitted via OSC 9;4. */
export interface TerminalProgressEvent {
  state: string;
  progress: number;
}

/** Payload for `onSelectionChange`: currently selected text (empty string when cleared). */
export interface TerminalSelectionChangeEvent {
  text: string;
}

/** Payload for `onHyperlinkClick`: URL or file path activated via Cmd/Ctrl+click. */
export interface TerminalHyperlinkClickEvent {
  url: string;
}

/** Payload for `onContextMenu`: right-click or keyboard context menu request. */
export interface TerminalContextMenuEvent {
  x: number;
  y: number;
  selection: string;
}

/** Imperative ref handle exposed by the native `<GhosttyTerminal>` component. */
export interface GhosttyTerminalRef {
  /** Underlying NSH host view node. */
  readonly node: ViewRef;
  /** Feeds UTF-8 text / VT sequences into the terminal emulator. */
  write(data: string): void;
  /** Feeds raw bytes (arbitrary chunk boundaries) into the terminal emulator. */
  writeRaw(bytes: Uint8Array): void;
  /** Performs a full terminal reset (RIS), clearing screen, scrollback, and modes. */
  reset(): void;
  /** Clears only scrollback history while keeping the active screen. */
  clearScrollback(): void;
  /** Moves keyboard focus into the terminal. */
  focus(): void;
  /** Releases keyboard focus from the terminal. */
  blur(): void;
  /** Pastes text into the terminal (honoring bracketed paste mode 2004). */
  paste(text: string): void;
  /** Scrolls the viewport by `delta` lines (negative = up into history, positive = down). */
  scrollLines(delta: number): void;
  /** Scrolls viewport to the top of scrollback history. */
  scrollToTop(): void;
  /** Scrolls viewport to the live bottom row. */
  scrollToBottom(): void;
  /** Searches scrollback + screen for `query`; resolves with total match count. */
  search(query: string): Promise<number>;
  /** Advances to the next search match; resolves `true` if a match exists. */
  findNext(): Promise<boolean>;
  /** Moves to the previous search match; resolves `true` if a match exists. */
  findPrev(): Promise<boolean>;
  /** Clears active search query and highlights. */
  clearSearch(): void;
  /** Selects all visible and scrollback text. */
  selectAll(): void;
  /** Clears any active text selection. */
  clearSelection(): void;
  /** Resolves with the currently selected text (or empty string). */
  selectionText(): Promise<string>;
  /** Resolves with the text of the active visible screen. */
  screenText(): Promise<string>;
  /** Resolves with the full text across scrollback and active screen. */
  text(): Promise<string>;
  /** Resolves with the current terminal title. */
  title(): Promise<string>;
  /** Resolves with the current working directory reported via OSC 7. */
  pwd(): Promise<string>;
  /** Resolves with the current column count. */
  cols(): Promise<number>;
  /** Resolves with the current row count. */
  rows(): Promise<number>;
  /** Resolves `true` while the alternate screen buffer (`?1049h`) is active. */
  isAlternateScreen(): Promise<boolean>;
  /** Resolves `true` while any mouse tracking mode is active. */
  isMouseTracking(): Promise<boolean>;
  /** Captures a binary VT state snapshot of the terminal. */
  snapshot(): Promise<Uint8Array>;
  /** Restores a previously captured binary VT state snapshot. */
  restoreSnapshot(data: Uint8Array): Promise<boolean>;
  /** Encodes the current rendered terminal frame as a binary `GHFR` GPU frame packet. */
  gpuPacket(): Promise<Uint8Array>;
  /** Resolves with the globally unique `SurfaceRegistry` session ID for native GPU surfaces. */
  sessionId(): Promise<number>;
  /** Resolves with the active renderer backend label (e.g. `"wgpu-metal (...)"` or `"canvas"`). */
  rendererBackend(): Promise<string>;
  /** Applies a custom theme patch JSON string at runtime; resolves `true` on valid JSON. */
  setCustomTheme(json: string): Promise<boolean>;
  /** Scrolls viewport to the previous OSC 133 semantic prompt; resolves `true` if jumped. */
  jumpToPrevPrompt(): Promise<boolean>;
  /** Scrolls viewport to the next OSC 133 semantic prompt; resolves `true` if jumped. */
  jumpToNextPrompt(): Promise<boolean>;
  /** Selects the OSC 133 command output block containing `(col, row)` and resolves with its text. */
  selectCommandOutput(col: number, row: number): Promise<string>;
  /** Resolves with the OSC 8 or auto-detected URL/file-path link at `(col, row)`, or `null`. */
  linkAt(col: number, row: number): Promise<string | null>;
  /** Sends an OSC 52 clipboard read reply containing `text` back to the host program via `onData`. */
  replyClipboardRead(text: string): void;
}

/** Alias matching the native module's generated ref interface. */
export type NativeGhosttyTerminalRef = GhosttyTerminalRef;

/** Configuration options for `createTerminalController()`. */
export interface TerminalControllerOptions {
  /** Initial terminal color theme (default `"auto"`). */
  theme?: TerminalThemeName;
  /** Initial rendering backend mode (default `"auto"`). */
  renderer?: TerminalRendererMode;
  /** Initial font size in points (default `13`). */
  fontSize?: number;
  /** Minimum allowed font size when zooming out (default `9`). */
  minFontSize?: number;
  /** Maximum allowed font size when zooming in (default `28`). */
  maxFontSize?: number;
  /** Enable OpenType programming ligatures in GPU mode (default `true`). */
  ligatures?: boolean;
  /** Optional custom runtime theme JSON string or config object. */
  customTheme?: string | CustomThemeConfig | null;
  /** Optional custom WGSL post-process fragment shader source (`fn post_process(...)`). */
  postProcessShader?: string | null;
}

/** Props for the high-level `<GhosttyTerminal>` TSX component. */
export interface GhosttyTerminalProps
  extends Omit<ComponentHostProps, "ref" | "accessibilityLabel" | "onContextMenu"> {
  /** Optional reactive controller syncing events and forwarding imperative calls. */
  controller?: TerminalController;
  /** Imperative ref to the underlying native `<GhosttyTerminal>` instance. */
  ref?: GhosttyTerminalRef | ((ref: GhosttyTerminalRef) => void);
  /** Show built-in floating `<TerminalSearchBar>` overlay when `controller.searchOpen()` is true (default `true`). */
  showSearchBar?: boolean;
  /** Show built-in theme-matched `<TerminalStatusBar>` footer below the canvas (default `false`). */
  showStatusBar?: boolean;
  /** Show built-in mobile `<TerminalTouchBar>` accessory keys (`true`, `false`, or `"auto"` for touch/mobile devices; default `false`). */
  showTouchBar?: boolean | "auto";
  /** Show built-in `<TerminalContextMenu>` overlay automatically on right-click when `controller` is provided (default `false`). */
  showContextMenu?: boolean;
  /** Optional copy callback invoked by the built-in `<TerminalContextMenu>` Copy action. */
  onCopy?: (text: string) => void;
  /** Optional paste callback invoked by the built-in `<TerminalContextMenu>` Paste action. */
  onPasteRequest?: () => void | Promise<void>;
  /** Optional extra element rendered on the right side of the built-in status bar. */
  statusBarExtra?: JSX.Element;
  /** Optional style applied directly to the inner native terminal canvas view. */
  terminalStyle?: StyleProp<ViewStyle>;
  /** Optional Tailwind classes applied directly to the inner native terminal canvas view. */
  terminalClass?: string;
  /** Maximum scrollback lines retained off-screen (default `10000`). */
  scrollback?: number;
  /** Monospace font family name (defaults to platform monospace). */
  fontFamily?: string | null;
  /** Font size in points (default `13`, or `controller.fontSize()`). */
  fontSize?: number;
  /** Row height in points (default `18`, or derived from `controller.fontSize()`). */
  lineHeight?: number;
  /** Terminal color preset (default `"auto"`, or `controller.theme()`). */
  theme?: TerminalThemeName;
  /** Rendering backend mode: `"auto"` (GPU when available), `"gpu"`, or `"canvas"` (default `"auto"`). */
  renderer?: TerminalRendererMode;
  /** Enable OpenType programming ligatures (`->`, `=>`, `!=`, `===`) in GPU mode (default `true`). */
  ligatures?: boolean;
  /** Optional runtime theme patch JSON string or `CustomThemeConfig` overriding the preset theme. */
  customTheme?: string | CustomThemeConfig | null;
  /** Automatically detect & highlight URLs (`https://...`, `file://...`) and `path:line:col` links on hover (default `true`). */
  autoDetectLinks?: boolean;
  /** Allow programs to request clipboard reads via OSC 52 `?` (emits `onClipboardRead`, default `false`). */
  clipboardRead?: boolean;
  /** Optional custom WGSL post-process shader fragment (`fn post_process(uv, color, time) -> vec4<f32>`). */
  postProcessShader?: string | null;
  /** Default cursor shape (default `"block"`). */
  cursorStyle?: CursorStyle;
  /** Whether the focused cursor blinks (default `false`). */
  cursorBlink?: boolean;
  /** How macOS Option acts as Alt/Meta (default `"false"`). */
  macosOptionAsAlt?: OptionAsAltMode;
  /** Enable VT mouse reporting when requested by applications (default `true`). */
  mouseReporting?: boolean;
  /** Allow applications to write clipboard data via OSC 52 (default `true`). */
  clipboardWrite?: boolean;
  /** Inner canvas padding in points (default `8`). */
  padding?: number;
  /** Accessibility label announced by screen readers. */
  accessibilityLabel?: string | null;
  /** Emitted when keyboard/mouse/paste input or VT device query replies produce bytes for the backend. */
  onData?: (event: TerminalDataEvent) => void;
  /** Emitted when the cell grid size changes (immediately on first layout, debounced during drags). */
  onResize?: (event: TerminalResizeEvent) => void;
  /** Emitted when the program updates the title via OSC 0 / OSC 2. */
  onTitleChange?: (event: TerminalTitleEvent) => void;
  /** Emitted when the program updates the working directory via OSC 7. */
  onPwdChange?: (event: TerminalPwdEvent) => void;
  /** Emitted when the program triggers BEL (`0x07`). */
  onBell?: () => void;
  /** Emitted when the program writes clipboard text via OSC 52. */
  onClipboardWrite?: (event: TerminalClipboardWriteEvent) => void;
  /** Emitted when the program requests clipboard contents via OSC 52 `?` (when `clipboardRead` is `true`). */
  onClipboardRead?: (event: TerminalClipboardReadEvent) => void;
  /** Emitted when the program posts a notification via OSC 9 / OSC 777. */
  onNotification?: (event: TerminalNotificationEvent) => void;
  /** Emitted when the program updates progress via OSC 9;4. */
  onProgress?: (event: TerminalProgressEvent) => void;
  /** Emitted when the user selection changes. */
  onSelectionChange?: (event: TerminalSelectionChangeEvent) => void;
  /** Emitted when the user Cmd/Ctrl+clicks an OSC 8 hyperlink or auto-detected link. */
  onHyperlinkClick?: (event: TerminalHyperlinkClickEvent) => void;
  /** Emitted when the user opens a context menu (right-click / Shift+F10) over the terminal. */
  onContextMenu?: (event: TerminalContextMenuEvent) => void;
}

/** Props for `<TerminalSearchBar>`. */
export interface TerminalSearchBarProps {
  /** Controller managing search state and native terminal forwarding. */
  controller: TerminalController;
  /** Optional theme override; defaults to `controller.theme()`. */
  theme?: TerminalThemeName;
  /** Optional container style overrides. */
  style?: StyleProp<ViewStyle>;
  /** Optional test identifier (defaults to `"terminal-search-bar"`). */
  testID?: string;
}

/** Props for `<TerminalStatusBar>`. */
export interface TerminalStatusBarProps {
  /** Controller supplying reactive terminal metadata. */
  controller: TerminalController;
  /** Optional theme override; defaults to `controller.theme()`. */
  theme?: TerminalThemeName;
  /** Optional container style overrides. */
  style?: StyleProp<ViewStyle>;
  /** Optional extra element placed in the right status cluster. */
  extra?: JSX.Element;
  /** Optional test identifier (defaults to `"terminal-status-bar"`). */
  testID?: string;
}

/** Props for `<TerminalTouchBar>`. */
export interface TerminalTouchBarProps {
  /** Callback receiving encoded VT key sequences (`ESC`, `TAB`, arrows, `Ctrl` combos). */
  onSendKey: (sequence: string) => void;
  /** Optional controller for theme synchronization, focus restoration, and scroll top/bottom shortcuts. */
  controller?: TerminalController;
  /** Optional theme override; defaults to `controller.theme()` or `"auto"`. */
  theme?: TerminalThemeName;
  /** Optional container style overrides. */
  style?: StyleProp<ViewStyle>;
  /** Optional test identifier (defaults to `"terminal-touch-bar"`). */
  testID?: string;
}

/** Single item rendered inside `<TerminalContextMenu>`. */
export interface TerminalContextMenuAction {
  id: string;
  label: string;
  shortcut?: string;
  disabled?: boolean;
  danger?: boolean;
  dividerBefore?: boolean;
  onSelect: () => void;
}

/** Props for `<TerminalContextMenu>`. */
export interface TerminalContextMenuProps {
  /** Controller bound to the terminal instance. */
  controller: TerminalController;
  /** Optional selection text override (defaults to `controller.selection()`). */
  selection?: string;
  /** Optional custom menu actions (defaults to `buildTerminalContextMenuItems(controller)`). */
  items?: readonly TerminalContextMenuAction[];
  /** Optional copy callback invoked with the selected text. */
  onCopy?: (text: string) => void;
  /** Optional paste callback invoked when the user chooses Paste. */
  onPaste?: () => void | Promise<void>;
  /** Optional close handler (defaults to `controller.closeContextMenu()`). */
  onClose?: () => void;
  /** Optional theme override; defaults to `controller.theme()`. */
  theme?: TerminalThemeName;
  /** Optional container style overrides. */
  style?: StyleProp<ViewStyle>;
  /** Optional test identifier (defaults to `"terminal-context-menu"`). */
  testID?: string;
}
