import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import {
  SettingsPage,
  type ExtensionsTabId,
  type HostsTabId,
  type SecurityTabId,
  type SettingsPageId,
} from "../app/components/settings/settings-page";
import { DesktopConnectionController } from "../app/desktop-connection";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const store = new AgentStore(true);
const themeStore = new ThemeStore();
const desktopConn = new DesktopConnectionController(store, { memorySecrets: true });

desktopConn.phase.set("picker");
desktopConn.mode.set("none");
store.connectionState.set("disconnected");
store.connectionError.set(
  "pig-daemon is not installed on this machine. Download it from Pig Code (Local Daemon tab or Settings -> General), install it into ~/.pigcode/bin, or connect to a remote host.",
);
store.usageError.set(store.connectionError());

const page = signal<SettingsPageId>("usage");
const extensionsTab = signal<ExtensionsTabId>("mcp");
const hostsTab = signal<HostsTabId>("devices");
const securityTab = signal<SecurityTabId>("sandbox");
const lastPickerTab = signal<string>("(none)");
const lastAction = signal<string>("(none)");

desktopConn.openPicker = (preferredTab) => {
  lastPickerTab.set(preferredTab ?? "default");
  desktopConn.pickerTab.set(preferredTab ?? null);
};
desktopConn.reconnectOrStart = async () => {
  lastAction.set("reconnect");
  return true;
};
store.fetchUsageReport = async () => null;
store.fetchUsageRequestLog = async () => null;

mount(() => (
  <View class="h-[800px] w-[1120px] flex-row bg-background">
    <View class="w-44 gap-2 border-r border-border p-3">
      <Button testID="nav-usage" class="rounded border border-border px-2 py-1" onPress={() => page.set("usage")}>
        <Text class="text-xs text-foreground">Usage</Text>
      </Button>
      <Button testID="nav-general" class="rounded border border-border px-2 py-1" onPress={() => page.set("general")}>
        <Text class="text-xs text-foreground">General</Text>
      </Button>
      <Button testID="nav-hosts" class="rounded border border-border px-2 py-1" onPress={() => { hostsTab.set("devices"); page.set("hosts"); }}>
        <Text class="text-xs text-foreground">Hosts</Text>
      </Button>
      <Button
        testID="sim-disconnected"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          desktopConn.mode.set("lan");
          store.connectionState.set("disconnected");
          store.connectionError.set("ECONNREFUSED 127.0.0.1:60375");
          desktopConn.error.set("ECONNREFUSED 127.0.0.1:60375");
        }}
      >
        <Text class="text-xs text-foreground">Sim Disconnected</Text>
      </Button>
      <Button
        testID="sim-connected"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          store.connectionState.set("connected");
          store.connectionError.set("");
          store.usageError.set("");
          desktopConn.error.set("");
          desktopConn.phase.set("connected");
        }}
      >
        <Text class="text-xs text-foreground">Sim Connected</Text>
      </Button>
      <Text testID="debug-page" class="text-[11px] text-muted-foreground">{`PAGE:${page()}`}</Text>
      <Text testID="debug-picker-tab" class="text-[11px] text-muted-foreground">{`PICKER:${lastPickerTab()}`}</Text>
      <Text testID="debug-action" class="text-[11px] text-muted-foreground">{`ACTION:${lastAction()}`}</Text>
    </View>
    <View class="min-w-0 flex-1">
      <SettingsPage
        store={store}
        themeStore={themeStore}
        desktopConn={desktopConn}
        page={page()}
        extensionsTab={extensionsTab()}
        hostsTab={hostsTab()}
        securityTab={securityTab()}
        onSelectExtensionsTab={(tab) => extensionsTab.set(tab)}
        onSelectHostsTab={(tab) => hostsTab.set(tab)}
        onSelectSecurityTab={(tab) => securityTab.set(tab)}
        onOpenLocalDaemonSettings={() => page.set("general")}
      />
    </View>
  </View>
));
