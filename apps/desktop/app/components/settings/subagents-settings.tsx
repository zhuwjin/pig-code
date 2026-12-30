import { Scroll, Text, View, computed, effect, signal, token } from "nsh";
import { Button, Dialog, Input, Select, Switch, Tooltip } from "nsh/base";
import { revealLocalPath } from "../../desktop-paths";
import { t, type MessageKey } from "../../i18n";
import type {
  SubagentProfileSnapshot,
  SubagentSaveInput,
  SubagentSource,
} from "../../protocol";
import type { UiContext } from "../../ui-context";
import { ConfirmDialog } from "../../ui/dialog";
import {
  DIALOG_BACKDROP_BLUR_STYLE,
  FLOATING_GLASS_STYLE,
  POPUP_MOTION_CLASS,
  popupGlassProps,
} from "../../ui/glass";
import { switchClasses } from "../../ui/switch";
import { Icon } from "../icon";

type SourceFilter = "all" | SubagentSource;

const SOURCE_FILTERS: { id: SourceFilter; labelKey: MessageKey }[] = [
  { id: "all", labelKey: "settings.subagents.filter_all" },
  { id: "built_in", labelKey: "settings.subagents.source.built_in" },
  { id: "plugin", labelKey: "settings.subagents.source.plugin" },
  { id: "user", labelKey: "settings.subagents.source.user" },
  { id: "project", labelKey: "settings.subagents.source.project" },
];

const THOUGHT_LEVELS: { value: string; labelKey: MessageKey }[] = [
  { value: "", labelKey: "settings.subagents.thought_default" },
  { value: "minimal", labelKey: "settings.subagents.thought_minimal" },
  { value: "low", labelKey: "settings.subagents.thought_low" },
  { value: "medium", labelKey: "settings.subagents.thought_medium" },
  { value: "high", labelKey: "settings.subagents.thought_high" },
  { value: "xhigh", labelKey: "settings.subagents.thought_xhigh" },
];

function sourceLabelKey(source: SubagentSource): MessageKey {
  switch (source) {
    case "built_in":
      return "settings.subagents.source.built_in";
    case "plugin":
      return "settings.subagents.source.plugin";
    case "user":
      return "settings.subagents.source.user";
    case "project":
      return "settings.subagents.source.project";
  }
}

function ActionTooltip(props: { label: string }) {
  return (
    <Tooltip delay={250} class="max-w-72 rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
      <Text class="text-xs text-foreground">{props.label}</Text>
    </Tooltip>
  );
}

