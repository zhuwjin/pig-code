import { Clipboard, Image, Scroll, Text, View, effect, openUrl, reduceMotion, signal, token } from "nsh";
import { Button, Dialog, Input, Switch } from "nsh/base";
import { DEFAULT_RELAY_URL } from "../../../../packages/client-core/relay-client";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { switchClasses } from "../ui/switch";
import { t } from "../i18n";
import type { DesktopConnectionController } from "../desktop-connection";
import { Icon } from "./icon";
import { LocalDaemonCard } from "./local-daemon-card";

export function StartupConnectDialog(props: {
  controller: DesktopConnectionController;
}) {
  const { controller } = props;
  const tab = signal<"local" | "relay" | "lan">(
    controller.pickerTab()
      ?? (controller.clientRelaySession() ? "relay" : controller.lanHosts().length > 0 ? "lan" : "local"),
  );
  const rememberLocal = signal(controller.startupMode() === "local");
  const relayUrl = signal(controller.clientRelaySession()?.relayUrl || DEFAULT_RELAY_URL);
  const showCustomServer = signal(false);
  const username = signal(controller.clientRelaySession()?.username || "");
  const password = signal("");
  const lanUrl = signal("");
  const lanToken = signal("");
  const lanName = signal("");
  const showManualLan = signal(false);
  const localError = signal("");

  const busy = () => controller.busy();
  const displayError = () => localError() || controller.error();

  effect(() => {
    const isRelay = tab() === "relay";
    const open = controller.pickerOpen();
    const signedIn = Boolean(controller.clientRelaySession());
    const url = relayUrl().trim();
    if (!open || !isRelay || signedIn || !/^https?:\/\/[^\s/]+/i.test(url)) {
      queueMicrotask(() => {
        if (controller.clientRelayProviders() !== null) controller.clientRelayProviders.set(null);
      });
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      if (!cancelled) void controller.fetchClientRelayProviders(url);
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  effect(() => {
    const pairing = controller.clientBrowserPairing();
    if (!pairing || !controller.pickerOpen() || controller.clientRelaySession()) return;
    let polling = false;
    const timer = setInterval(() => {
      if (polling) return;
      polling = true;
      void controller
        .pollClientBrowserSignInOnce()
        .then((status) => {
          if (status === "expired") {
            localError.set(t("settings.remote.device_code_expired"));
          }
        })
        .finally(() => {
          polling = false;
        });
    }, pairing.intervalSecs * 1000);
    return () => clearInterval(timer);
  });

  const allowPasswordRegister = () =>
    controller.clientRelayProviders()?.allow_password_registration !== false;

  const submitRelayPassword = async (authMode: "login" | "register") => {
    localError.set("");
    if (!relayUrl().trim() || !username().trim() || !password()) return;
    const ok = await controller.signInClientRelay(
      authMode,
      relayUrl().trim(),
      username().trim(),
      password(),
    );
    if (ok) password.set("");
  };

  const pasteLanLink = async () => {
    localError.set("");
    try {
      const text = (await Clipboard.readText()).trim();
      const parsed = controller.parseLanPairingText(text);
      if (!parsed) {
        localError.set(t("settings.remote.startup_lan_paste_invalid"));
        return;
      }
      lanUrl.set(parsed.url);
      lanToken.set(parsed.token);
      lanName.set(parsed.name);
      showManualLan.set(true);
    } catch {
      localError.set(t("settings.remote.startup_lan_paste_invalid"));
    }
  };

  const submitLan = async () => {
    localError.set("");
    if (!lanUrl().trim() || !lanToken().trim()) return;
    await controller.connectLanHost({
      url: lanUrl().trim(),
      token: lanToken().trim(),
      name: lanName().trim() || undefined,
    });
  };

  const sessionDisplayName = () => {
    const s = controller.clientRelaySession();
    return s?.displayName?.trim() || s?.username || "";
  };

  return (
    <Dialog
      open
      animation={reduceMotion() ? "none" : "fade"}
      accessibilityLabel={t("settings.remote.startup_title")}
      accessibilityDescription={t("settings.remote.startup_subtitle")}
      backdropClass="bg-black/55"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => {
        if (!open) controller.closePicker();
      }}
      testID="startup-connect-dialog"
      class="m-auto w-[520px] max-w-[94%] max-h-[86%] gap-4 rounded-xl border border-border bg-popover/95 p-5 shadow-2xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="flex-row items-start justify-between gap-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-3">
          <Icon name="pig" size={28} />
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-base font-semibold text-foreground">{t("settings.remote.startup_title")}</Text>
            <Text class="text-xs text-muted-foreground">{t("settings.remote.startup_subtitle")}</Text>
          </View>
        </View>
        <Button
          testID="startup-connect-close"
          accessibilityLabel={t("common.close")}
          class="h-7 w-7 shrink-0 items-center justify-center rounded-md hover:bg-accent"
          onPress={() => controller.closePicker()}
        >
          <Icon name="x" size={14} color={token("muted-foreground")} />
        </Button>
      </View>

      {/* Mode selector tabs */}
      <View class="flex-row gap-1 rounded-lg bg-muted p-1">
        {(
          [
            { id: "local", label: t("settings.remote.startup_tab_local"), icon: "terminal" },
            { id: "relay", label: t("settings.remote.startup_tab_relay"), icon: "globe" },
            { id: "lan", label: t("settings.remote.startup_tab_lan"), icon: "wifi" },
          ] as const
        ).map((item) => (
          <Button
            testID={`startup-tab-${item.id}`}
            class={
              tab() === item.id
                ? "flex-1 flex-row items-center justify-center gap-1.5 rounded-md bg-background py-1.5 shadow-sm"
                : "flex-1 flex-row items-center justify-center gap-1.5 rounded-md py-1.5 hover:bg-background/50"
            }
            onPress={() => {
              localError.set("");
              tab.set(item.id);
            }}
          >
            <Icon
              name={item.icon}
              size={13}
              color={tab() === item.id ? token("foreground") : token("muted-foreground")}
            />
            <Text
              class={
                tab() === item.id
                  ? "text-xs font-medium text-foreground"
                  : "text-xs text-muted-foreground"
              }
            >
              {item.label}
            </Text>
          </Button>
        ))}
      </View>

      <If when={displayError().length > 0}>
        <View testID="startup-connect-error" class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
          <Text style={{ userSelect: "text" }} class="text-xs text-destructive">{displayError()}</Text>
        </View>
      </If>

      <Scroll class="max-h-[420px]">
        <View class="gap-4">
          {/* Local Daemon Tab */}
          <If when={tab() === "local"}>
            <View class="gap-4 rounded-xl border border-border bg-card p-4">
              <View class="gap-1">
                <Text class="text-sm font-semibold text-foreground">{t("settings.remote.startup_local_title")}</Text>
                <Text class="text-xs leading-5 text-muted-foreground">{t("settings.remote.startup_local_desc")}</Text>
              </View>
              <LocalDaemonCard compact desktopConn={controller} />
              <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border/70 bg-background/60 px-3 py-2.5">
                <Text class="min-w-0 flex-1 text-xs text-foreground">
                  {t("settings.remote.startup_local_remember")}
                </Text>
                <Switch
                  testID="startup-remember-local"
                  accessibilityLabel={t("settings.remote.startup_local_remember")}
                  checked={rememberLocal()}
                  onChange={({ checked }) => rememberLocal.set(checked)}
                  {...switchClasses("md")}
                />
              </View>
              <Button
                testID="startup-start-local"
                disabled={busy()}
                class="items-center rounded-(--radius) bg-primary py-2.5 hover:opacity-90 disabled:opacity-40"
                onPress={() => void controller.startLocalDaemon(rememberLocal())}
              >
                <Text class="text-sm font-medium text-primary-foreground">
                  {t("settings.remote.startup_local_button")}
                </Text>
              </Button>
            </View>
          </If>

          {/* Pig Relay (Client-Only) Tab */}
          <If when={tab() === "relay"}>
            <View class="gap-3">
              <If when={!controller.clientRelaySession()}>
                <View class="gap-3 rounded-xl border border-border bg-card p-4">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote.startup_relay_desc")}</Text>

                  <View class="flex-row flex-wrap gap-2 pt-0.5">
                    <If when={Boolean(controller.clientRelayProviders()?.oauth.google)}>
                      <Button
                        testID="startup-relay-google"
                        disabled={busy() || !relayUrl().trim()}
                        class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent disabled:opacity-40"
                        onPress={() => void controller.signInClientRelayOAuth(relayUrl().trim(), "google")}
                      >
                        <Icon name="globe" size={14} color={token("foreground")} />
                        <Text class="text-xs font-medium text-foreground">{t("settings.remote.continue_google")}</Text>
                      </Button>
                    </If>
                    <If when={Boolean(controller.clientRelayProviders()?.oauth.github)}>
                      <Button
                        testID="startup-relay-github"
                        disabled={busy() || !relayUrl().trim()}
                        class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent disabled:opacity-40"
                        onPress={() => void controller.signInClientRelayOAuth(relayUrl().trim(), "github")}
                      >
                        <Icon name="github" size={14} color={token("foreground")} />
                        <Text class="text-xs font-medium text-foreground">{t("settings.remote.continue_github")}</Text>
                      </Button>
                    </If>
                    <Button
                      testID="startup-relay-browser"
                      disabled={busy() || !relayUrl().trim()}
                      class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent disabled:opacity-40"
                      onPress={() => void controller.startClientBrowserSignIn(relayUrl().trim())}
                    >
                      <Icon name="external-link" size={14} color={token("foreground")} />
                      <Text class="text-xs font-medium text-foreground">{t("settings.remote.sign_in_browser")}</Text>
                    </Button>
                  </View>

                  <If when={controller.clientBrowserPairing() !== null}>
                    <View class="gap-2 rounded-lg border border-border bg-muted/40 p-3">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.browser_waiting")}</Text>
                      <View class="flex-row items-center gap-2">
                        <Text class="font-mono text-base font-semibold text-foreground">
                          {controller.clientBrowserPairing()!.userCode}
                        </Text>
                        <Button
                          class="rounded border border-border px-2.5 py-1 hover:bg-accent"
                          onPress={() => void openUrl(controller.clientBrowserPairing()!.verificationUri).catch(() => {})}
                        >
                          <Text class="text-xs text-foreground">{t("settings.remote.open_browser_again")}</Text>
                        </Button>
                        <Button
                          class="rounded border border-border px-2.5 py-1 hover:bg-accent"
                          onPress={() => controller.cancelClientBrowserSignIn()}
                        >
                          <Text class="text-xs text-muted-foreground">{t("settings.remote.cancel_browser_sign_in")}</Text>
                        </Button>
                      </View>
                    </View>
                  </If>

                  <Text class="text-xs text-muted-foreground">{t("settings.remote.or_password")}</Text>
                  <View class="flex-row gap-2.5">
                    <View class="min-w-0 flex-1 gap-1">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.username")}</Text>
                      <Input
                        testID="startup-relay-username"
                        value={username()}
                        onChange={({ value }) => username.set(value)}
                        class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                      />
                    </View>
                    <View class="min-w-0 flex-1 gap-1">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.password")}</Text>
                      <Input
                        testID="startup-relay-password"
                        masked
                        value={password()}
                        onChange={({ value }) => password.set(value)}
                        onSubmit={() => void submitRelayPassword("login")}
                        class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                      />
                    </View>
                  </View>
                  <View class="flex-row items-center gap-2 pt-1">
                    <Button
                      testID="startup-relay-signin"
                      disabled={busy() || !relayUrl().trim() || !username().trim() || !password()}
                      class="rounded-(--radius) bg-primary px-4 py-2 hover:opacity-90 disabled:opacity-40"
                      onPress={() => void submitRelayPassword("login")}
                    >
                      <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.sign_in")}</Text>
                    </Button>
                    <If when={allowPasswordRegister()}>
                      <Button
                        testID="startup-relay-register"
                        disabled={busy() || !relayUrl().trim() || !username().trim() || !password()}
                        class="rounded-(--radius) border border-border px-4 py-2 hover:bg-accent disabled:opacity-40"
                        onPress={() => void submitRelayPassword("register")}
                      >
                        <Text class="text-sm text-foreground">{t("settings.remote.register")}</Text>
                      </Button>
                    </If>
                  </View>

                  <View class="gap-2 border-t border-border/70 pt-2.5">
                    <Button
                      testID="startup-relay-custom-server-toggle"
                      class="flex-row items-center justify-between gap-2 rounded-md py-1 hover:bg-accent/50"
                      onPress={() => showCustomServer.update((v) => !v)}
                    >
                      <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                        <Text class="text-xs text-muted-foreground">{t("settings.remote.custom_server")}</Text>
                        <Text class="font-mono text-[11px] text-muted-foreground/80">
                          {relayUrl().replace(/^https?:\/\//i, "")}
                        </Text>
                      </View>
                      <Icon
                        name={showCustomServer() ? "chevron-up" : "chevron-down"}
                        size={13}
                        color={token("muted-foreground")}
                      />
                    </Button>
                    <If when={showCustomServer()}>
                      <View class="gap-1.5">
                        <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.server_url")}</Text>
                        <Input
                          testID="startup-relay-url"
                          value={relayUrl()}
                          placeholder={t("settings.remote.server_url_placeholder")}
                          onChange={({ value }) => relayUrl.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                        />
                      </View>
                    </If>
                  </View>
                </View>
              </If>

              <If when={Boolean(controller.clientRelaySession())}>
                <View class="gap-3 rounded-xl border border-border bg-card p-4">
                  <View class="flex-row items-center justify-between gap-2">
                    <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                      <If when={Boolean(controller.clientRelaySession()?.avatarUrl)}>
                        <View class="h-9 w-9 shrink-0 overflow-hidden rounded-full border border-border bg-muted">
                          <Image
                            src={controller.clientRelaySession()!.avatarUrl!}
                            style={{ objectFit: "cover", width: 36, height: 36 }}
                          />
                        </View>
                      </If>
                      <If when={!controller.clientRelaySession()?.avatarUrl}>
                        <View class="h-9 w-9 shrink-0 items-center justify-center rounded-full border border-border bg-muted">
                          <Text class="text-xs font-semibold text-foreground">
                            {sessionDisplayName().slice(0, 2).toUpperCase() || "?"}
                          </Text>
                        </View>
                      </If>
                      <View class="min-w-0 flex-1">
                        <Text class="text-sm font-semibold text-foreground">{sessionDisplayName()}</Text>
                        <Text class="text-xs text-muted-foreground">
                          {controller.clientRelaySession()?.relayUrl || ""}
                        </Text>
                      </View>
                    </View>
                    <View class="flex-row items-center gap-1.5">
                      <Button
                        class="rounded border border-border px-2.5 py-1 hover:bg-accent"
                        onPress={() => void controller.refreshClientRelayDevices()}
                      >
                        <Text class="text-xs text-foreground">{t("settings.remote.refresh")}</Text>
                      </Button>
                      <Button
                        class="rounded border border-destructive/40 px-2.5 py-1 hover:bg-destructive/10"
                        onPress={() => void controller.signOutClientRelay()}
                      >
                        <Text class="text-xs text-destructive">{t("settings.remote.sign_out")}</Text>
                      </Button>
                    </View>
                  </View>

                  <If when={controller.clientRelayDevices().length === 0}>
                    <Text class="text-xs text-muted-foreground">{t("settings.remote.devices_empty")}</Text>
                  </If>
                  <View class="gap-2">
                    <Each of={controller.clientRelayDevices()} key={(d) => d.device_id}>
                      {(device) => (
                        <Button
                          testID={`startup-pick-device-${device().device_id}`}
                          disabled={!device().online || busy()}
                          class="flex-row items-center justify-between rounded-lg border border-border bg-background px-3 py-2.5 hover:bg-accent disabled:opacity-40"
                          onPress={() => void controller.connectClientRelayDevice(device())}
                        >
                          <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                            <Icon
                              name={device().online ? "wifi" : "wifi-off"}
                              size={14}
                              color={device().online ? token("primary") : token("muted-foreground")}
                            />
                            <View class="min-w-0 flex-1">
                              <Text class="text-sm font-medium text-foreground">{device().name}</Text>
                              <Text class="text-xs text-muted-foreground">
                                {`${device().os}/${device().arch} · ${device().online ? t("settings.remote.online") : t("settings.remote.offline")}`}
                              </Text>
                            </View>
                          </View>
                          <Text class="text-xs font-medium text-primary">{t("settings.remote.connect")}</Text>
                        </Button>
                      )}
                    </Each>
                  </View>
                </View>
              </If>
            </View>
          </If>

          {/* LAN Direct Tab */}
          <If when={tab() === "lan"}>
            <View class="gap-3 rounded-xl border border-border bg-card p-4">
              <Text class="text-xs text-muted-foreground">{t("settings.remote.startup_lan_desc")}</Text>
              <Button
                testID="startup-lan-paste"
                class="flex-row items-center justify-center gap-2 rounded-(--radius) bg-primary py-2.5 hover:opacity-90"
                onPress={() => void pasteLanLink()}
              >
                <Icon name="clipboard" size={14} color={token("primary-foreground")} />
                <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.startup_lan_paste")}</Text>
              </Button>

              <View class="gap-2.5 border-t border-border/70 pt-2.5">
                <Button
                  testID="startup-lan-manual-toggle"
                  class="flex-row items-center justify-between gap-2 rounded-md py-1 hover:bg-accent/50"
                  onPress={() => showManualLan.update((v) => !v)}
                >
                  <Text class="text-xs text-muted-foreground">{t("settings.remote.startup_lan_manual")}</Text>
                  <Icon
                    name={showManualLan() ? "chevron-up" : "chevron-down"}
                    size={13}
                    color={token("muted-foreground")}
                  />
                </Button>
                <If when={showManualLan()}>
                  <View class="gap-3">
                    <View class="gap-1.5">
                      <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.lan_ws_url")}</Text>
                      <Input
                        testID="startup-lan-url"
                        value={lanUrl()}
                        placeholder="ws://192.168.1.10:54321/"
                        onChange={({ value }) => lanUrl.set(value)}
                        class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                      />
                    </View>
                    <View class="flex-row gap-2.5">
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.lan_token")}</Text>
                        <Input
                          testID="startup-lan-token"
                          value={lanToken()}
                          onChange={({ value }) => lanToken.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                        />
                      </View>
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.device_name")}</Text>
                        <Input
                          testID="startup-lan-name"
                          value={lanName()}
                          placeholder={t("settings.remote.device_name_placeholder")}
                          onChange={({ value }) => lanName.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
                        />
                      </View>
                    </View>
                    <Button
                      testID="startup-lan-connect"
                      disabled={busy() || !lanUrl().trim() || !lanToken().trim()}
                      class="items-center rounded-(--radius) bg-primary py-2 hover:opacity-90 disabled:opacity-40"
                      onPress={() => void submitLan()}
                    >
                      <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.startup_lan_connect")}</Text>
                    </Button>
                  </View>
                </If>
              </View>

              <If when={controller.lanHosts().length > 0}>
                <View class="gap-2 border-t border-border pt-3">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.startup_lan_saved")}</Text>
                  <Each of={controller.lanHosts()} key={(h) => h.url}>
                    {(host) => (
                      <View class="flex-row items-center justify-between gap-2 rounded-lg border border-border bg-background px-3 py-2">
                        <Button
                          disabled={busy()}
                          class="min-w-0 flex-1 items-start"
                          onPress={() => void controller.connectLanHost(host())}
                        >
                          <Text class="text-sm font-medium text-foreground">{host().name}</Text>
                          <Text class="font-mono text-xs text-muted-foreground">{host().url}</Text>
                        </Button>
                        <Button
                          class="rounded border border-destructive/40 px-2 py-1 hover:bg-destructive/10"
                          onPress={() => void controller.removeLanHost(host().url)}
                        >
                          <Text class="text-xs text-destructive">{t("settings.remote.startup_lan_remove")}</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>
        </View>
      </Scroll>
    </Dialog>
  );
}
