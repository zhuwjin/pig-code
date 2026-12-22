import { Clipboard, colorScheme, effect, openUrl, platform, signal, Text, View } from "nsh";
import type { Signal } from "nsh";
import { Button } from "nsh/base";
import {
  createTerminalController,
  GhosttyTerminal,
  type CustomThemeConfig,
  type TerminalController,
  type TerminalThemeName,
} from "nsh-ghostty";
import { openLocalPath } from "../desktop-paths";
import { t } from "../i18n";
import { themePreviewColor } from "../themes";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";

const FONT_SIZE = 14;
const LINE_HEIGHT = 16.5;
const SCROLLBACK = 10_000;
const WINDOWS_TERMINAL_FONT_FALLBACK = "Cascadia Mono, Cascadia Code, Consolas, monospace";

function formatTerminalTabTitle(rawTitle: string, fallbackShell: string): string {
  const trimmed = rawTitle.trim();
  if (!trimmed) return fallbackShell || "shell";
  // Windows ConPTY and some shells emit the full executable path as OSC 0/2 title
  // (e.g. "C:\Program Files\PowerShell\7\pwsh.exe"). Show the clean executable name instead.
  const isExePath = /^(?:[A-Za-z]:[\\/]|\\\\|\/).+\.(?:exe|com|bat|cmd|ps1)$/i.test(trimmed)
    || /^\/(?:usr\/|opt\/|bin\/|sbin\/)[^\s]+$/i.test(trimmed);
  if (isExePath) {
    const leaf = trimmed.split(/[\\/]/).filter(Boolean).pop() ?? trimmed;
    return leaf.replace(/\.exe$/i, "") || fallbackShell || "shell";
  }
  return trimmed;
}

const DARK_ANSI_PALETTE = [
  "#1e1e24", "#f87171", "#4ade80", "#facc15",
  "#60a5fa", "#c084fc", "#22d3ee", "#e4e4e7",
  "#52525b", "#fca5a5", "#86efac", "#fde047",
  "#93c5fd", "#d8b4fe", "#67e8f9", "#fafafa",
];

const LIGHT_ANSI_PALETTE = [
  "#18181b", "#dc2626", "#16a34a", "#ca8a04",
  "#2563eb", "#9333ea", "#0891b2", "#52525b",
  "#71717a", "#ef4444", "#22c55e", "#eab308",
  "#3b82f6", "#a855f7", "#06b6d4", "#09090b",
];

type TerminalTab = {
  id: number;
  remoteId: string;
  controller: TerminalController;
  shell: string;
  exited: Signal<boolean>;
};

