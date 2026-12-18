import { List, Scroll, Text, View, effect, keymap, reduceMotion, resource, signal, token } from "nsh";
import { AlertDialog, Button, Dialog, Input, Menu, MenuItem, Switch } from "nsh/base";
import { t, tCount, type MessageKey } from "../../i18n";
import {
  errorMessage,
  skillScopeKey,
  type PluginScope,
  type PluginSkillInfo,
  type PluginWorkspace,
} from "../../protocol";
import type { UiContext } from "../../ui-context";
import { workspaceName, workspaceOptions } from "../../ui-context";
import { Icon } from "../icon";
import { Segmented } from "../segmented";

type ScopeKind = "user" | "project";
type EditorMode = "create" | "edit" | "view";

const OUTLINE_BUTTON = "flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 transition-colors hover:bg-accent active:bg-accent/70 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 motion-reduce:transition-none";
const PRIMARY_BUTTON = "flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-1.5 transition-opacity hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 motion-reduce:transition-none";
const DANGER_BUTTON = "flex-row items-center gap-1.5 rounded-(--radius) border border-destructive/40 px-3 py-1.5 transition-colors hover:bg-destructive/10 active:bg-destructive/20 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 motion-reduce:transition-none";

function sourceLabelKey(skill: PluginSkillInfo): MessageKey {
  if (skill.package) return "settings.skills.source.plugin";
  return skill.scope === "user" ? "settings.skills.source.user" : "settings.skills.source.project";
}

function isReadOnlySkill(skill: PluginSkillInfo): boolean {
  return Boolean(skill.package || skill.read_only);
}

function workspaceLabel(scope: PluginScope, workspaces: PluginWorkspace[]): string {
  if (scope === "user") return t("settings.skills.source.user");
  const workspace = workspaces.find((item) => item.path === scope.project.workspace);
  return workspace?.name ?? scope.project.workspace;
}

