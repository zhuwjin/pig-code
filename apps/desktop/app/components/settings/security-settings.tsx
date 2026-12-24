import { Scroll, Text, View, effect, linkedSignal, signal, token } from "nsh";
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

const PERMISSION_TOOLS = [
  { value: "Bash", title: "Bash" },
  { value: "ExecCommand", title: "ExecCommand" },
  { value: "Edit", title: "Edit" },
  { value: "Write", title: "Write" },
  { value: "Read", title: "Read" },
  { value: "WebFetch", title: "WebFetch" },
];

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
  const allowedDomainsInput = linkedSignal(() => (config()?.sandbox?.allowed_domains ?? []).join(", "));
  const browserMode = (): BrowserMode => config()?.browser?.mode ?? "headless";
  const cdpUrl = linkedSignal(() => config()?.browser?.cdp_url ?? "");
  const executable = linkedSignal(() => config()?.browser?.executable ?? "");
  const desktopEnabled = () => config()?.desktop?.enabled ?? false;
  const desktopDeniedInput = linkedSignal(() => (config()?.desktop?.denied_apps ?? []).join(", "));
  const desktopAllowedInput = linkedSignal(() => (config()?.desktop?.allowed_apps ?? []).join(", "));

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

  const codeMode = () => config()?.code_mode ?? "off";

  const codeModeOptions = () => [
    { value: "off" as const, label: t("settings.developer.code_mode.mode_off") },
    { value: "hybrid" as const, label: t("settings.developer.code_mode.mode_hybrid") },
    { value: "code_only" as const, label: t("settings.developer.code_mode.mode_code_only") },
  ];

  const codeModeHintKey = () => {
    const mode = codeMode();
    if (mode === "hybrid") return "settings.developer.code_mode.hint_hybrid" as const;
    if (mode === "code_only") return "settings.developer.code_mode.hint_code_only" as const;
    return "settings.developer.code_mode.hint_off" as const;
  };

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
  const denyReadRules = () => config()?.sandbox?.deny_read ?? [];
  const newDenyRead = signal("");
  const ruleTool = signal("Bash");
  const rulePattern = signal("");
  const ruleNotice = signal("");

  effect(() => {
    void props.store.cwd();
    queueMicrotask(() => {
      void props.store.refreshPermissions();
    });
  });

  const userAllowRules = () => props.store.permissionsState()?.user.allow ?? [];
  const userDenyRules = () => props.store.permissionsState()?.user.deny ?? [];
  const projectPerms = () => props.store.permissionsState()?.project ?? null;
  const projectPermsTrusted = () => Boolean(props.store.permissionsState()?.project_trusted);

  const addPermissionRule = (kind: "allow" | "deny") => {
    const pattern = rulePattern().trim();
    if (!pattern) {
      ruleNotice.set(t("settings.security.permissions.invalid_rule"));
      return;
    }
    const raw = `${ruleTool()}(${pattern})`;
    ruleNotice.set("");
    const nextAllow =
      kind === "allow"
        ? Array.from(new Set([...userAllowRules(), raw]))
        : userAllowRules();
    const nextDeny =
      kind === "deny"
        ? Array.from(new Set([...userDenyRules(), raw]))
        : userDenyRules();
    rulePattern.set("");
    void props.store.saveUserPermissions(nextAllow, nextDeny).then((saved) => {
      if (saved) ruleNotice.set(t("settings.security.permissions.saved"));
    });
  };

  const removePermissionRule = (kind: "allow" | "deny", rule: string) => {
    const nextAllow =
      kind === "allow"
        ? userAllowRules().filter((item) => item !== rule)
        : userAllowRules();
    const nextDeny =
      kind === "deny"
        ? userDenyRules().filter((item) => item !== rule)
        : userDenyRules();
    void props.store.saveUserPermissions(nextAllow, nextDeny);
  };

  const addDenyReadRule = () => {
    const value = newDenyRead().trim();
    if (!value) return;
    const next = Array.from(new Set([...denyReadRules(), value]));
    newDenyRead.set("");
    props.store.saveSandboxOptions({ deny_read: next });
  };

  const removeDenyReadRule = (rule: string) => {
    props.store.saveSandboxOptions({
      deny_read: denyReadRules().filter((item) => item !== rule),
    });
  };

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

          <View testID="developer-code-mode-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">{t("settings.developer.code_mode.title")}</Text>
              <Text class="text-xs text-muted-foreground">{t("settings.developer.code_mode.description")}</Text>
            </View>
            <View class="gap-3 p-4">
              <View class="flex-row items-center justify-between gap-4">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.code_mode.mode_label")}</Text>
                <Segmented
                  testID="developer-code-mode"
                  options={codeModeOptions()}
                  value={codeMode()}
                  onChange={(mode) => props.store.saveCodeMode(mode)}
                />
              </View>
              <Text testID="developer-code-mode-hint" class="text-xs leading-5 text-muted-foreground">
                {t(codeModeHintKey())}
              </Text>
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
                    autoCorrect={false}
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
                  autoCorrect={false}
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

          <View testID="security-permissions-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">
                {t("settings.security.permissions.title")}
              </Text>
              <Text class="text-xs leading-5 text-muted-foreground">
                {t("settings.security.permissions.description")}
              </Text>
            </View>
            <View class="gap-4 p-4">
              <View class="flex-row flex-wrap items-center gap-2">
                <View class="w-36">
                  <Select
                    items={PERMISSION_TOOLS}
                    value={ruleTool()}
                    onChange={({ value }) => {
                      if (value) ruleTool.set(value);
                    }}
                    accessibilityLabel={t("settings.security.permissions.tool_label")}
                    placement="bottom"
                    align="start"
                    popupClass="w-44 rounded-xl border border-border bg-popover p-1 shadow-xl"
                    itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
                    renderItem={(item) => (
                      <Text class="font-mono text-xs text-foreground">{item.title}</Text>
                    )}
                    trigger={
                      <View
                        role="button"
                        testID="permissions-tool-select"
                        class="h-9 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
                      >
                        <Text class="min-w-0 flex-1 font-mono text-xs text-foreground">
                          {ruleTool()}
                        </Text>
                        <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                      </View>
                    }
                  />
                </View>
                <Input
                  testID="permissions-pattern-input"
                  value={rulePattern()}
                  placeholder={t("settings.security.permissions.pattern_placeholder")}
                  autoCorrect={false}
                  onChange={({ value }) => rulePattern.set(value)}
                  onSubmit={() => addPermissionRule("allow")}
                  class="h-9 min-w-48 flex-1 rounded-(--radius) border border-border bg-background px-3 font-mono text-xs text-foreground"
                />
                <Button
                  testID="permissions-add-allow"
                  class="h-9 rounded-(--radius) border border-primary/40 bg-primary/15 px-3 hover:bg-primary/25"
                  onPress={() => addPermissionRule("allow")}
                >
                  <Text class="text-xs font-medium" style={{ color: token("primary") }}>
                    {t("settings.security.permissions.add_allow")}
                  </Text>
                </Button>
                <Button
                  testID="permissions-add-deny"
                  class="h-9 rounded-(--radius) border border-destructive/40 bg-destructive/10 px-3 hover:bg-destructive/20"
                  onPress={() => addPermissionRule("deny")}
                >
                  <Text class="text-xs font-medium text-destructive">
                    {t("settings.security.permissions.add_deny")}
                  </Text>
                </Button>
              </View>
              <If when={Boolean(props.store.permissionsError() || ruleNotice())}>
                <Text
                  class={`text-xs ${props.store.permissionsError() ? "text-destructive" : "text-muted-foreground"}`}
                >
                  {props.store.permissionsError() || ruleNotice()}
                </Text>
              </If>
              <View class="gap-2">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("settings.security.permissions.allow_title")}
                </Text>
                <If when={userAllowRules().length === 0}>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.security.permissions.empty_allow")}
                  </Text>
                </If>
                <View class="flex-row flex-wrap gap-1.5">
                  <Each of={userAllowRules()} key={(rule) => rule}>
                    {(rule) => (
                      <View
                        testID={`perm-allow-${rule()}`}
                        class="flex-row items-center gap-1.5 rounded-full border border-primary/30 bg-primary/10 px-2.5 py-1"
                      >
                        <Text class="font-mono text-xs text-foreground">{rule()}</Text>
                        <Button
                          testID={`perm-allow-remove-${rule()}`}
                          accessibilityLabel={t("settings.security.permissions.remove")}
                          class="h-4 w-4 items-center justify-center rounded-full hover:bg-accent"
                          onPress={() => removePermissionRule("allow", rule())}
                        >
                          <Icon name="x" size={11} color={token("muted-foreground")} />
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
              <View class="gap-2">
                <Text class="text-xs font-medium text-muted-foreground">
                  {t("settings.security.permissions.deny_title")}
                </Text>
                <If when={userDenyRules().length === 0}>
                  <Text class="text-xs text-muted-foreground">
                    {t("settings.security.permissions.empty_deny")}
                  </Text>
                </If>
                <View class="flex-row flex-wrap gap-1.5">
                  <Each of={userDenyRules()} key={(rule) => rule}>
                    {(rule) => (
                      <View
                        testID={`perm-deny-${rule()}`}
                        class="flex-row items-center gap-1.5 rounded-full border border-destructive/35 bg-destructive/10 px-2.5 py-1"
                      >
                        <Text class="font-mono text-xs text-destructive">{rule()}</Text>
                        <Button
                          testID={`perm-deny-remove-${rule()}`}
                          accessibilityLabel={t("settings.security.permissions.remove")}
                          class="h-4 w-4 items-center justify-center rounded-full hover:bg-destructive/20"
                          onPress={() => removePermissionRule("deny", rule())}
                        >
                          <Icon name="x" size={11} color={token("destructive")} />
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
              <If when={Boolean(projectPerms())}>
                <View class="gap-1.5 rounded-lg border border-border/70 bg-muted/20 p-3">
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.security.permissions.project_title")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t(
                      projectPermsTrusted()
                        ? "settings.security.permissions.project_trusted"
                        : "settings.security.permissions.project_untrusted",
                    )}
                  </Text>
                  <If when={(projectPerms()?.allow.length ?? 0) > 0}>
                    <Text class="font-mono text-[11px] text-muted-foreground">
                      {`allow: ${projectPerms()!.allow.join(", ")}`}
                    </Text>
                  </If>
                  <If when={(projectPerms()?.deny.length ?? 0) > 0}>
                    <Text class="font-mono text-[11px] text-destructive">
                      {`deny: ${projectPerms()!.deny.join(", ")}`}
                    </Text>
                  </If>
                </View>
              </If>
            </View>
          </View>

          <View testID="security-deny-read-section" class="rounded-xl border border-border">
            <View class="gap-1 border-b border-border p-4">
              <Text class="text-sm font-medium text-foreground">
                {t("settings.security.deny_read.title")}
              </Text>
              <Text class="text-xs leading-5 text-muted-foreground">
                {t("settings.security.deny_read.description")}
              </Text>
            </View>
            <View class="gap-3 p-4">
              <View class="flex-row items-center gap-2">
                <Input
                  testID="sandbox-deny-read-input"
                  value={newDenyRead()}
                  placeholder={t("settings.security.deny_read.placeholder")}
                  autoCorrect={false}
                  onChange={({ value }) => newDenyRead.set(value)}
                  onSubmit={addDenyReadRule}
                  class="h-9 min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-3 font-mono text-xs text-foreground"
                />
                <Button
                  testID="sandbox-deny-read-add"
                  disabled={!config() || !newDenyRead().trim()}
                  class="h-9 rounded-(--radius) border border-border bg-card px-3 hover:bg-accent disabled:opacity-40"
                  onPress={addDenyReadRule}
                >
                  <Text class="text-xs text-foreground">{t("settings.security.deny_read.add")}</Text>
                </Button>
              </View>
              <If when={denyReadRules().length === 0}>
                <Text class="text-xs text-muted-foreground">
                  {t("settings.security.deny_read.empty")}
                </Text>
              </If>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={denyReadRules()} key={(rule) => rule}>
                  {(rule) => (
                    <View
                      testID={`sandbox-deny-read-${rule()}`}
                      class="flex-row items-center gap-1.5 rounded-full border border-border bg-muted/40 px-2.5 py-1"
                    >
                      <Text class="font-mono text-xs text-foreground">{rule()}</Text>
                      <Button
                        testID={`sandbox-deny-read-remove-${rule()}`}
                        accessibilityLabel={t("settings.security.permissions.remove")}
                        class="h-4 w-4 items-center justify-center rounded-full hover:bg-accent"
                        onPress={() => removeDenyReadRule(rule())}
                      >
                        <Icon name="x" size={11} color={token("muted-foreground")} />
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </View>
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
