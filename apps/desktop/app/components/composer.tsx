import { batch, Clipboard, effect, Image, linkedSignal, Scroll, signal, Text, token, View } from "nsh";
import { Button, Command, type CommandItem, focus as focusEditor, Popover, RichEditor } from "nsh/base";
import { filterSlashCommands } from "../commands";
import {
  buildComposerDocument,
  createComposerEditor,
  insertComposerMention,
  measureComposerEditorHeight,
  measureComposerEditorLineHeight,
  readComposerDocument,
} from "../composer-editor";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { t } from "../i18n";
import { composerImage } from "../media";
import { errorMessage, type PluginScope } from "../protocol";
import type { UiContext } from "../ui-context";
import { sessionWorkspacePath, workspaceIdentityKey, workspaceName } from "../ui-context";
import { ActiveBorderBeam } from "./activity-orb";
import { ApprovalCard } from "./approval-card";
import { ComposerAux } from "./composer-aux";
import { ModelPicker, PermissionPicker, SlashCandidates, type SlashCandidate } from "./composer-popups";
import { DirectoryPicker } from "./directory-picker";
import { ExtensionBoundary } from "./extension-boundary";
import { Icon } from "./icon";
import { ImageViewer } from "./image-viewer";
import { QuestionCard } from "./question-card";
import { QueuePanel } from "./queue-panel";
import {
  SkinSurface,
  activeSkinOf,
  buildSkinRenderContext,
} from "./skin-surface";
import { SessionStatusBar } from "./stats";