export function SubagentsSettings(props: UiContext) {
  const { store } = props;

  const query = signal("");
  const sourceFilter = signal<SourceFilter>("all");
  const expandedPrompts = signal<Record<string, boolean>>({});
  const deleteTarget = signal<SubagentProfileSnapshot | null>(null);
  const saving = signal(false);
  const notice = signal("");

  // Editor state
  const editorOpen = signal(false);
  const editingOriginalName = signal<string | null>(null);
  const editorScope = signal<"user" | "project">("user");
  const editorName = signal("");
  const editorDescription = signal("");
  const editorModel = signal("");
  const editorThoughtLevel = signal("");
  const editorMaxTurns = signal("");
  const editorInjectAgentsMd = signal(true);
  const editorRestrictTools = signal(false);
  const editorTools = signal<string[]>([]);
  const editorAllowDelegation = signal(true);
  const editorPrompt = signal("");
  const editorError = signal("");

  effect(() => {
    void store.cwd();
    if (props.desktopConn && store.connectionState() !== "connected") return;
    queueMicrotask(() => {
      void store.refreshSubagents();
    });
  });

  const snapshot = () => store.subagentsSnapshot();
  const profiles = () => snapshot()?.profiles ?? [];
  const availableTools = () =>
    snapshot()?.available_tools ?? [
      "Read",
      "Write",
      "Edit",
      "ApplyPatch",
      "Glob",
      "Grep",
      "Lsp",
      "ExecCommand",
      "WriteStdin",
      "TodoList",
      "FetchURL",
      "Browser",
      "Worktree",
      "JobList",
      "JobOutput",
      "JobWait",
      "JobStop",
      "ReadMediaFile",
    ];
  const projectTrusted = () => Boolean(snapshot()?.project_trusted);

  const modelItems = computed(() => [
    { value: "", title: t("settings.subagents.model_inherit") },
    ...store.modelOptions().map(({ provider, model }) => ({
      value: `${provider.id}/${model.id}`,
      title: `${provider.name} / ${model.name ?? model.id}`,
    })),
  ]);

  const modelDisplayTitle = (value: string): string => {
    if (!value) return t("settings.subagents.model_inherit");
    return modelItems().find((item) => item.value === value)?.title ?? value;
  };

  const thoughtItems = () =>
    THOUGHT_LEVELS.map((item) => ({ value: item.value, title: t(item.labelKey) }));

  const thoughtDisplayTitle = (value: string): string => {
    const found = THOUGHT_LEVELS.find((item) => item.value === value);
    return found ? t(found.labelKey) : value;
  };

  const filteredProfiles = computed(() => {
    const filter = sourceFilter();
    const needle = query().trim().toLowerCase();
    return profiles().filter((profile) => {
      if (filter !== "all" && profile.source !== filter) return false;
      if (!needle) return true;
      return (
        profile.name.toLowerCase().includes(needle)
        || profile.description.toLowerCase().includes(needle)
        || (profile.plugin_id?.toLowerCase().includes(needle) ?? false)
      );
    });
  });

  const startCreate = () => {
    editingOriginalName.set(null);
    editorScope.set("user");
    editorName.set("");
    editorDescription.set("");
    editorModel.set("");
    editorThoughtLevel.set("");
    editorMaxTurns.set("");
    editorInjectAgentsMd.set(true);
    editorRestrictTools.set(false);
    editorTools.set(["Read", "Glob", "Grep"]);
    editorAllowDelegation.set(true);
    editorPrompt.set("");
    editorError.set("");
    notice.set("");
    editorOpen.set(true);
  };

  const startEdit = (profile: SubagentProfileSnapshot) => {
    editingOriginalName.set(profile.name);
    editorScope.set(profile.source === "project" ? "project" : "user");
    editorName.set(profile.name);
    editorDescription.set(profile.description);
    editorModel.set(profile.declared_model ?? "");
    editorThoughtLevel.set(profile.declared_thought_level ?? "");
    editorMaxTurns.set(profile.max_turns ? String(profile.max_turns) : "");
    editorInjectAgentsMd.set(profile.inject_agents_md);
    const hasRestrictedTools =
      Array.isArray(profile.tools)
      && profile.tools.length > 0
      && !profile.tools.includes("*");
    editorRestrictTools.set(hasRestrictedTools);
    editorTools.set(hasRestrictedTools ? [...profile.tools!] : ["Read", "Glob", "Grep"]);
    editorAllowDelegation.set(!(Array.isArray(profile.subagents) && profile.subagents.length === 0));
    editorPrompt.set(profile.system_prompt);
    editorError.set("");
    notice.set("");
    editorOpen.set(true);
  };

  const startClone = (profile: SubagentProfileSnapshot) => {
    editingOriginalName.set(null);
    editorScope.set("user");
    editorName.set(`${profile.name}-custom`.slice(0, 50));
    editorDescription.set(profile.description);
    editorModel.set(profile.effective_model ?? "");
    editorThoughtLevel.set(profile.effective_thought_level ?? "");
    editorMaxTurns.set(profile.max_turns ? String(profile.max_turns) : "");
    editorInjectAgentsMd.set(profile.inject_agents_md);
    const hasRestrictedTools =
      Array.isArray(profile.tools)
      && profile.tools.length > 0
      && !profile.tools.includes("*");
    editorRestrictTools.set(hasRestrictedTools);
    editorTools.set(hasRestrictedTools ? [...profile.tools!] : ["Read", "Glob", "Grep"]);
    editorAllowDelegation.set(!(Array.isArray(profile.subagents) && profile.subagents.length === 0));
    editorPrompt.set(profile.system_prompt);
    editorError.set("");
    notice.set("");
    editorOpen.set(true);
  };

  const toggleEditorTool = (toolName: string) => {
    editorTools.update((current) =>
      current.includes(toolName)
        ? current.filter((item) => item !== toolName)
        : [...current, toolName],
    );
  };

  const submitEditor = async () => {
    if (saving()) return;
    const name = editorName().trim();
    if (!/^[a-zA-Z0-9-]{3,50}$/.test(name)) {
      editorError.set(t("settings.subagents.validation_name"));
      return;
    }
    const description = editorDescription().trim();
    if (!description) {
      editorError.set(t("settings.subagents.validation_description"));
      return;
    }
    const prompt = editorPrompt().trim();
    if (!prompt) {
      editorError.set(t("settings.subagents.validation_prompt"));
      return;
    }
    const maxTurnsRaw = editorMaxTurns().trim();
    let maxTurns: number | null = null;
    if (maxTurnsRaw) {
      const parsed = Number(maxTurnsRaw);
      if (!Number.isInteger(parsed) || parsed <= 0) {
        editorError.set(t("settings.subagents.validation_max_turns"));
        return;
      }
      maxTurns = parsed;
    }
    if (editorRestrictTools() && editorTools().length === 0) {
      editorError.set(t("settings.subagents.validation_tools"));
      return;
    }

    const payload: SubagentSaveInput = {
      name,
      previous_name: editingOriginalName(),
      scope: editorScope(),
      description,
      tools: editorRestrictTools() ? editorTools() : null,
      subagents: editorAllowDelegation() ? null : [],
      model: editorModel().trim() || null,
      thought_level: editorModel().trim() ? (editorThoughtLevel().trim() || null) : null,
      max_turns: maxTurns,
      inject_agents_md: editorInjectAgentsMd(),
      system_prompt: prompt,
    };

    saving.set(true);
    editorError.set("");
    try {
      const saved = await store.saveSubagent(payload);
      if (saved) {
        editorOpen.set(false);
        notice.set(t("settings.subagents.saved", { name }));
      } else if (store.subagentsError()) {
        editorError.set(store.subagentsError());
      }
    } finally {
      saving.set(false);
    }
  };

  const confirmDelete = async () => {
    const target = deleteTarget();
    deleteTarget.set(null);
    if (!target || (target.source !== "user" && target.source !== "project")) return;
    const deleted = await store.deleteSubagent(target.source, target.name);
    if (deleted) {
      notice.set(t("settings.subagents.deleted", { name: target.name }));
    }
  };

  const applyQuickOverride = async (
    profile: SubagentProfileSnapshot,
    model: string | null,
    thoughtLevel: string | null,
  ) => {
    const effectiveModel = model?.trim() || null;
    const effectiveThought = effectiveModel ? (thoughtLevel?.trim() || null) : null;
    await store.setSubagentModelOverride(profile.name, effectiveModel, effectiveThought);
  };

  const togglePromptExpanded = (name: string) => {
    expandedPrompts.update((prev) => ({ ...prev, [name]: !prev[name] }));
  };

  return (
    <View testID="subagents-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="flex-row items-start justify-between gap-4 border-b border-border pb-4">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xl font-semibold text-foreground">
                {t("settings.subagents.title")}
              </Text>
              <Text class="text-sm text-muted-foreground">
                {t("settings.subagents.description")}
              </Text>
            </View>
            <View class="shrink-0 flex-row items-center gap-2">
              <Button
                testID="subagents-refresh"
                disabled={store.subagentsLoading()}
                class="h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) border border-border px-3 hover:bg-accent disabled:opacity-40"
                onPress={() => void store.refreshSubagents()}
              >
                <Icon name="refresh-cw" size={13} color={token("foreground")} />
                <Text class="text-xs text-foreground">{t("settings.subagents.refresh")}</Text>
              </Button>
              <Button
                testID="subagents-create"
                class="h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) bg-primary px-3 hover:opacity-90"
                onPress={startCreate}
              >
                <Icon name="plus" size={14} color={token("primary-foreground")} />
                <Text class="text-xs font-medium text-primary-foreground">
                  {t("settings.subagents.create")}
                </Text>
              </Button>
            </View>
          </View>

          <If when={Boolean(store.subagentsError())}>
            <View testID="subagents-error" class="rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-2.5">
              <Text class="text-xs text-destructive">{store.subagentsError()}</Text>
            </View>
          </If>

          <If when={notice().length > 0}>
            <View testID="subagents-notice" class="rounded-xl border border-border bg-muted/40 px-4 py-2.5">
              <Text class="text-xs text-muted-foreground">{notice()}</Text>
            </View>
          </If>

          <If when={Boolean(snapshot() && !snapshot()!.project_trusted && snapshot()!.untrusted_project_count > 0)}>
            <View
              testID="subagents-untrusted-banner"
              class="flex-row items-center gap-2.5 rounded-xl border border-warning/40 bg-warning/10 px-4 py-3"
            >
              <Icon name="shield-alert" size={15} color={token("warning")} class="shrink-0" />
              <Text class="min-w-0 flex-1 text-xs leading-5 text-foreground">
                {t("settings.subagents.untrusted_project_notice", {
                  count: String(snapshot()!.untrusted_project_count),
                })}
              </Text>
            </View>
          </If>

          <View class="flex-row flex-wrap items-center gap-2">
            <View class="h-9 min-w-48 flex-1 flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-2.5">
              <Icon name="search" size={13} color={token("muted-foreground")} />
              <Input
                testID="subagents-search"
                value={query()}
                placeholder={t("settings.subagents.search_placeholder")}
                autoCorrect={false}
                onChange={({ value }) => query.set(value)}
                class="min-w-0 flex-1 px-0 py-0 text-xs text-foreground placeholder:text-muted-foreground"
              />
              <If when={query().length > 0}>
                <Button
                  testID="subagents-search-clear"
                  accessibilityLabel={t("search.clear_label")}
                  class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-accent"
                  onPress={() => query.set("")}
                >
                  <Icon name="x" size={11} color={token("muted-foreground")} />
                </Button>
              </If>
            </View>
            <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
              <Each of={SOURCE_FILTERS} key={(item) => item.id}>
                {(item) => {
                  const selected = () => sourceFilter() === item().id;
                  return (
                    <Button
                      testID={`subagents-filter-${item().id}`}
                      selected={selected()}
                      class="h-7 shrink-0 items-center justify-center rounded-md px-2.5 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground"
                      onPress={() => sourceFilter.set(item().id)}
                    >
                      <Text class="text-xs font-medium">{t(item().labelKey)}</Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <If when={store.subagentsLoading() && profiles().length === 0}>
            <View class="items-center justify-center py-8">
              <Text class="text-xs text-muted-foreground">{t("settings.subagents.loading")}</Text>
            </View>
          </If>

          <If when={!store.subagentsLoading() && filteredProfiles().length === 0}>
            <View class="items-center justify-center rounded-xl border border-dashed border-border px-4 py-8">
              <Text class="text-xs text-muted-foreground">{t("settings.subagents.no_matches")}</Text>
            </View>
          </If>

          <View testID="subagents-list" class="gap-3">
            <Each of={filteredProfiles()} key={(p) => `${p.source}:${p.name}`}>
              {(profile) => {
                const isPromptOpen = () => Boolean(expandedPrompts()[profile().name]);
                const usesFrontmatterModel = () => Boolean(profile().declared_model);
                const overrideModelValue = () => profile().override_model ?? "";
                const overrideThoughtValue = () => profile().override_thought_level ?? "";
                const toolSummary = () => {
                  const tools = profile().tools;
                  if (!tools || tools.length === 0 || tools.includes("*")) {
                    return t("settings.subagents.tools_all");
                  }
                  const preview = tools.slice(0, 4).join(", ");
                  return tools.length > 4
                    ? `${preview} +${tools.length - 4}`
                    : preview;
                };

                return (
                  <View
                    testID={`subagent-card-${profile().name}`}
                    class="gap-3 rounded-xl border border-border bg-card/30 p-4"
                  >
                    <View class="flex-row items-start justify-between gap-3">
                      <View class="min-w-0 flex-1 gap-1">
                        <View class="flex-row flex-wrap items-center gap-1.5">
                          <Text class="font-mono text-sm font-semibold text-foreground">
                            {profile().name}
                          </Text>
                          <View class="rounded-full border border-border bg-muted/60 px-2 py-0.5">
                            <Text class="text-[10px] font-medium text-muted-foreground">
                              {profile().source === "plugin" && profile().plugin_id
                                ? `${t(sourceLabelKey(profile().source))} · ${profile().plugin_id}`
                                : t(sourceLabelKey(profile().source))}
                            </Text>
                          </View>
                          <If when={profile().shadows_builtin}>
                            <View class="rounded-full border border-primary/30 bg-primary/10 px-2 py-0.5">
                              <Text class="text-[10px] font-medium text-primary">
                                {t("settings.subagents.shadows_builtin")}
                              </Text>
                            </View>
                          </If>
                        </View>
                        <Text class="text-xs leading-5 text-muted-foreground">
                          {profile().description}
                        </Text>
                      </View>

                      <View class="shrink-0 flex-row items-center gap-1">
                        <Button
                          testID={`subagent-prompt-toggle-${profile().name}`}
                          tooltip={
                            <ActionTooltip
                              label={t(
                                isPromptOpen()
                                  ? "settings.subagents.hide_prompt"
                                  : "settings.subagents.view_prompt",
                              )}
                            />
                          }
                          class="h-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background px-2 hover:bg-accent"
                          onPress={() => togglePromptExpanded(profile().name)}
                        >
                          <Text class="text-[11px] text-foreground">
                            {t(
                              isPromptOpen()
                                ? "settings.subagents.hide_prompt"
                                : "settings.subagents.view_prompt",
                            )}
                          </Text>
                        </Button>

                        <If when={profile().editable}>
                          <Button
                            testID={`subagent-edit-${profile().name}`}
                            class="h-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background px-2 hover:bg-accent"
                            onPress={() => startEdit(profile())}
                          >
                            <Text class="text-[11px] text-foreground">
                              {t("settings.subagents.edit")}
                            </Text>
                          </Button>
                          <Button
                            testID={`subagent-delete-${profile().name}`}
                            accessibilityLabel={t("settings.subagents.delete")}
                            tooltip={<ActionTooltip label={t("settings.subagents.delete")} />}
                            class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-transparent hover:border-destructive/30 hover:bg-destructive/10"
                            onPress={() => deleteTarget.set(profile())}
                          >
                            <Icon name="trash" size={12} color={token("destructive")} />
                          </Button>
                        </If>

                        <If when={!profile().editable}>
                          <Button
                            testID={`subagent-clone-${profile().name}`}
                            class="h-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background px-2 hover:bg-accent"
                            onPress={() => startClone(profile())}
                          >
                            <Text class="text-[11px] text-foreground">
                              {t("settings.subagents.clone")}
                            </Text>
                          </Button>
                        </If>
                      </View>
                    </View>

                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <View class="rounded-md border border-border/70 bg-background/70 px-2 py-0.5">
                        <Text class="font-mono text-[11px] text-muted-foreground">
                          {toolSummary()}
                        </Text>
                      </View>
                      <If when={Boolean(profile().max_turns)}>
                        <View class="rounded-md border border-border/70 bg-background/70 px-2 py-0.5">
                          <Text class="font-mono text-[11px] text-muted-foreground">
                            {t("settings.subagents.max_turns_badge", {
                              count: String(profile().max_turns!),
                            })}
                          </Text>
                        </View>
                      </If>
                      <If when={!profile().inject_agents_md}>
                        <View class="rounded-md border border-border/70 bg-background/70 px-2 py-0.5">
                          <Text class="text-[11px] text-muted-foreground">
                            {t("settings.subagents.no_agents_md_badge")}
                          </Text>
                        </View>
                      </If>
                      <If when={Array.isArray(profile().subagents) && profile().subagents!.length === 0}>
                        <View class="rounded-md border border-border/70 bg-background/70 px-2 py-0.5">
                          <Text class="text-[11px] text-muted-foreground">
                            {t("settings.subagents.no_delegation_badge")}
                          </Text>
                        </View>
                      </If>
                      <If when={Boolean(profile().path)}>
                        <Button
                          testID={`subagent-reveal-${profile().name}`}
                          tooltip={<ActionTooltip label={t("sidebar.reveal_in_file_manager")} />}
                          class="flex-row items-center gap-1 rounded-md px-1.5 py-0.5 hover:bg-accent"
                          onPress={() => void revealLocalPath(profile().path!)}
                        >
                          <Icon name="folder-open" size={11} color={token("muted-foreground")} />
                          <Text style={{ numberOfLines: 1 }} class="max-w-72 font-mono text-[10px] text-muted-foreground">
                            {profile().path}
                          </Text>
                        </Button>
                      </If>
                    </View>

                    <View class="flex-row flex-wrap items-center gap-2 border-t border-border/60 pt-2.5">
                      <Text class="text-[11px] font-medium text-muted-foreground">
                        {t("settings.subagents.model_override_label")}
                      </Text>

                      <If when={usesFrontmatterModel()}>
                        <View class="rounded-md border border-primary/30 bg-primary/10 px-2 py-0.5">
                          <Text class="font-mono text-[11px] text-primary">
                            {t("settings.subagents.model_declared_badge", {
                              model: modelDisplayTitle(profile().declared_model!),
                            })}
                          </Text>
                        </View>
                      </If>

                      <If when={!usesFrontmatterModel()}>
                        <Select
                          items={modelItems()}
                          value={overrideModelValue()}
                          onChange={({ value }) => {
                            void applyQuickOverride(
                              profile(),
                              value || null,
                              value ? overrideThoughtValue() || null : null,
                            );
                          }}
                          accessibilityLabel={t("settings.subagents.model_override_label")}
                          placement="bottom"
                          align="start"
                          {...popupGlassProps("menu")}
                          popupClass={`max-h-72 w-72 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                          itemClass="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent selected:bg-accent/60"
                          renderItem={(item) => (
                            <View class="flex-row items-center gap-2">
                              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                                {item.title}
                              </Text>
                              <If when={overrideModelValue() === item.value}>
                                <Icon name="check" size={12} color={token("primary")} />
                              </If>
                            </View>
                          )}
                          trigger={
                            <View
                              role="button"
                              testID={`subagent-model-override-${profile().name}`}
                              class="h-7 w-60 cursor-pointer flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
                            >
                              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                                {modelDisplayTitle(overrideModelValue())}
                              </Text>
                              <Icon name="chevron-down" size={11} color={token("muted-foreground")} />
                            </View>
                          }
                        />

                        <If when={Boolean(overrideModelValue())}>
                          <Select
                            items={thoughtItems()}
                            value={overrideThoughtValue()}
                            onChange={({ value }) => {
                              void applyQuickOverride(
                                profile(),
                                overrideModelValue(),
                                value || null,
                              );
                            }}
                            accessibilityLabel={t("settings.subagents.field_thought")}
                            placement="bottom"
                            align="start"
                            {...popupGlassProps("menu")}
                            popupClass={`w-40 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                            itemClass="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent selected:bg-accent/60"
                            renderItem={(item) => (
                              <Text class="text-xs text-foreground">{item.title}</Text>
                            )}
                            trigger={
                              <View
                                role="button"
                                testID={`subagent-thought-override-${profile().name}`}
                                class="h-7 w-28 cursor-pointer flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
                              >
                                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                                  {thoughtDisplayTitle(overrideThoughtValue())}
                                </Text>
                                <Icon name="chevron-down" size={11} color={token("muted-foreground")} />
                              </View>
                            }
                          />
                          <Button
                            testID={`subagent-reset-override-${profile().name}`}
                            class="h-7 shrink-0 items-center justify-center rounded-(--radius) px-2 hover:bg-accent"
                            onPress={() => void applyQuickOverride(profile(), null, null)}
                          >
                            <Text class="text-[11px] text-muted-foreground">
                              {t("settings.subagents.reset_override")}
                            </Text>
                          </Button>
                        </If>
                      </If>
                    </View>

                    <If when={isPromptOpen()}>
                      <View
                        testID={`subagent-prompt-preview-${profile().name}`}
                        class="rounded-lg border border-border/70 bg-muted/30 p-3"
                      >
                        <Text
                          style={{ userSelect: "text" }}
                          class="font-mono text-[11px] leading-5 text-muted-foreground"
                        >
                          {profile().system_prompt}
                        </Text>
                      </View>
                    </If>
                  </View>
                );
              }}
            </Each>
          </View>
        </View>
      </Scroll>

      <If when={editorOpen()}>
        <Dialog
          open
          animation="fade"
          backdropClass="bg-popover/80"
          backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
          onOpenChange={({ open }) => {
            if (!open) editorOpen.set(false);
          }}
          testID="subagent-editor"
          class="mx-auto mt-[40px] w-[720px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
          style={FLOATING_GLASS_STYLE}
        >
          <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
            <View class="flex-row items-center gap-2">
              <Icon name="waypoints" size={16} color={token("primary")} />
              <Text class="text-base font-semibold text-foreground">
                {t(
                  editingOriginalName()
                    ? "settings.subagents.editor_edit_title"
                    : "settings.subagents.editor_create_title",
                )}
              </Text>
            </View>
            <Button
              testID="subagent-editor-close"
              accessibilityLabel={t("common.cancel")}
              class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-accent"
              onPress={() => editorOpen.set(false)}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>

          <Scroll style={{ maxHeight: 540 }} contentClass="gap-4 px-5 py-4" fadingEdgeLength={{ start: 6, end: 12 }}>
            <If when={editorError().length > 0}>
              <View testID="subagent-editor-error" class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
                <Text class="text-xs text-destructive">{editorError()}</Text>
              </View>
            </If>

            <View class="flex-row flex-wrap gap-4">
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.subagents.field_name")}
                </Text>
                <Input
                  testID="subagent-input-name"
                  autoFocus={!editingOriginalName()}
                  value={editorName()}
                  placeholder="code-reviewer"
                  autoCorrect={false}
                  onChange={({ value }) => editorName.set(value)}
                  class="h-9 rounded-(--radius) border border-border bg-background px-3 font-mono text-xs text-foreground"
                />
                <Text class="text-[11px] text-muted-foreground">
                  {t("settings.subagents.field_name_hint")}
                </Text>
              </View>

              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.subagents.field_scope")}
                </Text>
                <View class="flex-row items-center gap-1 rounded-lg border border-border bg-muted/40 p-1">
                  <Button
                    testID="subagent-scope-user"
                    disabled={Boolean(editingOriginalName())}
                    selected={editorScope() === "user"}
                    class="h-7 flex-1 items-center justify-center rounded-md px-2.5 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground disabled:opacity-60"
                    onPress={() => editorScope.set("user")}
                  >
                    <Text class="text-xs font-medium">{t("settings.subagents.scope_user")}</Text>
                  </Button>
                  <Button
                    testID="subagent-scope-project"
                    disabled={Boolean(editingOriginalName()) || !projectTrusted()}
                    selected={editorScope() === "project"}
                    class="h-7 flex-1 items-center justify-center rounded-md px-2.5 text-muted-foreground hover:bg-accent/60 selected:bg-background selected:text-foreground disabled:opacity-40"
                    onPress={() => editorScope.set("project")}
                  >
                    <Text class="text-xs font-medium">{t("settings.subagents.scope_project")}</Text>
                  </Button>
                </View>
                <Text class="text-[11px] text-muted-foreground">
                  {editorScope() === "project"
                    ? (snapshot()?.project_dir ?? ".pigcode/agents")
                    : (snapshot()?.user_dir ?? "~/.pigcode/agents")}
                </Text>
              </View>
            </View>

            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">
                {t("settings.subagents.field_description")}
              </Text>
              <Input
                testID="subagent-input-description"
                value={editorDescription()}
                placeholder={t("settings.subagents.field_description_placeholder")}
                onChange={({ value }) => editorDescription.set(value)}
                class="h-9 rounded-(--radius) border border-border bg-background px-3 text-xs text-foreground"
              />
            </View>

            <View class="flex-row flex-wrap gap-4">
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.subagents.field_model")}
                </Text>
                <Select
                  items={modelItems()}
                  value={editorModel()}
                  onChange={({ value }) => editorModel.set(value ?? "")}
                  accessibilityLabel={t("settings.subagents.field_model")}
                  placement="bottom"
                  align="start"
                  {...popupGlassProps("menu")}
                  popupClass={`max-h-72 w-72 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                  itemClass="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent selected:bg-accent/60"
                  renderItem={(item) => (
                    <View class="flex-row items-center gap-2">
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                        {item.title}
                      </Text>
                      <If when={editorModel() === item.value}>
                        <Icon name="check" size={12} color={token("primary")} />
                      </If>
                    </View>
                  )}
                  trigger={
                    <View
                      role="button"
                      testID="subagent-input-model"
                      class="h-9 w-full cursor-pointer flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3 hover:bg-accent"
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                        {modelDisplayTitle(editorModel())}
                      </Text>
                      <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                    </View>
                  }
                />
              </View>

              <View class="w-40 gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.subagents.field_thought")}
                </Text>
                <Select
                  items={thoughtItems()}
                  value={editorThoughtLevel()}
                  disabled={!editorModel()}
                  onChange={({ value }) => editorThoughtLevel.set(value ?? "")}
                  accessibilityLabel={t("settings.subagents.field_thought")}
                  placement="bottom"
                  align="start"
                  {...popupGlassProps("menu")}
                  popupClass={`w-44 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                  itemClass="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent selected:bg-accent/60"
                  renderItem={(item) => (
                    <Text class="text-xs text-foreground">{item.title}</Text>
                  )}
                  trigger={
                    <View
                      role="button"
                      testID="subagent-input-thought"
                      class={`h-9 w-full flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-3 ${
                        editorModel() ? "cursor-pointer hover:bg-accent" : "opacity-40"
                      }`}
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                        {thoughtDisplayTitle(editorThoughtLevel())}
                      </Text>
                      <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                    </View>
                  }
                />
              </View>

              <View class="w-32 gap-1.5">
                <Text class="text-xs font-medium text-foreground">
                  {t("settings.subagents.field_max_turns")}
                </Text>
                <Input
                  testID="subagent-input-max-turns"
                  value={editorMaxTurns()}
                  placeholder="20"
                  autoCorrect={false}
                  onChange={({ value }) => editorMaxTurns.set(value)}
                  class="h-9 rounded-(--radius) border border-border bg-background px-3 font-mono text-xs text-foreground"
                />
              </View>
            </View>

            <View class="gap-2 rounded-lg border border-border/70 bg-background/60 p-3">
              <View class="flex-row items-center justify-between gap-3">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.subagents.field_tools")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("settings.subagents.field_tools_hint")}
                  </Text>
                </View>
                <Switch
                  testID="subagent-restrict-tools"
                  checked={editorRestrictTools()}
                  accessibilityLabel={t("settings.subagents.field_tools")}
                  onChange={({ checked }) => editorRestrictTools.set(checked)}
                  {...switchClasses("md")}
                />
              </View>
              <If when={editorRestrictTools()}>
                <View class="flex-row flex-wrap gap-1.5 pt-1">
                  <Each of={availableTools()} key={(tool) => tool}>
                    {(tool) => {
                      const selected = () => editorTools().includes(tool());
                      return (
                        <Button
                          testID={`subagent-tool-${tool()}`}
                          selected={selected()}
                          class={`h-7 shrink-0 items-center justify-center rounded-full border px-2.5 ${
                            selected()
                              ? "border-primary/50 bg-primary/15"
                              : "border-border bg-background hover:bg-accent"
                          }`}
                          onPress={() => toggleEditorTool(tool())}
                        >
                          <Text
                            class={`font-mono text-[11px] ${
                              selected() ? "font-medium text-primary" : "text-muted-foreground"
                            }`}
                          >
                            {tool()}
                          </Text>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </If>
            </View>

            <View class="flex-row flex-wrap gap-4">
              <View class="min-w-56 flex-1 flex-row items-center justify-between gap-3 rounded-lg border border-border/70 bg-background/60 px-3 py-2.5">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.subagents.field_inject_agents_md")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("settings.subagents.field_inject_agents_md_hint")}
                  </Text>
                </View>
                <Switch
                  testID="subagent-inject-agents-md"
                  checked={editorInjectAgentsMd()}
                  accessibilityLabel={t("settings.subagents.field_inject_agents_md")}
                  onChange={({ checked }) => editorInjectAgentsMd.set(checked)}
                  {...switchClasses("md")}
                />
              </View>

              <View class="min-w-56 flex-1 flex-row items-center justify-between gap-3 rounded-lg border border-border/70 bg-background/60 px-3 py-2.5">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.subagents.field_allow_delegation")}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("settings.subagents.field_allow_delegation_hint")}
                  </Text>
                </View>
                <Switch
                  testID="subagent-allow-delegation"
                  checked={editorAllowDelegation()}
                  accessibilityLabel={t("settings.subagents.field_allow_delegation")}
                  onChange={({ checked }) => editorAllowDelegation.set(checked)}
                  {...switchClasses("md")}
                />
              </View>
            </View>

            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">
                {t("settings.subagents.field_prompt")}
              </Text>
              <Input
                testID="subagent-input-prompt"
                multiline
                value={editorPrompt()}
                placeholder={t("settings.subagents.field_prompt_placeholder")}
                onChange={({ value }) => editorPrompt.set(value)}
                class="min-h-36 rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground"
              />
            </View>
          </Scroll>

          <View class="flex-row items-center justify-end gap-2 border-t border-border/70 px-5 py-3">
            <Button
              testID="subagent-editor-cancel"
              class="h-9 shrink-0 items-center justify-center rounded-(--radius) border border-border px-3 hover:bg-accent"
              onPress={() => editorOpen.set(false)}
            >
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="subagent-editor-save"
              disabled={saving()}
              class="h-9 shrink-0 items-center justify-center rounded-(--radius) bg-primary px-4 hover:opacity-90 disabled:opacity-40"
              onPress={() => void submitEditor()}
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {t("settings.subagents.save")}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={deleteTarget() !== null}>
        <ConfirmDialog
          testID="subagent-delete-confirm"
          title={t("settings.subagents.confirm_delete_title", { name: deleteTarget()!.name })}
          description={t("settings.subagents.confirm_delete_description", {
            name: deleteTarget()!.name,
          })}
          confirmLabel={t("settings.subagents.delete")}
          cancelLabel={t("common.cancel")}
          onConfirm={() => void confirmDelete()}
          onCancel={() => deleteTarget.set(null)}
        />
      </If>
    </View>
  );
}