export function SkillsSettings(props: UiContext) {
  const { store } = props;
  const scopeKind = signal<ScopeKind>("user");
  const workspacePath = signal("");
  const search = signal("");
  const operationError = signal("");
  const deleting = signal(false);
  const editorOpen = signal(false);
  const editorMode = signal<EditorMode>("create");
  const editorScope = signal<PluginScope>("user");
  const editorSkill = signal<PluginSkillInfo | null>(null);
  const dirName = signal("");
  const markdown = signal("");
  const formError = signal("");
  const saving = signal(false);

  const currentScope = (): PluginScope | null => {
    if (scopeKind() === "user") return "user";
    const workspace = workspacePath();
    return workspace ? { project: { workspace } } : null;
  };
  const snapshot = () => {
    const scope = currentScope();
    return scope ? store.skillSnapshot(scope) : null;
  };
  const workspaces = (): PluginWorkspace[] => workspaceOptions(store)
    .filter((workspace) => workspace.remoteDeviceId === null)
    .map((workspace) => ({
      path: workspace.path,
      name: workspace.name,
      current: workspace.current,
    }));
  const skills = () => {
    const list = snapshot()?.skills.skills ?? [];
    if (scopeKind() === "project") {
      return list.filter((skill) => skill.scope !== "user");
    }
    return list;
  };
  const filteredSkills = () => {
    const query = search().trim().toLowerCase();
    if (!query) return skills();
    return skills().filter((skill) =>
      `${skill.name} ${skill.description} ${skill.when_to_use ?? ""} ${skill.package ?? ""}`
        .toLowerCase()
        .includes(query)
    );
  };
  const loading = () => {
    const scope = currentScope();
    return scope ? store.skillIsLoading(scope) : false;
  };
  const mutating = () => {
    const scope = currentScope();
    return scope ? store.skillMutating(scope) : false;
  };
  const trusted = () => scopeKind() === "user" || snapshot()?.skills.project_trusted === true;
  const canMaintain = () => currentScope() !== null && trusted() && !mutating();
  const selectedWorkspaceLabel = () => {
    const path = workspacePath();
    if (!path) return t("settings.skills.select_workspace");
    return workspaces().find((workspace) => workspace.path === path)?.name ?? workspaceName(path);
  };
  const pageError = () => {
    const scope = currentScope();
    return operationError() || (scope ? store.skillError(scope) : "");
  };

  const scopeTrigger = (): string | undefined => {
    const scope = currentScope();
    if (!scope) return undefined;
    if (scope === "user") return "user";
    const workspace = scope.project.workspace;
    return `project:${workspace}:${store.isWorkspaceTrusted(workspace) ? "1" : "0"}`;
  };

  resource(
    scopeTrigger,
    async () => {
      const scope = currentScope();
      if (!scope) return null;
      await store.refreshSkills(scope);
      return null;
    },
  );

  effect(() => {
    if (scopeKind() !== "project" || workspacePath()) return;
    const available = workspaces();
    const selected = available.find((workspace) => workspace.current) ?? available[0];
    if (selected) {
      const nextPath = selected.path;
      queueMicrotask(() => {
        if (scopeKind() === "project" && !workspacePath()) workspacePath.set(nextPath);
      });
    }
  });

  const refresh = () => {
    const scope = currentScope();
    if (!scope || mutating()) return;
    operationError.set("");
    void store.refreshSkills(scope);
  };

  const openCreate = () => {
    const scope = currentScope();
    if (!scope || !canMaintain()) return;
    editorMode.set("create");
    editorScope.set(scope);
    editorSkill.set(null);
    dirName.set("");
    markdown.set(t("settings.skills.editor.default_markdown"));
    formError.set("");
    editorOpen.set(true);
  };

  const openSkill = (skill: PluginSkillInfo) => {
    const mode: EditorMode = isReadOnlySkill(skill) || skill.markdown == null || !trusted() ? "view" : "edit";
    editorMode.set(mode);
    editorScope.set(skill.scope);
    editorSkill.set(skill);
    dirName.set(skill.dir_name);
    markdown.set(skill.markdown ?? "");
    formError.set("");
    editorOpen.set(true);
  };

  const closeEditor = () => {
    if (!saving()) editorOpen.set(false);
  };

  effect(() => {
    if (!editorOpen()) return;
    return keymap.bind("escape", closeEditor, { when: "always" });
  });

  const saveEditor = async () => {
    if (saving() || editorMode() === "view") return;
    const directory = dirName().trim();
    const content = markdown();
    if (!/^[a-z0-9-]{1,64}$/.test(directory)) {
      formError.set(t("settings.skills.error.dir_name"));
      return;
    }
    if (!content.trim()) {
      formError.set(t("settings.skills.error.markdown_required"));
      return;
    }
    if (new TextEncoder().encode(content).length > 100 * 1024) {
      formError.set(t("settings.skills.error.markdown_too_large"));
      return;
    }
    saving.set(true);
    formError.set("");
    const pageScope = currentScope();
    try {
      await store.saveSkill(editorScope(), directory, content, editorMode() === "create");
      if (pageScope && skillScopeKey(pageScope) !== skillScopeKey(editorScope())) {
        await store.refreshSkills(pageScope);
      }
      editorOpen.set(false);
    } catch (error) {
      formError.set(errorMessage(error));
    } finally {
      saving.set(false);
    }
  };

  const toggleSkill = (skill: PluginSkillInfo, enabled: boolean) => {
    const scope = currentScope();
    if (!scope || mutating()) return;
    operationError.set("");
    void store.setSkillEnabled(skill, scope, enabled).catch((error) => {
      operationError.set(errorMessage(error));
    });
  };

  const confirmDelete = async (skill: PluginSkillInfo) => {
    if (isReadOnlySkill(skill) || deleting() || mutating()) return;
    deleting.set(true);
    operationError.set("");
    try {
      const answer = await AlertDialog.show({
        title: t("settings.skills.delete.title", { name: skill.name }),
        description: t("settings.skills.delete.description", { name: skill.name }),
        actions: [
          { id: "cancel", label: t("common.cancel"), role: "cancel" },
          { id: "delete", label: t("common.delete"), role: "destructive" },
        ],
      });
      if (answer.action !== "delete") return;
      const pageScope = currentScope();
      await store.deleteSkill(skill.scope, skill.dir_name);
      if (pageScope && skillScopeKey(pageScope) !== skillScopeKey(skill.scope)) {
        await store.refreshSkills(pageScope);
      }
      if (editorSkill()?.path === skill.path) editorOpen.set(false);
    } catch (error) {
      operationError.set(errorMessage(error));
    } finally {
      deleting.set(false);
    }
  };

  const scopeOptions = () => [
    { value: "user" as const, label: t("settings.skills.scope.user") },
    { value: "project" as const, label: t("settings.skills.scope.project") },
  ];

  const header = (
    <View class="w-full max-w-[960px] gap-5 border-b border-border pb-5">
      <View class="flex-row items-start justify-between gap-4">
        <View class="min-w-0 flex-1 gap-1.5">
          <Text role="header" class="text-xl font-semibold text-foreground">{t("settings.skills.title")}</Text>
          <Text class="text-sm leading-5 text-muted-foreground">{t("settings.skills.description")}</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="skills-refresh"
            disabled={!currentScope() || mutating()}
            accessibilityLabel={t("settings.skills.refresh")}
            class={OUTLINE_BUTTON}
            onPress={refresh}
          >
            <Icon
              name="refresh-cw"
              size={13}
              class={loading() ? "animate-spin motion-reduce:animate-none" : undefined}
              color={token("foreground")}
            />
            <Text class="text-xs text-foreground">{t("settings.skills.refresh")}</Text>
          </Button>
          <Button
            testID="skills-create"
            disabled={!canMaintain()}
            class={PRIMARY_BUTTON}
            onPress={openCreate}
          >
            <Icon name="plus" size={14} color={token("primary-foreground")} />
            <Text class="text-xs font-medium text-primary-foreground">{t("settings.skills.create")}</Text>
          </Button>
        </View>
      </View>

      <View class="flex-row flex-wrap items-center gap-3">
        <Segmented
          testID="skills-scope"
          options={scopeOptions()}
          value={scopeKind()}
          onChange={(value) => {
            scopeKind.set(value);
            operationError.set("");
          }}
        />
        <If when={scopeKind() === "project"}>
          <Menu
            placement="bottom"
            align="start"
            popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
            trigger={
              <Button
                testID="skills-workspace-trigger"
                accessibilityLabel={t("settings.skills.workspace")}
                class="max-w-72 flex-row items-center gap-2 rounded-(--radius) border border-border px-3 py-1.5 transition-colors hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 motion-reduce:transition-none"
              >
                <Icon name="folder" size={13} color={token("muted-foreground")} />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                  {selectedWorkspaceLabel()}
                </Text>
                <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
              </Button>
            }
          >
            <Each of={workspaces()} key={(workspace) => workspace.path}>
              {(workspace) => (
                <MenuItem
                  testID={`skills-workspace-${workspace().path}`}
                  checked={workspacePath() === workspace().path}
                  class="rounded-(--radius) px-3 py-2 hover:bg-accent checked:bg-accent/60"
                  onSelect={() => {
                    workspacePath.set(workspace().path);
                    operationError.set("");
                  }}
                >
                  <View class="min-w-0 gap-0.5">
                    <Text style={{ numberOfLines: 1 }} class="text-xs text-foreground">{workspace().name}</Text>
                    <Text style={{ numberOfLines: 1 }} class="font-mono text-xs text-muted-foreground">
                      {workspace().path}
                    </Text>
                  </View>
                </MenuItem>
              )}
            </Each>
          </Menu>
        </If>
        <Input
          testID="skills-search"
          value={search()}
          placeholder={t("settings.skills.search")}
          accessibilityLabel={t("settings.skills.search")}
          onChange={({ value }) => search.set(value)}
          class="min-w-48 flex-1 rounded-(--radius) border border-input bg-background px-3 py-1.5 text-sm text-foreground placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring"
        />
        <Text class="text-xs text-muted-foreground" style={{ fontVariant: ["tabular-nums"] }}>
          {tCount("settings.skills.count", filteredSkills().length)}
        </Text>
      </View>

      <If when={scopeKind() === "project" && snapshot()?.skills.project_trusted === false}>
        <View testID="skills-untrusted" class="flex-row flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-muted/40 px-4 py-3">
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-xs font-medium text-foreground">{t("settings.skills.untrusted.title")}</Text>
            <Text class="text-xs leading-5 text-muted-foreground">{t("settings.skills.untrusted.description")}</Text>
          </View>
          <Button
            testID="skills-trust-workspace"
            class={PRIMARY_BUTTON}
            onPress={() => {
              const path = workspacePath();
              if (path) store.trustWorkspace(path);
            }}
          >
            <Text class="text-xs font-medium text-primary-foreground">{t("settings.skills.untrusted.action")}</Text>
          </Button>
        </View>
      </If>
      <If when={pageError().length > 0}>
        <View testID="skills-error" class="flex-row items-start gap-2 rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3">
          <Text role="alert" style={{ userSelect: "text" }} class="min-w-0 flex-1 text-xs leading-5 text-destructive">{pageError()}</Text>
          <Button
            testID="skills-error-dismiss"
            accessibilityLabel={t("common.close")}
            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
            onPress={() => {
              operationError.set("");
              const scope = currentScope();
              if (scope) store.clearSkillError(scope);
            }}
          >
            <Icon name="x" size={12} color={token("destructive")} />
          </Button>
        </View>
      </If>
    </View>
  );

  const empty = (
    <View class="w-full max-w-[960px] items-center gap-3 rounded-xl border border-dashed border-border px-6 py-10">
      <View class="h-11 w-11 items-center justify-center rounded-xl bg-muted/60">
        <Icon name={loading() ? "loader-circle" : "sparkles"} size={20} color={token("muted-foreground")} />
      </View>
      <If when={!currentScope()}>
        <View class="items-center gap-1">
          <Text class="text-sm font-medium text-foreground">{t("settings.skills.no_workspaces.title")}</Text>
          <Text class="text-center text-xs leading-5 text-muted-foreground">{t("settings.skills.no_workspaces.description")}</Text>
        </View>
      </If>
      <If when={currentScope() && loading() && !snapshot()}>
        <Text testID="skills-loading" class="text-sm text-muted-foreground">{t("settings.skills.loading")}</Text>
      </If>
      <If when={currentScope() && !loading() && !trusted()}>
        <Text class="text-center text-sm text-muted-foreground">{t("settings.skills.untrusted.empty")}</Text>
      </If>
      <If when={currentScope() && !loading() && pageError().length > 0 && !snapshot()}>
        <View class="items-center gap-2">
          <Text class="text-center text-sm text-muted-foreground">{t("settings.skills.load_failed")}</Text>
          <Button testID="skills-empty-refresh" class={OUTLINE_BUTTON} onPress={refresh}>
            <Text class="text-xs text-foreground">{t("settings.skills.refresh")}</Text>
          </Button>
        </View>
      </If>
      <If when={currentScope() && !loading() && trusted() && skills().length === 0 && !pageError()}>
        <View class="items-center gap-1">
          <Text class="text-sm font-medium text-foreground">{t("settings.skills.empty.title")}</Text>
          <Text class="text-center text-xs leading-5 text-muted-foreground">{t("settings.skills.empty.description")}</Text>
        </View>
        <Button testID="skills-empty-create" class={PRIMARY_BUTTON} onPress={openCreate}>
          <Icon name="plus" size={14} color={token("primary-foreground")} />
          <Text class="text-xs font-medium text-primary-foreground">{t("settings.skills.create")}</Text>
        </Button>
      </If>
      <If when={currentScope() && trusted() && skills().length > 0 && filteredSkills().length === 0}>
        <Text testID="skills-no-matches" class="text-sm text-muted-foreground">{t("settings.skills.no_matches")}</Text>
      </If>
    </View>
  );

  return (
    <View testID="skills-settings" class="relative min-h-0 min-w-0 flex-1 bg-background">
      <List
        testID="skills-list"
        each={filteredSkills()}
        keyExtractor={(skill) => skill.path}
        estimatedItemSize={152}
        class="min-h-0 min-w-0 flex-1"
        contentClass="gap-3 p-6"
        scrollbar
        header={header}
        empty={empty}
      >
        {(skill) => (
          <View
            testID={`skill-card-${skill().dir_name}`}
            class="w-full max-w-[960px] gap-3 rounded-xl border border-border bg-card/40 p-4"
          >
            <View class="flex-row items-start gap-3">
              <View class="h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-muted/50">
                <Icon name={skill().package ? "package" : "sparkles"} size={16} color={token("foreground")} />
              </View>
              <View class="min-w-0 flex-1 gap-1">
                <View class="flex-row flex-wrap items-center gap-2">
                  <Text class="text-sm font-semibold text-foreground">{skill().name}</Text>
                  <View class="rounded bg-muted px-1.5 py-0.5">
                    <Text class="text-xs text-muted-foreground">{t(sourceLabelKey(skill()))}</Text>
                  </View>
                  <If when={!skill().package && Boolean(skill().read_only)}>
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs text-muted-foreground">{t("settings.skills.read_only_badge")}</Text>
                    </View>
                  </If>
                  <If when={skill().overrides_user}>
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs text-muted-foreground">{t("settings.skills.override")}</Text>
                    </View>
                  </If>
                  <If when={!skill().has_frontmatter}>
                    <View class="rounded bg-muted px-1.5 py-0.5">
                      <Text class="text-xs text-muted-foreground">{t("settings.skills.no_frontmatter")}</Text>
                    </View>
                  </If>
                </View>
                <Text class="font-mono text-xs text-muted-foreground">{skill().dir_name}</Text>
              </View>
              <Switch
                testID={`skill-toggle-${skill().dir_name}`}
                checked={skill().enabled}
                disabled={mutating() || !trusted()}
                accessibilityLabel={t("settings.skills.toggle", { name: skill().name })}
                onChange={({ checked }) => toggleSkill(skill(), checked)}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary disabled:opacity-40 motion-reduce:transition-none"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4 motion-reduce:transition-none"
              />
            </View>

            <View class="gap-1.5">
              <Text class={skill().description ? "text-sm leading-5 text-foreground" : "text-sm leading-5 text-muted-foreground"}>
                {skill().description || t("settings.skills.no_description")}
              </Text>
              <If when={Boolean(skill().when_to_use)}>
                <Text class="text-xs leading-5 text-muted-foreground">
                  {t("settings.skills.when_to_use", { value: skill().when_to_use! })}
                </Text>
              </If>
              <Text style={{ userSelect: "text", numberOfLines: 1 }} class="font-mono text-xs text-muted-foreground">
                {skill().path}
              </Text>
            </View>

            <View class="flex-row flex-wrap items-center gap-2 border-t border-border/70 pt-3">
              <If when={skill().package}>
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                  {t("settings.skills.plugin_managed", { name: skill().package! })}
                </Text>
              </If>
              <If when={!skill().package && Boolean(skill().read_only)}>
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                  {t("settings.skills.external_read_only")}
                </Text>
              </If>
              <If when={!isReadOnlySkill(skill())}>
                <View class="flex-1" />
              </If>
              <Button testID={`skill-open-${skill().dir_name}`} class={OUTLINE_BUTTON} onPress={() => openSkill(skill())}>
                <Icon name={isReadOnlySkill(skill()) || skill().markdown == null || !trusted() ? "eye" : "pen-line"} size={13} color={token("foreground")} />
                <Text class="text-xs text-foreground">
                  {t(isReadOnlySkill(skill()) || skill().markdown == null || !trusted() ? "settings.skills.view" : "common.edit")}
                </Text>
              </Button>
              <If when={!isReadOnlySkill(skill())}>
                <Button
                  testID={`skill-delete-${skill().dir_name}`}
                  disabled={deleting() || mutating() || !trusted()}
                  class={DANGER_BUTTON}
                  onPress={() => void confirmDelete(skill())}
                >
                  <Icon name="trash" size={13} color={token("destructive")} />
                  <Text class="text-xs text-destructive">{t("common.delete")}</Text>
                </Button>
              </If>
            </View>
          </View>
        )}
      </List>

      <If when={editorOpen()}>
        <Dialog
          open
          animation={reduceMotion() ? "none" : "fade"}
          closeOnEscape={!saving()}
          closeOnBackdropPress={!saving()}
          closeOnSwipe={!saving()}
          accessibilityLabel={t(`settings.skills.editor.${editorMode()}_title`)}
          backdropClass="bg-black/50"
          onCancel={closeEditor}
          onOpenChange={({ open }) => { if (!open) closeEditor(); }}
          testID="skill-editor"
          class="m-auto max-h-[680px] w-[680px] max-w-[92%] gap-4 rounded-xl border border-border bg-popover p-5 shadow-xl"
        >
          <View class="flex-row items-start justify-between gap-3">
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-base font-semibold text-foreground">
                {t(`settings.skills.editor.${editorMode()}_title`)}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {workspaceLabel(editorScope(), workspaces())}
              </Text>
            </View>
            <Button
              testID="skill-editor-close"
              disabled={saving()}
              accessibilityLabel={t("common.close")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) transition-colors hover:bg-accent active:bg-accent/70 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 motion-reduce:transition-none"
              onPress={closeEditor}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>

          <Scroll class="-mr-5 max-h-[500px] pr-5">
            <View class="gap-4 pr-1">
              <If when={editorMode() === "view" && editorSkill()?.package}>
                <View class="gap-1 rounded-xl border border-border bg-muted/40 px-3 py-2.5">
                  <Text class="text-xs font-medium text-foreground">{t("settings.skills.editor.read_only")}</Text>
                  <Text class="text-xs leading-5 text-muted-foreground">
                    {t("settings.skills.editor.plugin_note", { name: editorSkill()?.package ?? "" })}
                  </Text>
                </View>
              </If>
              <If when={editorMode() === "view" && !editorSkill()?.package && Boolean(editorSkill()?.read_only)}>
                <View class="gap-1 rounded-xl border border-border bg-muted/40 px-3 py-2.5">
                  <Text class="text-xs font-medium text-foreground">{t("settings.skills.editor.external_read_only")}</Text>
                  <Text class="text-xs leading-5 text-muted-foreground">
                    {t("settings.skills.editor.external_note")}
                  </Text>
                </View>
              </If>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">{t("settings.skills.editor.directory")}</Text>
                <Input
                  testID="skill-directory"
                  value={dirName()}
                  accessibilityLabel={t("settings.skills.editor.directory")}
                  disabled={editorMode() !== "create"}
                  readonly={editorMode() !== "create"}
                  autoFocus={editorMode() === "create"}
                  placeholder={t("settings.skills.editor.directory_placeholder")}
                  onChange={({ value }) => dirName.set(value)}
                  onSubmit={() => void saveEditor()}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-ring"
                />
                <Text class="text-xs text-muted-foreground">{t("settings.skills.editor.directory_hint")}</Text>
              </View>
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">SKILL.md</Text>
                <If when={editorMode() !== "view" || markdown().length > 0}>
                  <Input
                    testID="skill-markdown"
                    multiline
                    value={markdown()}
                    accessibilityLabel="SKILL.md"
                    readonly={editorMode() === "view"}
                    autoFocus={editorMode() === "edit"}
                    placeholder={t("settings.skills.editor.markdown_placeholder")}
                    onChange={({ value }) => markdown.set(value)}
                    class="min-h-72 rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs leading-5 text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                  />
                </If>
                <If when={editorMode() === "view" && markdown().length === 0}>
                  <View class="rounded-xl border border-border bg-muted/30 px-3 py-4">
                    <Text class="text-xs leading-5 text-muted-foreground">{t("settings.skills.editor.content_unavailable")}</Text>
                  </View>
                </If>
                <If when={editorMode() !== "view"}>
                  <Text class="text-xs leading-5 text-muted-foreground">{t("settings.skills.editor.markdown_hint")}</Text>
                </If>
              </View>
              <If when={formError().length > 0}>
                <Text role="alert" testID="skill-form-error" style={{ userSelect: "text" }} class="text-xs leading-5 text-destructive">
                  {formError()}
                </Text>
              </If>
            </View>
          </Scroll>

          <View class="flex-row items-center justify-end gap-2 border-t border-border pt-4">
            <Button testID="skill-editor-cancel" disabled={saving()} class={OUTLINE_BUTTON} onPress={closeEditor}>
              <Text class="text-xs text-foreground">{t(editorMode() === "view" ? "common.close" : "common.cancel")}</Text>
            </Button>
            <If when={editorMode() !== "view"}>
              <Button
                testID="skill-editor-save"
                busy={saving()}
                disabled={saving()}
                class={PRIMARY_BUTTON}
                onPress={() => void saveEditor()}
              >
                <Text class="text-xs font-medium text-primary-foreground">
                  {t(saving() ? "settings.skills.editor.saving" : "common.save")}
                </Text>
              </Button>
            </If>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
