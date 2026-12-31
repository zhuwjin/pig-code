import { Clipboard, effect, linkedSignal, Scroll, signal, Text, token, View } from "nsh";
import { Button, Input, Switch, Tooltip } from "nsh/base";
import { t } from "../../i18n";
import type { BrowserMode, LspServerConfig, LspServerStatus } from "../../protocol";
import type { UiContext } from "../../ui-context";
import { switchClasses } from "../../ui/switch";
import { Icon } from "../icon";
import { Segmented } from "../segmented";
import { createSettingsAnchors, type SettingsFocusRequest } from "./settings-search";

const LSP_INSTALL_COMMANDS: Record<string, string> = {
  rust: "rustup component add rust-analyzer",
  typescript: "npm i -g @vtsls/language-server typescript",
  csharp: "dotnet tool install -g roslyn-language-server --prerelease",
  python: "pip install basedpyright",
  go: "go install golang.org/x/tools/gopls@latest",
  cpp: "winget install LLVM.LLVM",
};

function basenameOf(path: string): string {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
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

function parseExtensions(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\s,;\n]+/)) {
    const cleaned = part.trim().replace(/^\.+/, "").toLowerCase();
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}

function parseArgs(raw: string): string[] {
  return raw
    .trim()
    .split(/\s+/)
    .filter(Boolean);
}

function ActionTooltip(props: { label: string }) {
  return (
    <Tooltip delay={220} class="max-w-80 rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
      <Text class="font-mono text-[11px] text-foreground">{props.label}</Text>
    </Tooltip>
  );
}

