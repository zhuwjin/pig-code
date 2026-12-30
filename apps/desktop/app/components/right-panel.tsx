import { List, Scroll, Text, View, computed, effect, linkedSignal, openUrl, platform, reduceMotion, signal, token, type ListRef } from "nsh";
import { Button, Dialog, DiffView, Editor, Input, Menu, MenuItem, Popover, Select, Switch, Tab, Tabs, TextView, type DiffAnnotation, type DiffLineRange, type DiffViewRef, type EditorRef } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE, FLOATING_INTERACTIVE_GLASS_STYLE, POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { appLocale, t } from "../i18n";
import { resolveLocalizedLabel } from "../../../../sdk/pig-ui-plugin/index";
import type { ChatItem, GitFileChange, RightPanelRequest, SubagentView, JobSummary, TurnState } from "../protocol";
import { formatDiskBytes, type AgentStore } from "../store";
import { type UiContext } from "../ui-context";
import { buildConversationRows, conversationRowsEqual, formatDuration, pathParts, taskStatusLabel, turnDurationMs, type ConversationRow } from "../conversation";
import { ConfirmDialog } from "../ui/dialog";
import { switchClasses } from "../ui/switch";
import {
  diffViewClasses,
  extractSnippet,
  formatLineLocation,
  formatReviewFeedbackMarkdown,
  type DiffDraftTarget,
  type DiffReviewNote,
} from "./diff-review";
import { ExtensionBoundary } from "./extension-boundary";
import { Icon, type IconName } from "./icon";
import { BotInspectorContent } from "./bot-inspector";
import { MessageRow, type MessageProps } from "./messages";
import { RoutinesPanel } from "./routines-panel";
import { TeamChannelPanel } from "./team-workspace";
import { CodeCard } from "./tool-card";
import { WorkspaceFilesPanel } from "./workspace-files-panel";
import { TITLE_BAR_HEIGHT, WINDOW_CONTROLS_WIDTH } from "./window-controls";

function tabId(request: RightPanelRequest): string {
  switch (request.kind) {
    case "changes": return "changes";
    case "context": return "context";
    case "files": return "files";
    case "file": return `file:${request.path}`;
    case "subagent": return `subagent:${request.agentId}`;
    case "task": return `task:${request.task.id}`;
    case "compact": return "compact";
    case "bot": return `bot:${request.botId}`;
    case "team": return `team:${request.channelId}`;
    case "routines": return "routines";
    case "extension": return `extension:${request.tabId}`;
  }
}

function tabTitle(
  request: RightPanelRequest,
  botName?: (botId: string) => string | undefined,
  teamName?: (channelId: string) => string | undefined,
  extensionTitle?: (tabId: string) => string | undefined,
): string {
  switch (request.kind) {
    case "changes": return t("right_panel.tab.changes");
    case "context": return t("right_panel.tab.context");
    case "files": return t("right_panel.tab.files");
    case "file": return pathParts(request.path).name;
    case "subagent": return t("right_panel.tab.subagent");
    case "task": return t("right_panel.tab.task");
    case "compact": return t("right_panel.tab.compact");
    case "bot": return botName?.(request.botId) ?? t("right_panel.tab.bot");
    case "team": return teamName?.(request.channelId) ?? t("right_panel.tab.team");
    case "routines": return t("right_panel.tab.routines");
    case "extension": return extensionTitle?.(request.tabId) ?? request.tabId;
  }
}

function tabIcon(
  request: RightPanelRequest,
  extensionIcon?: (tabId: string) => IconName | undefined,
): IconName {
  switch (request.kind) {
    case "changes": return "git-branch";
    case "context": return "layers";
    case "files": return "folder";
    case "file": return "file-text";
    case "subagent": return "bot";
    case "task": return "square-terminal";
    case "compact": return "archive";
    case "bot": return "bot";
    case "team": return "users";
    case "routines": return "clock";
    case "extension": return extensionIcon?.(request.tabId) ?? "package";
  }
}

function createPersistedChangesDrafts() {
  return {
    reviewNotesByScope: signal<Record<string, DiffReviewNote[]>>({}),
    commitMessageByScope: signal<Record<string, string>>({}),
  };
}

type PersistedChangesDrafts = ReturnType<typeof createPersistedChangesDrafts>;

const persistedChangesDraftsByStore = new WeakMap<AgentStore, PersistedChangesDrafts>();

function getPersistedChangesDrafts(store: AgentStore): PersistedChangesDrafts {
  let entry = persistedChangesDraftsByStore.get(store);
  if (!entry) {
    entry = createPersistedChangesDrafts();
    persistedChangesDraftsByStore.set(store, entry);
  }
  return entry;
}

