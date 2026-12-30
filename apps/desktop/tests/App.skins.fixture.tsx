import { effect, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import {
  UiExtensionRegistry,
  skinThemeId,
} from "../../../packages/client-core/plugins/ui-extensions";
import {
  defineUiExtension,
  resolveLocalizedLabel,
} from "../../../sdk/pig-ui-plugin/mod";
import { SidebarBrand } from "../app/components/brand";
import { Composer } from "../app/components/composer";
import { HeroSuggestions } from "../app/components/hero";
import { MessageList } from "../app/components/messages";
import { SkinWindowOverlay } from "../app/components/skin-surface";
import { TitleBar } from "../app/components/title-bar";
import { appLocale } from "../app/i18n";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import { ThemePicker } from "../app/theme-picker";
import { createDesktopExtensionBindings } from "../app/view";

const store = new AgentStore(true, false);
const themeStore = new ThemeStore();
const registry = new UiExtensionRegistry("desktop");
const mode = signal<"workspace" | "appearance">("workspace");
const sendClicks = signal(0);

const sessionId = "skin-demo-session";
store.current.set(sessionId);
store.items.set({
  [sessionId]: [
    { kind: "user", id: "u1", text: "Hello skin", files: [], imageNums: [], sentAtMs: 1000 },
    { kind: "markdown", id: "a1", text: "Botanical glass reply.", streaming: false },
  ],
});
store.draft.set("Test draft");

// Spy on send() so we can verify skin sendButton invokes host onPress cleanly.
store.send = () => {
  sendClicks.update((n) => n + 1);
  return true;
};

effect(() => {
  const skins = registry.skins();
  const locale = appLocale();
  queueMicrotask(() => {
    if (registry.skins() !== skins || appLocale() !== locale) return;
    themeStore.syncSkins(
      skins.map((skin) => ({
        id: skin.themeId,
        name: resolveLocalizedLabel(skin.name, locale) || skin.id,
        description: skin.description ? resolveLocalizedLabel(skin.description, locale) : undefined,
        source: "skin" as const,
        mode: skin.mode,
        cssVars: skin.cssVars ?? {},
        parts: skin.parts,
        previewColors: skin.previewColors,
        extensionId: skin.extensionId,
        skinId: skin.id,
      })),
    );
  });
});

const MOSS_THEME_ID = skinThemeId("com.pigcode.ext.moss", "moss-glass");
const BROKEN_THEME_ID = skinThemeId("com.pigcode.ext.broken-skin", "broken-skin");

void registry.activate(createDesktopExtensionBindings(store, themeStore)).then(async () => {
  await registry.registerLocalExtension(
    "com.pigcode.ext.moss",
    defineUiExtension((api) => {
      api.registerSkin({
        id: "moss-glass",
        name: { en: "Moss Glass", "zh-CN": "青苔玻璃" },
        description: { en: "Botanical frosted glass skin", "zh-CN": "森系青苔毛玻璃皮肤" },
        mode: "light",
        previewColors: ["#d9e6dc", "#5a8f69", "#243528"],
        cssVars: {
          light: {
            background: "#dde7df",
            primary: "#4d7c59",
            foreground: "#1e2c21",
          },
        },
        parts: {
          "chat.assistant": {
            class: "rounded-2xl border border-white/60 bg-card/80 px-4 py-3",
            style: { backdropFilter: "blur(14px)" },
          },
          "composer.suggestion": {
            class: "rounded-full border border-white/50 bg-card/70 px-3 py-1",
          },
        },
        background: () => <View testID="moss-bg-layer" class="h-4 w-4 bg-primary/10" />,
        windowOverlay: () => <View testID="moss-window-overlay-decal" class="h-4 w-4 bg-primary/20" />,
        decorators: {
          composer: {
            behind: () => <View testID="moss-composer-behind" class="h-2 w-2 bg-primary/10" />,
            above: () => <View testID="moss-composer-above" class="h-2 w-2 bg-primary/20" />,
          },
          "chat.assistant": {
            above: () => <View testID="moss-assistant-above" class="h-2 w-2 bg-primary/20" />,
          },
          "chat.user": {
            above: () => <View testID="moss-user-above" class="h-2 w-2 bg-primary/20" />,
          },
          "composer.suggestion": {
            above: () => <View testID="moss-suggestion-above" class="h-2 w-2 bg-primary/20" />,
          },
          "title-bar": {
            above: () => <View testID="moss-titlebar-above" class="h-2 w-2 bg-primary/20" />,
          },
        },
        chrome: {
          brandIcon: () => <Text testID="moss-brand-pig">M</Text>,
          sendButton: ({ disabled, onPress }) => (
            <Button testID="moss-send-drop" disabled={disabled} onPress={onPress}>
              <Text>DropSend</Text>
            </Button>
          ),
          titleBarWidget: () => <Text testID="moss-title-switch">MossToggle</Text>,
        },
      });
      api.registerTitleBarWidget({
        id: "standalone-pill",
        render: () => <Text testID="standalone-title-widget">TB:OK</Text>,
      });
    }),
  );

  await registry.registerLocalExtension(
    "com.pigcode.ext.broken-skin",
    defineUiExtension((api) => {
      api.registerSkin({
        id: "broken-skin",
        name: "Broken Skin",
        decorators: {
          composer: {
            above: () => {
              throw new Error("composer decorator boom");
            },
          },
        },
        chrome: {
          brandIcon: () => {
            throw new Error("brand icon boom");
          },
          sendButton: () => {
            throw new Error("send button boom");
          },
        },
      });
    }),
  );
});

mount(() => (
  <View class="relative flex-1 bg-background p-2 gap-2">
    <View class="flex-row flex-wrap gap-2">
      <Button testID="btn-mode-workspace" onPress={() => mode.set("workspace")}>
        <Text>Workspace</Text>
      </Button>
      <Button testID="btn-mode-appearance" onPress={() => mode.set("appearance")}>
        <Text>Appearance</Text>
      </Button>
      <Button testID="btn-select-moss" onPress={() => themeStore.select(MOSS_THEME_ID)}>
        <Text>Select Moss</Text>
      </Button>
      <Button testID="btn-select-broken" onPress={() => themeStore.select(BROKEN_THEME_ID)}>
        <Text>Select Broken</Text>
      </Button>
      <Button testID="btn-select-pig" onPress={() => themeStore.select("pig")}>
        <Text>Select Pig</Text>
      </Button>
      <Button
        testID="btn-toggle-approval"
        onPress={() => {
          const current = store.approvals()[sessionId] ?? [];
          if (current.length > 0) {
            store.approvals.set({});
          } else {
            store.approvals.set({
              [sessionId]: [
                {
                  requestId: "req-1",
                  tool: "Bash",
                  detail: "rm -rf /tmp/demo",
                  availableDecisions: ["Allow", "Reject"],
                  requestedWriteRoots: [],
                },
              ],
            });
          }
        }}
      >
        <Text>Toggle Approval</Text>
      </Button>
      <Button
        testID="btn-disable-moss"
        onPress={() => registry.setExtensionEnabled("com.pigcode.ext.moss", false)}
      >
        <Text>Disable Moss</Text>
      </Button>
      <Text testID="send-click-count">{`sent:${sendClicks()}`}</Text>
    </View>

    <If when={mode() === "workspace"}>
      <View class="flex-1 gap-2">
        <TitleBar
          store={store}
          themeStore={themeStore}
          uiExtensions={registry}
          sidebarVisible={true}
          settingsVisible={false}
          rightPanelShown={false}
          terminalVisible={false}
          onToggleSidebar={() => {}}
          onToggleRight={() => {}}
          onToggleTerminal={() => {}}
        />
        <SidebarBrand ui={{ themeStore, uiExtensions: registry }} />
        <HeroSuggestions store={store} themeStore={themeStore} uiExtensions={registry} />
        <View class="min-h-0 flex-1">
          <MessageList
            store={store}
            themeStore={themeStore}
            uiExtensions={registry}
            items={store.items()[sessionId] ?? []}
          />
        </View>
        <Composer store={store} themeStore={themeStore} uiExtensions={registry} />
      </View>
    </If>

    <If when={mode() === "appearance"}>
      <ThemePicker
        section="appearance"
        store={themeStore}
        uiExtensions={registry}
        packages={() => []}
        onChange={() => {}}
        onLanguageChange={() => {}}
        onTogglePackage={() => {}}
        onRefreshPackages={() => {}}
        onInstallPlugin={async () => {}}
        onUninstallPlugin={() => {}}
      />
    </If>

    <SkinWindowOverlay store={store} themeStore={themeStore} uiExtensions={registry} />
  </View>
));
