import { Text, View } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { t } from "../../i18n";
import type { MessageKey } from "../../i18n";
import type { UiContext } from "../../ui-context";
import { DaemonRequiredGate } from "../daemon-required-overlay";
import { RemoteDevicesSettings } from "./remote-devices-settings";
import { RemoteSettings } from "./remote-settings";

export type HostsTabId = "devices" | "sync";

const HOSTS_TABS: { id: HostsTabId; labelKey: MessageKey }[] = [
  { id: "devices", labelKey: "settings.hosts.tab.devices" },
  { id: "sync", labelKey: "settings.hosts.tab.sync" },
];

export function HostsSettings(props: UiContext & {
  tab: HostsTabId;
  onSelectTab: (tab: HostsTabId) => void;
  onOpenLocalDaemonSettings?: () => void;
}) {
  return (
    <View testID="hosts-settings" class="min-h-0 flex-1 bg-background">
      <View class="border-b border-border px-6 pt-4">
        <Tabs class="flex-row items-center gap-1">
          <Each of={HOSTS_TABS} key={(item) => item.id}>
            {(item) => {
              const selected = () => props.tab === item().id;
              return (
                <Tab
                  testID={`hosts-tab-${item().id}`}
                  selected={selected()}
                  class={`border-b-2 px-3 pb-2.5 pt-1 ${selected() ? "border-primary" : "border-transparent hover:border-border"}`}
                  onPress={() => props.onSelectTab(item().id)}
                >
                  <Text class={selected() ? "text-sm text-foreground" : "text-sm text-muted-foreground"}>
                    {t(item().labelKey)}
                  </Text>
                </Tab>
              );
            }}
          </Each>
        </Tabs>
      </View>
      <View class="min-h-0 flex-1">
        <If when={props.tab === "devices"}>
          <DaemonRequiredGate
            store={props.store}
            themeStore={props.themeStore}
            desktopConn={props.desktopConn}
            onOpenLocalDaemonSettings={props.onOpenLocalDaemonSettings}
          >
            <RemoteDevicesSettings {...props} />
          </DaemonRequiredGate>
        </If>
        <If when={props.tab === "sync"}><RemoteSettings {...props} /></If>
      </View>
    </View>
  );
}
