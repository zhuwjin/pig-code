import { Scroll, Text, View, effect, signal, token } from "nsh";
import { Button, Input, Menu, MenuItem, Switch } from "nsh/base";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { t, type MessageKey } from "../i18n";
import type {
  BotCapabilities,
  BotMcpMode,
  BotMemoryFile,
  BotProfile,
  BotSkillInfo,
  BotSkillMode,
} from "../protocol";
import type { UiContext } from "../ui-context";
import { BotAvatar, BotAvatarPickerDialog } from "./bot-avatar";
import { DirectoryPicker } from "./directory-picker";
import { Icon } from "./icon";
import { RoutinesPanel } from "./routines-panel";
import { Segmented } from "./segmented";

const CAPABILITY_KEYS: Array<{
  key: keyof BotCapabilities;
  labelKey: MessageKey;
  descKey: MessageKey;
}> = [
  { key: "session_dispatch", labelKey: "settings.bots.cap.session_dispatch", descKey: "settings.bots.cap.session_dispatch_desc" },
  { key: "control_plane", labelKey: "settings.bots.cap.control_plane", descKey: "settings.bots.cap.control_plane_desc" },
  { key: "mcp", labelKey: "settings.bots.cap.mcp", descKey: "settings.bots.cap.mcp_desc" },
  { key: "skills", labelKey: "settings.bots.cap.skills", descKey: "settings.bots.cap.skills_desc" },
  { key: "network", labelKey: "settings.bots.cap.network", descKey: "settings.bots.cap.network_desc" },
  { key: "browser", labelKey: "settings.bots.cap.browser", descKey: "settings.bots.cap.browser_desc" },
  { key: "desktop", labelKey: "settings.bots.cap.desktop", descKey: "settings.bots.cap.desktop_desc" },
  { key: "subagents", labelKey: "settings.bots.cap.subagents", descKey: "settings.bots.cap.subagents_desc" },
];

const REASONING_LEVELS: Array<{ value: string | null; labelKey: MessageKey }> = [
  { value: null, labelKey: "bot.inspector.default_option" },
  { value: "low", labelKey: "composer.reasoning.low" },
  { value: "medium", labelKey: "composer.reasoning.medium" },
  { value: "high", labelKey: "composer.reasoning.high" },
];

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