function ChangeSection(props: UiContext & {
  title: string;
  changes: GitFileChange[];
  staged: boolean;
  noteCountByPath: (path: string, staged: boolean) => number;
  onDiscardRequest: (path: string) => void;
}) {
  const { store } = props;
  const busy = () => store.gitActionBusy();
  return (
    <View class="gap-1">
      <View class="flex-row items-center justify-between px-3 pb-1 pt-3">
        <Text class="text-xs font-medium text-muted-foreground">
          {`${props.title} (${props.changes.length})`}
        </Text>
        <If when={props.changes.length > 0}>
          <Button
            testID={props.staged ? "git-unstage-all" : "git-stage-all"}
            disabled={busy()}
            class="rounded px-1.5 py-0.5 hover:bg-accent disabled:opacity-40"
            onPress={() => {
              if (props.staged) {
                void store.gitUnstage([]);
              } else {
                void store.gitStage([]);
              }
            }}
          >
            <Text class="text-[11px] text-muted-foreground">
              {t(props.staged ? "right_panel.git.unstage_all" : "right_panel.git.stage_all")}
            </Text>
          </Button>
        </If>
      </View>
      <Each of={props.changes} key={(change) => `${props.staged}:${change.path}`}>
        {(change) => {
          const noteCount = () => props.noteCountByPath(change().path, props.staged);
          return (
            <View class="flex-row items-center gap-1 rounded-(--radius) pr-1 hover:bg-accent/50">
              <Button
                testID={`git-change-${props.staged ? "staged" : "unstaged"}-${change().path}`}
                class="min-w-0 flex-1 flex-row items-center gap-2 rounded-(--radius) px-3 py-1.5 hover:bg-accent"
                onPress={() => store.openGitDiff(change().path, props.staged)}
              >
                <Text class="w-4 shrink-0 text-xs text-muted-foreground">{change().status}</Text>
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm text-foreground">{change().path}</Text>
                <If when={noteCount() > 0}>
                  <View class="shrink-0 rounded-full bg-warning/20 px-1.5 py-0.5">
                    <Text class="text-[10px] font-semibold text-warning">{noteCount()}</Text>
                  </View>
                </If>
                <Text class="shrink-0 text-xs text-success">+{change().additions}</Text>
                <Text class="shrink-0 text-xs text-destructive">-{change().deletions}</Text>
              </Button>
              <If when={!props.staged}>
                <Button
                  testID={`git-stage-${change().path}`}
                  disabled={busy()}
                  accessibilityLabel={t("right_panel.git.stage")}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent disabled:opacity-40"
                  onPress={() => void store.gitStage([change().path])}
                >
                  <Icon name="plus" size={12} color={token("muted-foreground")} />
                </Button>
                <Button
                  testID={`git-discard-${change().path}`}
                  disabled={busy()}
                  accessibilityLabel={t("right_panel.git.discard")}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-destructive/15 disabled:opacity-40"
                  onPress={() => props.onDiscardRequest(change().path)}
                >
                  <Icon name="undo-2" size={12} color={token("muted-foreground")} />
                </Button>
              </If>
              <If when={props.staged}>
                <Button
                  testID={`git-unstage-${change().path}`}
                  disabled={busy()}
                  accessibilityLabel={t("right_panel.git.unstage")}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent disabled:opacity-40"
                  onPress={() => void store.gitUnstage([change().path])}
                >
                  <Icon name="minus" size={12} color={token("muted-foreground")} />
                </Button>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

function ChangesContent(props: UiContext) {
  const { store, themeStore } = props;
  const layout = signal<"unified" | "split">("unified");
  const softWrap = signal(true);
  const notesTrayOpen = signal(false);
  const editingNoteId = signal<string | null>(null);
  const expandedWorktreeId = signal<string | null>(null);
  const worktreeConfirm = signal<{ kind: "merge" | "discard"; id: string; branch: string; baseBranch: string } | null>(null);
  const scopeKey = computed(() => `${store.cwd()}|${store.remoteDeviceId() ?? ""}|${store.workMode()}`);
  const persisted = getPersistedChangesDrafts(store);
  const reviewNotes = () => persisted.reviewNotesByScope()[scopeKey()] ?? [];
  const setReviewNotes = (next: DiffReviewNote[]) => {
    const key = scopeKey();
    persisted.reviewNotesByScope.update((all) => ({ ...all, [key]: next }));
  };
  const updateReviewNotes = (fn: (prev: DiffReviewNote[]) => DiffReviewNote[]) => {
    const key = scopeKey();
    persisted.reviewNotesByScope.update((all) => ({ ...all, [key]: fn(all[key] ?? []) }));
  };
  const commitMessage = () => persisted.commitMessageByScope()[scopeKey()] ?? "";
  const setCommitMessage = (next: string) => {
    const key = scopeKey();
    persisted.commitMessageByScope.update((all) => ({ ...all, [key]: next }));
  };
  const draftTarget = linkedSignal<DiffDraftTarget | null>(() => {
    void scopeKey();
    return null;
  });
  const draftBody = linkedSignal(() => {
    void scopeKey();
    return "";
  });
  const discardPending = linkedSignal<{ path: string; untracked: boolean } | null>(() => {
    void scopeKey();
    return null;
  });
  let diffRef: DiffViewRef | undefined;
  let noteSeq = 0;

  effect(() => {
    const key = scopeKey();
    queueMicrotask(() => {
      if (scopeKey() !== key) return;
      store.closeGitDiff();
      store.clearGitFeedback();
      store.refreshGitStatus();
    });
  });

  const status = () => store.gitStatus();
  const diff = () => store.gitDiff();
  const pr = () => store.gitPrStatus();
  const busy = () => store.gitActionBusy();
  const behindCount = () => status()?.behind ?? 0;
  const aheadCount = () => status()?.ahead ?? 0;
  const currentBranchName = () => status()?.branch?.trim() || "";
  const canCreatePr = () => {
    const br = currentBranchName();
    return Boolean(br) && br !== "main" && br !== "master" && br !== "HEAD" && !pr();
  };
  const createPrOpen = signal(false);
  const prDraftLoading = signal(false);
  const prHeadBranch = signal("");
  const prBaseBranch = signal("main");
  const prBaseOptions = signal<string[]>(["main"]);
  const prTitle = signal("");
  const prBody = signal("");
  const prDraftMode = signal(false);
  const prAutoPush = signal(true);
  const loadPrDraft = async () => {
    prDraftLoading.set(true);
    const drafted = await store.gitDraftPr();
    prDraftLoading.set(false);
    if (!drafted) return;
    prHeadBranch.set(drafted.headBranch);
    prBaseBranch.set(drafted.baseBranch);
    prBaseOptions.set(drafted.baseBranches.length > 0 ? drafted.baseBranches : [drafted.baseBranch]);
    prTitle.set(drafted.title);
    prBody.set(drafted.body);
    prAutoPush.set(true);
  };
  const openCreatePrDialog = () => {
    prHeadBranch.set(currentBranchName());
    createPrOpen.set(true);
    void loadPrDraft();
  };
  const submitCreatePr = async () => {
    if (!prTitle().trim() || busy()) return;
    const created = await store.gitCreatePr({
      title: prTitle().trim(),
      body: prBody(),
      base: prBaseBranch().trim() || null,
      draft: prDraftMode(),
      pushIfNeeded: prAutoPush(),
    });
    if (created) {
      createPrOpen.set(false);
    }
  };
  const isPullDivergedError = () => {
    const err = store.gitActionError().toLowerCase();
    return err.includes("fast-forward") || err.includes("divergent") || err.includes("diverge");
  };
  const hasWorktreeSurface = () =>
    store.worktrees().length > 0 || store.worktreeNotice().length > 0 || store.worktreeError().length > 0;
  const stagedCount = () => status()?.staged.length ?? 0;

  const allDiffTargets = (): { path: string; staged: boolean; status: string }[] => {
    const st = status();
    if (!st) return [];
    return [
      ...st.unstaged.map((c) => ({ path: c.path, staged: false, status: c.status })),
      ...st.staged.map((c) => ({ path: c.path, staged: true, status: c.status })),
    ];
  };

  const stepDiffFile = (delta: -1 | 1) => {
    const active = diff();
    const list = allDiffTargets();
    if (!active || list.length <= 1) return;
    const idx = list.findIndex((item) => item.path === active.path && item.staged === active.staged);
    if (idx < 0) return;
    const next = list[(idx + delta + list.length) % list.length];
    if (next) store.openGitDiff(next.path, next.staged);
  };

  const requestDiscard = (path: string) => {
    const unstagedEntry = status()?.unstaged.find((c) => c.path === path);
    discardPending.set({ path, untracked: unstagedEntry?.status === "?" });
  };

  const noteMatchesSide = (note: DiffReviewNote, path: string, staged: boolean) =>
    note.path === path && (note.staged === undefined || note.staged === staged);

  const noteCountByPath = (path: string, staged: boolean) =>
    reviewNotes().filter((note) => noteMatchesSide(note, path, staged)).length;

  const activeAnnotations = (): DiffAnnotation[] => {
    const active = diff();
    if (!active) return [];
    return reviewNotes()
      .filter((note) => noteMatchesSide(note, active.path, active.staged) && note.side !== "file" && note.endLine !== undefined)
      .map((note) => ({
        id: note.id,
        side: note.side as "old" | "new",
        line: note.endLine!,
      }));
  };

  const activeFileNotes = () => {
    const active = diff();
    if (!active) return [];
    return reviewNotes().filter((note) => noteMatchesSide(note, active.path, active.staged) && note.side === "file");
  };

  const openLineDraft = (range: DiffLineRange) => {
    const active = diff();
    if (!active) return;
    const snippet = extractSnippet(active, range.side, range.start, range.end);
    editingNoteId.set(null);
    draftTarget.set({
      path: active.path,
      staged: active.staged,
      side: range.side,
      startLine: range.start,
      endLine: range.end,
      snippet,
    });
    draftBody.set("");
  };

  const openFileDraft = () => {
    const active = diff();
    if (!active) return;
    editingNoteId.set(null);
    draftTarget.set({ path: active.path, staged: active.staged, side: "file" });
    draftBody.set("");
  };

  const startEditNote = (note: DiffReviewNote) => {
    editingNoteId.set(note.id);
    draftTarget.set({
      path: note.path,
      staged: note.staged,
      side: note.side,
      startLine: note.startLine,
      endLine: note.endLine,
      snippet: note.snippet,
    });
    draftBody.set(note.body);
  };

  const cancelDraft = () => {
    editingNoteId.set(null);
    draftTarget.set(null);
    draftBody.set("");
  };

  const saveDraftNote = () => {
    const target = draftTarget();
    const body = draftBody().trim();
    if (!target || !body) return;
    const editId = editingNoteId();
    if (editId) {
      updateReviewNotes((all) =>
        all.map((note) => (note.id === editId ? { ...note, body } : note)),
      );
    } else {
      noteSeq += 1;
      updateReviewNotes((all) => [
        ...all,
        {
          id: `rp-note-${Date.now()}-${noteSeq}`,
          path: target.path,
          staged: target.staged,
          side: target.side,
          startLine: target.startLine,
          endLine: target.endLine,
          snippet: target.snippet,
          body,
        },
      ]);
    }
    editingNoteId.set(null);
    draftTarget.set(null);
    draftBody.set("");
    diffRef?.setSelectedLines(null);
  };

  const removeNote = (id: string) => {
    if (editingNoteId() === id) cancelDraft();
    updateReviewNotes((all) => all.filter((note) => note.id !== id));
  };

  const sendAllReviewNotes = () => {
    const notes = reviewNotes();
    if (notes.length === 0) return;
    const markdown = formatReviewFeedbackMarkdown(notes);
    if (store.sendReviewFeedbackToCurrentSession(markdown)) {
      setReviewNotes([]);
      cancelDraft();
    }
  };

  const insertAllReviewNotesToComposer = () => {
    const notes = reviewNotes();
    if (notes.length === 0) return;
    const markdown = formatReviewFeedbackMarkdown(notes);
    if (store.insertReviewFeedbackIntoComposer(markdown)) {
      setReviewNotes([]);
      cancelDraft();
    }
  };

  const draftCommit = async () => {
    const msg = await store.gitDraftCommitMessage();
    if (msg) setCommitMessage(msg);
  };

  const submitCommit = async () => {
    const msg = commitMessage().trim();
    if (!msg || stagedCount() === 0) return;
    const committedPaths = new Set((status()?.staged ?? []).map((c) => c.path));
    const created = await store.gitCommit(msg);
    if (created) {
      setCommitMessage("");
      updateReviewNotes((all) =>
        all.filter((note) => !(note.staged === true && committedPaths.has(note.path))),
      );
    }
  };

  return (
    <View class="relative min-h-0 flex-1">
      <View class="h-9 shrink-0 flex-row items-center gap-1.5 border-b border-border px-3">
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">
          {diff() ? diff()!.path : t("right_panel.file_changes")}
        </Text>
        <If when={diff()}>
          {(active) => (
            <View class="shrink-0 flex-row items-center gap-0.5">
              <If when={allDiffTargets().length > 1}>
                <Button
                  testID="git-diff-prev-file"
                  accessibilityLabel={t("right_panel.review.prev_file")}
                  class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                  onPress={() => stepDiffFile(-1)}
                >
                  <Icon name="chevron-left" size={12} color={token("muted-foreground")} />
                </Button>
                <Button
                  testID="git-diff-next-file"
                  accessibilityLabel={t("right_panel.review.next_file")}
                  class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                  onPress={() => stepDiffFile(1)}
                >
                  <Icon name="chevron-right" size={12} color={token("muted-foreground")} />
                </Button>
              </If>
              <Button
                testID="git-diff-prev-hunk"
                accessibilityLabel={t("right_panel.review.prev_hunk")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                onPress={() => diffRef?.previousHunk()}
              >
                <Icon name="arrow-up" size={11} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="git-diff-next-hunk"
                accessibilityLabel={t("right_panel.review.next_hunk")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                onPress={() => diffRef?.nextHunk()}
              >
                <Icon name="arrow-down" size={11} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="git-diff-wrap"
                accessibilityLabel={t("right_panel.review.soft_wrap")}
                class={`h-6 w-6 items-center justify-center rounded hover:bg-accent ${softWrap() ? "bg-accent/60" : ""}`}
                onPress={() => softWrap.update((w) => !w)}
              >
                <Icon name="text-wrap" size={11} color={softWrap() ? token("foreground") : token("muted-foreground")} />
              </Button>
              <Button
                testID="git-diff-layout"
                class="rounded px-1.5 py-1 hover:bg-accent"
                onPress={() => layout.update((mode) => (mode === "unified" ? "split" : "unified"))}
              >
                <Text class="text-[11px] text-muted-foreground">
                  {t(layout() === "unified" ? "right_panel.review.layout_unified" : "right_panel.review.layout_split")}
                </Text>
              </Button>
              <Button
                testID="git-diff-add-file-note"
                accessibilityLabel={t("right_panel.review.add_file_note")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                onPress={openFileDraft}
              >
                <Icon name="message-square-plus" size={12} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="git-diff-open-file"
                accessibilityLabel={t("right_panel.review.open_file")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
                onPress={() => store.openFile(active().path)}
              >
                <Icon name="file-text" size={12} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="git-diff-toggle-stage"
                disabled={busy()}
                accessibilityLabel={t(active().staged ? "right_panel.git.unstage" : "right_panel.git.stage")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-accent disabled:opacity-40"
                onPress={() => {
                  if (active().staged) {
                    void store.gitUnstage([active().path]);
                  } else {
                    void store.gitStage([active().path]);
                  }
                }}
              >
                <Icon name={active().staged ? "minus" : "plus"} size={12} color={token("muted-foreground")} />
              </Button>
              <If when={!active().staged}>
                <Button
                  testID="git-diff-discard"
                  disabled={busy()}
                  accessibilityLabel={t("right_panel.git.discard")}
                  class="h-6 w-6 items-center justify-center rounded hover:bg-destructive/15 disabled:opacity-40"
                  onPress={() => requestDiscard(active().path)}
                >
                  <Icon name="undo-2" size={12} color={token("muted-foreground")} />
                </Button>
              </If>
              <Button
                testID="git-diff-back"
                class="rounded px-2 py-1 hover:bg-accent"
                onPress={() => {
                  cancelDraft();
                  store.closeGitDiff();
                }}
              >
                <Text class="text-xs text-muted-foreground">{t("common.back")}</Text>
              </Button>
            </View>
          )}
        </If>
        <Button
          testID="right-refresh"
          accessibilityLabel={t("right_panel.refresh_changes")}
          class="h-7 w-7 shrink-0 items-center justify-center rounded hover:bg-accent"
          onPress={() => store.refreshGitStatus()}
        >
          <Icon name="refresh-cw" size={13} color={token("muted-foreground")} />
        </Button>
      </View>

      <If when={store.gitActionNotice().length > 0}>
        <View testID="git-action-notice" class="shrink-0 flex-row items-center gap-2 border-b border-success/30 bg-success/10 px-3 py-1.5">
          <Icon name="check" size={12} color={token("success")} />
          <Text style={{ numberOfLines: 2 }} class="min-w-0 flex-1 text-xs text-foreground">
            {store.gitActionNotice()}
          </Text>
          <Button class="h-5 w-5 items-center justify-center rounded hover:bg-foreground/10" onPress={() => store.clearGitFeedback()}>
            <Icon name="x" size={11} color={token("muted-foreground")} />
          </Button>
        </View>
      </If>

      <If when={store.gitActionError().length > 0}>
        <View testID="git-action-error" class="shrink-0 flex-row items-center gap-2 border-b border-destructive/40 bg-destructive/10 px-3 py-1.5">
          <Text style={{ numberOfLines: 3 }} class="min-w-0 flex-1 text-xs text-destructive">
            {store.gitActionError()}
          </Text>
          <If when={isPullDivergedError()}>
            <Button
              testID="git-pull-rebase-btn"
              disabled={busy()}
              class="shrink-0 rounded-(--radius) border border-destructive/40 bg-background px-2 py-0.5 hover:bg-accent disabled:opacity-40"
              onPress={() => void store.gitPull(true)}
            >
              <Text class="text-[11px] font-medium text-foreground">{t("right_panel.git.pull_rebase")}</Text>
            </Button>
          </If>
          <Button class="h-5 w-5 items-center justify-center rounded hover:bg-foreground/10" onPress={() => store.clearGitFeedback()}>
            <Icon name="x" size={11} color={token("destructive")} />
          </Button>
        </View>
      </If>

      <If when={diff()}>
        {(value) => {
          const hasTextSides = () =>
            value().old_content != null && value().new_content != null && !value().note;
          return (
            <View class="min-h-0 flex-1">
              <If when={value().note}>
                <Text class="px-3 py-2 text-xs text-muted-foreground">
                  {t(value().note === "Binary" ? "right_panel.diff.binary" : value().note === "TooLarge" ? "right_panel.diff.too_large" : "right_panel.diff.truncated")}
                </Text>
              </If>
              <If when={activeFileNotes().length > 0}>
                <View class="shrink-0 gap-1 border-b border-border bg-muted/20 px-3 py-2">
                  <Each of={activeFileNotes()} key={(n) => n.id}>
                    {(note) => (
                      <View testID={`git-file-note-${note().id}`} class="flex-row items-start justify-between gap-2 rounded-lg border border-warning/40 bg-card px-2.5 py-1.5">
                        <View class="min-w-0 flex-1 gap-0.5">
                          <Text class="font-mono text-[10px] font-semibold text-warning">{note().path}</Text>
                          <Text style={{ userSelect: "text" }} class="text-xs text-foreground">{note().body}</Text>
                        </View>
                        <View class="shrink-0 flex-row items-center gap-0.5">
                          <Button
                            testID={`git-note-edit-${note().id}`}
                            accessibilityLabel={t("right_panel.review.edit_note")}
                            class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                            onPress={() => startEditNote(note())}
                          >
                            <Icon name="pencil" size={10} color={token("muted-foreground")} />
                          </Button>
                          <Button
                            testID={`git-note-remove-${note().id}`}
                            accessibilityLabel={t("common.remove")}
                            class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                            onPress={() => removeNote(note().id)}
                          >
                            <Icon name="x" size={10} color={token("muted-foreground")} />
                          </Button>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <View class={themeStore.classes("diff.root", "min-h-0 flex-1")}>
                <If when={hasTextSides()}>
                  <DiffView
                    ref={(r) => { diffRef = r; }}
                    oldValue={value().old_content ?? ""}
                    newValue={value().new_content ?? ""}
                    language={value().path}
                    layout={layout()}
                    softWrap={softWrap()}
                    fontSize={12}
                    lineHeight={19}
                    classes={diffViewClasses(themeStore)}
                    annotations={activeAnnotations()}
                    renderAnnotation={(annotation) => {
                      const item = () => reviewNotes().find((n) => n.id === annotation.id);
                      return (
                        <View
                          testID={`git-inline-note-${annotation.id}`}
                          class="mx-3 my-1.5 flex-row items-start justify-between gap-2 rounded-lg border border-warning/45 bg-card px-3 py-2 shadow-sm"
                        >
                          <View class="min-w-0 flex-1 gap-1">
                            <View class="flex-row items-center gap-1.5">
                              <Icon name="message-square" size={11} color={token("warning")} />
                              <Text class="font-mono text-[10px] font-semibold text-warning">
                                {item() ? formatLineLocation(item()!) : `L${annotation.line + 1}`}
                              </Text>
                            </View>
                            <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-foreground">
                              {item()?.body ?? ""}
                            </Text>
                          </View>
                          <View class="shrink-0 flex-row items-center gap-0.5">
                            <Button
                              testID={`git-note-edit-${annotation.id}`}
                              accessibilityLabel={t("right_panel.review.edit_note")}
                              class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                              onPress={() => {
                                const found = item();
                                if (found) startEditNote(found);
                              }}
                            >
                              <Icon name="pencil" size={10} color={token("muted-foreground")} />
                            </Button>
                            <Button
                              testID={`git-note-remove-${annotation.id}`}
                              accessibilityLabel={t("common.remove")}
                              class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                              onPress={() => removeNote(annotation.id)}
                            >
                              <Icon name="x" size={10} color={token("muted-foreground")} />
                            </Button>
                          </View>
                        </View>
                      );
                    }}
                    renderAddAnnotation={(range) => (
                      <Button
                        testID={`git-add-note-${range.side}-${range.start}-${range.end}`}
                        accessibilityLabel={t("right_panel.review.add_line_note")}
                        class="h-4 w-4 items-center justify-center rounded bg-primary hover:opacity-90"
                        onPress={() => openLineDraft(range)}
                      >
                        <Text class="text-[11px] font-bold text-primary-foreground">+</Text>
                      </Button>
                    )}
                    class="min-h-0 flex-1"
                  />
                </If>
                <If when={!hasTextSides() && value().note !== "Binary" && value().note !== "TooLarge"}>
                  <DiffView
                    ref={(r) => { diffRef = r; }}
                    patch={value().diff}
                    language={value().path}
                    layout={layout()}
                    softWrap={softWrap()}
                    fontSize={12}
                    lineHeight={19}
                    classes={diffViewClasses(themeStore)}
                    class="min-h-0 flex-1"
                  />
                </If>
              </View>
              <If when={hasTextSides() && draftTarget() === null && reviewNotes().length === 0}>
                <Text class="shrink-0 border-t border-border/60 bg-muted/20 px-3 py-1 text-[10px] text-muted-foreground">
                  {t("right_panel.review.gutter_hint")}
                </Text>
              </If>
              <If when={draftTarget() !== null}>
                <View testID="git-review-draft-box" class="shrink-0 gap-1.5 border-t border-warning/45 bg-warning/10 p-2.5">
                  <Text class="font-mono text-[11px] font-semibold text-foreground">
                    {t("right_panel.review.draft_title", { location: formatLineLocation(draftTarget()!) })}
                  </Text>
                  <If when={Boolean(draftTarget()!.snippet)}>
                    <View class="rounded border border-border/60 bg-background/80 px-2 py-1">
                      <Text style={{ numberOfLines: 3 }} class="font-mono text-[10px] leading-4 text-muted-foreground">
                        {draftTarget()!.snippet!}
                      </Text>
                    </View>
                  </If>
                  <Input
                    testID="git-review-draft-input"
                    autoFocus
                    value={draftBody()}
                    placeholder={t("right_panel.review.draft_placeholder")}
                    onChange={({ value: text }) => draftBody.set(text)}
                    onSubmit={saveDraftNote}
                    class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                  />
                  <View class="flex-row justify-end gap-1.5">
                    <Button
                      testID="git-review-draft-cancel"
                      class="rounded px-2 py-1 hover:bg-accent"
                      onPress={cancelDraft}
                    >
                      <Text class="text-xs text-muted-foreground">{t("common.cancel")}</Text>
                    </Button>
                    <Button
                      testID="git-review-draft-save"
                      disabled={!draftBody().trim()}
                      class="rounded bg-primary px-2.5 py-1 disabled:opacity-40"
                      onPress={saveDraftNote}
                    >
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t(editingNoteId() ? "right_panel.review.save_edit" : "right_panel.review.save_note")}
                      </Text>
                    </Button>
                  </View>
                </View>
              </If>
            </View>
          );
        }}
      </If>

      <If when={!diff() && !status() && !hasWorktreeSurface()}>
        <View class="flex-1 items-center justify-center"><Text class="text-sm text-muted-foreground">{t("right_panel.reading_changes")}</Text></View>
      </If>
      <If when={!diff() && status()?.is_git === false && !hasWorktreeSurface()}>
        <View class="flex-1 items-center justify-center px-6">
          <Text class="text-center text-sm text-muted-foreground">{t("right_panel.not_git")}</Text>
        </View>
      </If>
      <If when={!diff() && (status()?.is_git || hasWorktreeSurface())}>
        <Scroll class="flex-1" contentClass="p-2">
          <If when={store.worktreeNotice().length > 0}>
            <View testID="worktree-notice" class="mb-2 rounded-lg border border-border bg-muted/40 px-3 py-2">
              <Text class="text-xs text-foreground">{store.worktreeNotice()}</Text>
            </View>
          </If>
          <If when={store.worktreeError().length > 0}>
            <View testID="worktree-error" class="mb-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
              <Text class="text-xs text-destructive">{store.worktreeError()}</Text>
            </View>
          </If>
          <If when={store.worktrees().length > 0}>
            <View testID="worktree-list" class="mb-2 gap-2 rounded-xl border border-border bg-muted/20 p-2.5">
              <View class="flex-row items-center gap-1.5">
                <Icon name="git-branch" size={13} color={token("primary")} />
                <Text class="min-w-0 flex-1 text-xs font-semibold text-foreground">{t("right_panel.worktree.title")}</Text>
                <If when={store.worktrees().some((entry) => (entry.disk_bytes ?? 0) > 0)}>
                  <Text testID="worktree-total-disk" class="shrink-0 font-mono text-[10px] text-muted-foreground">
                    {t("right_panel.worktree.total_disk", {
                      size: formatDiskBytes(
                        store.worktrees().reduce((sum, entry) => sum + (entry.disk_bytes ?? 0), 0),
                      ),
                    })}
                  </Text>
                </If>
                <If
                  when={store.worktrees().some(
                    (entry) => !entry.exists || (Boolean(entry.merged_into_base) && entry.dirty_files === 0),
                  )}
                >
                  <Button
                    testID="worktree-prune-btn"
                    disabled={store.worktreePruning()}
                    class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-0.5 hover:bg-accent disabled:opacity-40"
                    onPress={() => void store.pruneMergedWorktrees()}
                  >
                    <Icon name="trash" size={11} color={token("muted-foreground")} />
                    <Text class="text-[11px] text-foreground">
                      {t(store.worktreePruning() ? "right_panel.worktree.pruning" : "right_panel.worktree.prune_merged")}
                    </Text>
                  </Button>
                </If>
              </View>
              <Each of={store.worktrees()} key={(entry) => entry.worktree.id}>
                {(entry) => {
                  const wt = () => entry().worktree;
                  const statusTone = () =>
                    !entry().exists
                      ? "border-border bg-muted/60 text-muted-foreground"
                      : entry().merged_into_base && entry().dirty_files === 0
                        ? "border-success/40 bg-success/10 text-success"
                        : "border-warning/40 bg-warning/10 text-warning";
                  const statusLabel = () =>
                    !entry().exists
                      ? t("right_panel.worktree.missing_badge")
                      : entry().merged_into_base && entry().dirty_files === 0
                        ? t("right_panel.worktree.merged_badge")
                        : t("right_panel.worktree.unmerged_badge");
                  return (
                    <View
                      testID={`worktree-card-${wt().id}`}
                      class="gap-1.5 rounded-lg border border-border bg-background p-2.5"
                    >
                      <View class="flex-row items-center gap-1.5">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs font-medium text-foreground">
                          {wt().branch}
                        </Text>
                        <View class={`shrink-0 rounded-full border px-1.5 py-0.5 ${statusTone()}`}>
                          <Text class="text-[10px] font-medium">{statusLabel()}</Text>
                        </View>
                        <Text class="shrink-0 font-mono text-[11px] text-muted-foreground">
                          ← {wt().base_branch}
                        </Text>
                      </View>
                      <View class="flex-row items-center gap-1.5">
                        <Text class="min-w-0 flex-1 text-[11px] text-muted-foreground">
                          {t("right_panel.worktree.stats", {
                            commits: entry().commits_ahead,
                            dirty: entry().dirty_files,
                          })}
                        </Text>
                        <If when={typeof entry().disk_bytes === "number"}>
                          <Text testID={`worktree-disk-${wt().id}`} class="shrink-0 font-mono text-[10px] text-muted-foreground">
                            {formatDiskBytes(entry().disk_bytes ?? 0)}
                          </Text>
                        </If>
                      </View>
                      <Text style={{ numberOfLines: 1 }} class="font-mono text-[10px] text-muted-foreground/80">
                        {wt().worktree_path}
                      </Text>
                      <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
                        <If when={Boolean(wt().session_id)}>
                          <Button
                            testID={`worktree-open-${wt().id}`}
                            class="rounded border border-border bg-muted/40 px-2 py-0.5 hover:bg-accent"
                            onPress={() => store.openSession(wt().session_id!)}
                          >
                            <Text class="text-[11px] text-foreground">{t("right_panel.worktree.open_session")}</Text>
                          </Button>
                        </If>
                        <If when={entry().exists && entry().diff_files.length > 0}>
                          <Button
                            testID={`worktree-files-${wt().id}`}
                            class="rounded border border-border bg-muted/40 px-2 py-0.5 hover:bg-accent"
                            onPress={() =>
                              expandedWorktreeId.update((prev) => (prev === wt().id ? null : wt().id))
                            }
                          >
                            <Text class="text-[11px] text-foreground">
                              {t("right_panel.worktree.diff_files", { count: entry().diff_files.length })}
                            </Text>
                          </Button>
                        </If>
                        <If when={entry().exists && (entry().commits_ahead > 0 || entry().dirty_files > 0)}>
                          <Button
                            testID={`worktree-merge-${wt().id}`}
                            disabled={store.worktreeBusy() === wt().id}
                            class="rounded border border-primary/40 bg-primary/10 px-2 py-0.5 hover:bg-primary/20 disabled:opacity-40"
                            onPress={() =>
                              worktreeConfirm.set({
                                kind: "merge",
                                id: wt().id,
                                branch: wt().branch,
                                baseBranch: wt().base_branch,
                              })
                            }
                          >
                            <Text class="text-[11px] font-medium text-primary">{t("right_panel.worktree.merge")}</Text>
                          </Button>
                        </If>
                        <Button
                          testID={`worktree-discard-${wt().id}`}
                          disabled={store.worktreeBusy() === wt().id}
                          class="rounded border border-destructive/30 px-2 py-0.5 hover:bg-destructive/10 disabled:opacity-40"
                          onPress={() =>
                            worktreeConfirm.set({
                              kind: "discard",
                              id: wt().id,
                              branch: wt().branch,
                              baseBranch: wt().base_branch,
                            })
                          }
                        >
                          <Text class="text-[11px] text-destructive">{t("right_panel.worktree.discard")}</Text>
                        </Button>
                      </View>
                      <If when={expandedWorktreeId() === wt().id && entry().diff_files.length > 0}>
                        <View class="mt-1 gap-0.5 border-t border-border/60 pt-1.5">
                          <Each of={entry().diff_files} key={(file) => file.path}>
                            {(file) => (
                              <Button
                                testID={`worktree-diff-file-${wt().id}-${file().path}`}
                                class="flex-row items-center gap-1.5 rounded px-1.5 py-1 hover:bg-accent"
                                onPress={() => void store.openWorktreeFileDiff(wt().id, file().path)}
                              >
                                <Text class="w-3.5 shrink-0 font-mono text-[10px] text-muted-foreground">
                                  {file().status}
                                </Text>
                                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[11px] text-foreground">
                                  {file().path}
                                </Text>
                                <Text class="shrink-0 text-[10px] text-success">+{file().additions}</Text>
                                <Text class="shrink-0 text-[10px] text-destructive">-{file().deletions}</Text>
                              </Button>
                            )}
                          </Each>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
          <If when={status()?.is_git}>
            <ChangeSection
              {...props}
              title={t("right_panel.unstaged")}
              changes={status()!.unstaged}
              staged={false}
              noteCountByPath={noteCountByPath}
              onDiscardRequest={requestDiscard}
            />
            <ChangeSection
              {...props}
              title={t("right_panel.staged")}
              changes={status()!.staged}
              staged
              noteCountByPath={noteCountByPath}
              onDiscardRequest={requestDiscard}
            />
            <If when={status()!.unstaged.length + status()!.staged.length === 0}>
              <Text class="px-3 py-8 text-center text-sm text-muted-foreground">{t("right_panel.no_changes")}</Text>
            </If>
          </If>
        </Scroll>
      </If>

      {/* Review feedback batch bar + Git commit/push/PR delivery bar */}
      <If when={reviewNotes().length > 0 || (!diff() && Boolean(status()?.is_git))}>
        <View class="shrink-0 gap-2 border-t border-border bg-tool-surface px-3 py-2.5">
          <If when={reviewNotes().length > 0}>
            <View class="gap-1.5">
              <Button
                testID="git-review-tray-toggle"
                class="flex-row items-center justify-between rounded px-1 py-0.5 hover:bg-accent/60"
                onPress={() => notesTrayOpen.update((open) => !open)}
              >
                <Text class="text-[11px] font-medium text-warning">
                  {t("right_panel.review.queued_notes", { count: reviewNotes().length })}
                </Text>
                <Icon
                  name={notesTrayOpen() ? "chevron-down" : "chevron-up"}
                  size={12}
                  color={token("muted-foreground")}
                />
              </Button>
              <If when={notesTrayOpen()}>
                <Scroll class="max-h-36">
                  <View class="gap-1">
                    <Each of={reviewNotes()} key={(n) => n.id}>
                      {(note) => (
                        <View class="flex-row items-center gap-1.5 rounded border border-border bg-background px-2 py-1">
                          <Button
                            class="min-w-0 flex-1 items-start"
                            onPress={() => {
                              store.openGitDiff(note().path, Boolean(note().staged));
                              startEditNote(note());
                            }}
                          >
                            <Text style={{ numberOfLines: 1 }} class="font-mono text-[10px] font-semibold text-warning">
                              {formatLineLocation(note())}
                            </Text>
                            <Text style={{ numberOfLines: 1 }} class="text-[11px] text-foreground">
                              {note().body}
                            </Text>
                          </Button>
                          <Button
                            accessibilityLabel={t("common.remove")}
                            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                            onPress={() => removeNote(note().id)}
                          >
                            <Icon name="x" size={10} color={token("muted-foreground")} />
                          </Button>
                        </View>
                      )}
                    </Each>
                  </View>
                </Scroll>
              </If>
              <View class="flex-row items-center gap-1.5">
                <Button
                  testID="git-review-send"
                  class="min-w-0 flex-1 flex-row items-center justify-center gap-1.5 rounded-(--radius) border border-warning/50 bg-warning/15 px-2.5 py-1.5 hover:bg-warning/20"
                  onPress={sendAllReviewNotes}
                >
                  <Icon name="send" size={12} color={token("warning")} />
                  <Text style={{ numberOfLines: 1 }} class="text-xs font-semibold text-foreground">
                    {t("right_panel.review.send_to_session", { count: reviewNotes().length })}
                  </Text>
                </Button>
                <Button
                  testID="git-review-insert"
                  accessibilityLabel={t("right_panel.review.insert_to_composer")}
                  class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background hover:bg-accent"
                  onPress={insertAllReviewNotesToComposer}
                >
                  <Icon name="corner-up-left" size={12} color={token("muted-foreground")} />
                </Button>
                <Button
                  testID="git-review-clear"
                  accessibilityLabel={t("right_panel.review.clear_notes")}
                  class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background hover:bg-accent"
                  onPress={() => setReviewNotes([])}
                >
                  <Icon name="trash" size={12} color={token("muted-foreground")} />
                </Button>
              </View>
            </View>
          </If>

          <If when={!diff() && Boolean(status()?.is_git)}>
            <View class="gap-1.5">
              <View class="flex-row items-center gap-1.5">
                <Input
                  testID="git-commit-input"
                  value={commitMessage()}
                  placeholder={t("right_panel.git.commit_placeholder")}
                  onChange={({ value: text }) => setCommitMessage(text)}
                  onSubmit={() => void submitCommit()}
                  class="min-w-0 flex-1 rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                />
                <Button
                  testID="git-commit-draft"
                  disabled={busy() || stagedCount() === 0}
                  accessibilityLabel={t("right_panel.git.draft_message")}
                  class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border bg-background hover:bg-accent disabled:opacity-40"
                  onPress={() => void draftCommit()}
                >
                  <Icon name="sparkles" size={12} color={token("muted-foreground")} />
                </Button>
              </View>
              <View class="flex-row flex-wrap items-center gap-1.5">
                <Button
                  testID="git-commit-submit"
                  disabled={busy() || stagedCount() === 0 || !commitMessage().trim()}
                  class="min-w-0 flex-1 flex-row items-center justify-center gap-1.5 rounded-(--radius) bg-primary px-2.5 py-1.5 hover:opacity-90 disabled:opacity-40"
                  onPress={() => void submitCommit()}
                >
                  <Icon name="git-commit-horizontal" size={13} color={token("primary-foreground")} />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {`${t("right_panel.git.commit")} (${stagedCount()})`}
                  </Text>
                </Button>
                <Button
                  testID="git-fetch-submit"
                  disabled={busy()}
                  accessibilityLabel={t("right_panel.git.fetch")}
                  class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1.5 hover:bg-accent disabled:opacity-40"
                  onPress={() => void store.gitFetch()}
                >
                  <Icon name="refresh-cw" size={11} color={token("foreground")} />
                  <Text class="text-xs text-foreground">{t("right_panel.git.fetch")}</Text>
                </Button>
                <Button
                  testID="git-pull-submit"
                  disabled={busy()}
                  class={`shrink-0 flex-row items-center gap-1 rounded-(--radius) border px-2 py-1.5 hover:bg-accent disabled:opacity-40 ${
                    behindCount() > 0 ? "border-warning/50 bg-warning/10" : "border-border bg-background"
                  }`}
                  onPress={() => void store.gitPull(false)}
                >
                  <Icon name="arrow-down" size={12} color={behindCount() > 0 ? token("warning") : token("foreground")} />
                  <Text class="text-xs text-foreground">
                    {behindCount() > 0 ? `${t("right_panel.git.pull")} (${behindCount()})` : t("right_panel.git.pull")}
                  </Text>
                </Button>
                <Button
                  testID="git-push-submit"
                  disabled={busy()}
                  class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1.5 hover:bg-accent disabled:opacity-40"
                  onPress={() => void store.gitPush()}
                >
                  <Icon name="arrow-up" size={12} color={token("foreground")} />
                  <Text class="text-xs text-foreground">
                    {aheadCount() > 0 ? `${t("right_panel.git.push")} (${aheadCount()})` : t("right_panel.git.push")}
                  </Text>
                </Button>
                <If when={canCreatePr()}>
                  <Button
                    testID="git-pr-create-open"
                    disabled={busy()}
                    class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-primary/40 bg-primary/10 px-2.5 py-1.5 hover:bg-primary/15 disabled:opacity-40"
                    onPress={openCreatePrDialog}
                  >
                    <Icon name="git-pull-request" size={12} color={token("primary")} />
                    <Text class="text-xs font-medium text-primary">{t("right_panel.git.create_pr")}</Text>
                  </Button>
                </If>
                <If when={pr()}>
                  {(activePr) => {
                    const stateUpper = () => (activePr().state || "").toUpperCase();
                    const prTone = () =>
                      stateUpper() === "MERGED"
                        ? "border-primary/40 bg-primary/10 text-primary"
                        : stateUpper() === "CLOSED" || activePr().isDraft
                          ? "border-border bg-muted/50 text-muted-foreground"
                          : activePr().checksFailed > 0
                            ? "border-destructive/40 bg-destructive/10 text-destructive"
                            : activePr().checksPending > 0
                              ? "border-warning/40 bg-warning/10 text-warning"
                              : "border-success/40 bg-success/10 text-success";
                    const prColor = () =>
                      stateUpper() === "MERGED"
                        ? token("primary")
                        : stateUpper() === "CLOSED" || activePr().isDraft
                          ? token("muted-foreground")
                          : activePr().checksFailed > 0
                            ? token("destructive")
                            : activePr().checksPending > 0
                              ? token("warning")
                              : token("success");
                    const label = () => {
                      const base =
                        activePr().checksTotal > 0
                          ? t("right_panel.git.pr_checks", {
                              number: activePr().number,
                              passed: activePr().checksPassed,
                              total: activePr().checksTotal,
                            })
                          : t("right_panel.git.pr_badge", { number: activePr().number });
                      if (stateUpper() === "MERGED") return `${base} · ${t("right_panel.git.pr_merged")}`;
                      if (stateUpper() === "CLOSED") return `${base} · ${t("right_panel.git.pr_closed")}`;
                      if (activePr().isDraft) return `${base} · ${t("right_panel.git.pr_draft")}`;
                      return base;
                    };
                    return (
                      <Button
                        testID="git-pr-open"
                        accessibilityLabel={t("right_panel.git.open_pr", { number: activePr().number })}
                        class={`shrink-0 flex-row items-center gap-1 rounded-(--radius) border px-2 py-1.5 hover:opacity-90 ${prTone()}`}
                        onPress={() => openUrl(activePr().url)}
                      >
                        <Icon name="git-pull-request" size={12} color={prColor()} />
                        <Text class="text-xs font-medium">{label()}</Text>
                      </Button>
                    );
                  }}
                </If>
              </View>
              <If when={(pr()?.checksFailed ?? 0) > 0}>
                <Button
                  testID="git-pr-diagnose-ci"
                  disabled={store.prCiDiagnosing()}
                  class="flex-row items-center justify-center gap-1.5 rounded-(--radius) border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 hover:bg-destructive/15 disabled:opacity-40"
                  onPress={() => void store.diagnosePrCiFailure()}
                >
                  <Icon name="sparkles" size={12} color={token("destructive")} />
                  <Text class="text-xs font-medium text-destructive">
                    {t(store.prCiDiagnosing() ? "right_panel.git.diagnosing_ci" : "right_panel.git.diagnose_ci")}
                  </Text>
                </Button>
              </If>
            </View>
          </If>
        </View>
      </If>

      <If when={createPrOpen()}>
        <Dialog
          open
          testID="git-pr-create-dialog"
          animation={reduceMotion() ? "none" : "fade"}
          accessibilityLabel={t("right_panel.git.create_pr_title")}
          backdropClass="bg-black/50"
          backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
          onOpenChange={({ open }) => { if (!open) createPrOpen.set(false); }}
          class="m-auto w-[520px] max-w-[94%] gap-4 rounded-xl border border-border bg-popover/95 p-5 shadow-xl"
          style={FLOATING_GLASS_STYLE}
        >
          <View class="flex-row items-center justify-between gap-2">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-base font-semibold text-foreground">{t("right_panel.git.create_pr_title")}</Text>
              <Text class="font-mono text-xs text-muted-foreground">
                {t("right_panel.git.create_pr_head_base", {
                  head: prHeadBranch() || currentBranchName(),
                  base: prBaseBranch(),
                })}
              </Text>
            </View>
            <Button
              testID="git-pr-create-redraft"
              disabled={prDraftLoading() || busy()}
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void loadPrDraft()}
            >
              <Icon name="sparkles" size={12} color={token("primary")} />
              <Text class="text-xs text-foreground">{t("right_panel.git.create_pr_regenerate")}</Text>
            </Button>
          </View>
          <View class="gap-3">
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("right_panel.git.create_pr_field_base")}</Text>
              <Select
                items={prBaseOptions().map((b) => ({ value: b, title: b }))}
                value={prBaseBranch()}
                onChange={({ value }) => { if (value !== null) prBaseBranch.set(value); }}
                accessibilityLabel={t("right_panel.git.create_pr_field_base")}
                placement="bottom"
                align="start"
                popupClass="w-72 rounded-xl border border-border bg-popover p-1 shadow-xl"
                itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
                renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="font-mono text-xs text-foreground">{item.title}</Text>}
                trigger={
                  <View role="button" testID="git-pr-create-base" class="h-9 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-3 hover:bg-accent">
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">{prBaseBranch()}</Text>
                    <Icon name="chevron-down" size={12} />
                  </View>
                }
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("right_panel.git.create_pr_field_title")}</Text>
              <Input
                testID="git-pr-create-title"
                value={prTitle()}
                placeholder={t("right_panel.git.create_pr_field_title_placeholder")}
                onChange={({ value }) => prTitle.set(value)}
                class="h-9 rounded-(--radius) border border-border bg-background px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground"
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("right_panel.git.create_pr_field_body")}</Text>
              <Input
                testID="git-pr-create-body"
                multiline
                value={prBody()}
                placeholder={t("right_panel.git.create_pr_field_body_placeholder")}
                onChange={({ value }) => prBody.set(value)}
                class="min-h-28 max-h-52 rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground"
              />
            </View>
            <View class="gap-2">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs text-foreground">{t("right_panel.git.create_pr_draft_option")}</Text>
                <Switch
                  testID="git-pr-create-draft"
                  accessibilityLabel={t("right_panel.git.create_pr_draft_option")}
                  checked={prDraftMode()}
                  onChange={({ checked }) => prDraftMode.set(checked)}
                  {...switchClasses("md")}
                />
              </View>
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs text-foreground">{t("right_panel.git.create_pr_push_option")}</Text>
                <Switch
                  testID="git-pr-create-autopush"
                  accessibilityLabel={t("right_panel.git.create_pr_push_option")}
                  checked={prAutoPush()}
                  onChange={({ checked }) => prAutoPush.set(checked)}
                  {...switchClasses("md")}
                />
              </View>
            </View>
            <If when={store.gitActionError().length > 0}>
              <Text class="text-xs text-destructive">{store.gitActionError()}</Text>
            </If>
          </View>
          <View class="flex-row items-center justify-end gap-2 border-t border-border pt-3">
            <Button
              testID="git-pr-create-cancel"
              class="rounded-(--radius) border border-border px-3.5 py-1.5 hover:bg-accent"
              onPress={() => createPrOpen.set(false)}
            >
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="git-pr-create-submit"
              disabled={!prTitle().trim() || busy() || prDraftLoading()}
              class="rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90 disabled:opacity-40"
              onPress={() => void submitCreatePr()}
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {t(busy() ? "right_panel.git.create_pr_creating" : "right_panel.git.create_pr_submit")}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={discardPending() !== null}>
        <ConfirmDialog
          testID="git-discard-dialog"
          title={t(discardPending()!.untracked ? "right_panel.git.discard_untracked_title" : "right_panel.git.discard_title")}
          description={t(
            discardPending()!.untracked
              ? "right_panel.git.discard_untracked_description"
              : "right_panel.git.discard_description",
            { path: discardPending()!.path },
          )}
          cancelLabel={t("common.cancel")}
          confirmLabel={t(discardPending()!.untracked ? "right_panel.git.discard_untracked_confirm" : "right_panel.git.discard_confirm")}
          onCancel={() => discardPending.set(null)}
          onConfirm={() => {
            const target = discardPending();
            discardPending.set(null);
            if (target) {
              updateReviewNotes((all) =>
                all.filter((note) => !(note.path === target.path && !note.staged)),
              );
              void store.gitDiscard([target.path]);
            }
          }}
        />
      </If>

      <If when={worktreeConfirm() !== null}>
        <ConfirmDialog
          testID="worktree-confirm-dialog"
          title={t(
            worktreeConfirm()!.kind === "merge"
              ? "right_panel.worktree.merge_confirm_title"
              : "right_panel.worktree.discard_confirm_title",
            { branch: worktreeConfirm()!.branch, target: worktreeConfirm()!.baseBranch },
          )}
          description={t(
            worktreeConfirm()!.kind === "merge"
              ? "right_panel.worktree.merge_confirm_desc"
              : "right_panel.worktree.discard_confirm_desc",
            { branch: worktreeConfirm()!.branch, target: worktreeConfirm()!.baseBranch },
          )}
          cancelLabel={t("common.cancel")}
          confirmLabel={t(
            worktreeConfirm()!.kind === "merge"
              ? "right_panel.worktree.merge"
              : "right_panel.worktree.discard",
          )}
          onCancel={() => worktreeConfirm.set(null)}
          onConfirm={() => {
            const action = worktreeConfirm();
            worktreeConfirm.set(null);
            if (!action) return;
            if (action.kind === "merge") {
              void store.mergeWorktree(action.id);
            } else {
              void store.discardWorktree(action.id);
            }
          }}
        />
      </If>
    </View>
  );
}

function FileContent(props: UiContext & { request: Extract<RightPanelRequest, { kind: "file" }> }) {
  const content = signal("");
  const error = signal("");
  const truncated = signal(false);
  let editor: EditorRef | undefined;
  effect(() => {
    props.request.key;
    let cancelled = false;
    void props.store.readFile(
      props.request.path,
      props.request.cwd,
      props.request.remoteDeviceId ?? props.store.remoteDeviceId(),
    ).then((result) => {
      if (cancelled) return;
      content.set(result.content);
      truncated.set(result.truncated);
      error.set("");
      if (props.request.line) setTimeout(() => editor?.scrollToLine(props.request.line!), 50);
    }, (cause) => {
      if (cancelled) return;
      content.set("");
      error.set(cause instanceof Error ? cause.message : String(cause));
    });
    return () => { cancelled = true; };
  });
  return (
    <View class="min-h-0 flex-1">
      <View class="h-9 shrink-0 flex-row items-center gap-2 border-b border-border px-3">
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">{props.request.path}</Text>
        <If when={truncated()}><Text class="text-xs text-warning">{t("right_panel.first_2mb")}</Text></If>
      </View>
      <If when={error()}>
        <View class="flex-1 items-center justify-center p-6"><Text style={{ userSelect: "text" }} class="text-center text-sm text-destructive">{error()}</Text></View>
      </If>
      <If when={!error()}>
        <Editor
          ref={(node) => { editor = node; }}
          value={content()}
          language={props.request.path}
          readOnly
          softWrap={false}
          lineNumbers
          class="min-h-0 flex-1"
        />
      </If>
    </View>
  );
}

function TaskContent(props: UiContext & { request: Extract<RightPanelRequest, { kind: "task" }> }) {
  const task = () => props.request.task;
  const output = linkedSignal(() => task().output_tail);
  const cardsHeight = signal(0);
  const commandMaxHeight = () => cardsHeight() > 0
    ? Math.max(40, Math.floor((cardsHeight() - 8) / 2) - 26)
    : 160;
  effect(() => {
    const spillPath = task().spill_path;
    if (!spillPath) return;
    let cancelled = false;
    void props.store.readFile(spillPath, props.store.cwd()).then((result) => {
      if (!cancelled) output.set(result.content);
    }, () => {
      if (!cancelled) output.set(task().output_tail);
    });
    return () => { cancelled = true; };
  });
  return (
    <View class="min-h-0 flex-1 gap-2 p-3">
      <View class="flex-row items-center gap-2 px-1">
        <Text class="text-xs text-muted-foreground">
          {taskStatusLabel(task().status)} · {formatDuration((task().ended_at_ms ?? Date.now()) - task().started_at_ms)}
          {task().exit_code != null ? t("right_panel.exit_code", { code: task().exit_code ?? 0 }) : ""}
        </Text>
      </View>
      <View class="min-h-0 flex-1 gap-2" onLayout={({ bounds }) => cardsHeight.set(bounds.size.height)}>
        <CodeCard
          {...props}
          id={`task-${task().id}-command`}
          title={t("tools.command")}
          code={() => task().command}
          language="bash"
          maxHeight={commandMaxHeight()}
        />
        <CodeCard
          {...props}
          id={`task-${task().id}-output`}
          title={t("tools.output")}
          code={() => output()}
          language="text"
          fill
        />
      </View>
    </View>
  );
}

function subagentRows(
  agentId: string,
  history: SubagentView | undefined,
  task: JobSummary | undefined,
  fallbackDuration: number | undefined,
  turnCache: Map<string, TurnState>,
  turnFoldMode: "compact" | "timeline",
): ConversationRow[] {
  if (!history) return [];
  const items: ChatItem[] = [];
  const turns: TurnState[] = [];
  let turnIndex = -1;
  let currentTurnId: string | undefined;
  let firstUser = true;
  const startTurn = () => {
    turnIndex += 1;
    currentTurnId = `subagent-${agentId}-turn-${turnIndex}`;
    turns.push({
      id: currentTurnId,
      status: "done",
      startedAt: task?.started_at_ms ?? 0,
      changes: [],
      hooks: [],
    });
    return currentTurnId;
  };
  const turnForItem = () => currentTurnId ?? startTurn();
  history.items.forEach((item) => {
    if (item.kind === "user") {
      items.push({
        ...item,
        sentAtMs: item.sentAtMs > 0
          ? item.sentAtMs
          : firstUser
            ? (task?.started_at_ms ?? 0)
            : 0,
      });
      firstUser = false;
      currentTurnId = undefined;
      return;
    }
    const turnId = turnForItem();
    if (item.kind === "markdown" || item.kind === "reasoning") {
      items.push({ ...item, turnId });
    } else if (item.kind === "tool") {
      items.push({ ...item, turnId });
    } else {
      items.push(item);
    }
  });
  if (turns.length > 0) {
    const last = turns[turns.length - 1];
    last.status = history.running ? "running" : "done";
    const duration = task
      ? Math.max(0, (task.ended_at_ms ?? Date.now()) - task.started_at_ms)
      : fallbackDuration;
    last.durationMs = duration;
  }
  // The panel builds its turns itself, so keep one object per unchanged turn
  // instead of making the rows new every time.
  for (let index = 0; index < turns.length; index += 1) {
    const turn = turns[index];
    const cached = turnCache.get(turn.id);
    if (
      cached
      && cached.status === turn.status
      && cached.startedAt === turn.startedAt
      && cached.durationMs === turn.durationMs
    ) {
      turns[index] = cached;
    } else {
      turnCache.set(turn.id, turn);
    }
  }
  return buildConversationRows(items, turns, { turnFoldMode })
    .filter((row) => row.type !== "actions" && row.type !== "changes");
}

function SubagentContent(props: UiContext & { request: Extract<RightPanelRequest, { kind: "subagent" }> }) {
  const key = () => `${props.request.sessionId}:${props.request.agentId}`;
  const history = () => props.store.subagents()[key()];
  const task = () => (props.store.jobs()[props.request.sessionId] ?? [])
    .find((entry) => entry.kind === "subagent" && entry.agent_id === props.request.agentId);
  const parentTurnDuration = () => {
    const items = props.store.items()[props.request.sessionId] ?? [];
    const item = items.find((entry) => entry.kind === "tool" && entry.agents?.some((agent) => agent.agent_id === props.request.agentId));
    if (!item || item.kind !== "tool" || !item.turnId) return undefined;
    const turn = (props.store.turns()[props.request.sessionId] ?? []).find((entry) => entry.id === item.turnId);
    return turn ? turnDurationMs(turn) : undefined;
  };
  const sessionKey = () => `${props.request.sessionId}:${props.request.agentId}`;
  let cachedTurns = new Map<string, TurnState>();
  let cachedTurnsKey = "";
  const rows = computed(
    () => {
      const key = sessionKey();
      if (key !== cachedTurnsKey) {
        cachedTurns = new Map();
        cachedTurnsKey = key;
      }
      return subagentRows(
        props.request.agentId,
        history(),
        task(),
        parentTurnDuration(),
        cachedTurns,
        props.themeStore.turnFoldMode(),
      );
    },
    { equals: conversationRowsEqual },
  );
  const messageProps: MessageProps = {
    ...props,
    textFor: (item) => item.text,
    onImage: () => {},
  };
  const latestVisible = linkedSignal(() => {
    void sessionKey();
    return false;
  });
  let list: ListRef | undefined;
  let followedKey = "";
  effect(() => {
    const key = sessionKey();
    if (key === followedKey) return;
    followedKey = key;
    const timer = setTimeout(() => list?.scrollToEnd({ animated: false }), 40);
    return () => clearTimeout(timer);
  });
  return (
    <View class="relative min-h-0 min-w-0 flex-1">
      <View class="gap-1 border-b border-border px-3 py-2">
        <View class="flex-row items-center gap-2">
          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
            {history()?.title ?? t("right_panel.loading_subagent")}
          </Text>
          <If when={history()?.running}>
            <View class="h-1.5 w-1.5 rounded-full bg-success" />
            <Text class="text-xs text-muted-foreground">{t("right_panel.running")}</Text>
          </If>
        </View>
        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">{history()?.subtitle ?? props.request.agentId}</Text>
      </View>
      <List
        ref={(node) => { list = node; }}
        testID="subagent-message-list"
        each={rows()}
        keyExtractor={(row) => row.id}
        estimatedItemSize={28}
        class="min-h-0 min-w-0 w-full flex-1"
        contentClass="gap-4"
        alignment="bottom"
        maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 24 }}
        header={<View class="h-4" />}
        empty={<Text class="py-8 text-center text-sm text-muted-foreground">{t("right_panel.no_conversation")}</Text>}
        scrollbar
        onScroll={(event) => {
          const distance = event.contentSize.height - event.offset.y - event.size.height;
          latestVisible.set(distance > 24);
        }}
      >
        {(row) => <MessageRow {...messageProps} row={row} active={false} navEligible={false} />}
      </List>
      <If when={latestVisible()}>
        <View class="absolute inset-x-0 bottom-3 items-center" style={{ pointerEvents: "box-none" }}>
          <Button
            testID="subagent-latest"
            class="h-[38px] flex-row items-center gap-2 rounded-full border border-border bg-popover/85 px-4 shadow-lg hover:bg-accent"
            style={FLOATING_INTERACTIVE_GLASS_STYLE}
            onPress={() => {
              latestVisible.set(false);
              list?.scrollToEnd({ animated: true });
            }}
          >
            <Icon name="arrow-down" size={15} color={token("muted-foreground")} />
            <Text class="text-sm font-medium text-foreground">{t("messages.latest")}</Text>
          </Button>
        </View>
      </If>
    </View>
  );
}

function CompactContent(props: { text: string }) {
  return (
    <Scroll class="min-h-0 flex-1" contentClass="p-4">
      <TextView markdown={props.text} selectable classes={{ root: "text-sm leading-6 text-foreground" }} />
    </Scroll>
  );
}

function ContextContent(props: UiContext) {
  const { store } = props;
  effect(() => {
    store.cwd();
    store.config();
    queueMicrotask(() => {
      void store.refreshWorkspaceContext();
    });
  });
  const info = () => store.workspaceContext();
  return (
    <View testID="right-context-panel" class="min-h-0 flex-1">
      <View class="h-9 shrink-0 flex-row items-center gap-2 border-b border-border px-3">
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-muted-foreground">
          {t("right_panel.context.header")}
        </Text>
        <If when={info()}>
          {(ctx) => (
            <Text
              class={
                ctx().trusted
                  ? "rounded-full bg-success/15 px-2 py-0.5 text-[10px] font-medium text-success"
                  : "rounded-full bg-warning/15 px-2 py-0.5 text-[10px] font-medium text-warning"
              }
            >
              {t(ctx().trusted ? "right_panel.context.trusted" : "right_panel.context.untrusted")}
            </Text>
          )}
        </If>
        <Button
          testID="context-refresh"
          accessibilityLabel={t("right_panel.context.refresh")}
          class="h-7 w-7 items-center justify-center rounded hover:bg-accent"
          onPress={() => void store.refreshWorkspaceContext()}
        >
          <Icon name="refresh-cw" size={13} color={token("muted-foreground")} />
        </Button>
      </View>
      <Scroll class="flex-1" contentClass="gap-4 p-3">
        <If when={store.workspaceContextError().length > 0}>
          <Text class="rounded-(--radius) bg-destructive/10 px-3 py-2 text-xs text-destructive">
            {store.workspaceContextError()}
          </Text>
        </If>
        <If when={info()}>
          {(ctx) => (
            <View class="gap-4">
              <View class="gap-1.5 rounded-xl border border-border p-3">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-foreground">{t("right_panel.context.agents_md")}</Text>
                  <Text class="font-mono text-[11px] text-muted-foreground">{ctx().agents_md.length}</Text>
                </View>
                <If when={ctx().agents_md.length === 0}>
                  <Text class="text-xs text-muted-foreground">{t("right_panel.context.agents_md_empty")}</Text>
                </If>
                <Each of={ctx().agents_md} key={(entry) => entry.path}>
                  {(entry) => (
                    <Button
                      testID={`context-agents-md-${entry().label}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onPress={() => store.openFile(entry().path)}
                    >
                      <Icon name="book-open" size={12} color={token("muted-foreground")} />
                      <View class="min-w-0 flex-1">
                        <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">{entry().label}</Text>
                        <Text style={{ numberOfLines: 1 }} class="font-mono text-[10px] text-muted-foreground">{entry().path}</Text>
                      </View>
                    </Button>
                  )}
                </Each>
              </View>

              <View class="gap-1.5 rounded-xl border border-border p-3">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-foreground">{t("right_panel.context.memory")}</Text>
                  <Text class="font-mono text-[11px] text-muted-foreground">
                    {ctx().memory.lines} / {ctx().memory.max_lines}
                  </Text>
                </View>
                <If when={!ctx().memory.exists}>
                  <Text class="text-xs text-muted-foreground">{t("right_panel.context.memory_empty")}</Text>
                </If>
                <If when={ctx().memory.exists}>
                  <Button
                    testID="context-open-memory"
                    class="rounded-(--radius) bg-muted/40 p-2 hover:bg-accent"
                    onPress={() => store.openFile(ctx().memory.path)}
                  >
                    <Text style={{ numberOfLines: 6 }} class="font-mono text-[11px] leading-4 text-muted-foreground">
                      {ctx().memory.preview || ctx().memory.path}
                    </Text>
                  </Button>
                </If>
              </View>

              <View class="gap-2 rounded-xl border border-border p-3">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-foreground">{t("right_panel.context.mcp_servers")}</Text>
                  <Button
                    testID="context-manage-mcp"
                    class="rounded px-2 py-0.5 hover:bg-accent"
                    onPress={() => store.openSettingsTarget("mcp")}
                  >
                    <Text class="text-[11px] text-primary">{t("right_panel.context.manage")}</Text>
                  </Button>
                </View>
                <If when={ctx().mcp_servers.length === 0}>
                  <Text class="text-xs text-muted-foreground">{t("right_panel.context.mcp_empty")}</Text>
                </If>
                <Each of={ctx().mcp_servers} key={(server) => `${server.scope}:${server.name}`}>
                  {(server) => (
                    <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/30 px-2.5 py-1.5">
                      <Icon name="plug" size={12} color={server().disabled || server().error ? token("muted-foreground") : token("primary")} />
                      <View class="min-w-0 flex-1">
                        <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-foreground">{server().name}</Text>
                        <Text style={{ numberOfLines: 1 }} class="font-mono text-[10px] text-muted-foreground">
                          {server().transport} · {t(server().scope === "user" ? "settings.mcp.scope.user" : "settings.mcp.scope.project")}
                        </Text>
                      </View>
                      <Text
                        class={
                          server().error
                            ? "text-[10px] text-destructive"
                            : server().disabled
                              ? "text-[10px] text-muted-foreground"
                              : !server().trusted
                                ? "text-[10px] text-warning"
                                : "text-[10px] text-success"
                        }
                      >
                        {server().error
                          ? t("right_panel.context.status_invalid")
                          : server().disabled
                            ? t("right_panel.context.status_disabled")
                            : !server().trusted
                              ? t("right_panel.context.untrusted")
                              : t("right_panel.context.status_enabled")}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>

              <View class="gap-1.5 rounded-xl border border-border p-3">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-foreground">{t("right_panel.context.hooks")}</Text>
                  <Button
                    testID="context-manage-hooks"
                    class="rounded px-2 py-0.5 hover:bg-accent"
                    onPress={() => store.openSettingsTarget("hooks")}
                  >
                    <Text class="text-[11px] text-primary">{t("right_panel.context.manage")}</Text>
                  </Button>
                </View>
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs text-muted-foreground">
                    {t(ctx().hooks.enabled ? "right_panel.context.hooks_on" : "right_panel.context.hooks_off")}
                  </Text>
                  <Text class="font-mono text-[11px] text-muted-foreground">
                    {t("settings.hooks.configured.total", { count: String(ctx().hooks.total) })}
                  </Text>
                </View>
              </View>
            </View>
          )}
        </If>
      </Scroll>
    </View>
  );
}

function ActiveContent(props: UiContext & { request: RightPanelRequest }) {
  return (
    <View class="min-h-0 flex-1">
      <If when={props.request.kind === "changes"}><ChangesContent {...props} /></If>
      <If when={props.request.kind === "context"}><ContextContent {...props} /></If>
      <If when={props.request.kind === "files"}>
        <WorkspaceFilesPanel
          {...props}
          cwd={(props.request as Extract<RightPanelRequest, { kind: "files" }>).cwd}
          remoteDeviceId={(props.request as Extract<RightPanelRequest, { kind: "files" }>).remoteDeviceId}
        />
      </If>
      <If when={props.request.kind === "file"}>
        <FileContent {...props} request={props.request as Extract<RightPanelRequest, { kind: "file" }>} />
      </If>
      <If when={props.request.kind === "task"}>
        <TaskContent {...props} request={props.request as Extract<RightPanelRequest, { kind: "task" }>} />
      </If>
      <If when={props.request.kind === "subagent"}>
        <SubagentContent {...props} request={props.request as Extract<RightPanelRequest, { kind: "subagent" }>} />
      </If>
      <If when={props.request.kind === "compact"}>
        <CompactContent text={(props.request as Extract<RightPanelRequest, { kind: "compact" }>).text} />
      </If>
      <If when={props.request.kind === "bot"}>
        <BotInspectorContent {...props} botId={(props.request as Extract<RightPanelRequest, { kind: "bot" }>).botId} />
      </If>
      <If when={props.request.kind === "team"}>
        <TeamChannelPanel {...props} channelId={(props.request as Extract<RightPanelRequest, { kind: "team" }>).channelId} />
      </If>
      <If when={props.request.kind === "routines"}>
        <RoutinesPanel {...props} cwd={(props.request as Extract<RightPanelRequest, { kind: "routines" }>).cwd} projectOnly />
      </If>
      <If when={props.request.kind === "extension"}>
        <ExtensionTabContent {...props} tabId={(props.request as Extract<RightPanelRequest, { kind: "extension" }>).tabId} />
      </If>
    </View>
  );
}

function ExtensionTabContent(props: UiContext & { tabId: string }) {
  const tab = () => props.uiExtensions?.findRightPanelTab(props.tabId) ?? null;
  return (
    <View testID={`extension-right-tab-${props.tabId}`} class="min-h-0 flex-1">
      <If when={tab()}>
        {(entry) => (
          <ExtensionBoundary
            extensionId={entry().extensionId}
            slot={`right-panel:${entry().id}`}
            render={() =>
              entry().render({
                api: props.uiExtensions!.apiFor(entry().extensionId),
                extensionId: entry().extensionId,
              })
            }
          />
        )}
      </If>
      <If when={!tab()}>
        <View class="flex-1 items-center justify-center p-6">
          <Text class="text-xs text-muted-foreground">{t("ui_extensions.tab_unavailable")}</Text>
        </View>
      </If>
    </View>
  );
}

export function RightPanel(props: UiContext & {
  onClose: () => void;
  maximized: boolean;
  onToggleMaximize: () => void;
  sidebarVisible?: boolean;
  onToggleSidebar?: () => void;
}) {
  const projectTabs = signal<RightPanelRequest[]>([{ kind: "changes", key: "changes" }]);
  const projectActiveKey = signal("changes");
  const botAuxTabs = signal<RightPanelRequest[]>([]);
  const addOpen = signal(false);
  const tabListOpen = signal(false);
  const tabQuery = signal("");

  const isBotMode = () => props.store.workMode() === "bot";
  const activeChannel = () => props.store.activeTeamChannel();
  const activeChannelMembers = () => {
    const ch = activeChannel();
    if (!ch) return [];
    return ch.member_bot_ids.map((id) => props.store.botById(id) ?? { bot_id: id, name: id });
  };

  const primaryBotTab = (): RightPanelRequest | null => {
    const ch = activeChannel();
    if (ch) return { kind: "team", key: `team:${ch.channel_id}`, channelId: ch.channel_id };
    const bot = props.store.activeBot();
    if (bot) return { kind: "bot", key: `bot:${bot.bot_id}`, botId: bot.bot_id };
    return null;
  };

  const primaryBotId = computed(() => {
    if (!isBotMode()) return "";
    const primary = primaryBotTab();
    return primary ? tabId(primary) : "";
  });

  const botActiveKey = linkedSignal(() => primaryBotId());

  const tabs = (): RightPanelRequest[] => {
    if (!isBotMode()) return projectTabs();
    const primary = primaryBotTab();
    const primaryId = primary ? tabId(primary) : "";
    const aux = botAuxTabs().filter((tab) => tabId(tab) !== primaryId);
    return primary ? [primary, ...aux] : aux;
  };

  const activeKey = () => (isBotMode() ? botActiveKey() : projectActiveKey());
  const setActiveKey = (id: string) => {
    if (isBotMode()) botActiveKey.set(id);
    else projectActiveKey.set(id);
  };

  // Apply explicit right-panel open requests into the appropriate mode's tab strip.
  let lastRequestKey = "";
  effect(() => {
    const incoming = props.store.rightPanelRequest();
    if (!incoming || incoming.key === lastRequestKey) return;
    lastRequestKey = incoming.key;
    queueMicrotask(() => {
      const id = tabId(incoming);
      if (incoming.kind === "team" || incoming.kind === "bot") {
        const primary = primaryBotTab();
        const primaryId = primary ? tabId(primary) : "";
        if (id !== primaryId) {
          const existing = botAuxTabs().find((tab) => tabId(tab) === id);
          if (!existing) botAuxTabs.update((current) => [...current, incoming]);
          else if (existing.key !== incoming.key) {
            botAuxTabs.update((current) => current.map((tab) => (tabId(tab) === id ? incoming : tab)));
          }
        }
        botActiveKey.set(id);
        return;
      }
      if (incoming.kind === "changes" || incoming.kind === "context" || incoming.kind === "routines" || !isBotMode()) {
        const existing = projectTabs().find((tab) => tabId(tab) === id);
        if (!existing) projectTabs.update((current) => [...current, incoming]);
        else if (existing.key !== incoming.key) {
          projectTabs.update((current) => current.map((tab) => (tabId(tab) === id ? incoming : tab)));
        }
        projectActiveKey.set(id);
        return;
      }
      // File / subagent / task / compact opened from inside Bot mode.
      const existing = botAuxTabs().find((tab) => tabId(tab) === id);
      if (!existing) botAuxTabs.update((current) => [...current, incoming]);
      else if (existing.key !== incoming.key) {
        botAuxTabs.update((current) => current.map((tab) => (tabId(tab) === id ? incoming : tab)));
      }
      botActiveKey.set(id);
    });
  });

  const active = () => {
    const list = tabs();
    return list.find((tab) => tabId(tab) === activeKey()) ?? list[0];
  };

  const closeTab = (id: string) => {
    props.store.rightPanelRequest.set(null);
    if (isBotMode()) {
      const primary = primaryBotTab();
      const primaryId = primary ? tabId(primary) : "";
      if (id === primaryId) {
        botAuxTabs.set([]);
        tabListOpen.set(false);
        props.onClose();
        return;
      }
      const remaining = botAuxTabs().filter((tab) => tabId(tab) !== id);
      botAuxTabs.set(remaining);
      if (botActiveKey() === id) {
        botActiveKey.set(remaining.length ? tabId(remaining[remaining.length - 1]) : primaryId);
      }
      if (!primary && remaining.length === 0) {
        tabListOpen.set(false);
        props.onClose();
      }
      return;
    }
    const remaining = projectTabs().filter((tab) => tabId(tab) !== id);
    projectTabs.set(remaining);
    if (projectActiveKey() === id) {
      projectActiveKey.set(remaining.length ? tabId(remaining[remaining.length - 1]) : "");
    }
    if (remaining.length === 0) {
      projectTabs.set([{ kind: "changes", key: "changes" }]);
      projectActiveKey.set("changes");
      tabListOpen.set(false);
      props.onClose();
    }
  };

  const resolveTabTitle = (request: RightPanelRequest) =>
    tabTitle(
      request,
      (botId) => props.store.botById(botId)?.name,
      (channelId) => props.store.teamChannels().find((c) => c.channel_id === channelId)?.name,
      (extTabId) => {
        const entry = props.uiExtensions?.findRightPanelTab(extTabId);
        return entry ? resolveLocalizedLabel(entry.title, appLocale()) : undefined;
      },
    );
  const resolveTabIcon = (request: RightPanelRequest): IconName =>
    tabIcon(request, (extTabId) => {
      const entry = props.uiExtensions?.findRightPanelTab(extTabId);
      return (entry?.icon as IconName | undefined) ?? "package";
    });
  const extensionTabs = () => props.uiExtensions?.rightPanelTabs() ?? [];
  const filteredTabs = () => {
    const query = tabQuery().trim().toLowerCase();
    return query ? tabs().filter((tab) => resolveTabTitle(tab).toLowerCase().includes(query)) : tabs();
  };
  const showAddMenu = () => !isBotMode() || activeChannelMembers().length > 0 || extensionTabs().length > 0;
  return (
    <View testID="right-panel" class="w-full flex-1 bg-background">
      <View
        class="shrink-0 flex-row items-center border-b border-border"
        style={{
          height: titleBar().height || TITLE_BAR_HEIGHT,
          paddingLeft: props.maximized && props.sidebarVisible === false ? titleBar().left + 6 : 0,
          paddingRight: platform.os === "windows" ? WINDOW_CONTROLS_WIDTH + 2 : titleBar().right,
          borderBottomWidth: 0.5,
        }}
        desktop={{ windowDrag: true }}
      >
        <If when={props.maximized && props.sidebarVisible === false && Boolean(props.onToggleSidebar)}>
          <Button
            testID="right-panel-expand-sidebar"
            accessibilityLabel={t("title_bar.expand_sidebar")}
            class="mr-0.5 h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
            desktop={{ windowDrag: false }}
            onPress={() => props.onToggleSidebar?.()}
          >
            <Icon size={13} color={token("secondary-foreground")} name="panel-left" />
          </Button>
        </If>
        <Popover
          open={tabListOpen()}
          onOpenChange={({ open }) => {
            tabListOpen.set(open);
            if (!open) tabQuery.set("");
          }}
          placement="bottom"
          align="start"
          offset={4}
          margin={8}
          {...popupGlassProps("popover")}
          popupClass={`w-60 overflow-hidden rounded-xl border border-border bg-popover/85 shadow-xl ${POPUP_MOTION_CLASS}`}
          trigger={
            <View
              role="button"
              testID="right-tab-list-toggle"
              accessibilityLabel={t("right_panel.tab_list")}
              class="ml-1 h-7 w-7 shrink-0 items-center justify-center rounded hover:bg-accent"
              desktop={{ windowDrag: false }}
            >
              <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
            </View>
          }
        >
          <View class="w-full">
            <View class="h-10 flex-row items-center gap-2 border-b border-border px-3">
              <Icon name="search" size={14} color={token("muted-foreground")} />
              <Input
                testID="right-tab-search"
                autoFocus
                value={tabQuery()}
                onChange={({ value }) => tabQuery.set(value)}
                placeholder={t("right_panel.search_tabs")}
                class="min-w-0 flex-1 text-sm text-foreground placeholder:text-muted-foreground"
              />
            </View>
            <Scroll class="max-h-72" fadingEdgeLength={{ start: 6, end: 14 }}>
              <View class="py-1">
                <Text class="px-3 pb-1 pt-2 text-xs font-medium text-muted-foreground">{t("right_panel.open_tabs")}</Text>
                <View class="gap-0.5 px-1.5">
                  <Each of={filteredTabs()} key={(tab) => tabId(tab)}>
                    {(tab) => {
                      const id = () => tabId(tab());
                      return (
                        <View class="flex-row items-center gap-2 rounded-(--radius) px-2 hover:bg-accent">
                          <Button
                            testID={`right-tab-list-${id()}`}
                            class="min-w-0 flex-1 flex-row items-center gap-2 rounded-(--radius) px-1 py-1"
                            onPress={() => {
                              setActiveKey(id());
                              tabListOpen.set(false);
                            }}
                          >
                            <Icon name={resolveTabIcon(tab())} size={14} color={token("muted-foreground")} />
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm text-foreground">{resolveTabTitle(tab())}</Text>
                          </Button>
                          <Button
                            testID={`right-tab-list-close-${id()}`}
                            accessibilityLabel={t("right_panel.close_tab", { name: resolveTabTitle(tab()) })}
                            class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-foreground/10"
                            onPress={() => closeTab(id())}
                          >
                            <Icon name="x" size={12} color={token("muted-foreground")} />
                          </Button>
                        </View>
                      );
                    }}
                  </Each>
                </View>
                <If when={filteredTabs().length === 0}>
                  <Text class="px-3 py-2 text-sm text-muted-foreground">{t("right_panel.no_matching_tabs")}</Text>
                </If>
              </View>
            </Scroll>
          </View>
        </Popover>
        <Scroll horizontal scrollbar={false} fadingEdgeLength={16} class="min-w-0 flex-1" contentClass="h-9 items-center gap-1 px-1" desktop={{ windowDrag: true }}>
          <Tabs class="h-9 flex-row items-center gap-1">
            <Each of={tabs()} key={(tab) => tabId(tab)}>
              {(tab) => {
                const id = () => tabId(tab());
                return (
                  <View
                    onAuxClick={(event) => {
                      if (event.button === "middle") closeTab(id());
                    }}
                  >
                    <Tab
                      testID={`right-tab-${id()}`}
                      selected={activeKey() === id()}
                      class={`h-6 flex-row items-center gap-1 rounded-(--radius) pl-2 pr-1 ${activeKey() === id() ? "bg-accent" : "hover:bg-accent/60"}`}
                      onPress={() => setActiveKey(id())}
                    >
                      <Icon
                        name={resolveTabIcon(tab())}
                        size={14}
                        color={activeKey() === id() ? token("foreground") : token("muted-foreground")}
                      />
                      <Text class={activeKey() === id() ? "max-w-32 text-xs text-foreground" : "max-w-32 text-xs text-muted-foreground"} style={{ numberOfLines: 1 }}>
                        {resolveTabTitle(tab())}
                      </Text>
                      <Button
                        testID={`right-tab-close-${id()}`}
                        accessibilityLabel={t("right_panel.close_tab", { name: resolveTabTitle(tab()) })}
                        class="h-4 w-4 items-center justify-center rounded hover:bg-foreground/10"
                        onPress={() => closeTab(id())}
                      >
                        <Icon name="x" size={10} color={token("muted-foreground")} />
                      </Button>
                    </Tab>
                  </View>
                );
              }}
            </Each>
          </Tabs>
        </Scroll>
        <View class="shrink-0 flex-row items-center gap-0.5">
          <If when={showAddMenu()}>
            <Menu
              open={addOpen()}
              onOpenChange={({ open }) => addOpen.set(open)}
              placement="bottom"
              align="end"
              {...popupGlassProps("menu")}
              popupClass={`w-48 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
              trigger={
                <View
                  role="button"
                  testID="right-tab-add"
                  accessibilityLabel={t("right_panel.add_tab")}
                  class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
                  desktop={{ windowDrag: false }}
                >
                  <Icon name="plus" size={13} color={token("secondary-foreground")} />
                </View>
              }
            >
              <If when={!isBotMode()}>
                <MenuItem
                  testID="right-tab-add-changes"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    addOpen.set(false);
                    props.store.openChanges();
                  }}
                >
                  <Icon name="git-branch" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("right_panel.tab.changes")}</Text>
                </MenuItem>
                <MenuItem
                  testID="right-tab-add-files"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    addOpen.set(false);
                    props.store.openWorkspaceFiles();
                  }}
                >
                  <Icon name="folder" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("right_panel.tab.files")}</Text>
                </MenuItem>
                <MenuItem
                  testID="right-tab-add-context"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    addOpen.set(false);
                    props.store.openContext();
                  }}
                >
                  <Icon name="layers" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("right_panel.tab.context")}</Text>
                </MenuItem>
                <MenuItem
                  testID="right-tab-add-routines"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    addOpen.set(false);
                    props.store.openProjectRoutines();
                  }}
                >
                  <Icon name="clock" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("right_panel.tab.routines")}</Text>
                </MenuItem>
              </If>
              <If when={isBotMode()}>
                <Each of={activeChannelMembers()} key={(m) => m.bot_id}>
                  {(member) => (
                    <MenuItem
                      testID={`right-tab-add-bot-${member().bot_id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        addOpen.set(false);
                        props.store.openBotInspector(member().bot_id);
                      }}
                    >
                      <Icon name="bot" size={14} color={token("muted-foreground")} />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {member().name}
                      </Text>
                    </MenuItem>
                  )}
                </Each>
              </If>
              <If when={extensionTabs().length > 0}>
                <Each of={extensionTabs()} key={(tab) => tab.id}>
                  {(tab) => (
                    <MenuItem
                      testID={`right-tab-add-ext-${tab().id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        addOpen.set(false);
                        props.store.openExtensionTab(tab().id);
                      }}
                    >
                      <Icon
                        name={(tab().icon as IconName | undefined) ?? "package"}
                        size={14}
                        color={token("muted-foreground")}
                      />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {resolveLocalizedLabel(tab().title, appLocale())}
                      </Text>
                    </MenuItem>
                  )}
                </Each>
              </If>
            </Menu>
          </If>
          <Button
            testID="right-panel-maximize"
            accessibilityLabel={t(props.maximized ? "right_panel.restore" : "right_panel.fullscreen")}
            class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
            onPress={props.onToggleMaximize}
          >
            <Icon name={props.maximized ? "minimize-2" : "maximize-2"} size={13} color={token("secondary-foreground")} />
          </Button>
          <Button
            testID="right-panel-close"
            accessibilityLabel={t("right_panel.close_panel")}
            class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
            onPress={props.onClose}
          >
            <Icon name="panel-right-close" size={13} color={token("secondary-foreground")} />
          </Button>
        </View>
      </View>
      <If when={active()}>
        {(request) => <ActiveContent {...props} request={request()} />}
      </If>
    </View>
  );
}
