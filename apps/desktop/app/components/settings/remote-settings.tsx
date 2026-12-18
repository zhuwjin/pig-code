import { Clipboard, Image, Scroll, Text, View, effect, openUrl, signal, token } from "nsh";
import { Button, Input } from "nsh/base";
import { qrSvgDataUrl } from "../../../../../packages/client-core/qr";
import { DEFAULT_RELAY_URL, appendOAuthProviderHint } from "../../../../../packages/client-core/relay-client";
import { t } from "../../i18n";
import type {
  DeviceCodeStartResponse,
  RelayAuthProviders,
  RelayDeviceInfo,
} from "../../daemon-client";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";

export function RemoteSettings(props: UiContext) {
  const { store, desktopConn } = props;
  const serverUrl = signal(store.relayStatus()?.relay_url || DEFAULT_RELAY_URL);
  const showCustomServer = signal(false);
  const deviceName = signal("");
  const username = signal("");
  const password = signal("");
  const approveCode = signal("");
  const approveMessage = signal("");
  const pairing = signal<DeviceCodeStartResponse | null>(null);
  const pairingUrl = signal("");
  const pairingNotice = signal("");
  const autoPolling = signal(false);
  const providers = signal<RelayAuthProviders | null>(null);
  const lanCopied = signal("");
  const isClientOnly = () => Boolean(desktopConn && !desktopConn.localDaemonRunning());
  effect(() => {
    if (isClientOnly()) return;
    queueMicrotask(() => {
      void store.refreshLanStatus();
    });
  });

  const status = () => store.relayStatus();
  const lan = () => store.lanStatus();
  const busy = () => store.relayBusy() || store.switchingDevice();
  const activeDevice = () => store.activeDevice();

  effect(() => {
    const configured = Boolean(status()?.configured);
    const url = serverUrl().trim();
    if (configured || !/^https?:\/\/[^\s/]+/i.test(url)) {
      queueMicrotask(() => {
        if (providers() !== null) providers.set(null);
      });
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      void store.relayProviders(url).then((res) => {
        if (!cancelled) providers.set(res);
      });
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  const submitAuth = async (mode: "login" | "register") => {
    const url = serverUrl().trim();
    const user = username().trim();
    const pass = password();
    if (!url || !user || !pass) return;
    const ok = mode === "register"
      ? await store.relayRegister(url, user, pass, deviceName().trim() || undefined)
      : await store.relayLogin(url, user, pass, deviceName().trim() || undefined);
    if (ok) {
      password.set("");
      pairing.set(null);
      pairingUrl.set("");
      autoPolling.set(false);
      pairingNotice.set("");
    }
  };

  const startDeviceCode = async (openBrowser = false, provider?: "google" | "github") => {
    const url = serverUrl().trim();
    if (!url) return;
    pairingNotice.set("");
    const challenge = await store.relayDeviceStart(url, deviceName().trim() || undefined);
    if (challenge) {
      const targetUrl = appendOAuthProviderHint(challenge.verification_uri, provider);
      pairing.set(challenge);
      pairingUrl.set(targetUrl);
      autoPolling.set(openBrowser);
      pairingNotice.set(
        openBrowser ? t("settings.remote.browser_waiting") : t("settings.remote.device_code_pending"),
      );
      if (openBrowser) {
        void openUrl(targetUrl).catch(() => {});
      }
    }
  };

  const cancelPairing = () => {
    pairing.set(null);
    pairingUrl.set("");
    autoPolling.set(false);
    pairingNotice.set("");
  };

  const pollDeviceCode = async () => {
    const current = pairing();
    if (!current) return;
    const res = await store.relayDevicePoll(
      serverUrl().trim(),
      current.device_code,
      deviceName().trim() || undefined,
    );
    if (!res) return;
    if (res.status === "approved") {
      cancelPairing();
    } else if (res.status === "expired") {
      pairing.set(null);
      pairingUrl.set("");
      autoPolling.set(false);
      pairingNotice.set(t("settings.remote.device_code_expired"));
    } else {
      pairingNotice.set(
        autoPolling() ? t("settings.remote.browser_waiting") : t("settings.remote.device_code_pending"),
      );
    }
  };

  effect(() => {
    const current = pairing();
    if (!current || !autoPolling() || status()?.configured) return;
    const intervalMs = Math.max(2000, (current.interval_secs || 2) * 1000);
    const timer = setInterval(() => {
      if (!store.relayBusy()) {
        void pollDeviceCode();
      }
    }, intervalMs);
    return () => clearInterval(timer);
  });

  const allowPasswordRegister = () => providers()?.allow_password_registration !== false;
  const accountDisplayName = () => status()?.display_name?.trim() || status()?.username || "";
  const accountInitials = () => accountDisplayName().slice(0, 2).toUpperCase() || "?";

  const submitApprove = async () => {
    const code = approveCode().trim();
    if (!code) return;
    approveMessage.set("");
    const ok = await store.relayApproveCode(code);
    if (ok) {
      approveCode.set("");
      approveMessage.set(t("settings.remote.approve_success"));
    }
  };

  const isDeviceActive = (device: RelayDeviceInfo): boolean => {
    const active = activeDevice();
    if (active) return active.device_id === device.device_id;
    return status()?.device_id === device.device_id;
  };

  return (
    <View testID="remote-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.remote.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.remote.description")}</Text>
            <Text class="text-xs text-muted-foreground">{t("settings.remote.privacy_note")}</Text>
          </View>

          <If when={store.relayError().length > 0}>
            <View testID="remote-error" class="flex-row items-start gap-2 rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3">
              <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-xs text-destructive">{store.relayError()}</Text>
              <Button
                testID="remote-error-dismiss"
                accessibilityLabel={t("common.close")}
                class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
                onPress={() => store.relayError.set("")}
              >
                <Icon name="x" size={12} color={token("destructive")} />
              </Button>
            </View>
          </If>

          <If when={isClientOnly()}>
            <View testID="remote-client-only-card" class="gap-4 rounded-xl border border-border p-4">
              <View class="flex-row items-center justify-between gap-4">
                <View class="min-w-0 flex-1 gap-1">
                  <View class="flex-row items-center gap-2">
                    <Text class="rounded-full bg-primary/15 px-2 py-0.5 text-[11px] font-medium text-primary">
                      {t("settings.remote.client_only_badge")}
                    </Text>
                  </View>
                  <Text class="text-xs text-muted-foreground">{t("settings.remote.client_only_notice")}</Text>
                </View>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID="remote-client-open-picker"
                    class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent"
                    onPress={() => desktopConn?.openPicker()}
                  >
                    <Text class="text-xs text-foreground">{t("settings.remote.open_connection_picker")}</Text>
                  </Button>
                  <Button
                    testID="remote-client-start-local"
                    disabled={desktopConn?.busy()}
                    class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                    onPress={() => void desktopConn?.startLocalDaemon()}
                  >
                    <Text class="text-xs font-medium text-primary-foreground">{t("settings.remote.start_local_daemon")}</Text>
                  </Button>
                </View>
              </View>

              <If when={Boolean(desktopConn?.clientRelaySession())}>
                <View class="gap-3 border-t border-border pt-3">
                  <View class="flex-row items-center justify-between gap-3">
                    <View class="min-w-0 flex-1 flex-row items-center gap-3">
                      <If when={Boolean(desktopConn?.clientRelaySession()?.avatarUrl)}>
                        <View class="h-9 w-9 shrink-0 overflow-hidden rounded-full border border-border bg-muted">
                          <Image
                            src={desktopConn!.clientRelaySession()!.avatarUrl!}
                            style={{ objectFit: "cover", width: 36, height: 36 }}
                          />
                        </View>
                      </If>
                      <If when={!desktopConn?.clientRelaySession()?.avatarUrl}>
                        <View class="h-9 w-9 shrink-0 items-center justify-center rounded-full border border-border bg-muted">
                          <Text class="text-xs font-semibold text-foreground">
                            {(desktopConn?.clientRelaySession()?.displayName || desktopConn?.clientRelaySession()?.username || "?").slice(0, 2).toUpperCase()}
                          </Text>
                        </View>
                      </If>
                      <View class="min-w-0 flex-1">
                        <Text class="text-sm font-semibold text-foreground">
                          {desktopConn?.clientRelaySession()?.displayName || desktopConn?.clientRelaySession()?.username || ""}
                        </Text>
                        <Text class="text-xs text-muted-foreground">
                          {desktopConn?.clientRelaySession()?.relayUrl || ""}
                        </Text>
                      </View>
                    </View>
                    <View class="flex-row items-center gap-2">
                      <Button
                        class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                        onPress={() => void desktopConn?.refreshClientRelayDevices()}
                      >
                        <Text class="text-xs text-foreground">{t("settings.remote.refresh")}</Text>
                      </Button>
                      <Button
                        class="rounded-(--radius) border border-destructive/40 px-2.5 py-1 hover:bg-destructive/10"
                        onPress={() => void desktopConn?.signOutClientRelay()}
                      >
                        <Text class="text-xs text-destructive">{t("settings.remote.sign_out")}</Text>
                      </Button>
                    </View>
                  </View>

                  <View class="gap-2">
                    <Each of={desktopConn!.clientRelayDevices()} key={(d) => d.device_id}>
                      {(device) => (
                        <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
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
                          <If when={store.activeDevice()?.device_id === device().device_id}>
                            <Text class="rounded bg-primary/15 px-2 py-0.5 text-xs font-medium text-primary">
                              {t("settings.remote.active")}
                            </Text>
                          </If>
                          <If when={store.activeDevice()?.device_id !== device().device_id}>
                            <Button
                              disabled={!device().online || desktopConn?.busy()}
                              class="rounded-(--radius) border border-border px-3 py-1 hover:bg-accent disabled:opacity-40"
                              onPress={() => void desktopConn?.connectClientRelayDevice(device())}
                            >
                              <Text class="text-xs text-foreground">{t("settings.remote.connect")}</Text>
                            </Button>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </View>
              </If>
            </View>
          </If>

          <If when={!isClientOnly() && !status()?.configured}>
            <View testID="remote-auth-card" class="gap-4 rounded-xl border border-border p-4">
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.device_name")}</Text>
                <Input
                  testID="remote-device-name"
                  value={deviceName()}
                  placeholder={t("settings.remote.device_name_placeholder")}
                  onChange={({ value }) => deviceName.set(value)}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
                />
              </View>
              <View class="gap-2 pt-1">
                <View class="flex-row flex-wrap items-center gap-2">
                  <If when={Boolean(providers()?.oauth.google)}>
                    <Button
                      testID="remote-oauth-google"
                      disabled={busy() || !serverUrl().trim()}
                      class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent disabled:opacity-40"
                      onPress={() => void startDeviceCode(true, "google")}
                    >
                      <Icon name="globe" size={14} color={token("foreground")} />
                      <Text class="text-sm font-medium text-foreground">{t("settings.remote.continue_google")}</Text>
                    </Button>
                  </If>
                  <If when={Boolean(providers()?.oauth.github)}>
                    <Button
                      testID="remote-oauth-github"
                      disabled={busy() || !serverUrl().trim()}
                      class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent disabled:opacity-40"
                      onPress={() => void startDeviceCode(true, "github")}
                    >
                      <Icon name="github" size={14} color={token("foreground")} />
                      <Text class="text-sm font-medium text-foreground">{t("settings.remote.continue_github")}</Text>
                    </Button>
                  </If>
                  <Button
                    testID="remote-browser-sign-in"
                    disabled={busy() || !serverUrl().trim()}
                    class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent disabled:opacity-40"
                    onPress={() => void startDeviceCode(true)}
                  >
                    <Icon name="external-link" size={14} color={token("foreground")} />
                    <Text class="text-sm font-medium text-foreground">{t("settings.remote.sign_in_browser")}</Text>
                  </Button>
                </View>
                <Text class="text-xs text-muted-foreground">{t("settings.remote.or_password")}</Text>
              </View>
              <View class="flex-row gap-3">
                <View class="min-w-0 flex-1 gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.username")}</Text>
                  <Input
                    testID="remote-username"
                    value={username()}
                    onChange={({ value }) => username.set(value)}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
                <View class="min-w-0 flex-1 gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.remote.password")}</Text>
                  <Input
                    testID="remote-password"
                    masked
                    value={password()}
                    onChange={({ value }) => password.set(value)}
                    onSubmit={() => void submitAuth("login")}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row items-center gap-2 pt-1">
                <Button
                  testID="remote-sign-in"
                  disabled={busy() || !serverUrl().trim() || !username().trim() || !password()}
                  class="rounded-(--radius) bg-primary px-4 py-2 hover:opacity-90 disabled:opacity-40"
                  onPress={() => void submitAuth("login")}
                >
                  <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.sign_in")}</Text>
                </Button>
                <If when={allowPasswordRegister()}>
                  <Button
                    testID="remote-register"
                    disabled={busy() || !serverUrl().trim() || !username().trim() || !password()}
                    class="rounded-(--radius) border border-border px-4 py-2 hover:bg-accent disabled:opacity-40"
                    onPress={() => void submitAuth("register")}
                  >
                    <Text class="text-sm text-foreground">{t("settings.remote.register")}</Text>
                  </Button>
                </If>
              </View>
              <View class="gap-2 border-t border-border/70 pt-3">
                <Button
                  testID="remote-server-url-toggle"
                  class="flex-row items-center justify-between gap-2 rounded-md py-1 hover:bg-accent/50"
                  onPress={() => showCustomServer.update((v) => !v)}
                >
                  <View class="min-w-0 flex-1 flex-row items-center gap-2">
                    <Text class="text-xs text-muted-foreground">{t("settings.remote.custom_server")}</Text>
                    <Text class="font-mono text-[11px] text-muted-foreground/80">
                      {serverUrl().replace(/^https?:\/\//i, "")}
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
                      testID="remote-server-url"
                      value={serverUrl()}
                      placeholder={t("settings.remote.server_url_placeholder")}
                      onChange={({ value }) => serverUrl.set(value)}
                      class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                    />
                  </View>
                </If>
              </View>
            </View>

            <View testID="remote-device-code-card" class="gap-3 rounded-xl border border-border p-4">
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">{t("settings.remote.device_code_title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.remote.device_code_description")}</Text>
              </View>
              <If when={pairing() !== null}>
                <View class="gap-2 rounded-lg border border-border bg-muted/40 p-3">
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.remote.device_code_prompt", { url: pairing()!.verification_uri })}
                  </Text>
                  <View class="flex-row items-center gap-3">
                    <Text testID="remote-user-code" class="font-mono text-lg font-semibold text-foreground">
                      {pairing()!.user_code}
                    </Text>
                    <Button
                      class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                      onPress={() => void Clipboard.writeText(pairing()!.user_code)}
                    >
                      <Text class="text-xs text-foreground">{t("common.copy")}</Text>
                    </Button>
                    <Button
                      class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                      onPress={() => void openUrl(pairingUrl() || pairing()!.verification_uri).catch(() => {})}
                    >
                      <Text class="text-xs text-foreground">{t("settings.remote.open_browser_again")}</Text>
                    </Button>
                    <Button
                      class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                      onPress={() => cancelPairing()}
                    >
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.cancel_browser_sign_in")}</Text>
                    </Button>
                  </View>
                  <If when={pairingNotice().length > 0}>
                    <Text class="text-xs text-muted-foreground">{pairingNotice()}</Text>
                  </If>
                </View>
              </If>
              <View class="flex-row items-center gap-2">
                <Button
                  testID="remote-start-device-code"
                  disabled={busy() || !serverUrl().trim()}
                  class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent disabled:opacity-40"
                  onPress={() => void startDeviceCode(false)}
                >
                  <Text class="text-sm text-foreground">{t("settings.remote.start_device_code")}</Text>
                </Button>
                <If when={pairing() !== null}>
                  <Button
                    testID="remote-poll-device-code"
                    disabled={busy()}
                    class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                    onPress={() => void pollDeviceCode()}
                  >
                    <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.check_device_code")}</Text>
                  </Button>
                </If>
              </View>
            </View>
          </If>

          <If when={!isClientOnly() && Boolean(status()?.configured)}>
            <View testID="remote-account-card" class="gap-4 rounded-xl border border-border p-4">
              <View class="flex-row items-center justify-between gap-4">
                <View class="min-w-0 flex-1 flex-row items-center gap-3">
                  <If when={Boolean(status()?.avatar_url)}>
                    <View class="h-10 w-10 shrink-0 overflow-hidden rounded-full border border-border bg-muted">
                      <Image
                        src={status()!.avatar_url!}
                        style={{ objectFit: "cover", width: 40, height: 40 }}
                      />
                    </View>
                  </If>
                  <If when={!status()?.avatar_url}>
                    <View class="h-10 w-10 shrink-0 items-center justify-center rounded-full border border-border bg-muted">
                      <Text class="text-xs font-semibold text-foreground">{accountInitials()}</Text>
                    </View>
                  </If>
                  <View class="min-w-0 flex-1 gap-1">
                    <Text class="text-xs text-muted-foreground">{t("settings.remote.account_section")}</Text>
                    <View class="flex-row items-center gap-2">
                      <View
                        class="h-2.5 w-2.5 rounded-full"
                        style={{ backgroundColor: status()?.connected ? token("primary") : token("warning") }}
                      />
                      <Text class="text-base font-semibold text-foreground">{accountDisplayName()}</Text>
                      <If when={Boolean(status()?.display_name && status()?.username && status()?.display_name !== status()?.username)}>
                        <Text class="font-mono text-xs text-muted-foreground">{`@${status()?.username || ""}`}</Text>
                      </If>
                      <Text class="text-xs text-muted-foreground">
                        {status()?.connected ? t("settings.remote.status_connected") : t("settings.remote.status_connecting")}
                      </Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">
                      {`${status()?.device_name || ""} · ${status()?.relay_url || ""}`}
                    </Text>
                    <If when={Boolean(status()?.last_error)}>
                      <Text class="text-xs text-destructive">{status()?.last_error || ""}</Text>
                    </If>
                  </View>
                </View>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID="remote-refresh"
                    disabled={busy()}
                    class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent disabled:opacity-40"
                    onPress={() => void store.refreshRelayStatus()}
                  >
                    <Text class="text-sm text-foreground">{t("settings.remote.refresh")}</Text>
                  </Button>
                  <Button
                    testID="remote-sign-out"
                    disabled={busy()}
                    class="rounded-(--radius) border border-destructive/40 px-3 py-1.5 hover:bg-destructive/10 disabled:opacity-40"
                    onPress={() => void store.relayLogout()}
                  >
                    <Text class="text-sm text-destructive">{t("settings.remote.sign_out")}</Text>
                  </Button>
                </View>
              </View>
            </View>

            <View class="gap-3 rounded-xl border border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.remote.approve_title")}</Text>
              <View class="flex-row items-center gap-2">
                <Input
                  testID="remote-approve-input"
                  value={approveCode()}
                  placeholder={t("settings.remote.approve_placeholder")}
                  onChange={({ value }) => approveCode.set(value)}
                  onSubmit={() => void submitApprove()}
                  class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-3 py-1.5 font-mono text-sm text-foreground"
                />
                <Button
                  testID="remote-approve-submit"
                  disabled={busy() || !approveCode().trim()}
                  class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                  onPress={() => void submitApprove()}
                >
                  <Text class="text-sm font-medium text-primary-foreground">{t("settings.remote.approve_button")}</Text>
                </Button>
              </View>
              <If when={approveMessage().length > 0}>
                <Text class="text-xs text-muted-foreground">{approveMessage()}</Text>
              </If>
            </View>

            <View testID="remote-devices-card" class="gap-3 rounded-xl border border-border p-4">
              <View class="flex-row items-center justify-between">
                <Text class="text-sm font-medium text-foreground">{t("settings.remote.devices_title")}</Text>
                <If when={activeDevice() !== null}>
                  <Button
                    testID="remote-switch-local"
                    disabled={busy()}
                    class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                    onPress={() => void store.selectDevice(null)}
                  >
                    <Text class="text-xs text-foreground">{t("settings.remote.switch_local")}</Text>
                  </Button>
                </If>
              </View>
              <If when={store.relayDevices().length === 0}>
                <Text class="text-xs text-muted-foreground">{t("settings.remote.devices_empty")}</Text>
              </If>
              <Each of={store.relayDevices()} key={(device) => device.device_id}>
                {(device) => {
                  const isSelf = () => status()?.device_id === device().device_id;
                  const active = () => isDeviceActive(device());
                  return (
                    <View
                      testID={`remote-device-${device().device_id}`}
                      class="flex-row items-center justify-between gap-3 rounded-lg border border-border px-3 py-2.5"
                    >
                      <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                        <Icon name={device().online ? "wifi" : "wifi-off"} size={15} color={device().online ? token("primary") : token("muted-foreground")} />
                        <View class="min-w-0 flex-1 gap-0.5">
                          <View class="flex-row items-center gap-2">
                            <Text class="text-sm font-medium text-foreground">{device().name}</Text>
                            <If when={isSelf()}>
                              <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                                {t("settings.remote.this_device")}
                              </Text>
                            </If>
                            <If when={active()}>
                              <Text class="rounded bg-primary/15 px-1.5 py-0.5 text-[10px] text-primary">
                                {t("settings.remote.active")}
                              </Text>
                            </If>
                          </View>
                          <Text class="text-xs text-muted-foreground">
                            {`${device().os}/${device().arch} · ${device().online ? t("settings.remote.online") : t("settings.remote.offline")}`}
                          </Text>
                        </View>
                      </View>
                      <View class="flex-row items-center gap-2">
                        <If when={!active() && (device().online || isSelf())}>
                          <Button
                            testID={`remote-connect-${device().device_id}`}
                            disabled={busy()}
                            class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                            onPress={() => void store.selectDevice(isSelf() ? null : device())}
                          >
                            <Text class="text-xs text-foreground">
                              {isSelf() ? t("settings.remote.switch_local") : t("settings.remote.connect")}
                            </Text>
                          </Button>
                        </If>
                        <Button
                          testID={`remote-revoke-${device().device_id}`}
                          disabled={busy()}
                          class="rounded-(--radius) border border-destructive/40 px-2.5 py-1 hover:bg-destructive/10 disabled:opacity-40"
                          onPress={() => void store.relayRevokeDevice(device().device_id)}
                        >
                          <Text class="text-xs text-destructive">{t("settings.remote.revoke")}</Text>
                        </Button>
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          <If when={!isClientOnly()}>
          <View testID="lan-pairing-card" class="gap-4 rounded-xl border border-border p-4">
            <View class="flex-row items-center justify-between gap-3">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.remote.lan_title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.remote.lan_description")}</Text>
              </View>
              <Button
                testID="lan-toggle-button"
                disabled={store.lanBusy()}
                class={lan()?.enabled
                  ? "shrink-0 rounded-(--radius) border border-destructive/40 px-3 py-1.5 hover:bg-destructive/10 disabled:opacity-40"
                  : "shrink-0 rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"}
                onPress={() => void store.setLanEnabled(!lan()?.enabled)}
              >
                <Text class={lan()?.enabled ? "text-xs font-medium text-destructive" : "text-xs font-medium text-primary-foreground"}>
                  {lan()?.enabled ? t("settings.remote.lan_disable") : t("settings.remote.lan_enable")}
                </Text>
              </Button>
            </View>

            <If when={store.lanError().length > 0}>
              <Text class="text-xs text-destructive">{store.lanError()}</Text>
            </If>

            <If when={Boolean(lan()?.enabled)}>
              <View class="gap-3 rounded-lg bg-muted/40 p-3">
                <View class="flex-row items-start gap-4">
                  <If when={Boolean(lan()?.pairing_uri)}>
                    <View
                      testID="lan-pairing-qr"
                      class="shrink-0 items-center gap-1.5"
                    >
                      <View class="overflow-hidden rounded-xl border border-border bg-white p-2">
                        <Image
                          src={qrSvgDataUrl(lan()!.pairing_uri!)}
                          class="h-36 w-36"
                          style={{ objectFit: "contain" }}
                        />
                      </View>
                      <Text class="max-w-36 text-center text-[11px] leading-4 text-muted-foreground">
                        {t("settings.remote.lan_qr_hint")}
                      </Text>
                    </View>
                  </If>
                  <View class="min-w-0 flex-1 gap-3">
                    <View class="gap-1">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.lan_ws_url")}</Text>
                      <Text style={{ userSelect: "text" }} class="font-mono text-xs text-foreground">
                        {lan()?.ws_url ?? ""}
                      </Text>
                    </View>
                    <View class="gap-1">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.lan_token")}</Text>
                      <Text style={{ userSelect: "text" }} class="font-mono text-xs text-foreground">
                        {lan()?.token ?? ""}
                      </Text>
                    </View>
                    <View class="gap-1">
                      <Text class="text-xs text-muted-foreground">{t("settings.remote.lan_pairing_uri")}</Text>
                      <Text style={{ userSelect: "text" }} class="font-mono text-xs text-foreground">
                        {lan()?.pairing_uri ?? ""}
                      </Text>
                    </View>
                  </View>
                </View>
                <View class="flex-row flex-wrap items-center gap-2 pt-1">
                  <Button
                    testID="lan-copy-uri"
                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent"
                    onPress={() => {
                      const uri = lan()?.pairing_uri;
                      if (!uri) return;
                      void Clipboard.write({ text: uri }).then(() => lanCopied.set(t("settings.remote.lan_copied")));
                    }}
                  >
                    <Text class="text-xs text-foreground">{t("settings.remote.lan_copy_uri")}</Text>
                  </Button>
                  <Button
                    testID="lan-copy-token"
                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent"
                    onPress={() => {
                      const tok = lan()?.token;
                      if (!tok) return;
                      void Clipboard.write({ text: tok }).then(() => lanCopied.set(t("settings.remote.lan_copied")));
                    }}
                  >
                    <Text class="text-xs text-foreground">{t("settings.remote.lan_copy_token")}</Text>
                  </Button>
                  <Button
                    testID="lan-rotate-token"
                    disabled={store.lanBusy()}
                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                    onPress={() => void store.rotateLanToken()}
                  >
                    <Text class="text-xs text-foreground">{t("settings.remote.lan_rotate")}</Text>
                  </Button>
                  <If when={lanCopied().length > 0}>
                    <Text class="text-xs text-primary">{lanCopied()}</Text>
                  </If>
                </View>
              </View>
            </If>
          </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}
