import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { UiExtensionRegistry } from "../../../packages/client-core/plugins/ui-extensions";
import { defineUiExtension } from "../../../sdk/pig-ui-plugin/mod";
import { EmptyWorkspace } from "../app/components/hero";
import { RightPanel } from "../app/components/right-panel";
import { SessionStatusBar } from "../app/components/stats";
import { ToolRow } from "../app/components/tool-card";
import type { ToolItem } from "../app/protocol";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import { ThemePicker } from "../app/theme-picker";
import { createDesktopExtensionBindings } from "../app/view";

function makeToolItem(overrides: Partial<ToolItem> = {}): ToolItem {
  return {
    kind: "tool",
    id: "tool-1",
    tool: "DiagramPreview",
    summary: "architecture.mmd",
    detail: "{}",
    output: "graph TD; A-->B;",
    status: "done",
    approvalPending: false,
    ...overrides,
  };
}

const store = new AgentStore(true, false);
const themeStore = new ThemeStore();
const registry = new UiExtensionRegistry("desktop");
const activeView = signal<"right" | "tools" | "hero" | "status" | "plugins">("right");
const streamPhase = signal<"input" | "running" | "done">("input");

void registry.activate(createDesktopExtensionBindings(store, themeStore)).then(() =>
  registry.registerLocalExtension(
    "com.pigcode.ext.demo",
    defineUiExtension((api) => {
      api.registerRightPanelTab({
        id: "preview",
        title: { en: "Live Preview", "zh-CN": "实时预览" },
        render: () => (
          <View testID="demo-right-panel-body">
            <Text>Hello from Native UI Extension</Text>
          </View>
        ),
      });
      api.registerRightPanelTab({
        id: "crashing-tab",
        title: "Crashing Tab",
        render: () => {
          throw new Error("tab render crash");
        },
      });
      api.registerToolRenderer({
        id: "diagram-renderer",
        tools: "DiagramPreview",
        priority: 10,
        render: ({ item }) => (
          <View testID="custom-diagram-card">
            <Text>{`Custom Diagram: ${item().summary}`}</Text>
          </View>
        ),
      });
      api.registerToolRenderer({
        id: "crashing-tool-renderer",
        tools: "CrashingTool",
        render: () => {
          throw new Error("tool card boom");
        },
      });
      api.registerToolRenderer({
        id: "streaming-proxy-renderer",
        tools: ["LiveUi", "CallTool"],
        priority: 10,
        render: ({ item }) => {
          const current = item();
          if (current.tool === "CallTool" && !current.detail.includes("LiveUi")) {
            return null;
          }
          if (current.status === "running") {
            return (
              <View testID="streaming-ui-loading">
                <Text>Streaming UI…</Text>
              </View>
            );
          }
          if (current.status === "done") {
            return (
              <View testID="streaming-ui-done">
                <Text>{`Streaming Done: ${current.output}`}</Text>
              </View>
            );
          }
          return null;
        },
      });
      api.registerHero({
        id: "custom-hero",
        name: { en: "Neon Hero", "zh-CN": "霓虹封面" },
        render: () => (
          <View testID="demo-custom-hero">
            <Text>Welcome to Custom Hero</Text>
          </View>
        ),
      });
      api.registerStatusWidget({
        id: "demo-status",
        render: () => <Text testID="demo-status-pill">EXT:OK</Text>,
      });
      api.registerSettingsSection({
        id: "demo-settings",
        target: "plugins",
        title: { en: "Demo Settings", "zh-CN": "示例设置" },
        render: () => <Text testID="demo-ext-settings-body">EMBEDDED-SETTINGS-OK</Text>,
      });
    }),
  ),
);

const packages = signal([
  {
    id: "com.pigcode.demo-server",
    name: "Demo Server Plugin",
    version: "1.0.0",
    digest: "sha256:demo",
    root: "/plugins/demo",
    source: "user" as const,
    enabled: true,
    capabilities: [],
    ui_extensions: {
      desktop: {
        id: "com.pigcode.ext.demo",
        api: "1.0",
        slots: ["right_panel", "tool_renderer"],
      },
    },
    contributions: {},
  },
]);