function WorkspaceSelector(props: UiContext) {
  const open = signal(false);
  const pickerOpen = signal(false);
  const pickerRemoteDeviceId = signal<string | null>(null);
  const query = signal("");
  const selected = () => props.store.heroCwd();
  const selectedRemoteId = () => props.store.heroRemoteDeviceId();
  const selectedRemoteDevice = () => props.store.remoteDeviceById(selectedRemoteId());
  const isGlobal = () => props.store.heroGlobal();
  const inBotMode = () => props.store.workMode() === "bot";
  const activeBot = () => inBotMode()
    ? (props.store.botById(props.store.heroBotId()) ?? props.store.bots()[0] ?? null)
    : null;
  const allowWorkspacePicker = () => !inBotMode();

  type WorkspaceCandidate = { path: string; remoteDeviceId: string | null; key: string };
  const workspaces = (): WorkspaceCandidate[] => {
    const seen = new Set<string>();
    const list: WorkspaceCandidate[] = [];
    const push = (path: string, remoteDeviceId: string | null) => {
      const normalizedRemote = remoteDeviceId || null;
      const key = workspaceIdentityKey(path, normalizedRemote);
      if (!key || seen.has(key)) return;
      seen.add(key);
      list.push({ path, remoteDeviceId: normalizedRemote, key });
    };
    for (const ws of props.store.workspaces()) {
      if (!ws.hidden && ws.path) {
        push(ws.path, ws.remote_device_id ?? null);
      }
    }
    for (const session of props.store.sessions()) {
      if (!session.global && !session.bot_id && session.cwd) {
        push(sessionWorkspacePath(session), session.remote_device_id ?? null);
      }
    }
    if (selected()) push(selected()!, selectedRemoteId());
    return list;
  };
  const connectedRemotes = () => props.store.connectedRemoteDevices();

  const items = (): CommandItem[] => [
    ...workspaces().map((entry) => {
      const device = props.store.remoteDeviceById(entry.remoteDeviceId);
      const label = device ? `${workspaceName(entry.path)} · ${device.name}` : workspaceName(entry.path);
      const selectedKey = selected() ? workspaceIdentityKey(selected()!, selectedRemoteId()) : "";
      return {
        id: `workspace:${entry.key}`,
        label,
        keywords: [entry.path, ...(device ? [device.name, device.kind] : [])],
        checked: !isGlobal() && Boolean(selectedKey) && selectedKey === entry.key,
        group: "workspaces",
      };
    }),
    { id: "open-folder", label: `${t("composer.open_folder")} …`, group: "actions" },
    ...connectedRemotes().map((device) => ({
      id: `open-remote:${device.id}`,
      label: `${t("composer.open_remote_folder", { device: device.name })} …`,
      keywords: [device.name, device.kind, device.host ?? "", device.distro ?? "", device.container ?? ""],
      group: "actions",
    })),
    ...(selected()
      ? [{ id: "clear-workspace", label: t("composer.no_workspace"), checked: isGlobal(), group: "actions" }]
      : []),
  ];
  return (
    <View class="w-full flex-row flex-wrap items-center gap-2 border-b border-border pb-1">
      <If when={inBotMode() && activeBot() !== null}>
        <View testID="hero-active-bot" class="flex-row items-center gap-1.5 rounded-full bg-primary/10 px-3 py-1">
          <Icon name="bot" size={14} color={token("primary")} />
          <Text class="text-sm font-medium text-foreground">{activeBot()!.name}</Text>
        </View>
      </If>
      <If when={allowWorkspacePicker()}>
        <Popover
          open={open()}
          onOpenChange={({ open: value }) => {
            open.set(value);
            query.set("");
            if (value) void props.store.refreshRemoteDevices();
          }}
          closeOnEscape={false}
          onCancel={() => {
            if (query()) query.set("");
            else open.set(false);
          }}
          placement="top"
          align="start"
          offset={8}
          margin={8}
          {...popupGlassProps("popover")}
          popupClass={`w-72 overflow-hidden rounded-xl border border-border bg-popover/85 shadow-xl ${POPUP_MOTION_CLASS}`}
          trigger={
            <View role="button" testID="hero-cwd" class="flex-row items-center gap-1.5 rounded-full border border-transparent bg-accent/50 px-3 py-1 hover:bg-accent">
              <Icon
                name={isGlobal() ? "globe" : selectedRemoteId() ? "server" : "folder-closed"}
                color={selectedRemoteId() && !isGlobal() ? token("primary") : token("muted-foreground")}
              />
              <Text class={selected() || isGlobal() ? "text-sm text-foreground" : "text-sm text-muted-foreground"}>
                {isGlobal()
                  ? t("composer.global_session")
                  : (selected()
                    ? (selectedRemoteDevice()
                      ? `${selectedRemoteDevice()!.name} · ${workspaceName(selected()!)}`
                      : workspaceName(selected()!))
                    : t("composer.select_workspace"))}
              </Text>
              <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
            </View>
          }
        >
          <Command
            testID="hero-cwd-command"
            items={items()}
            query={query()}
            onQueryChange={({ query: value }) => query.set(value)}
            autoFocus
            placeholder={t("composer.search_workspace")}
            accessibilityLabel={t("composer.select_workspace")}
            searchAccessibilityLabel={t("composer.search_workspace")}
            class="w-72 bg-popover"
            searchBarClass="h-10 flex-row items-center gap-2 border-b border-border px-3"
            searchClass="min-w-0 flex-1 text-sm text-foreground placeholder:text-muted-foreground"
            searchPrefix={<Icon name="search" size={14} color={token("muted-foreground")} />}
            listClass="max-h-64"
            itemClass="group flex-row items-center gap-2 px-3 py-2 focus:bg-accent checked:bg-accent/60"
            groupClass="hidden"
            separatorClass="h-px bg-border"
            empty={<Text class="px-3 py-2 text-sm text-muted-foreground">{t("composer.no_matching_workspaces")}</Text>}
            renderItem={(entry) => {
              const isWorkspace = entry.id.startsWith("workspace:");
              const isOpenRemote = entry.id.startsWith("open-remote:");
              const wsKey = isWorkspace ? entry.id.slice("workspace:".length) : "";
              const wsCandidate = isWorkspace ? workspaces().find((w) => w.key === wsKey) : undefined;
              const testID = isWorkspace
                ? `hero-cwd-option-${workspaces().findIndex((w) => w.key === wsKey)}`
                : isOpenRemote
                  ? `hero-cwd-remote-${entry.id.slice("open-remote:".length)}`
                  : entry.id === "clear-workspace" ? "hero-cwd-clear" : `hero-cwd-${entry.id}`;
              return (
                <View testID={testID} class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Icon
                    name={
                      isOpenRemote || wsCandidate?.remoteDeviceId
                        ? "server"
                        : entry.id === "open-folder"
                          ? "folder-open"
                          : entry.id === "clear-workspace"
                            ? "globe"
                            : "folder-closed"
                    }
                    size={14}
                    color={isOpenRemote || wsCandidate?.remoteDeviceId ? token("primary") : token("muted-foreground")}
                  />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">{entry.label}</Text>
                  <If when={entry.checked}><Icon name="check" size={14} color={token("foreground")} /></If>
                </View>
              );
            }}
            onCancel={() => open.set(false)}
            onSelect={({ id }) => {
              if (id.startsWith("workspace:")) {
                const wsKey = id.slice("workspace:".length);
                const found = workspaces().find((w) => w.key === wsKey);
                if (found) {
                  props.store.selectHeroWorkspace(found.path, found.remoteDeviceId);
                }
                open.set(false);
                return;
              }
              open.set(false);
              if (id === "clear-workspace") {
                props.store.selectHeroWorkspace(null, null);
                return;
              }
              if (id.startsWith("open-remote:")) {
                pickerRemoteDeviceId.set(id.slice("open-remote:".length));
                pickerOpen.set(true);
                return;
              }
              pickerRemoteDeviceId.set(selectedRemoteId());
              pickerOpen.set(true);
            }}
          />
        </Popover>
        <If when={!isGlobal() && !selectedRemoteId() && !!selected()}>
          <Button
            testID="hero-worktree-toggle"
            accessibilityLabel={t("composer.worktree_toggle")}
            class={props.store.heroWorktree()
              ? "flex-row items-center gap-1.5 rounded-full border border-primary/40 bg-primary/15 px-3 py-1"
              : "flex-row items-center gap-1.5 rounded-full border border-transparent bg-accent/50 px-3 py-1 hover:bg-accent"}
            onPress={() => props.store.heroWorktree.update((v) => !v)}
          >
            <Icon
              name="git-branch"
              size={13}
              color={token(props.store.heroWorktree() ? "primary" : "muted-foreground")}
            />
            <Text class={props.store.heroWorktree() ? "text-sm text-foreground" : "text-sm text-muted-foreground"}>
              {t("composer.worktree_toggle")}
            </Text>
          </Button>
        </If>
      </If>
      <If when={pickerOpen()}>
        <DirectoryPicker
          {...props}
          initialPath={pickerRemoteDeviceId() === selectedRemoteId() ? (selected() ?? (pickerRemoteDeviceId() ? null : (props.store.activeWorkspacePath() || null))) : null}
          initialRemoteDeviceId={pickerRemoteDeviceId()}
          onSelect={(path, remoteDeviceId) => {
            props.store.selectHeroWorkspace(path, remoteDeviceId ?? null);
            pickerOpen.set(false);
          }}
          onClose={() => pickerOpen.set(false)}
        />
      </If>
    </View>
  );
}

