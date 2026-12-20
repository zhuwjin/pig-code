import { Clipboard, Scroll, Text, View, effect, openUrl, safeArea, signal, token } from "nsh";
import { Button, Input } from "nsh/base";
import { DEFAULT_RELAY_URL, t } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import { NativeQrScannerOverlay, type ScannerUnavailableReason } from "../components/native-qr-scanner";
import { SegmentedControl } from "../components/ui";
import type { MobileAppController } from "../connection";

export function OnboardingScreen(props: {
  controller: MobileAppController;
  onConnected?: () => void;
  onClose?: () => void;
}) {
  const { controller } = props;
  const tab = signal<"relay" | "lan">("relay");
  const relayUrl = signal(controller.relaySession()?.relayUrl || DEFAULT_RELAY_URL);
  const showCustomServer = signal(false);
  const username = signal(controller.relaySession()?.username || "");
  const password = signal("");
  const phoneName = signal("");
  const lanUrl = signal("");
  const lanToken = signal("");
  const lanName = signal("");
  const manualLan = signal(false);
  const scannerOpen = signal(false);

  effect(() => {
    const isRelayTab = tab() === "relay";
    const signedIn = Boolean(controller.relaySession());
    const url = relayUrl().trim();
    if (!isRelayTab || signedIn || !/^https?:\/\/[^\s/]+/i.test(url)) {
      queueMicrotask(() => {
        if (controller.relayProviders() !== null) controller.relayProviders.set(null);
      });
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      if (!cancelled) void controller.fetchRelayProviders(url);
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  });

  effect(() => {
    const pairing = controller.browserPairing();
    if (!pairing || controller.relaySession()) return;
    let polling = false;
    const timer = setInterval(() => {
      if (polling) return;
      polling = true;
      void controller.pollRelayBrowserSignInOnce().then((status) => {
        if (status === "approved") {
          if (controller.activeTarget()) props.onConnected?.();
        } else if (status === "expired") {
          controller.showToast(t("mobile.connect.browser_expired"), "error");
        }
      }).finally(() => {
        polling = false;
      });
    }, pairing.intervalSecs * 1000);
    return () => clearInterval(timer);
  });

  const startOAuthSignIn = async (provider: "google" | "github") => {
    controller.dismissToast();
    if (!relayUrl().trim()) return;
    const ok = await controller.signInRelayOAuth(
      relayUrl().trim(),
      provider,
      phoneName().trim() || t("mobile.connect.device_name_placeholder"),
    );
    if (ok && controller.activeTarget()) props.onConnected?.();
  };

  const startBrowserSignIn = async (provider?: "google" | "github") => {
    controller.dismissToast();
    if (!relayUrl().trim()) return;
    await controller.startRelayBrowserSignIn(
      relayUrl().trim(),
      phoneName().trim() || t("mobile.connect.device_name_placeholder"),
      provider,
    );
  };

  const allowPasswordRegister = () => controller.relayProviders()?.allow_password_registration !== false;

  const submitRelay = async (mode: "login" | "register") => {
    controller.dismissToast();
    if (!relayUrl().trim() || !username().trim() || !password()) return;
    const ok = await controller.signInRelay(
      mode,
      relayUrl().trim(),
      username().trim(),
      password(),
      phoneName().trim() || t("mobile.connect.device_name_placeholder"),
    );
    if (ok) {
      password.set("");
      if (controller.activeTarget()) props.onConnected?.();
    }
  };

  const submitLan = async () => {
    controller.dismissToast();
    if (!lanUrl().trim() || !lanToken().trim()) return;
    const ok = await controller.connectLanHost({
      url: lanUrl().trim(),
      token: lanToken().trim(),
      name: lanName().trim() || undefined,
    });
    if (ok) props.onConnected?.();
  };

  const pastePairing = async () => {
    controller.dismissToast();
    try {
      const text = (await Clipboard.readText()).trim();
      if (!controller.handleIncomingUrl(text)) {
        controller.showToast(t("mobile.connect.paste_invalid"), "error");
      }
    } catch {
      controller.showToast(t("mobile.connect.paste_invalid"), "error");
    }
  };

  const handleScannedCode = (code: string) => {
    scannerOpen.set(false);
    controller.dismissToast();
    if (controller.handleIncomingUrl(code)) {
      controller.hapticNotify("success");
    } else {
      controller.hapticNotify("error");
      controller.showToast(t("mobile.connect.scanner_invalid"), "error");
    }
  };

  const handleScannerUnavailable = (reason: ScannerUnavailableReason, detail?: string) => {
    scannerOpen.set(false);
    if (reason === "denied") {
      controller.showToast(t("mobile.connect.scanner_permission_denied"), "error");
    } else if (detail) {
      controller.showToast(`${t("mobile.connect.scanner_unavailable")} (${detail})`, "error");
    } else {
      controller.showToast(t("mobile.connect.scanner_unavailable"), "error");
    }
  };

  const insets = () => safeArea();

  return (
    <View
      testID="mobile-onboarding"
      class="relative flex-1 bg-background"
      style={{ paddingTop: insets().top, paddingBottom: insets().bottom }}
    >
      <Scroll class="flex-1">
        <View class="gap-5 px-5 py-6">
          <View class="flex-row items-center justify-between">
            <View class="flex-row items-center gap-3">
              <Icon name="pig" size={32} />
              <Text class="text-xl font-semibold text-foreground">{t("mobile.connect.title")}</Text>
            </View>
            <If when={Boolean(props.onClose)}>
              <Button
                testID="onboarding-close"
                accessibilityLabel={t("mobile.chat.close")}
                class="h-9 w-9 items-center justify-center rounded-full bg-muted"
                onPress={() => props.onClose?.()}
              >
                <Icon name="x" size={16} color={token("foreground")} />
              </Button>
            </If>
          </View>

          <Text class="text-sm text-muted-foreground">{t("mobile.connect.subtitle")}</Text>

          <SegmentedControl<"relay" | "lan">
            options={[
              { id: "relay", label: t("mobile.connect.mode_relay"), icon: "globe", testID: "connect-tab-relay" },
              { id: "lan", label: t("mobile.connect.mode_lan"), icon: "wifi", testID: "connect-tab-lan" },
            ]}
            value={tab}
            onChange={(next) => {
              controller.hapticSelect();
              controller.dismissToast();
              tab.set(next);
            }}
          />

          <If when={tab() === "relay"}>
            <View class="gap-4">
              <If when={!controller.relaySession()}>
                <View class="gap-3 rounded-2xl border border-border bg-card p-4">
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.device_name")}</Text>
                    <Input
                      testID="mobile-relay-device-name"
                      value={phoneName()}
                      placeholder={t("mobile.connect.device_name_placeholder")}
                      onChange={({ value }) => phoneName.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 text-sm text-foreground"
                    />
                  </View>

                  <View class="gap-2 pt-1">
                    <If when={Boolean(controller.relayProviders()?.oauth.google)}>
                      <Button
                        testID="mobile-relay-oauth-google"
                        disabled={controller.busy() || !relayUrl().trim()}
                        class="flex-row items-center justify-center gap-2 rounded-xl border border-border bg-background py-2.5 disabled:opacity-40"
                        onPress={() => void startOAuthSignIn("google")}
                      >
                        <Icon name="globe" size={15} color={token("foreground")} />
                        <Text class="text-sm font-medium text-foreground">{t("mobile.connect.continue_google")}</Text>
                      </Button>
                    </If>
                    <If when={Boolean(controller.relayProviders()?.oauth.github)}>
                      <Button
                        testID="mobile-relay-oauth-github"
                        disabled={controller.busy() || !relayUrl().trim()}
                        class="flex-row items-center justify-center gap-2 rounded-xl border border-border bg-background py-2.5 disabled:opacity-40"
                        onPress={() => void startOAuthSignIn("github")}
                      >
                        <Icon name="github" size={15} color={token("foreground")} />
                        <Text class="text-sm font-medium text-foreground">{t("mobile.connect.continue_github")}</Text>
                      </Button>
                    </If>
                    <Button
                      testID="mobile-relay-browser-signin"
                      disabled={controller.busy() || !relayUrl().trim()}
                      class="flex-row items-center justify-center gap-2 rounded-xl border border-border bg-background py-2.5 disabled:opacity-40"
                      onPress={() => void startBrowserSignIn()}
                    >
                      <Icon name="external-link" size={15} color={token("foreground")} />
                      <Text class="text-sm font-medium text-foreground">{t("mobile.connect.sign_in_browser")}</Text>
                    </Button>
                  </View>

                  <If when={controller.browserPairing() !== null}>
                    <View testID="mobile-relay-browser-waiting" class="gap-2.5 rounded-xl border border-border bg-muted/40 p-3">
                      <Text class="text-xs text-muted-foreground">
                        {t("mobile.connect.browser_waiting", { code: controller.browserPairing()!.userCode })}
                      </Text>
                      <Text class="font-mono text-base font-semibold text-foreground">
                        {controller.browserPairing()!.userCode}
                      </Text>
                      <View class="flex-row gap-2">
                        <Button
                          class="flex-1 items-center rounded-lg border border-border bg-background py-2"
                          onPress={() => void openUrl(controller.browserPairing()!.verificationUri).catch(() => {})}
                        >
                          <Text class="text-xs font-medium text-foreground">{t("mobile.connect.browser_open_again")}</Text>
                        </Button>
                        <Button
                          class="items-center rounded-lg border border-border px-3 py-2"
                          onPress={() => controller.cancelRelayBrowserSignIn()}
                        >
                          <Text class="text-xs text-muted-foreground">{t("mobile.connect.cancel")}</Text>
                        </Button>
                      </View>
                    </View>
                  </If>

                  <View class="flex-row items-center gap-2 py-0.5">
                    <View class="h-px flex-1 bg-border" />
                    <Text class="text-[11px] text-muted-foreground">{t("mobile.connect.or_password")}</Text>
                    <View class="h-px flex-1 bg-border" />
                  </View>

                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.username")}</Text>
                    <Input
                      testID="mobile-relay-username"
                      value={username()}
                      placeholder={t("mobile.connect.username")}
                      onChange={({ value }) => username.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 text-sm text-foreground"
                    />
                  </View>
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.password")}</Text>
                    <Input
                      testID="mobile-relay-password"
                      value={password()}
                      masked
                      placeholder={t("mobile.connect.password")}
                      onChange={({ value }) => password.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 text-sm text-foreground"
                    />
                  </View>
                  <View class="flex-row gap-2.5 pt-1">
                    <Button
                      testID="mobile-relay-signin"
                      disabled={controller.busy()}
                      class="flex-1 items-center rounded-xl bg-primary py-3 disabled:opacity-40"
                      onPress={() => void submitRelay("login")}
                    >
                      <Text class="text-sm font-medium text-primary-foreground">{t("mobile.connect.sign_in")}</Text>
                    </Button>
                    <If when={allowPasswordRegister()}>
                      <Button
                        testID="mobile-relay-register"
                        disabled={controller.busy()}
                        class="flex-1 items-center rounded-xl border border-border py-3 disabled:opacity-40"
                        onPress={() => void submitRelay("register")}
                      >
                        <Text class="text-sm font-medium text-foreground">{t("mobile.connect.register")}</Text>
                      </Button>
                    </If>
                  </View>

                  <View class="gap-2 border-t border-border/70 pt-2.5">
                    <Button
                      testID="mobile-relay-server-toggle"
                      class="flex-row items-center justify-between gap-2 py-1"
                      onPress={() => showCustomServer.update((v) => !v)}
                    >
                      <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                        <Text class="text-xs text-muted-foreground">{t("mobile.connect.custom_server")}</Text>
                        <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground/80">
                          {relayUrl().replace(/^https?:\/\//i, "")}
                        </Text>
                      </View>
                      <Icon
                        name={showCustomServer() ? "chevron-up" : "chevron-down"}
                        size={14}
                        color={token("muted-foreground")}
                      />
                    </Button>
                    <If when={showCustomServer()}>
                      <View class="gap-1.5">
                        <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.relay_url")}</Text>
                        <Input
                          testID="mobile-relay-url"
                          value={relayUrl()}
                          placeholder={t("mobile.connect.relay_url_placeholder")}
                          onChange={({ value }) => relayUrl.set(value)}
                          class="rounded-xl border border-border bg-background px-3 py-2.5 font-mono text-sm text-foreground"
                        />
                      </View>
                    </If>
                  </View>
                </View>
              </If>

              <If when={Boolean(controller.relaySession())}>
                <View class="gap-3 rounded-2xl border border-border bg-card p-4">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-sm font-medium text-foreground">{t("mobile.connect.choose_device")}</Text>
                    <Button
                      testID="mobile-relay-refresh-devices"
                      class="rounded-lg border border-border px-2.5 py-1"
                      onPress={() => void controller.refreshRelayDevices()}
                    >
                      <Text class="text-xs text-foreground">{t("settings.remote.refresh")}</Text>
                    </Button>
                  </View>
                  <If when={controller.relayDevices().length === 0}>
                    <Text class="text-xs text-muted-foreground">{t("mobile.connect.no_devices")}</Text>
                  </If>
                  <Each of={controller.relayDevices()} key={(d) => d.device_id}>
                    {(device) => (
                      <Button
                        testID={`mobile-pick-device-${device().device_id}`}
                        disabled={!device().online || controller.busy()}
                        class="flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-3 disabled:opacity-40"
                        onPress={() => {
                          void controller.connectRelayDevice(device()).then(() => {
                            if (controller.activeTarget()) props.onConnected?.();
                          });
                        }}
                      >
                        <View class="min-w-0 flex-1 flex-row items-center gap-3">
                          <Icon
                            name={device().online ? "wifi" : "wifi-off"}
                            size={16}
                            color={device().online ? token("success") : token("muted-foreground")}
                          />
                          <View class="min-w-0 flex-1">
                            <Text class="text-sm font-medium text-foreground">{device().name}</Text>
                            <Text class="text-xs text-muted-foreground">
                              {`${device().os}/${device().arch} · ${device().online ? t("settings.remote.online") : t("settings.remote.offline")}`}
                            </Text>
                          </View>
                        </View>
                        <Icon name="chevron-right" size={16} color={token("muted-foreground")} />
                      </Button>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </If>

          <If when={tab() === "lan"}>
            <View class="gap-4 rounded-2xl border border-border bg-card p-5">
              {/* QR-First Pairing View (default) */}
              <If when={!manualLan()}>
                <View testID="mobile-lan-scan-view" class="items-center gap-4">
                  <View class="h-20 w-20 items-center justify-center rounded-2xl border border-border bg-muted/40">
                    <Icon name="scan-qr-code" size={38} color={token("foreground")} />
                  </View>
                  <Text class="text-base font-semibold text-foreground">
                    {t("mobile.connect.lan_scan_title")}
                  </Text>

                  <View class="w-full gap-2.5 rounded-xl bg-muted/40 p-3.5">
                    <View class="flex-row items-start gap-2.5">
                      <View class="mt-0.5 h-5 w-5 shrink-0 items-center justify-center rounded-full bg-background border border-border">
                        <Text class="text-[11px] font-semibold text-foreground">1</Text>
                      </View>
                      <Text class="min-w-0 flex-1 text-xs leading-5 text-muted-foreground">
                        {t("mobile.connect.lan_scan_step1")}
                      </Text>
                    </View>
                    <View class="flex-row items-start gap-2.5">
                      <View class="mt-0.5 h-5 w-5 shrink-0 items-center justify-center rounded-full bg-background border border-border">
                        <Text class="text-[11px] font-semibold text-foreground">2</Text>
                      </View>
                      <Text class="min-w-0 flex-1 text-xs leading-5 text-muted-foreground">
                        {t("mobile.connect.lan_scan_step2")}
                      </Text>
                    </View>
                  </View>

                  <Button
                    testID="mobile-lan-open-scanner"
                    class="w-full flex-row items-center justify-center gap-2 rounded-xl bg-primary py-3"
                    onPress={() => {
                      controller.hapticImpact("light");
                      controller.dismissToast();
                      scannerOpen.set(true);
                    }}
                  >
                    <Icon name="camera" size={16} color={token("primary-foreground")} />
                    <Text class="text-sm font-medium text-primary-foreground">
                      {t("mobile.connect.open_scanner")}
                    </Text>
                  </Button>

                  <Button
                    testID="mobile-paste-pairing"
                    class="w-full flex-row items-center justify-center gap-2 rounded-xl border border-border bg-background py-2.5"
                    onPress={() => void pastePairing()}
                  >
                    <Icon name="clipboard" size={15} color={token("foreground")} />
                    <Text class="text-sm font-medium text-foreground">
                      {t("mobile.connect.paste_pairing")}
                    </Text>
                  </Button>

                  <Button
                    testID="mobile-lan-manual-toggle"
                    class="w-full flex-row items-center justify-center gap-2 rounded-xl border border-border/70 bg-muted/40 py-2.5"
                    onPress={() => {
                      controller.hapticSelect();
                      manualLan.set(true);
                    }}
                  >
                    <Icon name="keyboard" size={15} color={token("muted-foreground")} />
                    <Text class="text-sm font-medium text-foreground">
                      {t("mobile.connect.lan_manual_connect")}
                    </Text>
                  </Button>
                </View>
              </If>

              {/* Manual Input View (revealed only when user taps Manual Connection) */}
              <If when={manualLan()}>
                <View testID="mobile-lan-manual-view" class="gap-3">
                  <View class="flex-row items-center justify-between gap-2 pb-1">
                    <Text class="text-sm font-semibold text-foreground">
                      {t("mobile.connect.lan_manual_connect")}
                    </Text>
                    <Button
                      testID="mobile-lan-back-scan"
                      class="flex-row items-center gap-1 rounded-full bg-muted/60 px-2.5 py-1"
                      onPress={() => {
                        controller.hapticSelect();
                        manualLan.set(false);
                      }}
                    >
                      <Icon name="scan-qr-code" size={12} color={token("foreground")} />
                      <Text class="text-xs text-foreground">{t("mobile.connect.lan_back_to_scan")}</Text>
                    </Button>
                  </View>

                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.lan_url")}</Text>
                    <Input
                      testID="mobile-lan-url"
                      value={lanUrl()}
                      placeholder={t("mobile.connect.lan_url_placeholder")}
                      onChange={({ value }) => lanUrl.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 font-mono text-sm text-foreground"
                    />
                  </View>
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.lan_token")}</Text>
                    <Input
                      testID="mobile-lan-token"
                      value={lanToken()}
                      masked
                      placeholder={t("mobile.connect.lan_token_placeholder")}
                      onChange={({ value }) => lanToken.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 font-mono text-sm text-foreground"
                    />
                  </View>
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">{t("mobile.connect.lan_name")}</Text>
                    <Input
                      testID="mobile-lan-name"
                      value={lanName()}
                      placeholder={t("mobile.connect.lan_name_placeholder")}
                      onChange={({ value }) => lanName.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 text-sm text-foreground"
                    />
                  </View>
                  <Button
                    testID="mobile-lan-connect"
                    disabled={controller.busy()}
                    class="mt-1 items-center rounded-xl bg-primary py-3 disabled:opacity-40"
                    onPress={() => void submitLan()}
                  >
                    <Text class="text-sm font-medium text-primary-foreground">{t("mobile.connect.connect_lan")}</Text>
                  </Button>
                </View>
              </If>
            </View>
          </If>
        </View>
      </Scroll>

      <If when={scannerOpen()}>
        <NativeQrScannerOverlay
          onCode={handleScannedCode}
          onClose={() => scannerOpen.set(false)}
          onUnavailable={handleScannerUnavailable}
        />
      </If>
    </View>
  );
}