export function TerminalPanel(props: UiContext & { onClose: () => void }) {
  const tabs: TerminalTab[] = [];
  const tabIds = signal<number[]>([]);
  const activeId = signal(0);
  const error = signal("");
  let nextId = 1;
  let disposed = false;

  const resolvedMode = (): "light" | "dark" => {
    const mode = props.themeStore.mode();
    if (mode === "light" || mode === "dark") return mode;
    return colorScheme() === "dark" ? "dark" : "light";
  };

  const terminalFontFamily = (): string | null => {
    const custom = props.themeStore.fonts().mono?.trim();
    if (platform.os === "windows") {
      return custom ? `${custom}, ${WINDOWS_TERMINAL_FONT_FALLBACK}` : WINDOWS_TERMINAL_FONT_FALLBACK;
    }
    return custom || null;
  };

  const ghosttyThemeName = (): TerminalThemeName =>
    resolvedMode() === "light" ? "ghostty-light" : "ghostty-dark";

  const ghosttyCustomTheme = (): CustomThemeConfig => {
    const mode = resolvedMode();
    const active = props.themeStore.active();
    const background = themePreviewColor(active, "background", mode) ?? (mode === "light" ? "#ffffff" : "#09090b");
    const foreground = themePreviewColor(active, "foreground", mode) ?? (mode === "light" ? "#09090b" : "#fafafa");
    const selectionBackground = themePreviewColor(active, "selection", mode)
      ?? themePreviewColor(active, "accent", mode);
    return {
      background,
      foreground,
      cursor: foreground,
      ...(selectionBackground ? { selectionBackground } : {}),
      palette: mode === "light" ? LIGHT_ANSI_PALETTE : DARK_ANSI_PALETTE,
    };
  };

  const activeTab = () => tabs.find((tab) => tab.id === activeId());
  const report = (cause: unknown) => {
    const message = cause instanceof Error ? cause.message : String(cause);
    if (error() !== message) error.set(message);
  };
  const scheduleFocus = (tab?: TerminalTab) => {
    setTimeout(() => (tab ?? activeTab())?.controller.focus(), 0);
  };
  const write = (tab: TerminalTab, text: string) => {
    if (!text || tab.exited()) return;
    void props.store.agent.writeTerminal(tab.remoteId, text).catch(report);
  };
  const openTab = () => {
    const cwd = props.store.current() ? props.store.cwd() : (props.store.heroCwd() ?? props.store.cwd());
    const remoteDeviceId = props.store.activeRemoteDeviceId();
    const shell = (props.store.config()?.terminal_shell as string | null | undefined) ?? null;
    void props.store.agent.openTerminal(cwd, shell, remoteDeviceId).then((info) => {
      if (disposed) {
        void props.store.agent.closeTerminal(info.terminal_id).catch(() => {});
        return;
      }
      const id = nextId++;
      const controller = createTerminalController({
        theme: ghosttyThemeName(),
        renderer: "auto",
        ligatures: true,
        fontSize: FONT_SIZE,
      });
      const tab: TerminalTab = {
        id,
        remoteId: info.terminal_id,
        controller,
        shell: info.shell,
        exited: signal(Boolean(info.exited)),
      };
      tabs.push(tab);
      activeId.set(id);
      tabIds.set(tabs.map((item) => item.id));
      error.set("");
      scheduleFocus(tab);
    }, report);
  };
  const closeTab = (id: number) => {
    const index = tabs.findIndex((tab) => tab.id === id);
    if (index < 0) return;
    const removed = tabs[index];
    tabs.splice(index, 1);
    void props.store.agent.closeTerminal(removed.remoteId).catch(() => {});
    if (activeId() === id) activeId.set(tabs[Math.min(index, tabs.length - 1)]?.id ?? 0);
    tabIds.set(tabs.map((tab) => tab.id));
    scheduleFocus();
  };

  effect(() => {
    disposed = false;
    const unsubOutput = props.store.agent.onTerminalOutput((remoteId, data) => {
      const tab = tabs.find((item) => item.remoteId === remoteId);
      if (!tab) return;
      tab.controller.write(data);
    });
    const unsubExit = props.store.agent.onTerminalExit((remoteId) => {
      const tab = tabs.find((item) => item.remoteId === remoteId);
      if (tab && !tab.exited()) tab.exited.set(true);
    });
    queueMicrotask(() => {
      if (!disposed) openTab();
    });
    return () => {
      disposed = true;
      unsubOutput();
      unsubExit();
      for (const tab of tabs) {
        void props.store.agent.closeTerminal(tab.remoteId).catch(() => {});
      }
    };
  });
  effect(() => {
    activeId();
    scheduleFocus();
  });

  const handleHyperlink = (url: string) => {
    const trimmed = url.trim();
    if (!trimmed) return;
    if (/^https?:\/\//i.test(trimmed)) {
      void openUrl(trimmed).catch(() => {});
      return;
    }
    void openLocalPath(trimmed).catch(() => {});
  };

  return (
    <View testID="terminal-panel" class="h-full w-full bg-background">
      <View class="h-[30px] shrink-0 flex-row items-center gap-1 border-b border-border px-2">
        <Each of={tabIds()} key={(id) => id}>
          {(id) => {
            const tab = () => tabs.find((item) => item.id === id());
            const label = () => {
              const current = tab();
              if (!current) return "shell";
              const base = formatTerminalTabTitle(current.controller.title(), current.shell);
              return `${base}${current.exited() ? t("terminal.exited_suffix") : ""}`;
            };
            return (
              <View
                class={`h-6 max-w-[220px] shrink-0 flex-row items-center gap-1 overflow-hidden rounded-(--radius) pl-2.5 pr-1 ${activeId() === id() ? "bg-muted" : "hover:bg-accent/60"}`}
                onAuxClick={(event) => {
                  if (event.button === "middle") closeTab(id());
                }}
              >
                <Button
                  testID={`terminal-tab-${id()}`}
                  class="min-w-0 shrink flex-row items-center gap-1.5 overflow-hidden"
                  onPress={() => {
                    activeId.set(id());
                    scheduleFocus(tab());
                  }}
                >
                  <Icon name="square-terminal" size={14} />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-sm text-foreground">
                    {label()}
                  </Text>
                </Button>
                <Button
                  testID={`terminal-tab-close-${id()}`}
                  accessibilityLabel={t("terminal.close_tab")}
                  class="h-5 w-5 shrink-0 items-center justify-center rounded-(--radius) hover:bg-accent"
                  onPress={() => closeTab(id())}
                >
                  <Icon name="x" size={12} />
                </Button>
              </View>
            );
          }}
        </Each>
        <View class="flex-1" />
        <If when={tabIds().length > 0}>
          <Button
            testID="terminal-search"
            accessibilityLabel={t("terminal.search")}
            class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={() => {
              const current = activeTab();
              if (!current) return;
              if (current.controller.searchOpen()) current.controller.closeSearch();
              else current.controller.openSearch();
            }}
          >
            <Icon name="search" size={13} />
          </Button>
        </If>
        <Button
          testID="terminal-new-tab"
          accessibilityLabel={t("terminal.new_tab")}
          class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
          onPress={openTab}
        >
          <Icon name="plus" size={14} />
        </Button>
        <Button
          testID="terminal-close"
          accessibilityLabel={t("terminal.collapse")}
          class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
          onPress={props.onClose}
        >
          <Icon name="chevron-down" size={14} />
        </Button>
      </View>
      <If when={error()}>
        <Text class="px-3 py-1 text-xs text-destructive">{error()}</Text>
      </If>
      <If when={tabIds().length === 0}>
        <View class="flex-1 items-center justify-center gap-2">
          <Text class="text-sm text-muted-foreground">{t("terminal.empty")}</Text>
          <Button
            testID="terminal-empty-new"
            class="rounded-(--radius) border border-border px-3 py-1 hover:bg-accent"
            onPress={openTab}
          >
            <Text class="text-xs text-foreground">{t("terminal.new")}</Text>
          </Button>
        </View>
      </If>
      <If when={tabIds().length > 0}>
        <View class="relative min-h-0 flex-1">
          <Each of={tabIds()} key={(id) => id}>
            {(id) => {
              const current = tabs.find((item) => item.id === id());
              const active = () => activeId() === id();
              return (
                <View
                  testID={active() ? "terminal-output" : undefined}
                  class="absolute inset-0"
                  style={{
                    visibility: active() ? "visible" : "hidden",
                    pointerEvents: active() ? "auto" : "none",
                  }}
                >
                  <If when={Boolean(current)}>
                    <GhosttyTerminal
                      testID={`terminal-emulator-${id()}`}
                      controller={current!.controller}
                      class="h-full w-full"
                      scrollback={SCROLLBACK}
                      fontFamily={terminalFontFamily()}
                      fontSize={FONT_SIZE}
                      lineHeight={LINE_HEIGHT}
                      padding={6}
                      theme={ghosttyThemeName()}
                      customTheme={ghosttyCustomTheme()}
                      renderer="auto"
                      ligatures
                      autoDetectLinks
                      showContextMenu
                      clipboardWrite
                      cursorStyle="block"
                      cursorBlink
                      macosOptionAsAlt="left"
                      accessibilityLabel={t("terminal.output_label")}
                      onData={({ data }) => {
                        if (current) write(current, data);
                      }}
                      onResize={({ cols, rows }) => {
                        if (cols < 2 || rows < 2 || !current) return;
                        void props.store.agent.resizeTerminal(current.remoteId, cols, rows).catch(report);
                      }}
                      onClipboardWrite={({ text }) => {
                        if (text) void Clipboard.writeText(text).catch(() => {});
                      }}
                      onHyperlinkClick={({ url }) => handleHyperlink(url)}
                    />
                  </If>
                </View>
              );
            }}
          </Each>
        </View>
      </If>
    </View>
  );
}