mount(() => (
  <View class="flex-1 bg-background p-2 gap-2">
    <View class="flex-row gap-2">
      <Button testID="open-ext-tab" onPress={() => { activeView.set("right"); store.openExtensionTab("preview"); }}>
        <Text>Open Preview Tab</Text>
      </Button>
      <Button testID="open-crash-tab" onPress={() => { activeView.set("right"); store.openExtensionTab("crashing-tab"); }}>
        <Text>Open Crash Tab</Text>
      </Button>
      <Button testID="show-tools" onPress={() => activeView.set("tools")}>
        <Text>Tools</Text>
      </Button>
      <Button testID="show-hero" onPress={() => { registry.setActiveHero("custom-hero"); activeView.set("hero"); }}>
        <Text>Hero</Text>
      </Button>
      <Button testID="show-status" onPress={() => activeView.set("status")}>
        <Text>Status</Text>
      </Button>
      <Button testID="show-plugins" onPress={() => activeView.set("plugins")}>
        <Text>Plugins</Text>
      </Button>
    </View>

    <If when={activeView() === "right"}>
      <RightPanel
        store={store}
        themeStore={themeStore}
        uiExtensions={registry}
        onClose={() => {}}
        maximized={false}
        onToggleMaximize={() => {}}
      />
    </If>

    <If when={activeView() === "tools"}>
      <View class="gap-3">
        <ToolRow
          store={store}
          themeStore={themeStore}
          uiExtensions={registry}
          item={() => makeToolItem()}
        />
        <ToolRow
          store={store}
          themeStore={themeStore}
          uiExtensions={registry}
          item={() => makeToolItem({ id: "tool-crash", tool: "CrashingTool", summary: "safe fallback" })}
        />
        <View class="flex-row gap-2">
          <Button testID="stream-to-running" onPress={() => streamPhase.set("running")}>
            <Text>Stream Running</Text>
          </Button>
          <Button testID="stream-to-done" onPress={() => streamPhase.set("done")}>
            <Text>Stream Done</Text>
          </Button>
        </View>
        <ToolRow
          store={store}
          themeStore={themeStore}
          uiExtensions={registry}
          item={() => {
            const phase = streamPhase();
            if (phase === "input") {
              return makeToolItem({
                id: "tool-stream-proxy",
                tool: "CallTool",
                summary: "",
                detail: "",
                output: "",
                status: "input",
              });
            }
            if (phase === "running") {
              return makeToolItem({
                id: "tool-stream-proxy",
                tool: "CallTool",
                summary: "LiveUi",
                detail: "{\"name\":\"LiveUi\"}",
                output: "",
                status: "running",
              });
            }
            return makeToolItem({
              id: "tool-stream-proxy",
              tool: "CallTool",
              summary: "LiveUi",
              detail: "{\"name\":\"LiveUi\"}",
              output: "Canvas Ready",
              status: "done",
            });
          }}
        />
      </View>
    </If>

    <If when={activeView() === "hero"}>
      <EmptyWorkspace store={store} themeStore={themeStore} uiExtensions={registry} />
    </If>

    <If when={activeView() === "status"}>
      <SessionStatusBar store={store} themeStore={themeStore} uiExtensions={registry} />
    </If>

    <If when={activeView() === "plugins"}>
      <ThemePicker
        section="plugins"
        store={themeStore}
        uiExtensions={registry}
        packages={packages}
        onChange={() => {}}
        onLanguageChange={() => {}}
        onTogglePackage={(plugin) => {
          packages.update((items) =>
            items.map((item) => (item.id === plugin.id ? { ...item, enabled: !item.enabled } : item)),
          );
        }}
        onRefreshPackages={() => {}}
        onInstallPlugin={async () => {}}
        onUninstallPlugin={(plugin) => {
          packages.update((items) => items.filter((item) => item.id !== plugin.id));
        }}
      />
    </If>
  </View>
));