function AttachmentStrip(props: UiContext & {
  onPreview: (index: number) => void;
  onMention: (index: number) => void;
}) {
  const images = () => props.store.draftImages();
  return (
    <If when={images().length > 0}>
      <View class="w-full flex-row flex-wrap gap-2">
        <Each of={images()} key={(image) => image.id}>
          {(image, index) => (
            <View class="group relative h-14 w-14">
              <Button
                testID={`composer-image-${image().id}`}
                accessibilityLabel={t("messages.image_label", { index: index() + 1 })}
                class="h-14 w-14 overflow-hidden rounded-lg border border-border"
                onPress={() => props.onPreview(index())}
              >
                <Image src={image().preview} style={{ objectFit: "cover" }} class="h-14 w-14" />
              </Button>
              <View
                class="absolute inset-0 rounded-lg bg-black/45 opacity-0 group-hover:opacity-100"
                style={{ pointerEvents: "box-none" }}
              >
                <View class="absolute inset-0 flex-row items-center justify-center gap-1" style={{ pointerEvents: "box-none" }}>
                  <Button
                    testID={`composer-image-mention-${image().id}`}
                    accessibilityLabel={t("composer.image_mention", { index: index() + 1 })}
                    class="h-5 w-5 items-center justify-center rounded-full border border-border bg-background/90 text-foreground hover:bg-accent"
                    onPress={() => props.onMention(index() + 1)}
                  >
                    <Icon name="at-sign" size={12} color={token("foreground")} />
                  </Button>
                  <Button
                    testID={`composer-image-remove-${image().id}`}
                    accessibilityLabel={t("composer.remove_image")}
                    class="h-5 w-5 items-center justify-center rounded-full border border-border bg-background/90 text-foreground hover:bg-accent"
                    onPress={() => props.store.removeDraftImage(image().id)}
                  >
                    <Icon name="trash" size={12} color={token("foreground")} />
                  </Button>
                </View>
              </View>
              <View
                testID={`composer-image-badge-${image().id}`}
                class="absolute -bottom-1 -right-1 h-5 min-w-5 items-center justify-center rounded-full border border-border bg-background px-1"
                style={{ pointerEvents: "none" }}
              >
                <Text style={{ fontSize: 10, lineHeight: 12 }} class="text-foreground">{index() + 1}</Text>
              </View>
            </View>
          )}
        </Each>
      </View>
    </If>
  );
}

type MentionCandidate =
  | { kind: "bot"; id: string; label: string; subtitle: string }
  | { kind: "session"; id: string; label: string; subtitle: string }
  | { kind: "file"; id: string; label: string };

