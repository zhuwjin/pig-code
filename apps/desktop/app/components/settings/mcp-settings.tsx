import { Scroll, Text, View, effect, signal, token } from "nsh";
import { Button, Input, Switch } from "nsh/base";
import { t } from "../../i18n";
import type { McpServerRecord } from "../../protocol";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
import { Segmented } from "../segmented";

function splitArgs(raw: string): string[] {
  const out: string[] = [];
  let current = "";
  let quote: "\"" | "'" | null = null;
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (quote) {
      if (ch === quote) quote = null;
      else current += ch;
      continue;
    }
    if (ch === "\"" || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (current.length > 0) {
        out.push(current);
        current = "";
      }
    } else {
      current += ch;
    }
  }
  if (current.length > 0) out.push(current);
  return out;
}

function parseKeyValueLines(raw: string): Record<string, string> | undefined {
  const out: Record<string, string> = {};
  let found = false;
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const eq = trimmed.indexOf("=");
    if (eq <= 0) continue;
    const key = trimmed.slice(0, eq).trim();
    const val = trimmed.slice(eq + 1).trim();
    if (key) {
      out[key] = val;
      found = true;
    }
  }
  return found ? out : undefined;
}

export function McpSettings(props: UiContext) {
  const { store } = props;
  const editing = signal<boolean>(false);
  const originalName = signal<string | null>(null);
  const name = signal("");
  const transport = signal<"stdio" | "http">("stdio");
  const command = signal("");
  const argsInput = signal("");
  const url = signal("");
  const timeoutMs = signal("30000");
  const extraPairs = signal("");
  const saving = signal(false);

  effect(() => {
    store.cwd();
    queueMicrotask(() => {
      void store.refreshMcpServers();
    });
  });

  const userServers = () => store.mcpServers().filter((s) => s.scope === "user");
  const projectServers = () => store.mcpServers().filter((s) => s.scope === "project");

  const startCreate = () => {
    originalName.set(null);
    name.set("");
    transport.set("stdio");
    command.set("");
    argsInput.set("");
    url.set("");
    timeoutMs.set("30000");
    extraPairs.set("");
    editing.set(true);
  };

  const startEdit = (record: McpServerRecord) => {
    originalName.set(record.name);
    name.set(record.name);
    transport.set(record.transport === "http" ? "http" : "stdio");
    command.set(record.command ?? "");
    argsInput.set(record.args.join(" "));
    url.set(record.url ?? "");
    timeoutMs.set(String(record.timeout_ms || 30000));
    extraPairs.set("");
    editing.set(true);
  };

  const submit = async () => {
    const trimmedName = name().trim();
    if (!trimmedName) return;
    saving.set(true);
    try {
      const parsedTimeout = Number.parseInt(timeoutMs().trim(), 10);
      const pairs = parseKeyValueLines(extraPairs());
      const result = await store.upsertMcpServer({
        name: trimmedName,
        original_name: originalName(),
        transport: transport(),
        command: transport() === "stdio" ? command().trim() : null,
        args: transport() === "stdio" ? splitArgs(argsInput()) : [],
        env: transport() === "stdio" ? (pairs ?? null) : null,
        url: transport() === "http" ? url().trim() : null,
        headers: transport() === "http" ? (pairs ?? null) : null,
        timeout_ms: Number.isFinite(parsedTimeout) && parsedTimeout > 0 ? parsedTimeout : 30000,
        disabled: false,
      });
      if (result) {
        editing.set(false);
      }
    } finally {
      saving.set(false);
    }
  };

  const renderServerRow = (record: () => McpServerRecord) => {
    const isUser = () => record().scope === "user";
    const summary = () => {
      const r = record();
      if (r.transport === "http") return r.url ?? "";
      return [r.command ?? "", ...r.args].filter(Boolean).join(" ");
    };
    return (
      <View
        testID={`mcp-server-${record().scope}-${record().name}`}
        class="gap-2 border-b border-border p-4 last:border-b-0"
      >
        <View class="flex-row items-center gap-3">
          <View class="min-w-0 flex-1 gap-1">
            <View class="flex-row flex-wrap items-center gap-2">
              <Text class="text-sm font-medium text-foreground">{record().name}</Text>
              <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                {record().transport}
              </Text>
              <Text class="rounded-full border border-border px-2 py-0.5 text-[10px] text-muted-foreground">
                {t(isUser() ? "settings.mcp.scope.user" : "settings.mcp.scope.project")}
              </Text>
              <If when={!record().trusted}>
                <Text class="rounded-full bg-warning/15 px-2 py-0.5 text-[10px] text-warning">
                  {t("settings.mcp.untrusted_project")}
                </Text>
              </If>
              <If when={record().has_env}>
                <Text class="rounded-full bg-muted/60 px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                  {t("settings.mcp.env_count", { count: String(record().env_keys.length) })}
                </Text>
              </If>
              <If when={record().has_headers}>
                <Text class="rounded-full bg-muted/60 px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                  {t("settings.mcp.headers_count", { count: String(record().header_keys.length) })}
                </Text>
              </If>
              <If when={record().has_oauth}>
                <Text class="rounded-full bg-info/15 px-2 py-0.5 text-[10px] text-info">OAuth</Text>
              </If>
            </View>
            <Text style={{ numberOfLines: 1, userSelect: "text" }} class="font-mono text-xs text-muted-foreground">
              {summary()}
            </Text>
            <If when={Boolean(record().error)}>
              <Text class="text-xs text-destructive">{record().error}</Text>
            </If>
          </View>
          <If when={isUser()}>
            <View class="flex-row items-center gap-2">
              <Switch
                testID={`mcp-toggle-${record().name}`}
                checked={!record().disabled}
                accessibilityLabel={record().name}
                onChange={({ checked }) => void store.setMcpServerDisabled(record().name, !checked)}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
              <Button
                testID={`mcp-edit-${record().name}`}
                class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                onPress={() => startEdit(record())}
              >
                <Text class="text-xs text-foreground">{t("common.edit")}</Text>
              </Button>
              <Button
                testID={`mcp-delete-${record().name}`}
                class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-destructive/10"
                onPress={() => void store.deleteMcpServer(record().name)}
              >
                <Text class="text-xs text-destructive">{t("common.delete")}</Text>
              </Button>
            </View>
          </If>
        </View>
      </View>
    );
  };

  return (
    <View testID="mcp-settings" class="min-h-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-5 p-6">
          <View class="flex-row items-start justify-between gap-4 border-b border-border pb-4">
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-lg font-semibold text-foreground">{t("settings.mcp.title")}</Text>
              <Text class="text-xs leading-5 text-muted-foreground">{t("settings.mcp.description")}</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Button
                testID="mcp-refresh"
                class="h-8 flex-row items-center gap-1.5 rounded-(--radius) border border-border px-2.5 hover:bg-accent"
                onPress={() => void store.refreshMcpServers()}
              >
                <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
                <Text class="text-xs text-foreground">{t("settings.mcp.refresh")}</Text>
              </Button>
              <Button
                testID="mcp-add"
                class="h-8 flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3"
                onPress={startCreate}
              >
                <Icon name="plus" size={13} color={token("primary-foreground")} />
                <Text class="text-xs font-medium text-primary-foreground">{t("settings.mcp.add")}</Text>
              </Button>
            </View>
          </View>

          <If when={store.mcpError().length > 0}>
            <View testID="mcp-error" class="rounded-(--radius) border border-destructive/40 bg-destructive/10 px-3 py-2">
              <Text class="text-xs text-destructive">{store.mcpError()}</Text>
            </View>
          </If>

          <If when={editing()}>
            <View testID="mcp-editor" class="gap-4 rounded-xl border border-border bg-card p-4">
              <View class="flex-row items-center justify-between gap-3">
                <Text class="text-sm font-semibold text-foreground">
                  {originalName() ? t("settings.mcp.edit_title") : t("settings.mcp.add_title")}
                </Text>
                <Segmented
                  testID="mcp-transport"
                  options={[
                    { value: "stdio" as const, label: "Stdio" },
                    { value: "http" as const, label: "Streamable HTTP" },
                  ]}
                  value={transport()}
                  onChange={(value) => transport.set(value)}
                />
              </View>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.name_label")}</Text>
                <Input
                  testID="mcp-name-input"
                  value={name()}
                  onChange={({ value }) => name.set(value)}
                  placeholder={t("settings.mcp.name_placeholder")}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                />
              </View>
              <If when={transport() === "stdio"}>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.command_label")}</Text>
                  <Input
                    testID="mcp-command-input"
                    value={command()}
                    onChange={({ value }) => command.set(value)}
                    placeholder="npx"
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.args_label")}</Text>
                  <Input
                    testID="mcp-args-input"
                    value={argsInput()}
                    onChange={({ value }) => argsInput.set(value)}
                    placeholder="-y @modelcontextprotocol/server-filesystem ."
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </If>
              <If when={transport() === "http"}>
                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.url_label")}</Text>
                  <Input
                    testID="mcp-url-input"
                    value={url()}
                    onChange={({ value }) => url.set(value)}
                    placeholder="https://mcp.example.com/mcp"
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </If>
              <View class="flex-row gap-4">
                <View class="flex-1 gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t(transport() === "stdio" ? "settings.mcp.env_label" : "settings.mcp.headers_label")}
                  </Text>
                  <Input
                    testID="mcp-pairs-input"
                    value={extraPairs()}
                    onChange={({ value }) => extraPairs.set(value)}
                    placeholder={transport() === "stdio" ? "TOKEN=..." : "Authorization=Bearer ..."}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                  <Text class="text-[11px] text-muted-foreground">{t("settings.mcp.pairs_hint")}</Text>
                </View>
                <View class="w-40 gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.timeout_label")}</Text>
                  <Input
                    testID="mcp-timeout-input"
                    value={timeoutMs()}
                    onChange={({ value }) => timeoutMs.set(value)}
                    placeholder="30000"
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </View>
              <View class="flex-row justify-end gap-2">
                <Button
                  testID="mcp-cancel"
                  class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent"
                  onPress={() => editing.set(false)}
                >
                  <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
                </Button>
                <Button
                  testID="mcp-save"
                  disabled={saving() || !name().trim() || (transport() === "stdio" ? !command().trim() : !url().trim())}
                  class="rounded-(--radius) bg-primary px-3.5 py-1.5 disabled:opacity-40"
                  onPress={() => void submit()}
                >
                  <Text class="text-xs font-medium text-primary-foreground">{t("common.save")}</Text>
                </Button>
              </View>
            </View>
          </If>

          <View class="gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.user_section")}</Text>
            <If when={userServers().length === 0}>
              <View class="items-center rounded-xl border border-dashed border-border px-6 py-8">
                <Text class="text-sm text-muted-foreground">{t("settings.mcp.empty_user")}</Text>
              </View>
            </If>
            <If when={userServers().length > 0}>
              <View class="rounded-xl border border-border">
                <Each of={userServers()} key={(item) => `user:${item.name}`}>
                  {(item) => renderServerRow(item)}
                </Each>
              </View>
            </If>
          </View>

          <If when={projectServers().length > 0}>
            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">{t("settings.mcp.project_section")}</Text>
              <View class="rounded-xl border border-border">
                <Each of={projectServers()} key={(item) => `project:${item.name}`}>
                  {(item) => renderServerRow(item)}
                </Each>
              </View>
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}