function normalizeMemoryFilename(raw: string): string {
  const cleaned = raw
    .trim()
    .replace(/\\/g, "")
    .replace(/\//g, "")
    .replace(/\.\./g, "");
  if (!cleaned) return "";
  return cleaned.endsWith(".md") ? cleaned : `${cleaned}.md`;
}

export function BotInspectorContent(props: UiContext & { botId: string }) {
  const { store } = props;
  const tab = () => store.botInspectorTab();
  const bot = () => store.botById(props.botId);

  // Profile form state
  const name = signal("");
  const description = signal("");
  const systemPrompt = signal("");
  const providerId = signal<string | null>(null);
  const modelId = signal<string | null>(null);
  const reasoningLevel = signal<string | null>(null);
  const allowedFolders = signal<string[]>([]);
  const newFolder = signal("");
  const folderPickerOpen = signal(false);
  const modelMenuOpen = signal(false);
  const reasoningMenuOpen = signal(false);
  const avatarPickerOpen = signal(false);
  const profileNotice = signal("");
  let hydratedBotId = "";
  let hydratedBotKey = "";
  let profileDirty = false;

  // Memory editor state
  const selectedFile = signal("MEMORY.md");
  const memoryDraft = signal("");
  const memoryDirty = signal(false);
  const memoryBusy = signal(false);
  const memoryNotice = signal("");
  const memoryError = signal("");
  const creatingNote = signal(false);
  const newNoteName = signal("");
  let lastLoadedFileKey = "";

  // Bot private skills editor state
  const skillEditorOpen = signal(false);
  const skillEditorCreate = signal(true);
  const skillDirName = signal("");
  const skillMarkdown = signal("");
  const skillBusy = signal(false);
  const skillNotice = signal("");
  const skillError = signal("");

  effect(() => {
    const current = bot();
    if (!current) return;
    const switchedBot = current.bot_id !== hydratedBotId;
    const key = `${current.bot_id}:${current.updated_at_ms}`;
    if (!switchedBot && (profileDirty || key === hydratedBotKey)) return;
    hydratedBotId = current.bot_id;
    hydratedBotKey = key;
    profileDirty = false;
    queueMicrotask(() => {
      if (hydratedBotKey !== key) return;
      name.set(current.name);
      description.set(current.description);
      systemPrompt.set(current.system_prompt);
      providerId.set(current.provider_id ?? null);
      modelId.set(current.model_id ?? null);
      reasoningLevel.set(current.reasoning_level ?? null);
      allowedFolders.set([...(current.allowed_folders ?? [])]);
    });
  });

  effect(() => {
    const id = props.botId;
    queueMicrotask(() => {
      void store.inspectBotMemory(id);
      void store.loadBotParticipations(id);
      void store.loadBotSkills(id);
    });
  });

  effect(() => {
    if (tab() !== "capabilities") return;
    const id = props.botId;
    queueMicrotask(() => {
      void store.loadBotSkills(id);
      void store.refreshSkills("user");
      void store.refreshMcpServers();
    });
  });

  const privateSkills = (): BotSkillInfo[] => store.botSkills()[props.botId] ?? [];
  const globalSkills = () => store.skillSnapshot("user")?.skills.skills ?? [];
  const configuredMcpServers = () => store.mcpServers();

  const participations = () => store.botParticipations()[props.botId] ?? [];

  const inspection = () => store.botMemories()[props.botId] ?? null;
  const memoryFiles = (): BotMemoryFile[] => {
    const files = inspection()?.files ?? [];
    return [...files].sort((a, b) => {
      if (a.path === "MEMORY.md") return -1;
      if (b.path === "MEMORY.md") return 1;
      if (a.path === "archive.md") return 1;
      if (b.path === "archive.md") return -1;
      return a.path.localeCompare(b.path);
    });
  };

  effect(() => {
    const target = store.memoryTargetFile();
    if (!target || target.owner !== `bot:${props.botId}`) return;
    if (target.file && target.file !== "*") {
      const nextFile = target.file;
      lastLoadedFileKey = "";
      queueMicrotask(() => {
        selectedFile.set(nextFile);
        memoryDirty.set(false);
      });
    }
  });

  effect(() => {
    const files = memoryFiles();
    const currentPath = selectedFile();
    const match = files.find((f) => f.path === currentPath) ?? files[0];
    if (!match) return;
    const nextPath = match.path !== currentPath ? match.path : null;
    const key = `${props.botId}:${match.path}:${match.updated_at_ms}:${match.content.length}`;
    const shouldLoadContent = !memoryDirty() && key !== lastLoadedFileKey;
    if (shouldLoadContent) lastLoadedFileKey = key;
    if (!nextPath && !shouldLoadContent) return;
    const nextContent = match.content;
    queueMicrotask(() => {
      if (nextPath) selectedFile.set(nextPath);
      if (shouldLoadContent && !memoryDirty()) memoryDraft.set(nextContent);
    });
  });

  const modelOptions = () =>
    store.modelOptions().map(({ provider, model }) => ({
      providerId: provider.id,
      modelId: model.id,
      label: `${provider.name} / ${model.name || model.id}`,
      reasoningLevels: model.reasoning_levels ?? [],
      reasoningLabels: model.reasoning_labels ?? {},
    }));

  const selectedModelOption = () => {
    const pid = providerId();
    const mid = modelId();
    if (!pid || !mid) return null;
    return modelOptions().find((o) => o.providerId === pid && o.modelId === mid) ?? null;
  };

  const selectedModelLabel = () => {
    const pid = providerId();
    const mid = modelId();
    if (!pid || !mid) return t("bot.inspector.default_option");
    return selectedModelOption()?.label ?? `${pid} / ${mid}`;
  };

  const reasoningLevelOptions = (): Array<{ value: string | null; label: string }> => {
    const selected = selectedModelOption();
    if (selected && selected.reasoningLevels.length > 0) {
      return [
        { value: null, label: t("bot.inspector.default_option") },
        ...selected.reasoningLevels.map((id) => ({
          value: id,
          label: selected.reasoningLabels[id] ?? id,
        })),
      ];
    }
    return REASONING_LEVELS.map((item) => ({ value: item.value, label: t(item.labelKey) }));
  };

  const selectedReasoningLabel = () => {
    const value = reasoningLevel();
    const match = reasoningLevelOptions().find((item) => item.value === value);
    return match ? match.label : (value ?? t("bot.inspector.default_option"));
  };

  const saveProfile = () => {
    const current = bot();
    if (!current) return;
    const trimmedName = name().trim();
    if (!trimmedName) return;
    const nextPrompt = systemPrompt().trim();
    if (nextPrompt !== current.system_prompt) {
      store.botPromptHistory.update((map) => ({
        ...map,
        [current.bot_id]: [...(map[current.bot_id] ?? []).slice(-9), current.system_prompt],
      }));
    }
    const updated: BotProfile = {
      ...current,
      name: trimmedName,
      description: description().trim(),
      system_prompt: nextPrompt,
      provider_id: providerId(),
      model_id: modelId(),
      reasoning_level: reasoningLevel(),
      allowed_folders: allowedFolders(),
      updated_at_ms: Date.now(),
    };
    profileDirty = false;
    store.upsertBot(updated);
    profileNotice.set(t("bot.inspector.saved"));
  };

  const addAllowedFolder = () => {
    const trimmed = newFolder().trim();
    if (!trimmed) return;
    if (!allowedFolders().includes(trimmed)) {
      profileDirty = true;
      allowedFolders.update((list) => [...list, trimmed]);
    }
    newFolder.set("");
    if (profileNotice()) profileNotice.set("");
  };

  const removeAllowedFolder = (folder: string) => {
    profileDirty = true;
    allowedFolders.update((list) => list.filter((item) => item !== folder));
    if (profileNotice()) profileNotice.set("");
  };

  const rollbackPrompt = () => {
    if (store.undoBotPrompt(props.botId)) {
      profileNotice.set(t("bot.inspector.rolled_back"));
    }
  };

  const toggleCapability = (key: keyof BotCapabilities, checked: boolean) => {
    const current = bot();
    if (!current) return;
    store.upsertBot({
      ...current,
      capabilities: { ...current.capabilities, [key]: checked },
      updated_at_ms: Date.now(),
    });
  };

  const setSkillMode = (mode: BotSkillMode) => {
    const current = bot();
    if (!current) return;
    store.upsertBot({
      ...current,
      skill_mode: mode,
      updated_at_ms: Date.now(),
    });
  };

  const toggleAllowedSkill = (skillName: string, allowed: boolean) => {
    const current = bot();
    if (!current) return;
    const prev = current.allowed_skills ?? [];
    const next = allowed
      ? (prev.includes(skillName) ? prev : [...prev, skillName])
      : prev.filter((item) => item !== skillName);
    store.upsertBot({
      ...current,
      skill_mode: "selected",
      allowed_skills: next,
      updated_at_ms: Date.now(),
    });
  };

  const setMcpMode = (mode: BotMcpMode) => {
    const current = bot();
    if (!current) return;
    store.upsertBot({
      ...current,
      mcp_mode: mode,
      updated_at_ms: Date.now(),
    });
  };

  const toggleAllowedMcp = (serverName: string, allowed: boolean) => {
    const current = bot();
    if (!current) return;
    const prev = current.allowed_mcp_servers ?? [];
    const next = allowed
      ? (prev.includes(serverName) ? prev : [...prev, serverName])
      : prev.filter((item) => item !== serverName);
    store.upsertBot({
      ...current,
      mcp_mode: "selected",
      allowed_mcp_servers: next,
      updated_at_ms: Date.now(),
    });
  };

  const openCreateBotSkill = () => {
    skillEditorCreate.set(true);
    skillDirName.set("");
    skillMarkdown.set(t("settings.skills.editor.default_markdown"));
    skillError.set("");
    skillNotice.set("");
    skillEditorOpen.set(true);
  };

  const openEditBotSkill = (skill: BotSkillInfo) => {
    skillEditorCreate.set(false);
    skillDirName.set(skill.dir_name);
    skillMarkdown.set(skill.markdown);
    skillError.set("");
    skillNotice.set("");
    skillEditorOpen.set(true);
  };

  const submitBotSkill = async () => {
    const dir = skillDirName().trim();
    const md = skillMarkdown();
    if (!/^[a-z0-9-]{1,64}$/.test(dir)) {
      skillError.set(t("settings.skills.error.dir_name"));
      return;
    }
    if (!md.trim()) {
      skillError.set(t("settings.skills.error.markdown_required"));
      return;
    }
    skillBusy.set(true);
    skillError.set("");
    skillNotice.set("");
    try {
      await store.saveBotSkill(props.botId, dir, md, skillEditorCreate());
      skillEditorOpen.set(false);
      skillNotice.set(t("bot.inspector.skills.saved"));
    } catch (error) {
      skillError.set(error instanceof Error ? error.message : String(error));
    } finally {
      skillBusy.set(false);
    }
  };

  const removeBotSkill = async (dir: string) => {
    skillBusy.set(true);
    skillError.set("");
    skillNotice.set("");
    try {
      await store.deleteBotSkill(props.botId, dir);
      skillNotice.set(t("bot.inspector.skills.deleted"));
    } catch (error) {
      skillError.set(error instanceof Error ? error.message : String(error));
    } finally {
      skillBusy.set(false);
    }
  };

  const toggleBotSkill = async (skill: BotSkillInfo, enabled: boolean) => {
    skillError.set("");
    try {
      await store.setBotSkillEnabled(props.botId, skill.path, enabled);
    } catch (error) {
      skillError.set(error instanceof Error ? error.message : String(error));
    }
  };

  const selectMemoryFile = (path: string) => {
    selectedFile.set(path);
    memoryDirty.set(false);
    memoryNotice.set("");
    memoryError.set("");
    const match = memoryFiles().find((f) => f.path === path);
    if (match) {
      lastLoadedFileKey = `${props.botId}:${match.path}:${match.updated_at_ms}:${match.content.length}`;
      memoryDraft.set(match.content);
    }
  };

  const saveMemory = async () => {
    const path = selectedFile();
    if (!path) return;
    memoryBusy.set(true);
    memoryError.set("");
    memoryNotice.set("");
    try {
      const report = await store.saveBotMemory(props.botId, path, memoryDraft());
      memoryDirty.set(false);
      lastLoadedFileKey = "";
      if (report.redacted_count > 0 || report.archived_entries > 0) {
        memoryNotice.set(
          t("bot.inspector.memory.saved_with_guard", {
            redacted: report.redacted_count,
            archived: report.archived_entries,
          }),
        );
      } else {
        memoryNotice.set(t("bot.inspector.memory.saved"));
      }
    } catch (error) {
      memoryError.set(error instanceof Error ? error.message : String(error));
    } finally {
      memoryBusy.set(false);
    }
  };

  const createMemoryNote = async () => {
    const normalized = normalizeMemoryFilename(newNoteName());
    if (!normalized) return;
    memoryBusy.set(true);
    memoryError.set("");
    try {
      const title = normalized.replace(/\.md$/i, "");
      await store.saveBotMemory(props.botId, normalized, `# ${title}\n\n`);
      creatingNote.set(false);
      newNoteName.set("");
      selectedFile.set(normalized);
      memoryDirty.set(false);
      lastLoadedFileKey = "";
      memoryNotice.set(t("bot.inspector.memory.created", { path: normalized }));
    } catch (error) {
      memoryError.set(error instanceof Error ? error.message : String(error));
    } finally {
      memoryBusy.set(false);
    }
  };

  const deleteMemoryFile = async () => {
    const path = selectedFile();
    if (!path) return;
    memoryBusy.set(true);
    memoryError.set("");
    memoryNotice.set("");
    try {
      await store.deleteBotMemory(props.botId, path);
      memoryDirty.set(false);
      lastLoadedFileKey = "";
      if (path !== "MEMORY.md") selectedFile.set("MEMORY.md");
      memoryNotice.set(t(path === "MEMORY.md" ? "bot.inspector.memory.cleared" : "bot.inspector.memory.deleted", { path }));
    } catch (error) {
      memoryError.set(error instanceof Error ? error.message : String(error));
    } finally {
      memoryBusy.set(false);
    }
  };

  return (
    <View testID={`bot-inspector-${props.botId}`} class="min-h-0 flex-1 bg-background">
      <If when={!bot()}>
        <View class="flex-1 items-center justify-center p-6">
          <Text class="text-sm text-muted-foreground">{t("bot.inspector.not_found")}</Text>
        </View>
      </If>
      <If when={bot() !== null}>
        <View class="shrink-0 gap-2.5 border-b border-border px-3 py-3">
          <View class="flex-row items-center gap-2.5">
            <Button
              testID="inspector-bot-avatar-btn"
              accessibilityLabel={t("bot.avatar.change")}
              class="group relative shrink-0 rounded-xl hover:opacity-90"
              onPress={() => avatarPickerOpen.set(true)}
            >
              <BotAvatar bot={bot()!} size="lg" />
              <View class="absolute -bottom-1 -right-1 h-4 w-4 items-center justify-center rounded-full border border-border bg-popover">
                <Icon name="pencil" size={9} color={token("foreground")} />
              </View>
            </Button>
            <View class="min-w-0 flex-1">
              <View class="flex-row items-center gap-1.5">
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-semibold text-foreground">
                  {bot()!.name}
                </Text>
                <If when={bot()!.builtin}>
                  <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                    {t("settings.bots.builtin_badge")}
                  </Text>
                </If>
              </View>
              <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                {bot()!.bot_id}
              </Text>
            </View>
          </View>
          <Segmented
            testID="bot-inspector-tabs"
            class="w-full"
            tabClass="flex-1"
            value={tab()}
            onChange={(next) => {
              store.botInspectorTab.set(next);
              if (next === "memory") void store.inspectBotMemory(props.botId);
            }}
            options={[
              { value: "profile", label: t("bot.inspector.tab.profile") },
              { value: "capabilities", label: t("bot.inspector.tab.capabilities") },
              { value: "memory", label: t("bot.inspector.tab.memory") },
              { value: "routines", label: t("bot.inspector.tab.routines") },
            ]}
          />
        </View>

        <If when={tab() === "profile"}>
          <Scroll class="min-h-0 flex-1" contentClass="gap-3.5 p-3">
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">{t("settings.bots.field_name")}</Text>
              <Input
                testID="inspector-bot-name"
                value={name()}
                onChange={({ value }) => {
                  profileDirty = true;
                  name.set(value);
                  if (profileNotice()) profileNotice.set("");
                }}
                class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 text-sm text-foreground"
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">{t("settings.bots.field_description")}</Text>
              <Input
                testID="inspector-bot-desc"
                value={description()}
                placeholder={t("settings.bots.field_description_placeholder")}
                onChange={({ value }) => {
                  profileDirty = true;
                  description.set(value);
                  if (profileNotice()) profileNotice.set("");
                }}
                class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 text-sm text-foreground"
              />
            </View>
            <View class="gap-1">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.bots.field_prompt")}</Text>
                <If when={store.canUndoBotPrompt(props.botId)}>
                  <Button
                    testID="inspector-bot-rollback"
                    class="flex-row items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent"
                    onPress={rollbackPrompt}
                  >
                    <Icon name="undo-2" size={11} color={token("muted-foreground")} />
                    <Text class="text-[11px] text-muted-foreground">{t("bot.inspector.rollback")}</Text>
                  </Button>
                </If>
              </View>
              <Input
                testID="inspector-bot-prompt"
                multiline
                value={systemPrompt()}
                placeholder={t("settings.bots.field_prompt_placeholder")}
                onChange={({ value }) => {
                  profileDirty = true;
                  systemPrompt.set(value);
                  if (profileNotice()) profileNotice.set("");
                }}
                class="min-h-28 rounded-(--radius) border border-border bg-background px-2.5 py-2 text-sm text-foreground"
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">{t("bot.inspector.default_model")}</Text>
              <Menu
                open={modelMenuOpen()}
                onOpenChange={({ open }) => modelMenuOpen.set(open)}
                placement="bottom"
                align="start"
                {...popupGlassProps("menu")}
                popupClass={`max-h-60 w-64 overflow-hidden rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                trigger={
                  <View
                    role="button"
                    testID="inspector-bot-model"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-2.5 py-1.5 hover:bg-accent/50"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {selectedModelLabel()}
                    </Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <Scroll class="max-h-56" fadingEdgeLength={{ start: 6, end: 12 }}>
                  <MenuItem
                    testID="inspector-bot-model-default"
                    class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                    onSelect={() => {
                      profileDirty = true;
                      providerId.set(null);
                      modelId.set(null);
                      modelMenuOpen.set(false);
                    }}
                  >
                    <Text class="flex-1 text-sm text-foreground">{t("bot.inspector.default_option")}</Text>
                    <If when={!providerId() && !modelId()}>
                      <Icon name="check" size={13} color={token("foreground")} />
                    </If>
                  </MenuItem>
                  <Each of={modelOptions()} key={(item) => `${item.providerId}:${item.modelId}`}>
                    {(item) => (
                      <MenuItem
                        testID={`inspector-bot-model-${item().providerId}-${item().modelId}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                        onSelect={() => {
                          profileDirty = true;
                          providerId.set(item().providerId);
                          modelId.set(item().modelId);
                          modelMenuOpen.set(false);
                        }}
                      >
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                          {item().label}
                        </Text>
                        <If when={providerId() === item().providerId && modelId() === item().modelId}>
                          <Icon name="check" size={13} color={token("foreground")} />
                        </If>
                      </MenuItem>
                    )}
                  </Each>
                </Scroll>
              </Menu>
            </View>
            <View class="gap-1">
              <Text class="text-xs font-medium text-muted-foreground">{t("bot.inspector.reasoning_level")}</Text>
              <Menu
                open={reasoningMenuOpen()}
                onOpenChange={({ open }) => reasoningMenuOpen.set(open)}
                placement="bottom"
                align="start"
                {...popupGlassProps("menu")}
                popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                trigger={
                  <View
                    role="button"
                    testID="inspector-bot-reasoning"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-2.5 py-1.5 hover:bg-accent/50"
                  >
                    <Text class="text-sm text-foreground">{selectedReasoningLabel()}</Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <Each of={reasoningLevelOptions()} key={(item) => item.value ?? "default"}>
                  {(item) => (
                    <MenuItem
                      testID={`inspector-bot-reasoning-${item().value ?? "default"}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        profileDirty = true;
                        reasoningLevel.set(item().value);
                        reasoningMenuOpen.set(false);
                      }}
                    >
                      <Text class="flex-1 text-sm text-foreground">{item().label}</Text>
                      <If when={reasoningLevel() === item().value}>
                        <Icon name="check" size={13} color={token("foreground")} />
                      </If>
                    </MenuItem>
                  )}
                </Each>
              </Menu>
            </View>
            <View testID="inspector-bot-workspace-section" class="gap-2.5 rounded-lg border border-border p-3">
              <View class="gap-0.5">
                <Text class="text-xs font-semibold text-foreground">{t("bot.inspector.workspace.title")}</Text>
                <Text class="text-[11px] text-muted-foreground">{t("bot.inspector.workspace.description")}</Text>
              </View>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("bot.inspector.workspace.mounted_label")}</Text>
                <If when={allowedFolders().length > 0}>
                  <View class="gap-1">
                    <Each of={allowedFolders()} key={(folder) => folder}>
                      {(folder, index) => (
                        <View class="flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-muted/40 px-2 py-1">
                          <Icon name="folder-closed" size={12} color={token("muted-foreground")} />
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                            {folder()}
                          </Text>
                          <Button
                            testID={`inspector-bot-folder-remove-${index()}`}
                            accessibilityLabel={t("bot.inspector.workspace.remove_folder")}
                            class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                            onPress={() => removeAllowedFolder(folder())}
                          >
                            <Icon name="x" size={11} color={token("muted-foreground")} />
                          </Button>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
                <View class="flex-row items-center gap-1.5">
                  <Input
                    testID="inspector-bot-folder-input"
                    value={newFolder()}
                    placeholder={t("bot.inspector.workspace.mounted_placeholder")}
                    onChange={({ value }) => newFolder.set(value)}
                    onSubmit={addAllowedFolder}
                    class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2.5 py-1.5 font-mono text-xs text-foreground"
                  />
                  <Button
                    testID="inspector-bot-folder-browse"
                    accessibilityLabel={t("bot.inspector.workspace.add_folder")}
                    class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
                    onPress={() => folderPickerOpen.set(true)}
                  >
                    <Icon name="folder-open" size={12} color={token("muted-foreground")} />
                  </Button>
                  <Button
                    testID="inspector-bot-folder-add"
                    class="shrink-0 rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
                    onPress={addAllowedFolder}
                  >
                    <Text class="text-xs font-medium text-foreground">{t("bot.inspector.workspace.add_folder")}</Text>
                  </Button>
                </View>
                <If when={folderPickerOpen()}>
                  <DirectoryPicker
                    {...props}
                    onSelect={(path) => {
                      folderPickerOpen.set(false);
                      const trimmed = path.trim();
                      if (!trimmed) return;
                      if (!allowedFolders().includes(trimmed)) {
                        profileDirty = true;
                        allowedFolders.update((list) => [...list, trimmed]);
                      }
                    }}
                    onClose={() => folderPickerOpen.set(false)}
                  />
                </If>
              </View>
            </View>
            <View class="flex-row items-center gap-2 pt-1">
              <Button
                testID="inspector-bot-save"
                class="rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90"
                onPress={saveProfile}
              >
                <Text class="text-sm font-medium text-primary-foreground">{t("settings.bots.save")}</Text>
              </Button>
              <If when={profileNotice().length > 0}>
                <Text testID="inspector-bot-notice" class="text-xs text-muted-foreground">{profileNotice()}</Text>
              </If>
            </View>
            <View testID="inspector-bot-participations" class="gap-2 rounded-lg border border-border bg-muted/20 p-2.5">
              <Text class="text-xs font-medium text-foreground">{t("bot.inspector.participation.title")}</Text>
              <If when={participations().length === 0}>
                <Text class="text-xs text-muted-foreground">{t("bot.inspector.participation.empty")}</Text>
              </If>
              <If when={participations().length > 0}>
                <View class="gap-1.5">
                  <Each of={participations()} key={(entry) => entry.id}>
                    {(entry) => (
                      <Button
                        testID={`inspector-participation-${entry().session_id}`}
                        class="w-full items-start gap-1 rounded-(--radius) border border-border/70 bg-background px-2.5 py-2 hover:bg-accent"
                        onPress={() => store.openDispatchedSession(entry().session_id, entry().kind === "worktree_dispatch")}
                      >
                        <View class="w-full flex-row items-center gap-1.5">
                          <Icon
                            name={entry().kind === "worktree_dispatch" ? "git-branch" : "at-sign"}
                            size={12}
                            color={token("primary")}
                          />
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs font-medium text-foreground">
                            {entry().session_title || entry().cwd || entry().session_id}
                          </Text>
                          <Text class="shrink-0 rounded-full bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                            {t(entry().kind === "worktree_dispatch"
                              ? "bot.inspector.participation.kind_dispatch"
                              : "bot.inspector.participation.kind_expert")}
                          </Text>
                        </View>
                        <If when={Boolean(entry().worktree_branch)}>
                          <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                            {entry().worktree_branch}
                          </Text>
                        </If>
                        <If when={entry().summary.trim().length > 0}>
                          <Text style={{ numberOfLines: 2 }} class="text-left text-xs text-muted-foreground">
                            {entry().summary}
                          </Text>
                        </If>
                      </Button>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          </Scroll>
        </If>

        <If when={tab() === "capabilities"}>
          <Scroll class="min-h-0 flex-1" contentClass="gap-3.5 p-3">
            <View class="rounded-lg border border-border">
              <Each of={CAPABILITY_KEYS} key={(item) => item.key}>
                {(item, index) => (
                  <View
                    class={`flex-row items-center gap-3 p-3 ${index() < CAPABILITY_KEYS.length - 1 ? "border-b border-border" : ""}`}
                  >
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">{t(item().labelKey)}</Text>
                      <Text class="text-xs text-muted-foreground">{t(item().descKey)}</Text>
                    </View>
                    <Switch
                      testID={`inspector-cap-${item().key}`}
                      checked={Boolean(bot()!.capabilities[item().key])}
                      accessibilityLabel={t(item().labelKey)}
                      onChange={({ checked }) => toggleCapability(item().key, checked)}
                      trackClass="h-5 w-9 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40"
                      thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                    />
                  </View>
                )}
              </Each>
            </View>

            <If when={bot()!.capabilities.skills}>
              <View testID="inspector-bot-skills" class="gap-2.5 rounded-lg border border-border p-3">
                <View class="gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("bot.inspector.skills.title")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("bot.inspector.skills.description")}</Text>
                </View>

                <View class="gap-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">
                    {t("bot.inspector.skills.global_scope")}
                  </Text>
                  <Segmented
                    testID="inspector-bot-skill-mode"
                    class="w-full"
                    tabClass="flex-1"
                    value={bot()!.skill_mode ?? "all"}
                    onChange={(next) => setSkillMode(next as BotSkillMode)}
                    options={[
                      { value: "all", label: t("bot.inspector.skills.mode_all") },
                      { value: "selected", label: t("bot.inspector.skills.mode_selected") },
                      { value: "own_only", label: t("bot.inspector.skills.mode_own_only") },
                    ]}
                  />
                  <If when={(bot()!.skill_mode ?? "all") === "selected"}>
                    <If when={globalSkills().length === 0}>
                      <Text class="text-xs text-muted-foreground">{t("bot.inspector.skills.global_empty")}</Text>
                    </If>
                    <If when={globalSkills().length > 0}>
                      <View class="gap-1 rounded-md border border-border/70 bg-muted/20 p-2">
                        <Each of={globalSkills()} key={(item) => item.path}>
                          {(item) => {
                            const checked = () => (bot()!.allowed_skills ?? []).includes(item().name);
                            return (
                              <View class="flex-row items-center gap-2 py-0.5">
                                <View class="min-w-0 flex-1">
                                  <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                                    {item().name}
                                  </Text>
                                </View>
                                <Switch
                                  testID={`inspector-global-skill-${item().name}`}
                                  checked={checked()}
                                  accessibilityLabel={item().name}
                                  onChange={({ checked: next }) => toggleAllowedSkill(item().name, next)}
                                  trackClass="h-4 w-8 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                                  thumbClass="h-3 w-3 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                                />
                              </View>
                            );
                          }}
                        </Each>
                      </View>
                    </If>
                  </If>
                </View>

                <View class="gap-2 border-t border-border/70 pt-2.5">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-xs font-medium text-muted-foreground">
                      {t("bot.inspector.skills.private_title")}
                    </Text>
                    <Button
                      testID="inspector-bot-skill-create"
                      class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2 py-1 hover:bg-accent"
                      onPress={openCreateBotSkill}
                    >
                      <Icon name="plus" size={11} color={token("foreground")} />
                      <Text class="text-[11px] text-foreground">{t("bot.inspector.skills.new")}</Text>
                    </Button>
                  </View>

                  <If when={skillNotice().length > 0}>
                    <Text testID="inspector-bot-skill-notice" class="text-xs text-success">
                      {skillNotice()}
                    </Text>
                  </If>
                  <If when={skillError().length > 0}>
                    <Text testID="inspector-bot-skill-error" class="text-xs text-destructive">
                      {skillError()}
                    </Text>
                  </If>

                  <If when={skillEditorOpen()}>
                    <View testID="inspector-bot-skill-editor" class="gap-2 rounded-md border border-border bg-muted/20 p-2.5">
                      <Input
                        testID="inspector-bot-skill-dir"
                        value={skillDirName()}
                        disabled={!skillEditorCreate()}
                        readonly={!skillEditorCreate()}
                        placeholder={t("bot.inspector.skills.dir_placeholder")}
                        onChange={({ value }) => skillDirName.set(value)}
                        class="rounded-(--radius) border border-border bg-background px-2 py-1 font-mono text-xs text-foreground disabled:opacity-60"
                      />
                      <Input
                        testID="inspector-bot-skill-md"
                        multiline
                        value={skillMarkdown()}
                        onChange={({ value }) => skillMarkdown.set(value)}
                        class="min-h-36 rounded-(--radius) border border-border bg-background px-2 py-1.5 font-mono text-xs text-foreground"
                      />
                      <View class="flex-row items-center justify-end gap-1.5">
                        <Button
                          testID="inspector-bot-skill-cancel"
                          disabled={skillBusy()}
                          class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                          onPress={() => skillEditorOpen.set(false)}
                        >
                          <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
                        </Button>
                        <Button
                          testID="inspector-bot-skill-save"
                          disabled={skillBusy()}
                          class="rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90 disabled:opacity-40"
                          onPress={() => void submitBotSkill()}
                        >
                          <Text class="text-xs font-medium text-primary-foreground">{t("common.save")}</Text>
                        </Button>
                      </View>
                    </View>
                  </If>

                  <If when={privateSkills().length === 0 && !skillEditorOpen()}>
                    <Text class="text-xs text-muted-foreground">{t("bot.inspector.skills.private_empty")}</Text>
                  </If>
                  <If when={privateSkills().length > 0}>
                    <View class="gap-1.5">
                      <Each of={privateSkills()} key={(item) => item.path}>
                        {(item) => (
                          <View
                            testID={`inspector-bot-skill-${item().dir_name}`}
                            class="gap-1.5 rounded-md border border-border/80 bg-background p-2"
                          >
                            <View class="flex-row items-center gap-2">
                              <View class="min-w-0 flex-1">
                                <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                                  {item().name}
                                </Text>
                                <If when={item().description.length > 0}>
                                  <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
                                    {item().description}
                                  </Text>
                                </If>
                              </View>
                              <Switch
                                testID={`inspector-bot-skill-toggle-${item().dir_name}`}
                                checked={item().enabled}
                                accessibilityLabel={t("settings.skills.toggle", { name: item().name })}
                                onChange={({ checked }) => void toggleBotSkill(item(), checked)}
                                trackClass="h-4 w-8 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                                thumbClass="h-3 w-3 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                              />
                            </View>
                            <View class="flex-row items-center justify-end gap-1.5">
                              <Button
                                testID={`inspector-bot-skill-edit-${item().dir_name}`}
                                class="rounded border border-border px-2 py-0.5 hover:bg-accent"
                                onPress={() => openEditBotSkill(item())}
                              >
                                <Text class="text-[11px] text-foreground">{t("common.edit")}</Text>
                              </Button>
                              <Button
                                testID={`inspector-bot-skill-delete-${item().dir_name}`}
                                disabled={skillBusy()}
                                class="rounded border border-destructive/40 px-2 py-0.5 hover:bg-destructive/10"
                                onPress={() => void removeBotSkill(item().dir_name)}
                              >
                                <Text class="text-[11px] text-destructive">{t("common.delete")}</Text>
                              </Button>
                            </View>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              </View>
            </If>

            <If when={bot()!.capabilities.mcp}>
              <View testID="inspector-bot-mcp" class="gap-2.5 rounded-lg border border-border p-3">
                <View class="gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("bot.inspector.mcp.title")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("bot.inspector.mcp.description")}</Text>
                </View>
                <Segmented
                  testID="inspector-bot-mcp-mode"
                  class="w-full"
                  tabClass="flex-1"
                  value={bot()!.mcp_mode ?? "all"}
                  onChange={(next) => setMcpMode(next as BotMcpMode)}
                  options={[
                    { value: "all", label: t("bot.inspector.mcp.mode_all") },
                    { value: "selected", label: t("bot.inspector.mcp.mode_selected") },
                  ]}
                />
                <If when={(bot()!.mcp_mode ?? "all") === "selected"}>
                  <If when={configuredMcpServers().length === 0}>
                    <Text class="text-xs text-muted-foreground">{t("bot.inspector.mcp.empty")}</Text>
                  </If>
                  <If when={configuredMcpServers().length > 0}>
                    <View class="gap-1 rounded-md border border-border/70 bg-muted/20 p-2">
                      <Each of={configuredMcpServers()} key={(srv) => `${srv.scope}:${srv.name}`}>
                        {(srv) => {
                          const checked = () => (bot()!.allowed_mcp_servers ?? []).includes(srv().name);
                          return (
                            <View class="flex-row items-center gap-2 py-0.5">
                              <View class="min-w-0 flex-1">
                                <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">
                                  {srv().name}
                                </Text>
                                <Text style={{ numberOfLines: 1 }} class="font-mono text-[10px] text-muted-foreground">
                                  {srv().url || [srv().command ?? "", ...(srv().args ?? [])].filter(Boolean).join(" ")}
                                </Text>
                              </View>
                              <Switch
                                testID={`inspector-mcp-server-${srv().name}`}
                                checked={checked()}
                                accessibilityLabel={srv().name}
                                onChange={({ checked: next }) => toggleAllowedMcp(srv().name, next)}
                                trackClass="h-4 w-8 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                                thumbClass="h-3 w-3 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                              />
                            </View>
                          );
                        }}
                      </Each>
                    </View>
                  </If>
                </If>
              </View>
            </If>
          </Scroll>
        </If>

        <If when={tab() === "memory"}>
          <View class="min-h-0 flex-1 gap-2 p-3">
            <If when={inspection() !== null}>
              <View testID="inspector-memory-budget" class="flex-row flex-wrap items-center gap-2 rounded-lg border border-border bg-muted/30 px-2.5 py-1.5">
                <Text class="text-[11px] text-muted-foreground">
                  {t("bot.inspector.memory.budget", {
                    lines: inspection()!.budget.lines,
                    maxLines: inspection()!.budget.max_lines,
                    size: formatBytes(inspection()!.budget.bytes),
                    maxSize: formatBytes(inspection()!.budget.max_bytes),
                  })}
                </Text>
                <If when={inspection()!.budget.over_budget}>
                  <Text class="rounded bg-warning/20 px-1.5 py-0.5 text-[10px] font-medium text-warning">
                    {t("bot.inspector.memory.over_budget")}
                  </Text>
                </If>
              </View>
            </If>
            <View class="flex-row items-center gap-1">
              <Scroll horizontal class="min-w-0 flex-1" contentClass="flex-row items-center gap-1">
                <Each of={memoryFiles()} key={(file) => file.path}>
                  {(file) => {
                    const active = () => selectedFile() === file().path;
                    return (
                      <Button
                        testID={`inspector-memory-file-${file().path}`}
                        selected={active()}
                        class={`shrink-0 rounded-(--radius) border px-2 py-1 ${active() ? "border-primary bg-primary/10" : "border-border hover:bg-accent/50"}`}
                        onPress={() => selectMemoryFile(file().path)}
                      >
                        <Text class={`font-mono text-xs ${active() ? "text-foreground" : "text-muted-foreground"}`}>
                          {file().path}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </Scroll>
              <Button
                testID="inspector-memory-new"
                accessibilityLabel={t("bot.inspector.memory.new_note")}
                class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
                onPress={() => creatingNote.update((v) => !v)}
              >
                <Icon name="plus" size={12} color={token("foreground")} />
              </Button>
              <Button
                testID="inspector-memory-refresh"
                accessibilityLabel={t("bot.inspector.memory.refresh")}
                class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
                onPress={() => {
                  memoryDirty.set(false);
                  lastLoadedFileKey = "";
                  void store.inspectBotMemory(props.botId);
                }}
              >
                <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
              </Button>
            </View>
            <If when={creatingNote()}>
              <View class="flex-row items-center gap-1.5">
                <Input
                  testID="inspector-memory-new-name"
                  autoFocus
                  value={newNoteName()}
                  placeholder={t("bot.inspector.memory.new_placeholder")}
                  onChange={({ value }) => newNoteName.set(value)}
                  onSubmit={() => void createMemoryNote()}
                  class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1 font-mono text-xs text-foreground"
                />
                <Button
                  testID="inspector-memory-new-confirm"
                  class="rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90"
                  onPress={() => void createMemoryNote()}
                >
                  <Text class="text-xs font-medium text-primary-foreground">{t("common.confirm")}</Text>
                </Button>
              </View>
            </If>
            <Input
              testID="inspector-memory-editor"
              multiline
              value={memoryDraft()}
              onChange={({ value }) => {
                memoryDraft.set(value);
                memoryDirty.set(true);
                if (memoryNotice()) memoryNotice.set("");
              }}
              class="min-h-40 flex-1 rounded-(--radius) border border-border bg-background p-2.5 font-mono text-xs text-foreground"
            />
            <If when={memoryError().length > 0}>
              <Text testID="inspector-memory-error" class="text-xs text-destructive">{memoryError()}</Text>
            </If>
            <If when={memoryNotice().length > 0}>
              <Text testID="inspector-memory-notice" class="text-xs text-muted-foreground">{memoryNotice()}</Text>
            </If>
            <View class="flex-row items-center justify-between gap-2">
              <Button
                testID="inspector-memory-save"
                disabled={memoryBusy()}
                class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                onPress={() => void saveMemory()}
              >
                <Text class="text-xs font-medium text-primary-foreground">{t("settings.bots.save")}</Text>
              </Button>
              <Button
                testID="inspector-memory-delete"
                disabled={memoryBusy()}
                class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-destructive/10 disabled:opacity-40"
                onPress={() => void deleteMemoryFile()}
              >
                <Text class="text-xs text-destructive">
                  {t(selectedFile() === "MEMORY.md" ? "bot.inspector.memory.clear" : "settings.bots.delete")}
                </Text>
              </Button>
            </View>
          </View>
        </If>

        <If when={tab() === "routines"}>
          <RoutinesPanel {...props} botId={props.botId} />
        </If>
        <BotAvatarPickerDialog
          open={avatarPickerOpen()}
          value={bot()!.avatar}
          botId={bot()!.bot_id}
          onChange={(nextAvatar) => {
            const current = bot();
            if (!current) return;
            store.upsertBot({
              ...current,
              avatar: nextAvatar,
              updated_at_ms: Date.now(),
            });
          }}
          onClose={() => avatarPickerOpen.set(false)}
        />
      </If>
    </View>
  );
}