export function ToolsSettings(props: UiContext & {
  focus?: () => SettingsFocusRequest | null;
}) {
  const anchors = createSettingsAnchors(() => props.focus?.() ?? null);
  const config = () => props.store.config();
  const browserMode = (): BrowserMode => config()?.browser?.mode ?? "headless";
  const cdpUrl = linkedSignal(() => config()?.browser?.cdp_url ?? "");
  const executable = linkedSignal(() => config()?.browser?.executable ?? "");
  const desktopEnabled = () => config()?.desktop?.enabled ?? false;
  const desktopDeniedInput = linkedSignal(() => (config()?.desktop?.denied_apps ?? []).join(", "));
  const desktopAllowedInput = linkedSignal(() => (config()?.desktop?.allowed_apps ?? []).join(", "));
  const historySearchEnabled = () => config()?.history_search?.enabled ?? false;

  // LSP state
  const lspEnabled = () => config()?.lsp?.enabled ?? true;
  const lspStatuses = () => props.store.lspStatuses();
  const lspLoading = () => props.store.lspStatusLoading();
  const lspIdleBucket = (): "300" | "600" | "1800" => {
    const secs = config()?.lsp?.idle_timeout_secs ?? 600;
    if (secs <= 300) return "300";
    if (secs >= 1800) return "1800";
    return "600";
  };
  const lspReadyCount = () => lspStatuses().filter((s) => s.enabled && s.available).length;
  const copiedInstallId = signal<string | null>(null);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;

  // Inline edit drawer state for an existing server
  const editingLspId = signal<string | null>(null);
  const editCmd = signal("");
  const editArgs = signal("");
  const editExts = signal("");
  const editSolution = signal("");
  const editConfiguration = signal("");
  const editPlatform = signal("");

  // Inline add form state for a new custom server
  const addingLsp = signal(false);
  const newId = signal("");
  const newExts = signal("");
  const newCmd = signal("");
  const newArgs = signal("");
  const newError = signal("");

  effect(() => {
    void config()?.lsp;
    if (props.desktopConn && props.store.connectionState() !== "connected") return;
    queueMicrotask(() => {
      props.store.refreshLspStatus();
    });
  });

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

  const idleTimeoutOptions = () => [
    { value: "300" as const, label: t("settings.developer.lsp.idle_5m") },
    { value: "600" as const, label: t("settings.developer.lsp.idle_10m") },
    { value: "1800" as const, label: t("settings.developer.lsp.idle_30m") },
  ];

  const browserModeOptions = () => [
    { value: "headless" as const, label: t("settings.developer.browser.mode_headless") },
    { value: "attach" as const, label: t("settings.developer.browser.mode_attach") },
    { value: "headed" as const, label: t("settings.developer.browser.mode_headed") },
  ];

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

  const toggleLspServer = (item: LspServerStatus, enabled: boolean) => {
    const existing = config()?.lsp?.servers?.[item.id];
    const next: LspServerConfig = {
      ...(existing ?? {}),
      enabled,
    };
    // If re-enabling a builtin that has no other custom fields, remove redundant override.
    if (
      item.builtin &&
      enabled &&
      !next.command &&
      !(next.args && next.args.length > 0) &&
      !(next.extensions && next.extensions.length > 0) &&
      !next.solution &&
      !next.configuration &&
      !next.platform &&
      !(next.env && Object.keys(next.env).length > 0)
    ) {
      props.store.saveLspServer(item.id, null);
    } else {
      props.store.saveLspServer(item.id, next);
    }
  };

  const openEditServer = (item: LspServerStatus) => {
    if (editingLspId() === item.id) {
      editingLspId.set(null);
      return;
    }
    const existing = config()?.lsp?.servers?.[item.id];
    editCmd.set(existing?.command ?? "");
    editArgs.set((existing?.args ?? []).join(" "));
    editExts.set((existing?.extensions ?? item.extensions).join(", "));
    editSolution.set(existing?.solution ?? "");
    editConfiguration.set(existing?.configuration ?? "");
    editPlatform.set(existing?.platform ?? "");
    addingLsp.set(false);
    editingLspId.set(item.id);
  };

  const saveEditServer = (item: LspServerStatus) => {
    const existing = config()?.lsp?.servers?.[item.id];
    const cmd = editCmd().trim() || null;
    const args = parseArgs(editArgs());
    const exts = item.builtin ? (existing?.extensions ?? []) : parseExtensions(editExts());
    const solution = item.id === "csharp" ? (editSolution().trim() || null) : (existing?.solution ?? null);
    const configuration =
      item.id === "csharp" ? (editConfiguration().trim() || null) : (existing?.configuration ?? null);
    const platform =
      item.id === "csharp" ? (editPlatform().trim() || null) : (existing?.platform ?? null);
    const enabled = existing?.enabled ?? true;
    const next: LspServerConfig = {
      ...(existing ?? {}),
      enabled,
      command: cmd,
      args,
      extensions: exts,
      solution,
      configuration,
      platform,
    };
    if (
      item.builtin &&
      enabled &&
      !cmd &&
      args.length === 0 &&
      exts.length === 0 &&
      !solution &&
      !configuration &&
      !platform &&
      !(next.env && Object.keys(next.env).length > 0)
    ) {
      props.store.saveLspServer(item.id, null);
    } else {
      props.store.saveLspServer(item.id, next);
    }
    editingLspId.set(null);
  };

  const resetOrDeleteServer = (item: LspServerStatus) => {
    props.store.saveLspServer(item.id, null);
    editingLspId.set(null);
  };

  const submitNewServer = () => {
    const id = newId().trim().toLowerCase().replace(/[^a-z0-9_-]+/g, "-");
    const exts = parseExtensions(newExts());
    const cmd = newCmd().trim();
    if (!id || exts.length === 0 || !cmd) {
      newError.set(t("settings.developer.lsp.validation_required"));
      return;
    }
    const args = parseArgs(newArgs());
    props.store.saveLspServer(id, {
      enabled: true,
      command: cmd,
      args,
      extensions: exts,
    });
    newId.set("");
    newExts.set("");
    newCmd.set("");
    newArgs.set("");
    newError.set("");
    addingLsp.set(false);
  };

  const copyInstallCommand = (id: string, cmd: string) => {
    void Clipboard.writeText(cmd).then(() => {
      copiedInstallId.set(id);
      if (copiedTimer !== undefined) clearTimeout(copiedTimer);
      copiedTimer = setTimeout(() => {
        if (copiedInstallId() === id) copiedInstallId.set(null);
      }, 1600);
    });
  };

  return (
    <View testID="tools-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="gap-2 border-b border-border pb-4">
            <Text class="text-xl font-semibold text-foreground">{t("settings.tools.title")}</Text>
            <Text class="text-sm text-muted-foreground">{t("settings.tools.description")}</Text>
          </View>

          <View ref={anchors.bind("code-mode")} testID="developer-code-mode-section" class={anchors.cardClass("code-mode")}>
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

          <View ref={anchors.bind("lsp-intelligence")} testID="developer-lsp-section" class={anchors.cardClass("lsp-intelligence")}>
            <View class="flex-row items-center gap-3 border-b border-border p-4">
              <View class="min-w-0 flex-1 gap-1">
                <View class="flex-row items-center gap-2">
                  <Text class="text-sm font-medium text-foreground">{t("settings.developer.lsp.title")}</Text>
                  <If when={lspEnabled() && lspStatuses().length > 0}>
                    <View
                      class={
                        lspReadyCount() > 0
                          ? "flex-row items-center gap-1.5 rounded-full bg-emerald-500/12 px-2 py-0.5"
                          : "flex-row items-center gap-1.5 rounded-full bg-muted px-2 py-0.5"
                      }
                    >
                      <View
                        class={
                          lspReadyCount() > 0
                            ? "h-1.5 w-1.5 rounded-full bg-emerald-500"
                            : "h-1.5 w-1.5 rounded-full bg-muted-foreground/50"
                        }
                      />
                      <Text
                        class={
                          lspReadyCount() > 0
                            ? "text-[11px] font-medium text-emerald-500"
                            : "text-[11px] text-muted-foreground"
                        }
                      >
                        {t("settings.developer.lsp.ready_count", {
                          ready: String(lspReadyCount()),
                          total: String(lspStatuses().length),
                        })}
                      </Text>
                    </View>
                  </If>
                </View>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.lsp.description")}</Text>
              </View>

              <If when={lspEnabled()}>
                <Button
                  testID="developer-lsp-refresh"
                  disabled={lspLoading()}
                  onPress={() => props.store.refreshLspStatus()}
                  class="h-8 w-8 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background hover:bg-accent disabled:opacity-40"
                >
                  <Icon name="refresh-cw" size={13} color={token("muted-foreground")} />
                  <ActionTooltip
                    label={
                      lspLoading()
                        ? t("settings.developer.lsp.refreshing")
                        : t("settings.developer.lsp.refresh")
                    }
                  />
                </Button>
              </If>

              <Switch
                testID="developer-lsp-enabled"
                checked={lspEnabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.lsp.title")}
                onChange={({ checked }) => props.store.saveLspOptions({ enabled: checked })}
                {...switchClasses("md")}
              />
            </View>

            <If when={lspEnabled()}>
              <View class="gap-3 p-4">
                <View class="flex-row items-center justify-between gap-3">
                  <View class="flex-row items-center gap-2.5">
                    <Text class="text-xs text-muted-foreground">
                      {t("settings.developer.lsp.idle_timeout_label")}
                    </Text>
                    <Segmented
                      testID="developer-lsp-idle-timeout"
                      options={idleTimeoutOptions()}
                      value={lspIdleBucket()}
                      onChange={(val) =>
                        props.store.saveLspOptions({ idle_timeout_secs: Number(val) })
                      }
                    />
                  </View>

                  <Button
                    testID="developer-lsp-add-toggle"
                    onPress={() => {
                      editingLspId.set(null);
                      newError.set("");
                      addingLsp.set(!addingLsp());
                    }}
                    class="h-7 shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
                  >
                    <Icon name="plus" size={12} color={token("foreground")} />
                    <Text class="text-xs font-medium text-foreground">
                      {t("settings.developer.lsp.add_server")}
                    </Text>
                  </Button>
                </View>

                <If when={addingLsp()}>
                  <View testID="developer-lsp-add-form" class="gap-2.5 rounded-lg border border-border bg-muted/20 p-3">
                    <View class="flex-row gap-2.5">
                      <View class="flex-1 gap-1">
                        <Text class="text-[11px] font-medium text-muted-foreground">
                          {t("settings.developer.lsp.field_id")}
                        </Text>
                        <Input
                          testID="developer-lsp-new-id"
                          value={newId()}
                          placeholder={t("settings.developer.lsp.field_id_placeholder")}
                          autoCorrect={false}
                          onChange={({ value }) => newId.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                        />
                      </View>
                      <View class="flex-1 gap-1">
                        <Text class="text-[11px] font-medium text-muted-foreground">
                          {t("settings.developer.lsp.field_extensions")}
                        </Text>
                        <Input
                          testID="developer-lsp-new-exts"
                          value={newExts()}
                          placeholder={t("settings.developer.lsp.field_extensions_placeholder")}
                          autoCorrect={false}
                          onChange={({ value }) => newExts.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                        />
                      </View>
                    </View>
                    <View class="flex-row gap-2.5">
                      <View class="flex-1 gap-1">
                        <Text class="text-[11px] font-medium text-muted-foreground">
                          {t("settings.developer.lsp.field_command")}
                        </Text>
                        <Input
                          testID="developer-lsp-new-cmd"
                          value={newCmd()}
                          placeholder="zls"
                          autoCorrect={false}
                          onChange={({ value }) => newCmd.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                        />
                      </View>
                      <View class="flex-1 gap-1">
                        <Text class="text-[11px] font-medium text-muted-foreground">
                          {t("settings.developer.lsp.field_args")}
                        </Text>
                        <Input
                          testID="developer-lsp-new-args"
                          value={newArgs()}
                          placeholder="--stdio"
                          autoCorrect={false}
                          onChange={({ value }) => newArgs.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                        />
                      </View>
                    </View>
                    <View class="flex-row items-center justify-between gap-2 pt-0.5">
                      <Text class="min-w-0 flex-1 text-[11px] text-destructive">
                        {newError()}
                      </Text>
                      <View class="flex-row items-center gap-2">
                        <Button
                          onPress={() => {
                            addingLsp.set(false);
                            newError.set("");
                          }}
                          class="h-7 rounded-(--radius) border border-border px-2.5 hover:bg-accent"
                        >
                          <Text class="text-xs text-muted-foreground">
                            {t("settings.developer.lsp.cancel")}
                          </Text>
                        </Button>
                        <Button
                          testID="developer-lsp-new-save"
                          onPress={submitNewServer}
                          class="h-7 rounded-(--radius) bg-primary px-3 hover:opacity-90"
                        >
                          <Text class="text-xs font-medium text-primary-foreground">
                            {t("settings.developer.lsp.save")}
                          </Text>
                        </Button>
                      </View>
                    </View>
                  </View>
                </If>

                <If when={lspStatuses().length > 0}>
                  <View class="gap-1.5">
                    {lspStatuses().map((item) => {
                      const overrideCfg = config()?.lsp?.servers?.[item.id];
                      const hasOverride = Boolean(overrideCfg);
                      const cmdName = item.resolved_command ? basenameOf(item.resolved_command) : null;
                      const readyDetail = cmdName
                        ? item.adapter && item.adapter !== "standard"
                          ? `${cmdName} · ${item.adapter}`
                          : cmdName
                        : null;
                      const candidatesText = (item.candidates ?? []).join(" / ");
                      const installCmd = LSP_INSTALL_COMMANDS[item.id];
                      const isCopied = copiedInstallId() === item.id;
                      const isEditing = editingLspId() === item.id;
                      const serverEnabled = overrideCfg?.enabled ?? true;
                      const extSummary = item.extensions.slice(0, 4).map((ext) => `.${ext}`).join(" ");
                      const extraExtCount = item.extensions.length > 4 ? item.extensions.length - 4 : 0;

                      return (
                        <View
                          testID={`developer-lsp-server-${item.id}`}
                          class="overflow-hidden rounded-lg border border-border/70 bg-muted/15"
                        >
                          <View class="flex-row items-center gap-3 px-3 py-2.5">
                            <View
                              class={
                                !serverEnabled
                                  ? "h-2 w-2 shrink-0 rounded-full bg-muted-foreground/20"
                                  : item.available
                                    ? "h-2 w-2 shrink-0 rounded-full bg-emerald-500"
                                    : "h-2 w-2 shrink-0 rounded-full bg-muted-foreground/35"
                              }
                            />

                            <View class="min-w-0 flex-1 gap-0.5">
                              <View class="flex-row items-center gap-1.5">
                                <Text
                                  class={
                                    serverEnabled
                                      ? "text-xs font-medium text-foreground"
                                      : "text-xs font-medium text-muted-foreground"
                                  }
                                >
                                  {item.label}
                                </Text>
                                <View class="rounded bg-muted/70 px-1.5 py-0.5">
                                  <Text class="font-mono text-[10px] text-muted-foreground">
                                    {extraExtCount > 0 ? `${extSummary} +${extraExtCount}` : extSummary}
                                  </Text>
                                </View>
                                <If when={!item.builtin}>
                                  <View class="rounded bg-accent px-1.5 py-0.5">
                                    <Text class="text-[10px] text-accent-foreground">
                                      {t("settings.developer.lsp.custom_badge")}
                                    </Text>
                                  </View>
                                </If>
                                <If when={Boolean(overrideCfg?.solution)}>
                                  <View class="rounded bg-muted/70 px-1.5 py-0.5">
                                    <Text class="font-mono text-[10px] text-muted-foreground">
                                      {basenameOf(overrideCfg!.solution!)}
                                    </Text>
                                  </View>
                                </If>
                                <If when={Boolean(overrideCfg?.configuration || overrideCfg?.platform)}>
                                  <View class="rounded bg-muted/70 px-1.5 py-0.5">
                                    <Text class="font-mono text-[10px] text-muted-foreground">
                                      {[overrideCfg?.configuration, overrideCfg?.platform].filter(Boolean).join("|")}
                                    </Text>
                                  </View>
                                </If>
                              </View>

                              <If when={item.available && Boolean(readyDetail)}>
                                <View class="flex-row items-center">
                                  <Text class="truncate font-mono text-[11px] text-muted-foreground">
                                    {readyDetail}
                                  </Text>
                                  <If when={Boolean(item.resolved_command)}>
                                    <ActionTooltip label={item.resolved_command!} />
                                  </If>
                                </View>
                              </If>

                              <If when={!item.available && Boolean(candidatesText)}>
                                <Text class="truncate font-mono text-[11px] text-muted-foreground/70">
                                  {candidatesText}
                                </Text>
                              </If>
                            </View>

                            <View class="shrink-0 flex-row items-center gap-1.5">
                              <If when={!item.available && Boolean(installCmd)}>
                                <Button
                                  testID={`developer-lsp-install-${item.id}`}
                                  onPress={() => copyInstallCommand(item.id, installCmd!)}
                                  class="h-6 flex-row items-center gap-1 rounded-(--radius) border border-border/80 bg-background/80 px-2 hover:bg-accent"
                                >
                                  <Icon
                                    name={isCopied ? "check" : "copy"}
                                    size={11}
                                    color={token(isCopied ? "foreground" : "muted-foreground")}
                                  />
                                  <Text class="text-[11px] text-muted-foreground">
                                    {isCopied
                                      ? t("settings.developer.lsp.copied")
                                      : t("settings.developer.lsp.copy_install")}
                                  </Text>
                                  <ActionTooltip label={installCmd!} />
                                </Button>
                              </If>

                              <Button
                                testID={`developer-lsp-config-${item.id}`}
                                onPress={() => openEditServer(item)}
                                class={
                                  isEditing
                                    ? "h-7 w-7 items-center justify-center rounded-(--radius) bg-accent"
                                    : "h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
                                }
                              >
                                <Icon name="settings" size={12} color={token("muted-foreground")} />
                                <ActionTooltip label={t("settings.developer.lsp.configure")} />
                              </Button>

                              <Switch
                                testID={`developer-lsp-toggle-${item.id}`}
                                checked={serverEnabled}
                                disabled={!config()}
                                accessibilityLabel={item.label}
                                onChange={({ checked }) => toggleLspServer(item, checked)}
                                {...switchClasses("sm")}
                              />
                            </View>
                          </View>

                          <If when={isEditing}>
                            <View class="gap-2.5 border-t border-border/60 bg-background/60 px-3 py-3">
                              <View class="flex-row gap-2.5">
                                <View class="flex-1 gap-1">
                                  <Text class="text-[11px] font-medium text-muted-foreground">
                                    {t("settings.developer.lsp.field_command")}
                                  </Text>
                                  <Input
                                    value={editCmd()}
                                    placeholder={
                                      candidatesText || t("settings.developer.lsp.field_command_placeholder")
                                    }
                                    autoCorrect={false}
                                    onChange={({ value }) => editCmd.set(value)}
                                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                  />
                                </View>
                                <View class="flex-1 gap-1">
                                  <Text class="text-[11px] font-medium text-muted-foreground">
                                    {t("settings.developer.lsp.field_args")}
                                  </Text>
                                  <Input
                                    value={editArgs()}
                                    placeholder={t("settings.developer.lsp.field_args_placeholder")}
                                    autoCorrect={false}
                                    onChange={({ value }) => editArgs.set(value)}
                                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                  />
                                </View>
                              </View>

                              <If when={item.id === "csharp"}>
                                <View class="gap-1">
                                  <Text class="text-[11px] font-medium text-muted-foreground">
                                    {t("settings.developer.lsp.field_solution")}
                                  </Text>
                                  <Input
                                    value={editSolution()}
                                    placeholder={t("settings.developer.lsp.field_solution_placeholder")}
                                    autoCorrect={false}
                                    onChange={({ value }) => editSolution.set(value)}
                                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                  />
                                </View>
                                <View class="flex-row gap-2.5">
                                  <View class="flex-1 gap-1">
                                    <Text class="text-[11px] font-medium text-muted-foreground">
                                      {t("settings.developer.lsp.field_configuration")}
                                    </Text>
                                    <Input
                                      value={editConfiguration()}
                                      placeholder={t("settings.developer.lsp.field_configuration_placeholder")}
                                      autoCorrect={false}
                                      onChange={({ value }) => editConfiguration.set(value)}
                                      class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                    />
                                  </View>
                                  <View class="flex-1 gap-1">
                                    <Text class="text-[11px] font-medium text-muted-foreground">
                                      {t("settings.developer.lsp.field_platform")}
                                    </Text>
                                    <Input
                                      value={editPlatform()}
                                      placeholder={t("settings.developer.lsp.field_platform_placeholder")}
                                      autoCorrect={false}
                                      onChange={({ value }) => editPlatform.set(value)}
                                      class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                    />
                                  </View>
                                </View>
                              </If>

                              <If when={!item.builtin}>
                                <View class="gap-1">
                                  <Text class="text-[11px] font-medium text-muted-foreground">
                                    {t("settings.developer.lsp.field_extensions")}
                                  </Text>
                                  <Input
                                    value={editExts()}
                                    placeholder={t("settings.developer.lsp.field_extensions_placeholder")}
                                    autoCorrect={false}
                                    onChange={({ value }) => editExts.set(value)}
                                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                                  />
                                </View>
                              </If>

                              <View class="flex-row items-center justify-between gap-2 pt-0.5">
                                <View>
                                  <If when={!item.builtin}>
                                    <Button
                                      onPress={() => resetOrDeleteServer(item)}
                                      class="h-7 flex-row items-center gap-1 rounded-(--radius) border border-destructive/40 px-2.5 hover:bg-destructive/10"
                                    >
                                      <Icon name="trash" size={11} color={token("destructive")} />
                                      <Text class="text-xs text-destructive">
                                        {t("settings.developer.lsp.delete")}
                                      </Text>
                                    </Button>
                                  </If>
                                  <If when={item.builtin && hasOverride}>
                                    <Button
                                      onPress={() => resetOrDeleteServer(item)}
                                      class="h-7 rounded-(--radius) border border-border px-2.5 hover:bg-accent"
                                    >
                                      <Text class="text-xs text-muted-foreground">
                                        {t("settings.developer.lsp.reset")}
                                      </Text>
                                    </Button>
                                  </If>
                                </View>

                                <View class="flex-row items-center gap-2">
                                  <Button
                                    onPress={() => editingLspId.set(null)}
                                    class="h-7 rounded-(--radius) border border-border px-2.5 hover:bg-accent"
                                  >
                                    <Text class="text-xs text-muted-foreground">
                                      {t("settings.developer.lsp.cancel")}
                                    </Text>
                                  </Button>
                                  <Button
                                    onPress={() => saveEditServer(item)}
                                    class="h-7 rounded-(--radius) bg-primary px-3 hover:opacity-90"
                                  >
                                    <Text class="text-xs font-medium text-primary-foreground">
                                      {t("settings.developer.lsp.save")}
                                    </Text>
                                  </Button>
                                </View>
                              </View>
                            </View>
                          </If>
                        </View>
                      );
                    })}
                  </View>
                </If>

                <If when={lspStatuses().length === 0 && !lspLoading()}>
                  <Text class="text-xs text-muted-foreground">{t("settings.developer.lsp.empty")}</Text>
                </If>
              </View>
            </If>
          </View>

          <View ref={anchors.bind("history-search")} testID="developer-history-search-section" class={anchors.cardClass("history-search")}>
            <View class="flex-row items-center gap-4 p-4">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.developer.history_search.title")}</Text>
                <Text class="text-xs text-muted-foreground">{t("settings.developer.history_search.description")}</Text>
              </View>
              <Switch
                testID="developer-history-search-enabled"
                checked={historySearchEnabled()}
                disabled={!config()}
                accessibilityLabel={t("settings.developer.history_search.title")}
                onChange={({ checked }) => props.store.saveHistorySearchOptions({ enabled: checked })}
                {...switchClasses("md")}
              />
            </View>
          </View>

          <View ref={anchors.bind("browser-automation")} testID="developer-browser-section" class={anchors.cardClass("browser-automation")}>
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

          <View ref={anchors.bind("desktop-control")} testID="developer-desktop-section" class={anchors.cardClass("desktop-control")}>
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
                {...switchClasses("md")}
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
        </View>
      </Scroll>
    </View>
  );
}
