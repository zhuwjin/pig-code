import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import { appShortcuts } from "../app/shortcuts";
import { SearchPopup, type AppPaletteAction } from "../app/components/search-popup";
import { QuickOpenPopup } from "../app/components/quick-open-popup";
import { ShortcutsCheatSheetDialog, ShortcutsSettingsSection } from "../app/components/shortcuts-ui";
import { ExtensionsSettings } from "../app/components/settings/extensions-settings";
import { SecuritySettings } from "../app/components/settings/security-settings";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

store.config.set({
  providers: [],
  default_provider: "",
  default_model: "",
  hooks: {
    enabled: true,
    timeout_ms: 60000,
    max_output_bytes: 32768,
    session_start: [],
    user_prompt_submit: [],
    pre_tool_use: [],
    permission_request: [],
    post_tool_use: [],
    post_tool_use_failure: [],
    stop: [],
  },
  sandbox: {
    enabled: true,
    allow_degraded: false,
    deny_read: [],
  },
  security: {
    trusted_projects: [],
  },
});
store.saveConfig = (next) => {
  store.config.set(next);
  return true;
};
store.permissionsState.set({
  user: { allow: [], deny: [], path: "/tmp/permissions.toml" },
  project: null,
  project_trusted: false,
});
store.refreshPermissions = async () => store.permissionsState();
store.saveUserPermissions = async (allow, deny) => {
  const saved = { allow, deny, path: "/tmp/permissions.toml" };
  store.permissionsState.set({ user: saved, project: null, project_trusted: false });
  return saved;
};
store.searchFiles = (query) => {
  const all = ["src/main.rs", "apps/desktop/app/view.tsx", "README.md"];
  const q = query.trim().toLowerCase();
  store.fileSearchResults.set({
    query,
    results: q ? all.filter((f) => f.toLowerCase().includes(q)) : all,
  });
};

const activeView = signal<"none" | "palette" | "quick-open" | "shortcuts" | "hooks" | "security">("palette");
const lastAction = signal("");
const previewedFile = signal("");

const actions: AppPaletteAction[] = [
  {
    id: "toggle-terminal",
    title: "显示 / 隐藏底部终端",
    keywords: "terminal",
    shortcut: appShortcuts.bindingFor("toggle_terminal"),
    run: () => lastAction.set("terminal-toggled"),
  },
  {
    id: "open-usage",
    title: "打开设置：用量与费用",
    keywords: "usage billing",
    run: () => lastAction.set("usage-opened"),
  },
];

mount(() => (
  <View class="h-full w-full bg-background p-4">
    <View class="mb-3 flex-row items-center gap-2">
      <Button testID="nav-palette" onPress={() => activeView.set("palette")}>
        <Text class="text-xs">palette</Text>
      </Button>
      <Button testID="nav-quick-open" onPress={() => activeView.set("quick-open")}>
        <Text class="text-xs">quick-open</Text>
      </Button>
      <Button testID="nav-shortcuts" onPress={() => activeView.set("shortcuts")}>
        <Text class="text-xs">shortcuts</Text>
      </Button>
      <Button testID="nav-hooks" onPress={() => activeView.set("hooks")}>
        <Text class="text-xs">hooks</Text>
      </Button>
      <Button testID="nav-security" onPress={() => activeView.set("security")}>
        <Text class="text-xs">security</Text>
      </Button>
      <Text testID="status-action" class="text-xs">{`action:${lastAction()}`}</Text>
      <Text testID="status-preview" class="text-xs">{`preview:${previewedFile()}`}</Text>
      <Text testID="status-draft-files" class="text-xs">{`attached:${store.draftFiles().join(",")}`}</Text>
    </View>

    <If when={activeView() === "palette"}>
      <SearchPopup
        store={store}
        themeStore={themeStore}
        actions={actions}
        onClose={() => activeView.set("none")}
      />
    </If>

    <If when={activeView() === "quick-open"}>
      <QuickOpenPopup
        store={store}
        themeStore={themeStore}
        onClose={() => activeView.set("none")}
        onOpenPreview={(path) => previewedFile.set(path)}
      />
    </If>

    <If when={activeView() === "shortcuts"}>
      <View class="gap-4">
        <ShortcutsSettingsSection />
        <ShortcutsCheatSheetDialog onClose={() => {}} onOpenSettings={() => {}} />
      </View>
    </If>

    <If when={activeView() === "hooks"}>
      <ExtensionsSettings
        store={store}
        themeStore={themeStore}
        tab="hooks"
        onSelectTab={() => {}}
      />
    </If>

    <If when={activeView() === "security"}>
      <SecuritySettings store={store} themeStore={themeStore} />
    </If>
  </View>
));