function MentionCandidates(props: {
  candidates: MentionCandidate[];
  selected: number;
  hasBots: boolean;
  onSelect: (candidate: MentionCandidate) => void;
  onHover?: (index: number) => void;
}) {
  const firstBotIndex = () => props.candidates.findIndex((item) => item.kind === "bot");
  const firstSessionIndex = () => props.candidates.findIndex((item) => item.kind === "session");
  const firstFileIndex = () => props.candidates.findIndex((item) => item.kind === "file");
  const hasMultipleGroups = () => {
    let groups = 0;
    if (firstBotIndex() >= 0) groups += 1;
    if (firstSessionIndex() >= 0) groups += 1;
    if (firstFileIndex() >= 0) groups += 1;
    return groups > 1 || firstSessionIndex() >= 0 || props.hasBots;
  };
  return (
    <View
      testID="mention-candidates"
      class="absolute bottom-full left-0 right-0 z-40 mb-1.5 overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-xl"
    >
      <Scroll class="max-h-64" fadingEdgeLength={{ start: 6, end: 14 }}>
        <View>
          <Each of={props.candidates} key={(item) => `${item.kind}:${item.id}`}>
            {(item, index) => (
              <View>
                <If when={hasMultipleGroups() && index() === firstBotIndex()}>
                  <Text class="px-2.5 pb-0.5 pt-1 text-[11px] font-medium uppercase text-muted-foreground">
                    {t("composer.mention_bots_heading")}
                  </Text>
                </If>
                <If when={hasMultipleGroups() && index() === firstSessionIndex()}>
                  <Text class="px-2.5 pb-0.5 pt-1.5 text-[11px] font-medium uppercase text-muted-foreground">
                    {t("composer.mention_sessions_heading")}
                  </Text>
                </If>
                <If when={hasMultipleGroups() && index() === firstFileIndex()}>
                  <Text class="px-2.5 pb-0.5 pt-1.5 text-[11px] font-medium uppercase text-muted-foreground">
                    {t("composer.mention_files_heading")}
                  </Text>
                </If>
                <Button
                  testID={
                    item().kind === "bot"
                      ? `mention-bot-${item().id}`
                      : item().kind === "session"
                        ? `mention-session-${item().id}`
                        : `mention-${index()}`
                  }
                  selected={index() === props.selected}
                  class="w-full flex-row items-center gap-2 rounded-lg px-2.5 py-1.5 selected:bg-accent"
                  onMouseEnter={() => props.onHover?.(index())}
                  onPress={() => props.onSelect(item())}
                >
                  <Icon
                    name={
                      item().kind === "bot"
                        ? "bot"
                        : item().kind === "session"
                          ? "message-square"
                          : "file-text"
                    }
                    size={14}
                    color={token(item().kind === "file" ? "muted-foreground" : "primary")}
                  />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs font-semibold text-foreground">
                    {item().kind === "bot" ? `@${item().label}` : item().label}
                  </Text>
                  <If when={item().kind !== "file" && ((item() as { subtitle?: string }).subtitle?.length ?? 0) > 0}>
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">
                      {(item() as { subtitle?: string }).subtitle}
                    </Text>
                  </If>
                </Button>
              </View>
            )}
          </Each>
          <If when={props.candidates.length === 0}>
            <Text class="px-3 py-2 text-xs text-muted-foreground">
              {t(props.hasBots ? "composer.no_matching_mentions" : "composer.no_matching_files")}
            </Text>
          </If>
        </View>
      </Scroll>
    </View>
  );
}

