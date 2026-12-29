import { effect, signal, Text, token, View } from "nsh";
import type { JSX } from "nsh";
import { Button } from "nsh/base";
import { getLocalDaemonStatus } from "../daemon-client";
import type { DesktopConnectionController } from "../desktop-connection";
import { t } from "../i18n";
import type { AgentStore } from "../store";
import type { ThemeStore } from "../theme";
import { FLOATING_GLASS_STYLE } from "../ui/glass";
import { ActivityOrb } from "./activity-orb";
import { Icon } from "./icon";

export function isDaemonMissingError(message: string): boolean {
  if (!message) return false;
  return /pig-daemon is not installed|daemon binary not found/i.test(message);
}

export interface DaemonRequiredGateProps {
  store: AgentStore;
  themeStore: ThemeStore;
  desktopConn?: DesktopConnectionController;
  /** Whether the wrapped view requires an active daemon connection (default: true). */
  required?: boolean;
  /** Navigate directly to Settings -> General scrolled to the Local Daemon section. */
  onOpenLocalDaemonSettings?: () => void;
  /** Optional override for tests so they do not depend on host binary installation state. */
  localInstalledOverride?: boolean | null;
  children: JSX.Element;
}

export function DaemonRequiredGate(props: DaemonRequiredGateProps) {
  const localInstalled = signal<boolean | null>(props.localInstalledOverride ?? null);

  const connState = () => props.store.connectionState();
  const locked = () =>
    props.required !== false
    && Boolean(props.desktopConn)
    && connState() !== "connected";

  let probeNonce = 0;
  effect(() => {
    const isLocked = locked();
    const pickerOpen = props.desktopConn?.pickerOpen() ?? false;
    if (props.localInstalledOverride !== undefined) {
      queueMicrotask(() => localInstalled.set(props.localInstalledOverride ?? null));
      return;
    }
    if (!isLocked || pickerOpen) return;
    probeNonce += 1;
    const current = probeNonce;
    queueMicrotask(() => {
      void getLocalDaemonStatus()
        .then((status) => {
          if (probeNonce === current) localInstalled.set(status.installed);
        })
        .catch(() => {
          // Ignore probe errors on unsupported environments.
        });
    });
  });

  const isConnecting = () => {
    const state = connState();
    return (
      state === "connecting"
      || state === "reconnecting"
      || Boolean(props.desktopConn?.busy())
      || props.desktopConn?.phase() === "probing"
    );
  };

  const rawError = () =>
    props.desktopConn?.error()
    || props.store.connectionError()
    || props.store.usageError()
    || props.store.globalError()
    || "";

  const isRemoteMode = () => {
    const mode = props.desktopConn?.mode();
    return mode === "remote" || mode === "lan";
  };

  const isMissingDaemon = () => {
    if (isConnecting()) return false;
    if (isDaemonMissingError(rawError())) return true;
    return localInstalled() === false && !isRemoteMode();
  };

  const detailError = () => {
    if (isConnecting() || isMissingDaemon()) return "";
    return rawError().trim();
  };

  const handleInstallLocal = () => {
    if (props.onOpenLocalDaemonSettings) {
      props.onOpenLocalDaemonSettings();
      return;
    }
    props.desktopConn?.openPicker("local");
  };

  return (
    <View class="relative min-h-0 min-w-0 flex-1 overflow-hidden">
      <View
        testID="daemon-required-content"
        class="min-h-0 min-w-0 flex-1"
        style={locked() ? { pointerEvents: "none", opacity: 0.42, filter: "blur(3px)" } : undefined}
        importantForAccessibility={locked() ? "no-hide-descendants" : "yes"}
      >
        {props.children}
      </View>

      <If when={locked()}>
        <View
          testID="daemon-required-overlay"
          class="absolute inset-0 z-30 items-center justify-center bg-background/55 px-6 py-8"
          style={{ backdropFilter: "blur(10px)" }}
        >
          <View
            testID="daemon-required-card"
            class="w-full max-w-[440px] items-center gap-4 rounded-2xl border border-border bg-popover/92 p-6 shadow-2xl"
            style={FLOATING_GLASS_STYLE}
          >
            <If when={isConnecting()}>
              <View class="h-12 w-12 items-center justify-center rounded-2xl border border-primary/25 bg-primary/10">
                <ActivityOrb variant="connecting" size={22} themeStore={props.themeStore} />
              </View>
              <View class="items-center gap-1.5">
                <Text testID="daemon-required-title" class="text-center text-base font-semibold text-foreground">
                  {t("daemon_gate.connecting_title")}
                </Text>
                <Text class="text-center text-xs leading-5 text-muted-foreground">
                  {t("daemon_gate.connecting_desc")}
                </Text>
              </View>
              <View class="flex-row flex-wrap items-center justify-center gap-2.5 pt-1">
                <Button
                  testID="daemon-gate-switch-host"
                  class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent"
                  onPress={() => props.desktopConn?.openPicker()}
                >
                  <Icon name="plug" size={14} color={token("foreground")} />
                  <Text class="text-xs font-medium text-foreground">{t("daemon_gate.switch_host")}</Text>
                </Button>
              </View>
            </If>

            <If when={!isConnecting() && isMissingDaemon()}>
              <View class="h-12 w-12 items-center justify-center rounded-2xl border border-warning/30 bg-warning/10">
                <Icon name="download" size={22} color={token("warning")} />
              </View>
              <View class="items-center gap-1.5">
                <Text testID="daemon-required-title" class="text-center text-base font-semibold text-foreground">
                  {t("daemon_gate.missing_title")}
                </Text>
                <Text class="text-center text-xs leading-5 text-muted-foreground">
                  {t("daemon_gate.missing_desc")}
                </Text>
              </View>
              <View class="flex-row flex-wrap items-center justify-center gap-2.5 pt-1">
                <Button
                  testID="daemon-gate-install"
                  class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-4 py-2 hover:opacity-90"
                  onPress={handleInstallLocal}
                >
                  <Icon name="download" size={14} color={token("primary-foreground")} />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("daemon_gate.install_local")}
                  </Text>
                </Button>
                <Button
                  testID="daemon-gate-connect-remote"
                  class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent"
                  onPress={() => props.desktopConn?.openPicker("relay")}
                >
                  <Icon name="globe" size={14} color={token("foreground")} />
                  <Text class="text-xs font-medium text-foreground">
                    {t("daemon_gate.connect_remote")}
                  </Text>
                </Button>
              </View>
            </If>

            <If when={!isConnecting() && !isMissingDaemon()}>
              <View class="h-12 w-12 items-center justify-center rounded-2xl border border-destructive/30 bg-destructive/10">
                <Icon name="wifi-off" size={22} color={token("destructive")} />
              </View>
              <View class="items-center gap-1.5">
                <Text testID="daemon-required-title" class="text-center text-base font-semibold text-foreground">
                  {t("daemon_gate.disconnected_title")}
                </Text>
                <Text class="text-center text-xs leading-5 text-muted-foreground">
                  {t("daemon_gate.disconnected_desc")}
                </Text>
              </View>
              <If when={detailError().length > 0}>
                <View
                  testID="daemon-required-error"
                  class="w-full rounded-lg border border-destructive/35 bg-destructive/10 px-3 py-2"
                >
                  <Text
                    style={{ userSelect: "text", numberOfLines: 4 }}
                    class="text-center text-xs leading-5 text-destructive"
                  >
                    {detailError()}
                  </Text>
                </View>
              </If>
              <View class="flex-row flex-wrap items-center justify-center gap-2.5 pt-1">
                <Button
                  testID="daemon-gate-retry"
                  class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-4 py-2 hover:opacity-90"
                  onPress={() => void props.desktopConn?.reconnectOrStart()}
                >
                  <Icon name="refresh-cw" size={14} color={token("primary-foreground")} />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t(isRemoteMode() ? "daemon_gate.reconnect" : "daemon_gate.start_local")}
                  </Text>
                </Button>
                <Button
                  testID="daemon-gate-switch-host"
                  class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent"
                  onPress={() => props.desktopConn?.openPicker()}
                >
                  <Icon name="plug" size={14} color={token("foreground")} />
                  <Text class="text-xs font-medium text-foreground">
                    {t("daemon_gate.switch_host")}
                  </Text>
                </Button>
              </View>
              <If when={Boolean(props.onOpenLocalDaemonSettings)}>
                <Button
                  testID="daemon-gate-open-general"
                  class="rounded-md px-2 py-1 hover:bg-accent"
                  onPress={() => props.onOpenLocalDaemonSettings?.()}
                >
                  <Text class="text-xs text-muted-foreground">
                    {t("daemon_gate.manage_local_daemon")}
                  </Text>
                </Button>
              </If>
            </If>
          </View>
        </View>
      </If>
    </View>
  );
}
