import { Scroll, Text, View, effect, signal, token } from "nsh";
import { Button, Input, Select, Switch } from "nsh/base";
import { t } from "../../i18n";
import type {
  BrowserMode,
  SandboxNetworkMode,
  SandboxUnknownDomainPolicy,
} from "../../protocol";
import { ConfirmDialog } from "../../ui/dialog";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
import { Segmented } from "../segmented";

function parseDomainList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,;\n]+/)) {
    const cleaned = part.trim().toLowerCase();
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}

function parseAppList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,;\n]+/)) {
    const cleaned = part.trim();
    const key = cleaned.toLowerCase();
    if (!cleaned || seen.has(key)) continue;
    seen.add(key);
    out.push(cleaned);
  }
  return out;
}

export function SecuritySettings(props: UiContext) {
  const config = () => props.store.config();
  const sandboxEnabled = () => config()?.sandbox?.enabled ?? true;
  const allowDegraded = () => config()?.sandbox?.allow_degraded ?? false;
  const degradedConfirmOpen = signal(false);
  const sandboxStatus = () => {
    config();
    return props.store.sandboxStatus();
  };
  const sandboxNetworkMode = (): SandboxNetworkMode => {
    const explicit = config()?.sandbox?.network_mode;
    return explicit === "block" || explicit === "allowlist" ? explicit : "allow";
  };
  const unknownDomainPolicy = (): SandboxUnknownDomainPolicy =>
    config()?.sandbox?.unknown_domain_policy === "prompt" ? "prompt" : "deny";
  const allowedDomainsInput = signal((config()?.sandbox?.allowed_domains ?? []).join(", "));
  const browserMode = (): BrowserMode => config()?.browser?.mode ?? "headless";
  const cdpUrl = signal(config()?.browser?.cdp_url ?? "");
  const executable = signal(config()?.browser?.executable ?? "");
  const desktopEnabled = () => config()?.desktop?.enabled ?? false;
  const desktopDeniedInput = signal((config()?.desktop?.denied_apps ?? []).join(", "));
  const desktopAllowedInput = signal((config()?.desktop?.allowed_apps ?? []).join(", "));

  effect(() => {
    allowedDomainsInput.set((config()?.sandbox?.allowed_domains ?? []).join(", "));
  });
  effect(() => {
    cdpUrl.set(config()?.browser?.cdp_url ?? "");
  });
  effect(() => {
    executable.set(config()?.browser?.executable ?? "");
  });
  effect(() => {
    desktopDeniedInput.set((config()?.desktop?.denied_apps ?? []).join(", "));
  });
  effect(() => {
    desktopAllowedInput.set((config()?.desktop?.allowed_apps ?? []).join(", "));
  });

  const saveDesktopDeniedApps = () => {
    const next = parseAppList(desktopDeniedInput());
    const saved = config()?.desktop?.denied_apps ?? [];
    if (next.length !== saved.length || next.some((item, index) => item !== saved[index])) {
      props.store.saveDesktopOptions({ denied_apps: next });
    }
  };

  const saveDesktopAllowedApps = () => {
    const next = parseAppList(desktopAllowedInput());
    const saved = config()?.desktop?.allowed_apps ?? [];
    if (next.length !== saved.length || next.some((item, index) => item !== saved[index])) {
      props.store.saveDesktopOptions({ allowed_apps: next });
    }
  };

  const saveAllowedDomains = () => {
    const next = parseDomainList(allowedDomainsInput());
    const saved = config()?.sandbox?.allowed_domains ?? [];
    if (next.length !== saved.length || next.some((item, index) => item !== saved[index])) {
      props.store.saveSandboxOptions({ allowed_domains: next });
    }
  };

  const saveCdpUrl = () => {
    const next = cdpUrl().trim() || null;
    const saved = config()?.browser?.cdp_url?.trim() || null;
    if (next !== saved) props.store.saveBrowserOptions({ cdp_url: next });
  };

  const saveExecutable = () => {
    const next = executable().trim() || null;
    const saved = config()?.browser?.executable?.trim() || null;
    if (next !== saved) props.store.saveBrowserOptions({ executable: next });
  };

  const networkModeOptions = () => [
    { value: "allow" as const, label: t("settings.developer.sandbox.network_mode_allow") },
    { value: "block" as const, label: t("settings.developer.sandbox.network_mode_block") },
    { value: "allowlist" as const, label: t("settings.developer.sandbox.network_mode_allowlist") },
  ];

  const unknownDomainOptions = () => [
    { value: "deny" as const, label: t("settings.developer.sandbox.unknown_domain_deny") },
    { value: "prompt" as const, label: t("settings.developer.sandbox.unknown_domain_prompt") },
  ];

  const browserModeOptions = () => [
    { value: "headless" as const, label: t("settings.developer.browser.mode_headless") },
    { value: "attach" as const, label: t("settings.developer.browser.mode_attach") },
    { value: "headed" as const, label: t("settings.developer.browser.mode_headed") },
  ];

  const guardianValue = () => {
    const provider = config()?.security?.guardian_provider_id?.trim() ?? "";
    const model = config()?.security?.guardian_model_id?.trim() ?? "";
    return provider && model ? `${provider}::${model}` : "";
  };

  const guardianItems = () => [
    { value: "", title: t("settings.security.guardian.follow_session") },
    ...props.store.modelOptions().map(({ provider, model }) => ({
      value: `${provider.id}::${model.id}`,
      title: `${provider.name} / ${model.name ?? model.id}`,
    })),
  ];

  const guardianTitle = () => {
    const val = guardianValue();
    if (!val) return t("settings.security.guardian.follow_session");
    return guardianItems().find((item) => item.value === val)?.title ?? val.replace("::", " / ");
  };

  const trustedProjects = () => config()?.security?.trusted_projects ?? [];

  const statusText = () => {
    const status = sandboxStatus();
    if (!status) return "";
    if (!status.supported) {
      return t("settings.developer.sandbox.status_unsupported", { backend: status.backend });
    }
    if (status.enforcement === "partial") {
      return t("settings.developer.sandbox.status_partial", { backend: status.backend });
    }
    return t("settings.developer.sandbox.status_ready", { backend: status.backend });
  };

  const tierLabel = () => {
    const status = sandboxStatus();
    if (!status || !status.supported) return t("settings.developer.sandbox.tier_unavailable");
    return status.enforcement === "partial"
      ? t("settings.developer.sandbox.tier_partial")
      : t("settings.developer.sandbox.tier_full");
  };

  const degradedHint = () => {
    const status = sandboxStatus();
    if (!status) return "";
    if (status.full_supported) return t("settings.developer.sandbox.degraded_hint_full_active");
    if (status.degraded_available && status.degraded_backend) {
      return t("settings.developer.sandbox.degraded_hint_available", { backend: status.degraded_backend });
    }
    return t("settings.developer.sandbox.degraded_hint_unavailable");
  };

  const capabilityPillClass = (active: boolean) =>
    active
      ? "rounded-full border border-border bg-muted/60 px-2 py-0.5 text-[11px] text-foreground"
      : "rounded-full border border-border/60 px-2 py-0.5 text-[11px] text-muted-foreground/70";

  return (
    <View testID="security-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.security.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.security.description")}</Text>
          </View>

          <View class="rounded-xl border border-border">
            <View class="gap-3 border-b border-border p-4">
              <View class="flex-row items-center gap-4">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-sm font-medium text-foreground">{t("settings.developer.sandbox.label")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.sandbox.description")}</Text>
                  <If when={!sandboxEnabled()}>
                    <Text testID="developer-sandbox-status" class="text-xs text-destructive">
                      {t("settings.developer.sandbox.status_disabled")}
                    </Text>
                  </If>
                  <If when={sandboxEnabled() && sandboxStatus() !== null}>
                    <Text
                      testID="developer-sandbox-status"
                      class={
                        sandboxStatus()!.supported && sandboxStatus()!.enforcement !== "partial"
                          ? "text-xs text-muted-foreground"
                          : "text-xs text-destructive"
                      }
                    >
                      {statusText()}
                    </Text>
                  </If>
                </View>
                <Switch
                  testID="developer-sandbox-enabled"
                  checked={sandboxEnabled()}
                  disabled={!config()}
                  accessibilityLabel={t("settings.developer.sandbox.label")}
                  onChange={({ checked }) => props.store.saveSandboxOptions({ enabled: checked })}
                  trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                  thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                />
              </View>
              <If when={sandboxEnabled() && sandboxStatus() !== null}>
                <View testID="developer-sandbox-capabilities" class="flex-row flex-wrap items-center gap-1.5">
                  <View
                    testID="developer-sandbox-tier"
                    class={
                      sandboxStatus()!.enforcement === "full"
                        ? "rounded-full bg-primary/15 px-2 py-0.5"
                        : "rounded-full bg-destructive/15 px-2 py-0.5"
                    }
                  >
                    <Text
                      class={
                        sandboxStatus()!.enforcement === "full"
                          ? "text-[11px] font-medium text-primary"
                          : "text-[11px] font-medium text-destructive"
                      }
                    >
                      {tierLabel()}
                    </Text>
                  </View>
                  <Text
                    testID="developer-sandbox-cap-write"
                    class={capabilityPillClass(Boolean(sandboxStatus()!.capabilities?.write_confine))}
                  >
                    {t("settings.developer.sandbox.cap_write_confine")}
                  </Text>
                  <Text
                    testID="developer-sandbox-cap-read-deny"
                    class={capabilityPillClass(Boolean(sandboxStatus()!.capabilities?.read_deny))}
                  >
                    {t("settings.developer.sandbox.cap_read_deny")}
                  </Text>
                  <Text
                    testID="developer-sandbox-cap-network-block"
                    class={capabilityPillClass(Boolean(sandboxStatus()!.capabilities?.network_block))}
                  >
                    {t("settings.developer.sandbox.cap_network_block")}
                  </Text>
                  <Text
                    testID="developer-sandbox-cap-domain-proxy"
                    class={capabilityPillClass(Boolean(sandboxStatus()!.capabilities?.domain_proxy))}
                  >
                    {t("settings.developer.sandbox.cap_domain_proxy")}
                  </Text>
                </View>
              </If>
            </View>
            <If when={sandboxEnabled()}>
              <View testID="developer-sandbox-degraded-row" class="flex-row items-center gap-4 border-b border-border p-4">
                <View class="min-w-0 flex-1 gap-1">
                  <Text class="text-sm font-medium text-foreground">
                    {t("settings.developer.sandbox.degraded_label")}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.developer.sandbox.degraded_description")}
                  </Text>
                  <If when={degradedHint().length > 0}>
                    <Text testID="developer-sandbox-degraded-hint" class="text-xs text-muted-foreground">
                      {degradedHint()}
                    </Text>
                  </If>
                </View>
                <Switch
                  testID="developer-sandbox-allow-degraded"
                  checked={allowDegraded()}
                  disabled={!config()}
                  accessibilityLabel={t("settings.developer.sandbox.degraded_label")}
                  onChange={({ checked }) => {
                    if (checked) {
                      degradedConfirmOpen.set(true);
                    } else {
                      props.store.saveSandboxOptions({ allow_degraded: false });
                    }
                  }}
                  trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                  thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                />
              </View>
              <View testID="developer-sandbox-network-section" class="gap-4 p-4">
                <View class="flex-row items-center justify-between gap-4">
                  <Text class="text-sm font-medium text-foreground">
                    {t("settings.developer.sandbox.network_mode_label")}
                  </Text>
                  <Segmented
                    testID="developer-sandbox-network-mode"
                    options={networkModeOptions()}
                    value={sandboxNetworkMode()}
                    onChange={(mode) => props.store.saveSandboxOptions({ network_mode: mode })}
                  />
                </View>
                <If when={sandboxNetworkMode() === "allowlist"}>
                  <View class="gap-1.5">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.developer.sandbox.allowed_domains_label")}
                    </Text>
                    <Input
                      testID="developer-sandbox-allowed-domains"
                      value={allowedDomainsInput()}
                      placeholder={t("settings.developer.sandbox.allowed_domains_placeholder")}
                      onChange={({ value }) => allowedDomainsInput.set(value)}
                      onBlur={saveAllowedDomains}
                      onSubmit={saveAllowedDomains}
                      class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                    />
                    <Text class="text-xs text-muted-foreground">
                      {t("settings.developer.sandbox.allowed_domains_hint")}
                    </Text>
                  </View>
                  <View class="flex-row items-center justify-between gap-4">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("settings.developer.sandbox.unknown_domain_label")}
                    </Text>
                    <Segmented
                      testID="developer-sandbox-unknown-domain"
                      options={unknownDomainOptions()}
                      value={unknownDomainPolicy()}
                      onChange={(policy) => props.store.saveSandboxOptions({ unknown_domain_policy: policy })}
                    />
                  </View>
                </If>
              </View>
            </If>
          </View>

          <View testID="security-guardian-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.security.guardian.title")}</Text>
              <Text class="text-xs leading-5 text-muted-foreground">{t("settings.security.guardian.description")}</Text>
            </View>
            <View class="flex-row items-center justify-between gap-4 p-4">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-sm font-medium text-foreground">{t("settings.security.guardian.model_label")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.security.guardian.model_hint")}</Text>
              </View>
              <Select
                items={guardianItems()}
                value={guardianValue()}
                onChange={({ value }) => {
                  const raw = value ?? "";
                  if (!raw) {
                    props.store.saveSecurityOptions({
                      guardian_provider_id: null,
                      guardian_model_id: null,
                    });
                    return;
                  }
                  const sep = raw.indexOf("::");
                  if (sep > 0) {
                    props.store.saveSecurityOptions({
                      guardian_provider_id: raw.slice(0, sep),
                      guardian_model_id: raw.slice(sep + 2),
                    });
                  }
                }}
                accessibilityLabel={t("settings.security.guardian.model_label")}
                placement="bottom"
                align="end"
                popupClass="max-h-72 w-80 rounded-xl border border-border bg-popover p-1 shadow-xl"
                itemClass="rounded-(--radius) px-3 py-2 hover:bg-accent selected:bg-accent/60"
                renderItem={(item) => (
                  <View testID={item.value ? `guardian-model-${item.value}` : "guardian-model-default"} class="flex-row items-center gap-2">
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">{item.title}</Text>
                    <If when={guardianValue() === item.value}>
                      <Icon name="check" size={13} color={token("primary")} />
                    </If>
                  </View>
                )}
                trigger={
                  <View
                    role="button"
                    testID="security-guardian-model"
                    class="h-9 w-72 cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-3 hover:bg-accent"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {guardianTitle()}
                    </Text>
                    <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                  </View>
                }
              />
            </View>
          </View>

          <View testID="developer-browser-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.developer.browser.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.developer.browser.description")}</Text>
            </View>
            <View class="gap-4 p-4">
              <View class="flex-row items-center justify-between gap-4">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.browser.mode_label")}</Text>
                <Segmented
                  testID="developer-browser-mode"
                  options={browserModeOptions()}
                  value={browserMode()}
                  onChange={(mode) => props.store.saveBrowserOptions({ mode })}
                />
              </View>
              <If when={browserMode() === "attach"}>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.browser.cdp_url_label")}</Text>
                  <Input
                    testID="developer-browser-cdp-url"
                    value={cdpUrl()}
                    placeholder={t("settings.developer.browser.cdp_url_placeholder")}
                    onChange={({ value }) => cdpUrl.set(value)}
                    onBlur={saveCdpUrl}
                    onSubmit={saveCdpUrl}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.browser.cdp_url_hint")}</Text>
                </View>
              </If>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.browser.executable_label")}</Text>
                <Input
                  testID="developer-browser-executable"
                  value={executable()}
                  placeholder={t("settings.developer.browser.executable_placeholder")}
                  onChange={({ value }) => executable.set(value)}
                  onBlur={saveExecutable}
                  onSubmit={saveExecutable}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                />
              </View>
            </View>
          </View>

          <View testID="developer-desktop-section" class="rounded-xl border border-border">
            <View class="flex-row items-center gap-4 border-b border-border p-4">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.desktop.title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.description")}</Text>
              </View>
              <Switch
                testID="developer-desktop-enabled"
                checked={desktopEnabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.desktop.title")}
                onChange={({ checked }) => props.store.saveDesktopOptions({ enabled: checked })}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
            </View>
            <If when={desktopEnabled()}>
              <View class="gap-4 p-4">
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.desktop.denied_apps_label")}</Text>
                  <Input
                    testID="developer-desktop-denied-apps"
                    value={desktopDeniedInput()}
                    placeholder={t("settings.developer.desktop.denied_apps_placeholder")}
                    onChange={({ value }) => desktopDeniedInput.set(value)}
                    onBlur={saveDesktopDeniedApps}
                    onSubmit={saveDesktopDeniedApps}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.denied_apps_hint")}</Text>
                </View>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.developer.desktop.allowed_apps_label")}</Text>
                  <Input
                    testID="developer-desktop-allowed-apps"
                    value={desktopAllowedInput()}
                    placeholder={t("settings.developer.desktop.allowed_apps_placeholder")}
                    onChange={({ value }) => desktopAllowedInput.set(value)}
                    onBlur={saveDesktopAllowedApps}
                    onSubmit={saveDesktopAllowedApps}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.desktop.allowed_apps_hint")}</Text>
                </View>
              </View>
            </If>
          </View>

          <View testID="security-trusted-projects" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.security.trusted_projects.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.security.trusted_projects.description")}</Text>
            </View>
            <If when={trustedProjects().length === 0}>
              <View class="p-4">
                <Text class="text-xs text-muted-foreground">{t("settings.security.trusted_projects.empty")}</Text>
              </View>
            </If>
            <If when={trustedProjects().length > 0}>
              <View>
                <Each of={trustedProjects()} key={(path) => path}>
                  {(path) => (
                    <View class="flex-row items-center gap-3 border-b border-border px-4 py-2.5 last:border-b-0">
                      <Icon name="folder" size={14} color={token("muted-foreground")} />
                      <Text style={{ numberOfLines: 1, userSelect: "text" }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                        {path()}
                      </Text>
                      <Button
                        testID={`trusted-project-revoke-${path()}`}
                        class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-destructive/10"
                        onPress={() => props.store.removeTrustedProject(path())}
                      >
                        <Text class="text-xs text-destructive">{t("settings.security.trusted_projects.revoke")}</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </View>
        </View>
      </Scroll>
      <If when={degradedConfirmOpen()}>
        <ConfirmDialog
          testID="developer-sandbox-degraded-confirm"
          title={t("settings.developer.sandbox.degraded_confirm_title")}
          description={t("settings.developer.sandbox.degraded_confirm_description")}
          confirmLabel={t("settings.developer.sandbox.degraded_confirm_accept")}
          cancelLabel={t("settings.developer.sandbox.degraded_confirm_cancel")}
          onConfirm={() => {
            degradedConfirmOpen.set(false);
            props.store.saveSandboxOptions({ allow_degraded: true });
          }}
          onCancel={() => degradedConfirmOpen.set(false)}
        />
      </If>
    </View>
  );
}