export function Composer(props: UiContext & { hero?: boolean | (() => boolean); onHeightChange?: (height: number) => void }) {
  const { store, themeStore } = props;
  const isHero = () => (typeof props.hero === "function" ? props.hero() : Boolean(props.hero));
  const slashIndex = linkedSignal(() => {
    void store.draft();
    return 0;
  });
  const mentionIndex = linkedSignal(() => {
    void store.draft();
    return 0;
  });
  const inputFocused = signal(false);
  const editorRevision = signal(0);
  const dismissedRevision = signal<number | null>(null);
  const preview = signal<number | null>(null);
  const sessionId = () => store.current();
  const running = () => {
    const id = sessionId();
    return id ? (store.running()[id] ?? false) : false;
  };
  const approval = () => {
    const id = sessionId();
    return id ? (store.approvals()[id] ?? [])[0] : undefined;
  };
  const question = () => {
    const id = sessionId();
    return id ? store.questions()[id] : null;
  };
  const slash = () => {
    const rev = editorRevision();
    if (approval() || question() || dismissedRevision() === rev) return null;
    const state = editor.suggestion("slash");
    return state?.active ? state : null;
  };
  const slashQuery = () => slash()?.query ?? null;
  const skillScope = (): PluginScope => {
    const cwd = store.cwd().trim();
    const bot = store.activeBot();
    const isPrivateBotDir = Boolean(
      bot && cwd.replace(/\\/g, "/").replace(/\/+$/, "").endsWith(`/workspaces/bots/${bot.bot_id}`),
    );
    if (!cwd || store.remoteDeviceId() || isPrivateBotDir) {
      return "user";
    }
    return { project: { workspace: cwd } };
  };
  const slashCandidates = (): SlashCandidate[] => {
    const query = slashQuery();
    if (query === null) return [];
    const normalized = query.trim().toLowerCase();
    const out: SlashCandidate[] = filterSlashCommands(query).map((command) => ({
      kind: "command",
      name: command.name,
      description: t(command.descriptionKey),
    }));
    const bot = store.activeBot();
    if (bot && !bot.capabilities.skills) return out;
    const byName = new Map<string, Extract<SlashCandidate, { kind: "skill" }>>();
    const includeGlobal = !bot || (bot.skill_mode ?? "all") !== "own_only";
    if (includeGlobal) {
      const snapshot = store.skillSnapshot(skillScope()) ?? store.skillSnapshot("user");
      const trusted = snapshot?.skills.project_trusted ?? false;
      const allowedSet = bot && bot.skill_mode === "selected" ? new Set(bot.allowed_skills ?? []) : null;
      for (const skill of snapshot?.skills.skills ?? []) {
        if (!skill.enabled) continue;
        const isProjectSkill = skill.scope !== "user";
        if (isProjectSkill && !trusted) continue;
        if (allowedSet && !allowedSet.has(skill.name)) continue;
        byName.set(skill.name, {
          kind: "skill",
          name: skill.name,
          description: skill.description || t("settings.skills.no_description"),
          source: skill.package ? "plugin" : isProjectSkill ? "project" : "user",
        });
      }
    }
    if (bot) {
      for (const skill of store.botSkills()[bot.bot_id] ?? []) {
        if (!skill.enabled) continue;
        byName.set(skill.name, {
          kind: "skill",
          name: skill.name,
          description: skill.description || t("settings.skills.no_description"),
          source: "bot",
        });
      }
    }
    const matchingSkills = [...byName.values()]
      .filter((skill) => !normalized
        || skill.name.toLowerCase().includes(normalized)
        || skill.description.toLowerCase().includes(normalized))
      .sort((a, b) => a.name.localeCompare(b.name));
    out.push(...matchingSkills);
    return out;
  };
  const mention = () => {
    const rev = editorRevision();
    if (approval() || question() || dismissedRevision() === rev) return null;
    const state = editor.suggestion("mention");
    return state?.active ? state : null;
  };
  const canMentionBots = () => !isHero() && Boolean(sessionId()) && !store.activeBot();
  const mentionCandidates = (): MentionCandidate[] => {
    const current = mention();
    if (!current) return [];
    const q = (current.query ?? "").trim().toLowerCase();
    const out: MentionCandidate[] = [];
    if (canMentionBots()) {
      for (const bot of store.bots()) {
        if (
          !q
          || bot.name.toLowerCase().includes(q)
          || bot.bot_id.toLowerCase().includes(q)
          || bot.description.toLowerCase().includes(q)
        ) {
          out.push({
            kind: "bot",
            id: bot.bot_id,
            label: bot.name,
            subtitle: bot.model_id ?? bot.description,
          });
        }
      }
    }
    const search = store.fileSearchResults();
    const paths = search.query === (current.query ?? "") ? search.results : [];
    for (const path of paths) {
      out.push({ kind: "file", id: path, label: path });
    }
    // Past sessions for `@session` context reference (prioritize same-workspace
    // sessions first, exclude current session and already-referenced ones).
    const activeSid = sessionId();
    const activeCwd = (isHero() ? store.heroCwd() : store.cwd()) ?? "";
    const alreadyReferenced = new Set(store.draftSessions());
    const matchingSessions = store
      .sessions()
      .filter((s) => {
        if (s.id === activeSid || s.archived || alreadyReferenced.has(s.id)) return false;
        const title = (s.title || t("sidebar.untitled_session")).toLowerCase();
        const ws = sessionWorkspacePath(s).toLowerCase();
        return !q || title.includes(q) || s.id.toLowerCase().includes(q) || ws.includes(q);
      })
      .sort((a, b) => {
        const aSame = Boolean(activeCwd) && sessionWorkspacePath(a) === activeCwd ? 1 : 0;
        const bSame = Boolean(activeCwd) && sessionWorkspacePath(b) === activeCwd ? 1 : 0;
        if (aSame !== bSame) return bSame - aSame;
        return (b.updated_at ?? 0) - (a.updated_at ?? 0);
      })
      .slice(0, 6);
    for (const s of matchingSessions) {
      const wsPath = sessionWorkspacePath(s);
      out.push({
        kind: "session",
        id: s.id,
        label: s.title?.trim() || t("sidebar.untitled_session"),
        subtitle: wsPath ? workspaceName(wsPath) : t("sidebar.global_session"),
      });
    }
    return out;
  };
  const chooseSlash = (candidate: SlashCandidate) => {
    const current = slash();
    if (!current) return;
    if (candidate.kind === "skill") {
      insertComposerMention(editor, "skill", `/${candidate.name}`, candidate.name, current.range);
      editor.focus();
      return;
    }
    const name = candidate.name;
    const label = name === "/btw"
      ? t("commands.btw_label")
      : name === "/compact"
        ? t("commands.compact_label")
        : name === "/plan"
          ? t("commands.plan_label")
          : name === "/setup"
            ? t("commands.setup_label")
            : t("commands.clear_label");
    insertComposerMention(editor, "command", name, label, current.range);
    editor.focus();
  };
  const chooseMention = (candidate: MentionCandidate) => {
    const current = mention();
    if (!current) return;
    if (candidate.kind === "bot") {
      insertComposerMention(editor, "bot", candidate.id, candidate.label, current.range);
      store.draftExpertBotId.set(candidate.id);
    } else if (candidate.kind === "session") {
      insertComposerMention(editor, "session", candidate.id, candidate.label, current.range);
      if (!store.draftSessions().includes(candidate.id)) {
        store.draftSessions.update((prev) => [...prev, candidate.id]);
      }
    } else {
      insertComposerMention(
        editor,
        "file",
        candidate.id,
        candidate.id.split(/[\\/]/).pop() ?? candidate.id,
        current.range,
      );
    }
    editor.focus();
    store.fileSearchResults.set({ query: "", results: [] });
  };
  const submit = (opposite = false) => {
    if (approval() || question()) return;
    if (!opposite && mention()) {
      const candidates = mentionCandidates();
      if (candidates.length > 0) {
        chooseMention(candidates[Math.min(mentionIndex(), candidates.length - 1)]);
        return;
      }
    }
    const candidates = slashCandidates();
    if (!opposite && candidates.length > 0) {
      chooseSlash(candidates[Math.min(slashIndex(), candidates.length - 1)]);
      return;
    }
    if (opposite) store.sendWithOppositeDelivery();
    else store.send();
  };
  const handlePopupKey = (key: "ArrowUp" | "ArrowDown" | "Tab" | "Escape") => {
    if (key === "Escape") {
      dismissedRevision.set(editorRevision());
      return;
    }
    if (mention()) {
      const candidates = mentionCandidates();
      if (candidates.length === 0) return;
      if (key === "ArrowUp") {
        mentionIndex.update((index) => (index - 1 + candidates.length) % candidates.length);
      } else if (key === "ArrowDown") {
        mentionIndex.update((index) => (index + 1) % candidates.length);
      } else if (key === "Tab") {
        chooseMention(candidates[Math.min(mentionIndex(), candidates.length - 1)]);
      }
      return;
    }
    const candidates = slashCandidates();
    if (candidates.length === 0) return;
    if (key === "ArrowUp") {
      slashIndex.update((index) => (index - 1 + candidates.length) % candidates.length);
    } else if (key === "ArrowDown") {
      slashIndex.update((index) => (index + 1) % candidates.length);
    } else if (key === "Tab") {
      chooseSlash(candidates[Math.min(slashIndex(), candidates.length - 1)]);
    }
  };
  const { editor, setPopupOpen } = createComposerEditor(
    submit,
    () => store.threadSearchOpen.set(true),
    handlePopupKey,
  );
  const editorHeight = signal(40);
  let editorResizeFrame: number | undefined;
  let editorWidth = 0;
  let editorLineHeight = 0;
  const syncDraft = () => {
    const value = readComposerDocument(editor.doc, store.draftImages());
    const files = store.draftFiles();
    const skills = store.draftSkills();
    const sessions = store.draftSessions();
    const nextExpertBot = value.bots[0] ?? null;
    batch(() => {
      if (store.draft() !== value.text) store.draft.set(value.text);
      if (value.files.length !== files.length || value.files.some((file, index) => file !== files[index])) {
        store.draftFiles.set(value.files);
      }
      if (value.skills.length !== skills.length || value.skills.some((skill, index) => skill !== skills[index])) {
        store.draftSkills.set(value.skills);
      }
      if (value.sessions.length !== sessions.length || value.sessions.some((sid, index) => sid !== sessions[index])) {
        store.draftSessions.set(value.sessions);
      }
      if (store.draftExpertBotId() !== nextExpertBot) {
        store.draftExpertBotId.set(nextExpertBot);
      }
      editorRevision.set(editor.revision);
    });
  };
  const scheduleEditorResize = () => {
    if (editorResizeFrame !== undefined) cancelAnimationFrame(editorResizeFrame);
    editorResizeFrame = requestAnimationFrame(() => {
      editorResizeFrame = undefined;
      const measured = measureComposerEditorHeight(editor);
      const lineHeight = measureComposerEditorLineHeight(editor);
      if (lineHeight !== null) editorLineHeight = lineHeight;
      const maxHeight = editorLineHeight > 0 ? 8 + editorLineHeight * 10 : 208;
      if (measured !== null) editorHeight.set(Math.max(40, Math.min(maxHeight, measured)));
    });
  };
  editor.on("revision", () => {
    syncDraft();
    scheduleEditorResize();
  });
  effect(() => () => {
    if (editorResizeFrame !== undefined) cancelAnimationFrame(editorResizeFrame);
  });
  effect(() => {
    editorRevision();
    const text = store.draft();
    const files = store.draftFiles();
    const skills = store.draftSkills();
    const sessionIds = store.draftSessions();
    const images = store.draftImages();
    const expertBotId = store.draftExpertBotId();
    const current = readComposerDocument(editor.doc, images);
    const sameFiles = current.files.length === files.length && current.files.every((file, index) => file === files[index]);
    const sameSkills = current.skills.length === skills.length && current.skills.every((skill, index) => skill === skills[index]);
    const sameSessions = current.sessions.length === sessionIds.length && current.sessions.every((sid, index) => sid === sessionIds[index]);
    const sameBot = (current.bots[0] ?? null) === expertBotId;
    if (current.current && current.text === text && sameFiles && sameSkills && sameSessions && sameBot) return;
    const expertBot = expertBotId ? store.botById(expertBotId) : null;
    const bots = expertBot ? [{ id: expertBot.bot_id, label: expertBot.name }] : [];
    const sessionTokens = sessionIds.map((id) => {
      const found = store.sessions().find((item) => item.id === id);
      return { id, label: found?.title?.trim() || id };
    });
    const nextDoc = buildComposerDocument(text, files, images, bots, skills, sessionTokens);
    queueMicrotask(() => {
      editor.setContent(nextDoc);
      editor.run(focusEditor("end"));
    });
  });
  effect(() => {
    const current = mention();
    if (!current) return;
    const timer = setTimeout(() => store.searchFiles(current.query ?? ""), 120);
    return () => clearTimeout(timer);
  });
  effect(() => {
    if (slashQuery() === null) return;
    const bot = store.activeBot();
    if (bot && !bot.capabilities.skills) return;
    const includeGlobal = !bot || (bot.skill_mode ?? "all") !== "own_only";
    if (includeGlobal) {
      const scope = skillScope();
      if (!store.skillSnapshot(scope) && !store.skillIsLoading(scope)) {
        queueMicrotask(() => {
          void store.refreshSkills(scope);
        });
      }
    }
    if (bot && store.botSkills()[bot.bot_id] === undefined) {
      queueMicrotask(() => {
        void store.loadBotSkills(bot.bot_id);
      });
    }
  });
  effect(() => {
    const hasPopup = Boolean(mention()) || slashCandidates().length > 0;
    setPopupOpen(hasPopup);
  });
  const queue = () => store.currentQueue();
  const showQueue = () => !isHero() && !approval() && !question() && (
    queue().pending.length > 0 || queue().steer.length > 0 || queue().paused || queue().held
  );
  const sendDisabled = () => !store.draft().trim() && store.draftImages().length === 0;
  const defaultSendButton = () => (
    <Button
      testID="send-button"
      accessibilityLabel={t("composer.send")}
      disabled={sendDisabled()}
      style={themeStore.styles("composer.send-button")}
      class={themeStore.classes(
        "composer.send-button",
        "h-6 w-6 items-center justify-center rounded-full bg-primary active:bg-primary/90 disabled:opacity-30",
      )}
      onPress={() => store.send()}
    >
      <Icon name="arrow-up" size={14} color={token("primary-foreground")} />
    </Button>
  );
  const skinSendButton = () => {
    const skin = activeSkinOf(props);
    return skin?.chrome?.sendButton ? skin : null;
  };
  const sendButton = () => (
    <>
      <If when={skinSendButton()}>
        {(skin) => (
          <View testID={`skin-send-button-${skin().id}`} class="shrink-0">
            <ExtensionBoundary
              extensionId={skin().extensionId}
              slot={`skin-send-button:${skin().id}`}
              silent
              fallback={defaultSendButton}
              render={() =>
                skin().chrome!.sendButton!({
                  ...buildSkinRenderContext(props, skin()),
                  disabled: sendDisabled(),
                  running: running(),
                  onPress: () => {
                    if (!sendDisabled()) store.send();
                  },
                })
              }
            />
          </View>
        )}
      </If>
      <If when={!skinSendButton()}>{defaultSendButton()}</If>
    </>
  );
  return (
    <View
      class={isHero() ? "p-3 pb-1" : "px-4 pb-1 pt-2"}
      onLayout={({ bounds }) => props.onHeightChange?.(bounds.size.height)}
    >
      <View class="mx-auto w-full" style={{ maxWidth: 860 }}>
        <If when={showQueue()}><QueuePanel {...props} /></If>
        <View class="relative">
          <SkinSurface
            ui={props}
            target="composer"
            focused={inputFocused()}
            streaming={running()}
            disabled={Boolean(approval() || question())}
          >
            <View
              style={themeStore.styles("composer.root")}
              class={themeStore.classes(
                "composer.root",
                inputFocused()
                  ? "relative gap-2 overflow-hidden rounded-2xl border border-ring/40 bg-composer px-2 pb-2 pt-2"
                  : "relative gap-2 overflow-hidden rounded-2xl border border-input bg-composer px-2 pb-2 pt-2",
              )}
            >
          <If when={isHero()}><WorkspaceSelector {...props} /></If>
          <If when={!isHero() && (store.currentTodos().length > 0 || store.currentJobs().length > 0 || store.currentChanges().length > 0)}>
            <ComposerAux {...props} />
          </If>
          <If when={question()}>
            {(value) => <QuestionCard {...props} question={value()} />}
          </If>
          <If when={approval()}>
            {(value) => <ApprovalCard {...props} approval={value()} />}
          </If>
          <If when={!question() && !approval()}>
            <AttachmentStrip
              {...props}
              onPreview={(index) => {
                editor.blur();
                preview.set(index);
              }}
              onMention={(index) => {
                const image = store.draftImages()[index - 1];
                if (!image) return;
                insertComposerMention(editor, "image", image.id, t("messages.image_label", { index }));
                editor.focus();
              }}
            />
            <View class="relative">
              <RichEditor
                editor={editor}
                testID="composer-input"
                onFocus={() => inputFocused.set(true)}
                onBlur={() => inputFocused.set(false)}
                onLayout={({ bounds }) => {
                  if (editorWidth === bounds.size.width) return;
                  editorWidth = bounds.size.width;
                  scheduleEditorResize();
                }}
                style={{ height: editorHeight() }}
                onPasteFiles={({ paste }) => {
                  void (async () => {
                    syncDraft();
                    const text = await Clipboard.readText();
                    if (text) editor.insertContent(text);
                    syncDraft();
                    const remaining = Math.max(0, 8 - store.draftImages().length);
                    const pastedImages = paste.files.filter((file) => file.mime.startsWith("image/"));
                    const images = pastedImages.slice(0, remaining);
                    store.addDraftImages(images.map((image) => composerImage({
                      bytes: Array.from(image.data),
                      mime: image.mime || "image/png",
                    })));
                    if (images.length < pastedImages.length) {
                      store.globalError.set(t("composer.image_limit"));
                    }
                    for (const uri of paste.uris) {
                      const path = decodeURIComponent(uri.replace(/^file:\/\//, "").replace(/^\/(?=[A-Za-z]:)/, ""));
                      const duplicateImage = pastedImages.length > 0 && /\.(avif|bmp|gif|heic|heif|ico|jpe?g|png|svg|tiff?|webp)$/i.test(path);
                      if (path && !duplicateImage) {
                        insertComposerMention(editor, "file", path, path.split(/[\\/]/).pop() ?? path);
                      }
                    }
                  })();
                }}
                placeholder={t(queue().paused
                  ? "composer.paused_hint"
                  : running()
                    ? store.config()?.default_delivery === "steer"
                      ? "composer.steer_hint"
                      : "composer.queue_hint"
                    : store.config()?.default_delivery === "steer"
                      ? "composer.steer_keys"
                      : "composer.queue_keys")}
                classes={{
                  content: "min-h-10 p-1 text-sm text-foreground",
                  caret: "bg-foreground",
                  selection: "bg-foreground/20",
                  placeholder: "text-muted-foreground",
                  nodes: {
                    file: "h-[18px] align-text-bottom",
                    image: "h-[18px] align-text-bottom",
                    command: "h-[18px] align-text-bottom",
                    skill: "h-[18px] align-text-bottom",
                    bot: "h-[18px] align-text-bottom",
                    space: "px-0.5",
                  },
                }}
                class={themeStore.classes(
                  "composer.input",
                  "min-h-10 text-foreground",
                )}
              />
            </View>
            <View class="flex-row items-center gap-2">
              <PermissionPicker {...props} />
              <View class="flex-1" />
              <ModelPicker {...props} />
              <If when={running() || Boolean(store.expertStreams()[store.current() ?? ""]?.running)}>
                <Button
                  testID="stop-button"
                  accessibilityLabel={t("composer.stop")}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded-full border border-foreground/20 bg-secondary hover:border-destructive/50 hover:bg-destructive/15 active:bg-destructive/25"
                  onPress={() => store.stop()}
                >
                  <View class="h-2 w-2 rounded-[2px] bg-foreground" />
                </Button>
              </If>
              {sendButton()}
            </View>
          </If>
          <If when={(running() || store.hasOptimisticSendForCurrent()) && themeStore.borderBeam() !== "off"}>
            <ActiveBorderBeam themeStore={themeStore} borderRadius={16} />
          </If>
          </View>
          </SkinSurface>
          <If when={!question() && !approval() && slashCandidates().length > 0}>
            <SlashCandidates
              candidates={slashCandidates()}
              selected={slashIndex()}
              onHover={(index) => slashIndex.set(index)}
              onSelect={chooseSlash}
            />
          </If>
          <If when={!question() && !approval() && mention()}>
            <MentionCandidates
              candidates={mentionCandidates()}
              selected={mentionIndex()}
              hasBots={canMentionBots() && store.bots().length > 0}
              onHover={(index) => mentionIndex.set(index)}
              onSelect={chooseMention}
            />
          </If>
        </View>
        <If when={!isHero()}>
          <SessionStatusBar {...props} />
        </If>
      </View>
      <ImageViewer
        images={store.draftImages().map((image, index) => ({
          src: image.preview,
          label: t("messages.image_label", { index: index + 1 }),
        }))}
        index={preview()}
        onIndexChange={(index) => preview.set(index)}
        onClose={() => preview.set(null)}
      />
    </View>
  );
}
