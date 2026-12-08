import {
  effect,
  Scroll,
  signal,
  Text,
  token,
  View,
} from "nsh";
import { Button, Input, Popover } from "nsh/base";
import { formatClock } from "../conversation";
import { t } from "../i18n";
import type {
  TeamChannel,
  TeamTask,
  TeamTaskAttachment,
  TeamTaskComment,
  TeamTaskStatus,
  WorktreeStatus,
} from "../protocol";
import { errorMessage } from "../protocol";
import type { UiContext } from "../ui-context";
import { BotAvatar } from "./bot-avatar";
import { DirectoryPicker } from "./directory-picker";
import { Icon } from "./icon";
import { Segmented } from "./segmented";
import { TaskMarkdownBody, TaskMarkdownEditor } from "./task-markdown-editor";
import {
  ALL_TASK_STATUSES,
  nextTaskStatus,
  shortTaskWorkspaceName,
  taskRefLabel,
  taskStatusClass,
  taskStatusLabelKey,
  TeamTaskDialog,
  unsatisfiedDepLabelsForTask,
} from "./team-task-dialog";

type TasksViewMode = "board" | "list";
type TasksGroupBy = "channel" | "parent";

const BOARD_COLUMNS: TeamTaskStatus[] = [
  "todo",
  "in_progress",
  "in_review",
  "blocked",
  "done",
];

function TeamTaskDetailView(props: UiContext & {
  task: () => TeamTask;
  onBack: () => void;
  onEditDialog: (task: TeamTask) => void;
}) {
  const { store } = props;
  const editingDesc = signal(false);
  const descDraft = signal("");
  const descAttachments = signal<TeamTaskAttachment[]>([]);
  const commentDraft = signal("");
  const commentAttachments = signal<TeamTaskAttachment[]>([]);
  const commentBusy = signal(false);
  const detailError = signal("");
  const editingDeps = signal(false);
  const workspacePickerOpen = signal(false);
  const handoffConflictLabel = signal<string | null>(null);
  const commentSendToSession = signal(false);
  const commentStatusMenuOpen = signal(false);
  const pendingCommentStatus = signal<TeamTaskStatus | null>(null);
  const commentSentBanner = signal<{ text: string; sessionId?: string } | null>(null);

  const channel = (): TeamChannel | null =>
    props.task().channel_id
      ? (store.teamChannels().find((ch) => ch.channel_id === props.task().channel_id) ?? null)
      : null;
  const channelTasks = (): TeamTask[] => store.teamTasks()[props.task().channel_id ?? ""] ?? [];
  const members = () => {
    const ch = channel();
    if (ch) {
      return ch.member_bot_ids.map((id) => store.botById(id) ?? { bot_id: id, name: id, avatar: null });
    }
    return store.bots();
  };
  const runningNow = () => store.isTaskRunning(props.task());
  const linkedSessionMeta = () => {
    const sid = props.task().active_session_id;
    if (!sid) return null;
    return store.sessions().find((s) => s.id === sid) ?? null;
  };
  const formatSystemComment = (raw: string): string => {
    const trimmed = raw.trim();
    const resolveSessionLabel = (sid: string): string =>
      store.sessions().find((s) => s.id === sid)?.title?.trim() || sid;

    // Handles both legacy `Claimed by session `s1` (session `s1`)` and clean `Claimed by session `s1``.
    const claimSessionMatch = /^Claimed by session `([^`]+)`(?:\s*\(session `[^`]+`\))?$/.exec(trimmed);
    if (claimSessionMatch) {
      return t("team.task.system.claimed_by_session", {
        session: resolveSessionLabel(claimSessionMatch[1]!),
      });
    }
    const claimBotMatch = /^Claimed by @([^\s`]+)\s*\(session `([^`]+)`\)$/.exec(trimmed);
    if (claimBotMatch) {
      const botId = claimBotMatch[1]!;
      const botName = store.botById(botId)?.name || `@${botId}`;
      return t("team.task.system.claimed_by_bot", {
        bot: botName,
        session: resolveSessionLabel(claimBotMatch[2]!),
      });
    }
    const mergedMatch = /^Accepted & merged branch `([^`]+)` into `([^`]+)`/.exec(trimmed);
    if (mergedMatch) {
      return t("team.task.review.merged_notice", {
        branch: mergedMatch[1]!,
        target: mergedMatch[2]!,
      });
    }
    const keepBranchMatch = /^Accepted as done\. Clean worktree removed; branch `([^`]+)` retained\.$/.exec(trimmed);
    if (keepBranchMatch) {
      return t("team.task.system.accepted_keep_branch", {
        branch: keepBranchMatch[1]!,
      });
    }
    if (trimmed.startsWith("Accepted as done. Worktree has uncommitted files")) {
      return t("team.task.review.kept_dirty_notice");
    }
    if (trimmed === "Accepted as done.") {
      return t("team.task.system.accepted_done");
    }
    const statusLabel = (slug: string): string => {
      const valid = ALL_TASK_STATUSES.includes(slug as TeamTaskStatus);
      return valid ? t(taskStatusLabelKey(slug as TeamTaskStatus)) : slug;
    };
    const statusChangeMatch = /^Status changed:\s*([a-z_]+)\s*->\s*([a-z_]+)(?:\s*—\s*(.+))?$/.exec(trimmed);
    if (statusChangeMatch) {
      const from = statusLabel(statusChangeMatch[1]!);
      const to = statusLabel(statusChangeMatch[2]!);
      const note = statusChangeMatch[3]?.trim();
      return note
        ? t("team.task.system.status_changed_note", { from, to, note })
        : t("team.task.system.status_changed", { from, to });
    }
    const statusNoteMatch = /^Status note \(([a-z_]+)\):\s*(.+)$/.exec(trimmed);
    if (statusNoteMatch) {
      return t("team.task.system.status_note", {
        status: statusLabel(statusNoteMatch[1]!),
        note: statusNoteMatch[2]!.trim(),
      });
    }
    const assigneeMatch = /^Assignee changed:\s*(.+)$/.exec(trimmed);
    if (assigneeMatch) {
      const rawTarget = assigneeMatch[1]!.trim();
      let targetLabel: string;
      if (rawTarget === "default") {
        targetLabel = channel() ? t("team.task.unassigned") : t("team.task.assignee_project_default");
      } else if (rawTarget.startsWith("@")) {
        const bid = rawTarget.slice(1);
        targetLabel = store.botById(bid)?.name || rawTarget;
      } else {
        targetLabel = rawTarget;
      }
      return t("team.task.system.assignee_changed", { target: targetLabel });
    }
    return raw;
  };

  const comments = (): TeamTaskComment[] => store.teamTaskComments()[props.task().task_id] ?? [];
  const parentTask = (): TeamTask | null => {
    const pid = props.task().parent_task_id;
    if (!pid) return null;
    return channelTasks().find((item) => item.task_id === pid) ?? null;
  };
  const subtasks = (): TeamTask[] =>
    channelTasks().filter((item) => item.parent_task_id === props.task().task_id);
  const depTasks = (): TeamTask[] => {
    const deps = props.task().depends_on ?? [];
    return deps
      .map((id) => channelTasks().find((item) => item.task_id === id))
      .filter((item): item is TeamTask => Boolean(item));
  };
  const depCandidates = (): TeamTask[] =>
    channelTasks().filter(
      (item) => item.task_id !== props.task().task_id && item.task_id !== props.task().parent_task_id,
    );
  const pendingDeps = () => unsatisfiedDepLabelsForTask(props.task(), channelTasks());
  const worktreeStatus = (): WorktreeStatus | null =>
    store.taskWorktrees()[props.task().task_id] ?? null;
  const worktreeBusy = () => store.taskWorktreeBusy() === props.task().task_id;
  const hasWorktreeMode = () =>
    props.task().execution_mode === "worktree" || Boolean(props.task().worktree_id) || worktreeStatus() !== null;
  const canWakeSession = () => Boolean(linkedSessionMeta() || channel());
  const isWorkableStatus = (st: TeamTaskStatus) =>
    st === "todo" || st === "in_progress" || st === "in_review" || st === "blocked";

  effect(() => {
    const task = props.task();
    const id = task.task_id;
    editingDesc.set(false);
    editingDeps.set(false);
    handoffConflictLabel.set(null);
    commentStatusMenuOpen.set(false);
    pendingCommentStatus.set(null);
    commentSentBanner.set(null);
    const hasTarget = Boolean(
      (task.active_session_id && store.sessions().some((s) => s.id === task.active_session_id))
      || task.channel_id,
    );
    commentSendToSession.set(
      hasTarget && (task.status === "in_progress" || task.status === "in_review" || task.status === "blocked"),
    );
    detailError.set("");
    void store.loadTeamTaskComments(id);
    void store.loadTaskWorktreeStatus(id);
  });

  const updateTask = async (patch: Partial<TeamTask>, note?: string) => {
    detailError.set("");
    try {
      await store.upsertTeamTask(
        {
          ...props.task(),
          ...patch,
          updated_at_ms: Date.now(),
        },
        note,
      );
    } catch (err) {
      detailError.set(errorMessage(err));
    }
  };

  const startDescEdit = () => {
    descDraft.set(props.task().description ?? "");
    descAttachments.set([...(props.task().attachments ?? [])]);
    editingDesc.set(true);
  };

  const saveDescEdit = async () => {
    await updateTask({
      description: descDraft().trim(),
      attachments: descAttachments(),
    });
    editingDesc.set(false);
  };

  const dispatchCurrentTask = async (forceHandoff = false) => {
    handoffConflictLabel.set(null);
    detailError.set("");
    try {
      const res = await store.dispatchTeamTask(props.task(), { forceHandoff });
      if (res.conflict) {
        handoffConflictLabel.set(res.activeLabel || t("team.task.handoff.active_unknown"));
      } else if (res.error) {
        detailError.set(res.error);
      }
    } catch (err) {
      detailError.set(errorMessage(err));
    }
  };

  const submitComment = async () => {
    const text = commentDraft().trim();
    const atts = commentAttachments();
    const hasContent = text.length > 0 || atts.length > 0;
    const current = props.task();
    const chosen = pendingCommentStatus();
    const targetStatus = chosen && chosen !== current.status ? chosen : undefined;
    const changingStatus = Boolean(targetStatus);
    if (!hasContent && !changingStatus) return;

    commentStatusMenuOpen.set(false);
    commentBusy.set(true);
    detailError.set("");
    commentSentBanner.set(null);
    try {
      if (hasContent) {
        await store.addTeamTaskComment(current.task_id, text, atts, false);
      }
      if (changingStatus && targetStatus) {
        await updateTask({ status: targetStatus });
      }
      const nextStatus = targetStatus ?? current.status;
      const shouldWake = hasContent
        && commentSendToSession()
        && canWakeSession()
        && isWorkableStatus(nextStatus);
      if (shouldWake) {
        const latestTask = store.allTeamTasks().find((item) => item.task_id === current.task_id) ?? {
          ...current,
          status: nextStatus,
        };
        const wakeRes = await store.sendCommentToTaskSession(latestTask, text, atts, {
          keepStatus: Boolean(targetStatus),
        });
        if (wakeRes.sent) {
          if (wakeRes.mode === "session" && wakeRes.sessionId) {
            const label = store.sessions().find((s) => s.id === wakeRes.sessionId)?.title?.trim() || wakeRes.sessionId;
            commentSentBanner.set({
              text: wakeRes.steered
                ? t("team.task.comment.steered_session", { session: label })
                : t("team.task.comment.sent_to_session", { session: label }),
              sessionId: wakeRes.sessionId,
            });
          } else if (wakeRes.mode === "channel") {
            commentSentBanner.set({
              text: t("team.task.comment.sent_to_channel", { channel: channel()?.name || current.channel_id }),
            });
          }
        }
      }
      commentDraft.set("");
      commentAttachments.set([]);
      pendingCommentStatus.set(null);
    } catch (err) {
      detailError.set(errorMessage(err));
    } finally {
      commentBusy.set(false);
    }
  };

  const toggleDependency = (depId: string) => {
    const current = props.task().depends_on ?? [];
    const next = current.includes(depId)
      ? current.filter((id) => id !== depId)
      : [...current, depId];
    void updateTask({ depends_on: next });
  };

  const deleteCurrentTask = async () => {
    const current = props.task();
    await store.deleteTeamTask(current.channel_id, current.task_id);
    props.onBack();
  };

  return (
    <View testID="task-detail-view" class="min-h-0 min-w-0 flex-1 bg-background">
      {/* Top Bar */}
      <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border/70 px-4 py-2.5">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <Button
            testID="task-detail-back"
            class="flex-row items-center gap-1 rounded-(--radius) px-2 py-1 hover:bg-muted"
            onPress={props.onBack}
          >
            <Icon name="arrow-left" size={14} color={token("muted-foreground")} />
            <Text class="text-xs font-medium text-muted-foreground">{t("team.tasks.back")}</Text>
          </Button>
          <Text class="font-mono text-xs font-semibold text-primary">
            {taskRefLabel(props.task())}
          </Text>
          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-semibold text-foreground">
            {props.task().title}
          </Text>
        </View>
        <View class="shrink-0 flex-row items-center gap-1.5">
          <If when={channel() !== null}>
            <Button
              testID="task-detail-open-channel"
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-muted"
              onPress={() => void store.openTeamChannel(props.task().channel_id, props.task().thread_id ?? null)}
            >
              <Icon name="users" size={12} color={token("primary")} />
              <Text class="text-xs text-foreground">{channel()!.name}</Text>
            </Button>
          </If>
          <Button
            testID="task-detail-edit-btn"
            class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-muted"
            onPress={() => props.onEditDialog(props.task())}
          >
            <Icon name="pencil" size={12} color={token("muted-foreground")} />
            <Text class="text-xs text-foreground">{t("team.task.edit")}</Text>
          </Button>
          <Button
            testID="task-detail-delete-btn"
            accessibilityLabel={t("team.task.delete")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) border border-border hover:bg-destructive/10"
            onPress={() => void deleteCurrentTask()}
          >
            <Icon name="trash" size={12} color={token("destructive")} />
          </Button>
        </View>
      </View>

      <If when={detailError() !== ""}>
        <View class="shrink-0 px-4 pt-2">
          <View class="rounded-(--radius) bg-destructive/10 px-3 py-1.5">
            <Text class="text-xs text-destructive">{detailError()}</Text>
          </View>
        </View>
      </If>

      {/* Main Split: Left Issue Body & Comments | Right Metadata Sidebar */}
      <View class="min-h-0 flex-1 flex-row">
        <Scroll class="min-h-0 min-w-0 flex-1" contentClass="gap-5 px-6 py-5">
          {/* Issue Title Header */}
          <View class="gap-2">
            <View class="flex-row flex-wrap items-center gap-2">
              <Text class="font-mono text-xs font-semibold text-primary">
                {taskRefLabel(props.task())}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {t("team.task.detail.created_meta", {
                  creator: props.task().creator_name || t("team.task.creator_me"),
                  time: formatClock(props.task().created_at_ms),
                })}
              </Text>
              <If when={pendingDeps().length > 0}>
                <View class="flex-row items-center gap-1 rounded-full border border-warning/35 bg-warning/10 px-2 py-0.5">
                  <Icon name="clock" size={10} color={token("warning")} />
                  <Text class="text-[11px] font-medium text-warning">
                    {t("team.task.waiting_on", { deps: pendingDeps().join(", ") })}
                  </Text>
                </View>
              </If>
            </View>
            <View class="flex-row items-center gap-2.5">
              <View class={`rounded-full border px-2.5 py-0.5 ${taskStatusClass(props.task().status)}`}>
                <Text class="text-xs font-medium">{t(taskStatusLabelKey(props.task().status))}</Text>
              </View>
              <Text class="min-w-0 flex-1 text-lg font-semibold text-foreground">
                {props.task().title}
              </Text>
            </View>
          </View>

          {/* Description & Description Attachments */}
          <View class="gap-2.5 rounded-xl border border-border/80 bg-card p-4">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-semibold text-foreground">{t("team.task.detail.goal")}</Text>
              <If when={!editingDesc()}>
                <Button
                  testID="task-detail-edit-desc-btn"
                  class="flex-row items-center gap-1 rounded-(--radius) px-2 py-1 hover:bg-muted"
                  onPress={startDescEdit}
                >
                  <Icon name="pencil" size={11} color={token("muted-foreground")} />
                  <Text class="text-[11px] text-muted-foreground">{t("team.task.detail.edit_desc")}</Text>
                </Button>
              </If>
            </View>

            <If when={!editingDesc()}>
              <TaskMarkdownBody
                {...props}
                markdown={() => props.task().description}
                attachments={() => props.task().attachments ?? []}
                emptyText={t("team.task.detail.empty_desc")}
                testIDPrefix="task-desc-att"
              />
            </If>

            <If when={editingDesc()}>
              <View class="gap-2">
                <TaskMarkdownEditor
                  {...props}
                  testID="task-detail-desc-input"
                  autoFocus
                  value={descDraft}
                  onChange={(value) => descDraft.set(value)}
                  attachments={descAttachments}
                  onAttachmentsChange={(updater) => descAttachments.update(updater)}
                  onError={(msg) => detailError.set(msg)}
                  placeholder={t("team.task.dialog.description_placeholder")}
                  minHeight={140}
                  defaultMode="split"
                />
                <View class="flex-row items-center justify-end gap-1.5">
                  <Button
                    class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-muted"
                    onPress={() => editingDesc.set(false)}
                  >
                    <Text class="text-xs text-muted-foreground">{t("common.cancel")}</Text>
                  </Button>
                  <Button
                    testID="task-detail-desc-save"
                    class="rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90"
                    onPress={() => void saveDescEdit()}
                  >
                    <Text class="text-xs font-medium text-primary-foreground">{t("settings.bots.save")}</Text>
                  </Button>
                </View>
              </View>
            </If>

            <If when={Boolean(props.task().result_summary)}>
              <View class="gap-1 border-t border-border/60 pt-2.5">
                <Text class="text-[11px] font-semibold text-muted-foreground">
                  {t("team.task.detail.result_summary")}
                </Text>
                <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-foreground">
                  {props.task().result_summary}
                </Text>
              </View>
            </If>
          </View>

          {/* Worktree & Diff Review Panel */}
          <If when={hasWorktreeMode() || store.taskWorktreeNotice().length > 0 || store.taskWorktreeError().length > 0}>
            <View testID="task-detail-worktree-card" class="gap-2.5 rounded-xl border border-border/80 bg-card p-4">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="flex-row items-center gap-2">
                  <Icon name="git-branch" size={14} color={token("primary")} />
                  <Text class="text-xs font-semibold text-foreground">
                    {t("team.task.worktree.card_title")}
                  </Text>
                  <If when={worktreeStatus() !== null}>
                    <Text class="rounded-full border border-primary/40 bg-primary/10 px-2 py-0.5 font-mono text-[11px] text-primary">
                      {worktreeStatus()!.worktree.branch}
                    </Text>
                    <Text class="font-mono text-[10px] text-muted-foreground">
                      {`← ${worktreeStatus()!.worktree.base_branch}`}
                    </Text>
                  </If>
                </View>

                <View class="flex-row items-center gap-1.5">
                  <If when={worktreeStatus() !== null}>
                    <Button
                      testID="task-worktree-refresh"
                      disabled={worktreeBusy()}
                      class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-muted disabled:opacity-40"
                      onPress={() => void store.loadTaskWorktreeStatus(props.task().task_id)}
                    >
                      <Icon name="refresh-cw" size={10} color={token("muted-foreground")} />
                      <Text class="text-[11px] text-foreground">{t("team.task.worktree.refresh")}</Text>
                    </Button>
                  </If>
                  <If when={Boolean(props.task().active_session_id) && worktreeStatus() !== null}>
                    <Button
                      testID="task-worktree-open-diff"
                      class="flex-row items-center gap-1 rounded-(--radius) border border-primary/40 bg-primary/10 px-2.5 py-1 hover:bg-primary/20"
                      onPress={() => store.openTaskDiffReview(props.task())}
                    >
                      <Icon name="file-diff" size={11} color={token("primary")} />
                      <Text class="text-[11px] font-medium text-primary">
                        {t("team.task.worktree.open_diff")}
                      </Text>
                    </Button>
                  </If>
                  <If when={worktreeStatus() !== null && worktreeStatus()!.exists}>
                    <Button
                      testID="task-worktree-merge"
                      disabled={worktreeBusy()}
                      class="flex-row items-center gap-1 rounded-(--radius) border border-success/45 bg-success/10 px-2.5 py-1 hover:bg-success/20 disabled:opacity-40"
                      onPress={() => void store.mergeTaskWorktree(props.task())}
                    >
                      <Icon name="git-merge" size={11} color={token("success")} />
                      <Text class="text-[11px] font-medium text-success">
                        {t("team.task.worktree.merge_btn")}
                      </Text>
                    </Button>
                    <Button
                      testID="task-worktree-discard"
                      disabled={worktreeBusy()}
                      class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-destructive/10 disabled:opacity-40"
                      onPress={() => void store.discardTaskWorktree(props.task(), true)}
                    >
                      <Icon name="trash" size={10} color={token("destructive")} />
                      <Text class="text-[11px] text-destructive">
                        {t("team.task.worktree.discard")}
                      </Text>
                    </Button>
                  </If>
                </View>
              </View>

              <If when={store.taskWorktreeNotice().length > 0}>
                <View testID="task-worktree-notice" class="rounded-lg border border-success/35 bg-success/10 px-3 py-1.5">
                  <Text class="text-xs text-success">{store.taskWorktreeNotice()}</Text>
                </View>
              </If>

              <If when={store.taskWorktreeError().length > 0}>
                <View testID="task-worktree-error" class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-1.5">
                  <Text class="text-xs text-destructive">{store.taskWorktreeError()}</Text>
                </View>
              </If>

              <If when={worktreeStatus() === null && props.task().execution_mode === "worktree"}>
                <Text class="text-xs text-muted-foreground">
                  {t("team.task.worktree.pending_hint")}
                </Text>
              </If>

              <If when={worktreeStatus() !== null}>
                <View class="gap-2">
                  <View class="flex-row flex-wrap items-center gap-2">
                    <Text class="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground">
                      {t("team.task.worktree.commits_ahead", { count: worktreeStatus()!.commits_ahead })}
                    </Text>
                    <Text class="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground">
                      {t("team.task.worktree.dirty_files", { count: worktreeStatus()!.dirty_files })}
                    </Text>
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[10px] text-muted-foreground">
                      {worktreeStatus()!.worktree.worktree_path}
                    </Text>
                  </View>

                  <If when={worktreeStatus()!.diff_files.length > 0}>
                    <View class="gap-1 rounded-lg border border-border/60 bg-background/70 p-2">
                      <Each of={worktreeStatus()!.diff_files.slice(0, 12)} key={(f) => f.path}>
                        {(file) => (
                          <View class="flex-row items-center gap-2 py-0.5">
                            <Text class="w-4 shrink-0 text-center font-mono text-[10px] font-semibold text-primary">
                              {file().status}
                            </Text>
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[11px] text-foreground">
                              {file().path}
                            </Text>
                            <Text class="shrink-0 font-mono text-[10px] text-success">
                              {`+${file().additions}`}
                            </Text>
                            <Text class="shrink-0 font-mono text-[10px] text-destructive">
                              {`-${file().deletions}`}
                            </Text>
                          </View>
                        )}
                      </Each>
                      <If when={worktreeStatus()!.diff_files.length > 12}>
                        <Text class="pt-1 text-[10px] text-muted-foreground">
                          {t("team.task.worktree.more_files", { count: worktreeStatus()!.diff_files.length - 12 })}
                        </Text>
                      </If>
                    </View>
                  </If>
                </View>
              </If>
            </View>
          </If>

          {/* Subtasks Section (if any) */}
          <If when={subtasks().length > 0}>
            <View class="gap-2">
              <Text class="text-xs font-semibold text-foreground">
                {t("team.task.detail.subtasks", { count: subtasks().length })}
              </Text>
              <View class="gap-1.5">
                <Each of={subtasks()} key={(sub) => sub.task_id}>
                  {(sub) => (
                    <Button
                      testID={`task-detail-subtask-${sub().task_id}`}
                      class="flex-row items-center gap-2 rounded-lg border border-border/80 bg-card px-3 py-2 hover:bg-muted/50"
                      onPress={() => store.openTaskDetail(sub().task_id)}
                    >
                      <Text class="font-mono text-xs font-semibold text-primary">
                        {taskRefLabel(sub())}
                      </Text>
                      <View class={`rounded-full border px-1.5 py-0.5 ${taskStatusClass(sub().status)}`}>
                        <Text class="text-[10px] font-medium">{t(taskStatusLabelKey(sub().status))}</Text>
                      </View>
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-foreground">
                        {sub().title}
                      </Text>
                      <If when={Boolean(sub().assignee_bot_id)}>
                        <Text class="shrink-0 text-[11px] text-muted-foreground">
                          {`@${sub().assignee_bot_id}`}
                        </Text>
                      </If>
                    </Button>
                  )}
                </Each>
              </View>
            </View>
          </If>

          {/* Activity & Comments Timeline */}
          <View class="gap-3">
            <View class="flex-row items-center gap-2">
              <Text class="text-xs font-semibold text-foreground">{t("team.task.detail.activity")}</Text>
              <Text class="rounded-full bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                {String(comments().length)}
              </Text>
            </View>

            <If when={comments().length === 0}>
              <Text class="text-xs text-muted-foreground">{t("team.task.detail.no_comments")}</Text>
            </If>

            <Each of={comments()} key={(c) => c.comment_id}>
              {(comment) => {
                const isBot = () => comment().author_kind === "bot";
                const isSystem = () => comment().author_kind === "system";
                const botProfile = () => isBot()
                  ? (store.botById(comment().author_id) ?? { bot_id: comment().author_id, name: comment().author_name })
                  : null;
                if (isSystem()) {
                  return (
                    <View
                      testID={`task-comment-${comment().comment_id}`}
                      class="flex-row items-center gap-2 rounded-lg border border-border/60 bg-muted/35 px-3 py-1.5"
                    >
                      <Icon name="arrow-right-left" size={11} color={token("primary")} />
                      <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
                        {formatSystemComment(comment().content)}
                      </Text>
                      <Text class="shrink-0 font-mono text-[10px] text-muted-foreground">
                        {formatClock(comment().created_at_ms)}
                      </Text>
                    </View>
                  );
                }
                return (
                  <View
                    testID={`task-comment-${comment().comment_id}`}
                    class="gap-2 rounded-xl border border-border/80 bg-card p-3.5"
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-2">
                        <If when={botProfile() !== null}>
                          <BotAvatar bot={botProfile()!} size="xs" />
                        </If>
                        <If when={botProfile() === null}>
                          <View class="h-5 w-5 items-center justify-center rounded-full bg-primary/15">
                            <Icon name="user" size={11} color={token("primary")} />
                          </View>
                        </If>
                        <Text class="text-xs font-semibold text-foreground">
                          {comment().author_name}
                        </Text>
                        <Text class="text-[11px] text-muted-foreground">
                          {formatClock(comment().created_at_ms)}
                        </Text>
                      </View>
                      <If when={comment().author_kind === "human"}>
                        <Button
                          testID={`task-comment-delete-${comment().comment_id}`}
                          accessibilityLabel={t("common.remove")}
                          class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                          onPress={() => void store.deleteTeamTaskComment(props.task().task_id, comment().comment_id)}
                        >
                          <Icon name="trash" size={11} color={token("muted-foreground")} />
                        </Button>
                      </If>
                    </View>
                    <TaskMarkdownBody
                      {...props}
                      markdown={() => comment().content}
                      attachments={() => comment().attachments ?? []}
                      testIDPrefix={`task-cmt-att-${comment().comment_id}`}
                    />
                  </View>
                );
              }}
            </Each>

            {/* Comment Composer (unified GitHub-style split status/approve action + rich send-back/comment) */}
            <View class="gap-2">
              <TaskMarkdownEditor
                {...props}
                testID="task-comment-input"
                value={commentDraft}
                onChange={(value) => commentDraft.set(value)}
                attachments={commentAttachments}
                onAttachmentsChange={(updater) => commentAttachments.update(updater)}
                onError={(msg) => detailError.set(msg)}
                placeholder={t("team.task.detail.comment_placeholder")}
                minHeight={96}
                defaultMode="write"
                extraFooterLeft={
                  <If when={Boolean(props.task().assignee_bot_id)}>
                    <Button
                      testID="task-comment-mention-assignee"
                      class="rounded-(--radius) border border-border/70 bg-background px-2 py-0.5 hover:bg-muted"
                      onPress={() => {
                        const mention = `@${props.task().assignee_bot_id} `;
                        commentDraft.update((prev) => (prev.includes(mention) ? prev : `${mention}${prev}`));
                      }}
                    >
                      <Text class="text-[11px] text-primary">{`@${props.task().assignee_bot_id}`}</Text>
                    </Button>
                  </If>
                }
              />
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="flex-row items-center gap-2">
                  <If when={canWakeSession() && isWorkableStatus(props.task().status)}>
                    <Button
                      testID="task-comment-wake-toggle"
                      selected={commentSendToSession()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${
                        commentSendToSession()
                          ? "border-primary/60 bg-primary/15"
                          : "border-border/80 bg-background hover:bg-muted"
                      }`}
                      onPress={() => commentSendToSession.update((v) => !v)}
                    >
                      <View
                        class={`h-2 w-2 rounded-full ${
                          commentSendToSession() ? "bg-primary" : "bg-muted-foreground/40"
                        }`}
                      />
                      <Text
                        class={`text-[11px] ${
                          commentSendToSession() ? "font-medium text-primary" : "text-muted-foreground"
                        }`}
                      >
                        {t("team.task.comment.send_to_session")}
                      </Text>
                    </Button>
                  </If>
                </View>

                <View class="flex-row items-center gap-2">
                  {/* Single Status Selector Popover + Single Primary Submit Button (unambiguous!) */}
                  {(() => {
                    const activeStatuses: TeamTaskStatus[] = ["todo", "in_progress", "in_review", "blocked"];
                    const closingStatuses: TeamTaskStatus[] = ["done", "cancelled"];
                    const dotColor = (st: TeamTaskStatus) => {
                      switch (st) {
                        case "in_progress":
                          return token("primary");
                        case "in_review":
                          return token("warning");
                        case "blocked":
                          return token("destructive");
                        case "done":
                          return token("success");
                        default:
                          return token("muted-foreground");
                      }
                    };
                    const iconFor = (st: TeamTaskStatus) =>
                      st === "done" ? "circle-check" : st === "cancelled" ? "ban" : "circle-dot";
                    const selectedPending = (): TeamTaskStatus | null => {
                      const chosen = pendingCommentStatus();
                      return chosen && chosen !== props.task().status ? chosen : null;
                    };
                    const hasDraft = () => commentDraft().trim().length > 0 || commentAttachments().length > 0;
                    const effectiveNextStatus = () => selectedPending() ?? props.task().status;
                    const willCommentWake = () =>
                      hasDraft()
                      && commentSendToSession()
                      && canWakeSession()
                      && isWorkableStatus(effectiveNextStatus());
                    const submitLabel = () => {
                      const pending = selectedPending();
                      if (pending) {
                        if ((props.task().status === "done" || props.task().status === "cancelled") && pending === "todo") {
                          return hasDraft()
                            ? t("team.task.comment.comment_and_reopen")
                            : t("team.task.comment.reopen_only");
                        }
                        const statusText = t(taskStatusLabelKey(pending));
                        return hasDraft()
                          ? t("team.task.comment.comment_and_set_status", { status: statusText })
                          : t("team.task.comment.set_status_only", { status: statusText });
                      }
                      return commentSendToSession() && canWakeSession() && isWorkableStatus(props.task().status)
                        ? t("team.task.comment.submit_and_continue")
                        : t("team.task.detail.comment_submit");
                    };
                    const renderOption = (st: TeamTaskStatus) => {
                      const isSelected = () => (selectedPending() ?? props.task().status) === st;
                      const isCurrent = () => props.task().status === st;
                      return (
                        <Button
                          testID={`task-comment-status-opt-${st}`}
                          class={`w-full flex-row items-center gap-2 rounded-lg px-2.5 py-1.5 hover:bg-muted ${
                            isSelected() ? "bg-muted/60" : ""
                          }`}
                          onPress={() => {
                            pendingCommentStatus.set(st === props.task().status ? null : st);
                            commentStatusMenuOpen.set(false);
                          }}
                        >
                          <Icon name={iconFor(st)} size={12} color={dotColor(st)} />
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-foreground">
                            {t(taskStatusLabelKey(st))}
                          </Text>
                          <If when={isCurrent()}>
                            <Text class="shrink-0 text-[10px] text-muted-foreground">
                              {t("team.task.comment.current_badge")}
                            </Text>
                          </If>
                          <If when={isSelected()}>
                            <Icon name="check" size={11} color={token("primary")} />
                          </If>
                        </Button>
                      );
                    };
                    return (
                      <>
                        <Popover
                          open={commentStatusMenuOpen()}
                          onOpenChange={({ open }) => commentStatusMenuOpen.set(open)}
                          placement="top"
                          align="end"
                          popupClass="w-52 overflow-hidden rounded-xl border border-border bg-popover p-1.5 shadow-xl"
                          trigger={
                            <View
                              role="button"
                              testID="task-comment-status-menu"
                              accessibilityLabel={t("team.task.comment.status_action_btn")}
                              class={`flex-row items-center gap-1.5 rounded-(--radius) border px-3 py-1.5 hover:bg-muted ${
                                selectedPending() !== null
                                  ? "border-primary/60 bg-primary/10"
                                  : "border-border bg-background"
                              }`}
                            >
                              <Icon
                                name={selectedPending() !== null ? iconFor(selectedPending()!) : "circle-dot"}
                                size={12}
                                color={selectedPending() !== null ? dotColor(selectedPending()!) : token("muted-foreground")}
                              />
                              <Text
                                class={`text-xs font-medium ${
                                  selectedPending() !== null ? "text-primary" : "text-foreground"
                                }`}
                              >
                                {selectedPending() !== null
                                  ? t(taskStatusLabelKey(selectedPending()!))
                                  : t("team.task.comment.status_action_btn")}
                              </Text>
                              <Icon name="chevron-down" size={11} color={token("muted-foreground")} />
                            </View>
                          }
                        >
                          <View class="gap-0.5">
                            <Each of={activeStatuses} key={(st) => st}>
                              {(st) => renderOption(st())}
                            </Each>
                            <View class="my-1 border-t border-border/70" />
                            <Text class="px-2.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                              {t("team.task.comment.status_group_close")}
                            </Text>
                            <Each of={closingStatuses} key={(st) => st}>
                              {(st) => renderOption(st())}
                            </Each>
                          </View>
                        </Popover>

                        <Button
                          testID="task-comment-submit"
                          disabled={commentBusy() || worktreeBusy() || (!hasDraft() && selectedPending() === null)}
                          class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90 disabled:opacity-40"
                          onPress={() => void submitComment()}
                        >
                          <If when={willCommentWake()}>
                            <Icon name="send" size={11} color={token("primary-foreground")} />
                          </If>
                          <Text class="text-xs font-medium text-primary-foreground">
                            {submitLabel()}
                          </Text>
                        </Button>
                      </>
                    );
                  })()}
                </View>
              </View>

              <If when={commentSentBanner() !== null}>
                <View
                  testID="task-comment-sent-banner"
                  class="flex-row items-center justify-between gap-2 rounded-lg border border-primary/30 bg-primary/10 px-3 py-1.5"
                >
                  <Text class="min-w-0 flex-1 text-xs text-primary">
                    {commentSentBanner()!.text}
                  </Text>
                  <If when={Boolean(commentSentBanner()!.sessionId)}>
                    <Button
                      testID="task-comment-open-woken-session"
                      class="shrink-0 rounded px-2 py-0.5 hover:bg-primary/15"
                      onPress={() => store.openSession(commentSentBanner()!.sessionId!)}
                    >
                      <Text class="text-xs font-medium text-primary">
                        {t("team.task.comment.view_session")}
                      </Text>
                    </Button>
                  </If>
                </View>
              </If>
            </View>
          </View>
        </Scroll>

        {/* Right Metadata Sidebar */}
        <Scroll class="w-72 shrink-0 border-l border-border/70 bg-background" contentClass="gap-4 p-4">
          {/* Status */}
          <View class="gap-1.5">
            <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.detail.status")}</Text>
            <View class="flex-row flex-wrap gap-1">
              <Each of={ALL_TASK_STATUSES} key={(st) => st}>
                {(st) => {
                  const active = () => props.task().status === st();
                  return (
                    <Button
                      testID={`task-detail-status-${st()}`}
                      selected={active()}
                      class={`rounded-full border px-2 py-0.5 ${
                        active() ? taskStatusClass(st()) : "border-border/70 bg-background hover:bg-muted"
                      }`}
                      onPress={() => {
                        if (st() !== props.task().status) void updateTask({ status: st() });
                      }}
                    >
                      <Text class={`text-[11px] ${active() ? "font-medium" : "text-muted-foreground"}`}>
                        {t(taskStatusLabelKey(st()))}
                      </Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          {/* Assignee */}
          <View class="gap-1.5">
            <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.dialog.assignee_label")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Button
                selected={!props.task().assignee_bot_id}
                class={`flex-row items-center gap-1.5 rounded-full border px-2 py-0.5 ${
                  !props.task().assignee_bot_id
                    ? "border-primary bg-primary/15"
                    : "border-border/70 bg-background hover:bg-muted"
                }`}
                onPress={() => void updateTask({ assignee_bot_id: null })}
              >
                <View
                  class="items-center justify-center rounded-full bg-muted"
                  style={{ width: 18, height: 18 }}
                >
                  <Icon
                    name={channel() ? "user" : "terminal"}
                    size={10}
                    color={token(!props.task().assignee_bot_id ? "primary" : "muted-foreground")}
                  />
                </View>
                <Text class={`text-[11px] ${!props.task().assignee_bot_id ? "font-medium text-foreground" : "text-foreground"}`}>
                  {channel() ? t("team.task.unassigned") : t("team.task.assignee_project_default")}
                </Text>
              </Button>
              <Each of={members()} key={(m) => m.bot_id}>
                {(member) => {
                  const active = () => props.task().assignee_bot_id === member().bot_id;
                  return (
                    <Button
                      selected={active()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2 py-0.5 ${
                        active()
                          ? "border-primary bg-primary/15"
                          : "border-border/70 bg-background hover:bg-muted"
                      }`}
                      onPress={() => void updateTask({ assignee_bot_id: member().bot_id })}
                    >
                      <BotAvatar bot={member()} size="xs" />
                      <Text class={`text-[11px] ${active() ? "font-medium text-foreground" : "text-foreground"}`}>
                        {member().name}
                      </Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          {/* Workspace Binding */}
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.dialog.workspace_label")}</Text>
              <Button
                testID="task-detail-pick-workspace"
                class="rounded px-1.5 py-0.5 hover:bg-muted"
                onPress={() => workspacePickerOpen.set(true)}
              >
                <Text class="text-[10px] text-primary">{t("team.task.dialog.workspace_pick")}</Text>
              </Button>
            </View>
            <If when={Boolean(props.task().workspace_cwd)}>
              <View class="flex-row items-center gap-1.5 rounded-lg border border-border/80 bg-card px-2 py-1.5">
                <Icon name="folder-open" size={12} color={token("primary")} />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[11px] text-foreground">
                  {shortTaskWorkspaceName(props.task().workspace_cwd!)}
                </Text>
                <Button
                  accessibilityLabel={t("common.remove")}
                  class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                  onPress={() => void updateTask({ workspace_cwd: null })}
                >
                  <Icon name="x" size={10} color={token("muted-foreground")} />
                </Button>
              </View>
            </If>
            <If when={!props.task().workspace_cwd}>
              <Text class="text-xs text-muted-foreground">{t("team.task.workspace_default")}</Text>
            </If>
          </View>

          {/* Execution Mode */}
          <View class="gap-1.5">
            <Text class="text-[11px] font-medium text-muted-foreground">
              {t("team.task.execution_mode.label")}
            </Text>
            <Segmented
              testID="task-detail-execution-mode"
              class="w-full"
              tabClass="flex-1"
              value={props.task().execution_mode ?? "local"}
              onChange={(next) => void updateTask({ execution_mode: next })}
              options={[
                { value: "local", label: t("team.task.execution_mode.local") },
                { value: "worktree", label: t("team.task.execution_mode.worktree") },
              ]}
            />
            <If when={Boolean(props.task().base_branch)}>
              <Text class="font-mono text-[10px] text-muted-foreground">
                {`${t("team.task.execution_mode.base_branch_label")}: ${props.task().base_branch}`}
              </Text>
            </If>
          </View>

          {/* Linked Execution Session */}
          <If when={Boolean(props.task().active_session_id)}>
            <View class="gap-1.5">
              <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.detail.execution_session")}</Text>
              <Button
                testID="task-detail-open-session"
                class="flex-row items-center gap-1.5 rounded-lg border border-border/80 bg-card px-2.5 py-1.5 hover:bg-muted"
                onPress={() => store.openSession(props.task().active_session_id!)}
              >
                <If
                  when={runningNow()}
                  else={<Icon name="message-square" size={11} color={token("primary")} />}
                >
                  <Icon name="loader-circle" size={11} class="animate-spin" color={token("primary")} />
                </If>
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-foreground">
                  {linkedSessionMeta()?.title || t("team.task.detail.open_session")}
                </Text>
              </Button>
            </View>
          </If>

          {/* Parent Task */}
          <View class="gap-1.5">
            <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.dialog.parent_label")}</Text>
            <If when={parentTask() !== null}>
              <Button
                class="flex-row items-center gap-1.5 rounded-lg border border-border/80 bg-card px-2.5 py-1.5 hover:bg-muted"
                onPress={() => store.openTaskDetail(parentTask()!.task_id)}
              >
                <Text class="font-mono text-[11px] font-semibold text-primary">
                  {taskRefLabel(parentTask()!)}
                </Text>
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-foreground">
                  {parentTask()!.title}
                </Text>
              </Button>
            </If>
            <If when={parentTask() === null}>
              <Text class="text-xs text-muted-foreground">{t("team.task.dialog.parent_none")}</Text>
            </If>
          </View>

          {/* Prerequisites (depends_on) */}
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-[11px] font-medium text-muted-foreground">{t("team.task.depends_on")}</Text>
              <If when={depCandidates().length > 0}>
                <Button
                  testID="task-detail-edit-deps"
                  class="rounded px-1.5 py-0.5 hover:bg-muted"
                  onPress={() => editingDeps.update((v) => !v)}
                >
                  <Text class="text-[10px] text-primary">
                    {editingDeps() ? t("tools.done") : t("team.task.edit")}
                  </Text>
                </Button>
              </If>
            </View>
            <If when={!editingDeps()}>
              <If when={depTasks().length === 0}>
                <Text class="text-xs text-muted-foreground">{t("team.task.detail.no_deps")}</Text>
              </If>
              <View class="gap-1">
                <Each of={depTasks()} key={(dep) => dep.task_id}>
                  {(dep) => (
                    <Button
                      class="flex-row items-center gap-1.5 rounded-lg border border-border/70 bg-card px-2 py-1 hover:bg-muted"
                      onPress={() => store.openTaskDetail(dep().task_id)}
                    >
                      <Text class="font-mono text-[11px] font-semibold text-primary">{taskRefLabel(dep())}</Text>
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-foreground">
                        {dep().title}
                      </Text>
                      <Text class={`rounded-full border px-1.5 py-0.5 text-[9px] ${taskStatusClass(dep().status)}`}>
                        {t(taskStatusLabelKey(dep().status))}
                      </Text>
                    </Button>
                  )}
                </Each>
              </View>
            </If>
            <If when={editingDeps()}>
              <View class="flex-row flex-wrap gap-1">
                <Each of={depCandidates()} key={(dep) => dep.task_id}>
                  {(dep) => {
                    const selected = () => (props.task().depends_on ?? []).includes(dep().task_id);
                    const label = () => {
                      const cur = dep();
                      return cur.number && cur.number > 0 ? `#${cur.number} ${cur.title}` : cur.title;
                    };
                    return (
                      <Button
                        selected={selected()}
                        class={`max-w-full rounded-full border px-2 py-0.5 ${
                          selected()
                            ? "border-warning/60 bg-warning/15"
                            : "border-border bg-background hover:bg-muted"
                        }`}
                        onPress={() => toggleDependency(dep().task_id)}
                      >
                        <Text style={{ numberOfLines: 1 }} class="text-[11px] text-foreground">
                          {label()}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </If>
          </View>

          {/* Single-Active Handoff Conflict Warning */}
          <If when={handoffConflictLabel() !== null}>
            <View
              testID="task-detail-handoff-conflict"
              class="gap-2 rounded-lg border border-warning/45 bg-warning/10 p-2.5"
            >
              <Text class="text-[11px] leading-4 text-warning">
                {t("team.task.handoff.conflict", { active: handoffConflictLabel()! })}
              </Text>
              <Button
                testID="task-detail-force-handoff"
                class="w-full items-center rounded-(--radius) bg-warning px-2.5 py-1.5 hover:opacity-90"
                onPress={() => void dispatchCurrentTask(true)}
              >
                <Text class="text-xs font-medium text-background">{t("team.task.handoff.force")}</Text>
              </Button>
            </View>
          </If>

          {/* Dispatch CTA */}
          <If when={props.task().status !== "done" && props.task().status !== "cancelled"}>
            <Button
              testID="task-detail-dispatch"
              class="w-full flex-row items-center justify-center gap-1.5 rounded-(--radius) bg-primary py-2 hover:opacity-90"
              onPress={() => void dispatchCurrentTask(false)}
            >
              <Icon name="play" size={12} color={token("primary-foreground")} />
              <Text class="text-xs font-medium text-primary-foreground">
                {props.task().active_session_id
                  ? t("team.task.detail.handoff_now")
                  : t("team.task.detail.dispatch_now")}
              </Text>
            </Button>
          </If>

          {/* Updated timestamp */}
          <View class="border-t border-border/60 pt-3">
            <Text class="text-[11px] text-muted-foreground">
              {t("team.task.detail.updated_at", { time: formatClock(props.task().updated_at_ms) })}
            </Text>
          </View>
        </Scroll>
      </View>

      <If when={workspacePickerOpen()}>
        <DirectoryPicker
          {...props}
          initialPath={props.task().workspace_cwd || undefined}
          onSelect={(path) => {
            workspacePickerOpen.set(false);
            void updateTask({ workspace_cwd: path });
          }}
          onClose={() => workspacePickerOpen.set(false)}
        />
      </If>
    </View>
  );
}

export function TeamTasksWorkspace(props: UiContext) {
  const { store } = props;
  const viewMode = signal<TasksViewMode>("board");
  const groupBy = signal<TasksGroupBy>("channel");
  const searchQuery = signal("");
  const assigneeFilter = signal<string>("all");
  const dialogOpen = signal(false);
  const dialogStatus = signal<TeamTaskStatus>("todo");
  const dialogEditing = signal<TeamTask | null>(null);

  const channelFilter = () => store.tasksWorkspaceChannelFilter();
  const cwdFilter = () => store.tasksWorkspaceCwdFilter();
  const channels = () => store.teamChannels();
  const allTasks = () => store.allTeamTasks();
  const workspaceFilterOptions = (): string[] => {
    const seen = new Set<string>();
    const list: string[] = [];
    const push = (raw?: string | null) => {
      const cleaned = raw?.trim() ?? "";
      if (!cleaned || cleaned === "." || seen.has(cleaned)) return;
      seen.add(cleaned);
      list.push(cleaned);
    };
    for (const task of allTasks()) push(task.workspace_cwd);
    for (const ws of store.workspaces()) {
      if (!ws.hidden && !ws.remote_device_id) push(ws.path);
    }
    return list.slice(0, 10);
  };

  const detailTask = (): TeamTask | null => {
    const id = store.activeTaskDetailId();
    if (!id) return null;
    return allTasks().find((item) => item.task_id === id) ?? null;
  };

  effect(() => {
    void store.loadAllTeamTasks();
  });

  const channelNameById = (cid: string): string => {
    if (!cid) return t("team.tasks.standalone_scope");
    return channels().find((ch) => ch.channel_id === cid)?.name ?? cid;
  };

  const scopeBadgeLabel = (task: TeamTask): string => {
    if (task.channel_id) return channelNameById(task.channel_id);
    if (task.workspace_cwd) return shortTaskWorkspaceName(task.workspace_cwd);
    return t("team.tasks.standalone_scope");
  };

  const filteredTasks = (): TeamTask[] => {
    const q = searchQuery().trim().toLowerCase();
    const chFilter = channelFilter();
    const wsFilter = cwdFilter();
    const asgn = assigneeFilter();
    return allTasks().filter((task) => {
      if (chFilter === "standalone" && task.channel_id !== "") return false;
      if (chFilter !== "all" && chFilter !== "standalone" && task.channel_id !== chFilter) return false;
      if (wsFilter !== "all" && (task.workspace_cwd ?? "") !== wsFilter) return false;
      if (asgn === "unassigned" && task.assignee_bot_id) return false;
      if (asgn !== "all" && asgn !== "unassigned" && task.assignee_bot_id !== asgn) return false;
      if (q) {
        const ref = task.number ? `#${task.number}` : "";
        const hay = `${ref} ${task.title} ${task.description} ${task.assignee_bot_id ?? ""} ${scopeBadgeLabel(task)} ${task.workspace_cwd ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  };

  const tasksForColumn = (status: TeamTaskStatus): TeamTask[] =>
    filteredTasks().filter((task) => task.status === status);

  const groupedListSections = (): Array<{ key: string; title: string; tasks: TeamTask[] }> => {
    const list = filteredTasks();
    if (groupBy() === "channel") {
      const map = new Map<string, TeamTask[]>();
      for (const task of list) {
        const arr = map.get(task.channel_id) ?? [];
        arr.push(task);
        map.set(task.channel_id, arr);
      }
      return Array.from(map.entries()).map(([cid, tasks]) => ({
        key: `ch:${cid}`,
        title: channelNameById(cid),
        tasks,
      }));
    }
    const byId = new Map(allTasks().map((task) => [task.task_id, task]));
    const groups = new Map<string, { title: string; tasks: TeamTask[] }>();
    for (const task of list) {
      const parent = task.parent_task_id ? byId.get(task.parent_task_id) : null;
      const key = parent ? `parent:${parent.task_id}` : "parent:standalone";
      const title = parent
        ? `${taskRefLabel(parent)} ${parent.title}`
        : t("team.tasks.standalone_group");
      const entry = groups.get(key) ?? { title, tasks: [] };
      entry.tasks.push(task);
      groups.set(key, entry);
    }
    return Array.from(groups.entries()).map(([key, val]) => ({
      key,
      title: val.title,
      tasks: val.tasks,
    }));
  };

  const openCreateDialog = (status: TeamTaskStatus = "todo") => {
    dialogEditing.set(null);
    dialogStatus.set(status);
    dialogOpen.set(true);
  };

  const openEditDialog = (task: TeamTask) => {
    dialogEditing.set(task);
    dialogStatus.set(task.status);
    dialogOpen.set(true);
  };

  const cycleAssigneeFilter = () => {
    const bots = store.bots().map((b) => b.bot_id);
    const options = ["all", ...bots, "unassigned"];
    const idx = options.indexOf(assigneeFilter());
    assigneeFilter.set(options[(idx + 1) % options.length] ?? "all");
  };

  const assigneeFilterLabel = (): string => {
    const current = assigneeFilter();
    if (current === "all") return t("team.tasks.filter_assignee_all");
    if (current === "unassigned") return t("team.task.unassigned");
    return store.botById(current)?.name ?? current;
  };

  const renderTaskCard = (task: () => TeamTask) => {
    const chTasks = () => store.teamTasks()[task().channel_id] ?? [];
    const pendingDeps = () => unsatisfiedDepLabelsForTask(task(), chTasks());
    const hasDeps = () => (task().depends_on?.length ?? 0) > 0;
    const parent = () => {
      const pid = task().parent_task_id;
      if (!pid) return null;
      return chTasks().find((item) => item.task_id === pid) ?? null;
    };
    const assigneeBot = () => {
      const id = task().assignee_bot_id;
      if (!id) return null;
      return store.botById(id) ?? { bot_id: id, name: id, avatar: null };
    };
    const attachmentCount = () => task().attachments?.length ?? 0;
    const commentCount = () => task().comment_count ?? 0;

    return (
      <View
        testID={`tasks-board-card-${task().task_id}`}
        class="gap-2 rounded-xl border border-border/80 bg-card p-3 hover:border-primary/40"
      >
        <Button
          testID={`tasks-board-open-${task().task_id}`}
          class="w-full gap-1.5 text-left"
          onPress={() => store.openTaskDetail(task().task_id)}
        >
          <View class="flex-row items-center justify-between gap-1.5">
            <View class="flex-row items-center gap-1.5">
              <Text class="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] font-semibold text-primary">
                {taskRefLabel(task())}
              </Text>
              <Text style={{ numberOfLines: 1 }} class="max-w-28 text-[10px] text-muted-foreground">
                {scopeBadgeLabel(task())}
              </Text>
              <If when={store.isTaskRunning(task())}>
                <Icon name="loader-circle" size={10} class="animate-spin" color={token("primary")} />
              </If>
              <If when={task().execution_mode === "worktree" || Boolean(task().worktree_id)}>
                <Icon name="git-branch" size={10} color={token("primary")} />
              </If>
            </View>
            <If when={parent() !== null}>
              <Text class="rounded bg-muted/80 px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                {taskRefLabel(parent()!)}
              </Text>
            </If>
          </View>
          <Text class="text-left text-xs font-semibold leading-5 text-foreground">
            {task().title}
          </Text>
          <If when={task().description.trim().length > 0}>
            <Text style={{ numberOfLines: 2 }} class="text-left text-[11px] leading-4 text-muted-foreground">
              {task().description}
            </Text>
          </If>
        </Button>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <If when={pendingDeps().length > 0}>
            <View class="flex-row items-center gap-1 rounded-full border border-warning/35 bg-warning/10 px-1.5 py-0.5">
              <Icon name="clock" size={9} color={token("warning")} />
              <Text class="text-[10px] font-medium text-warning">
                {t("team.task.waiting_on", { deps: pendingDeps().join(", ") })}
              </Text>
            </View>
          </If>
          <If when={hasDeps() && pendingDeps().length === 0 && task().status === "todo"}>
            <View class="flex-row items-center gap-1 rounded-full border border-success/35 bg-success/10 px-1.5 py-0.5">
              <Icon name="check" size={9} color={token("success")} />
              <Text class="text-[10px] font-medium text-success">{t("team.task.ready")}</Text>
            </View>
          </If>
        </View>

        <View class="flex-row items-center justify-between gap-2 pt-0.5">
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <If when={assigneeBot() !== null}>
              <BotAvatar bot={assigneeBot()!} size="xs" />
              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-[11px] text-muted-foreground">
                {assigneeBot()!.name}
              </Text>
            </If>
            <If when={assigneeBot() === null}>
              <Text class="text-[11px] text-muted-foreground">
                {task().channel_id ? t("team.task.unassigned") : t("team.task.assignee_project_default")}
              </Text>
            </If>
          </View>
          <View class="shrink-0 flex-row items-center gap-2">
            <If when={attachmentCount() > 0}>
              <View class="flex-row items-center gap-0.5">
                <Icon name="paperclip" size={10} color={token("muted-foreground")} />
                <Text class="text-[10px] text-muted-foreground">{String(attachmentCount())}</Text>
              </View>
            </If>
            <If when={commentCount() > 0}>
              <View class="flex-row items-center gap-0.5">
                <Icon name="message-square" size={10} color={token("muted-foreground")} />
                <Text class="text-[10px] text-muted-foreground">{String(commentCount())}</Text>
              </View>
            </If>
          </View>
        </View>
      </View>
    );
  };

  return (
    <View testID="team-tasks-workspace" class="min-h-0 min-w-0 flex-1 bg-background">
      <If when={detailTask() !== null}>
        <TeamTaskDetailView
          {...props}
          task={() => detailTask()!}
          onBack={() => store.openTaskDetail(null)}
          onEditDialog={openEditDialog}
        />
      </If>

      <If when={detailTask() === null}>
        {/* Top Toolbar */}
        <View class="shrink-0 gap-2 border-b border-border/70 px-4 py-3">
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Icon name="list-checks" size={16} color={token("primary")} />
              <Text class="text-sm font-semibold text-foreground">{t("team.tasks.title")}</Text>
              <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-xs text-muted-foreground">
                {String(filteredTasks().length)}
              </Text>
            </View>

            <View class="flex-row flex-wrap items-center gap-2">
              <View class="w-44 flex-row items-center gap-1.5 rounded-(--radius) border border-border bg-background px-2 py-1">
                <Icon name="search" size={12} color={token("muted-foreground")} />
                <Input
                  testID="tasks-workspace-search"
                  value={searchQuery()}
                  placeholder={t("team.tasks.search_placeholder")}
                  onChange={({ value }) => searchQuery.set(value)}
                  class="min-w-0 flex-1 bg-transparent text-xs text-foreground"
                />
              </View>

              <Button
                testID="tasks-workspace-assignee-filter"
                class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-muted"
                onPress={cycleAssigneeFilter}
              >
                <Icon name="bot" size={12} color={token("muted-foreground")} />
                <Text class="text-xs text-foreground">{assigneeFilterLabel()}</Text>
              </Button>

              <If when={viewMode() === "list"}>
                <Button
                  testID="tasks-workspace-group-toggle"
                  class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-muted"
                  onPress={() => groupBy.update((g) => (g === "channel" ? "parent" : "channel"))}
                >
                  <Icon name="layers" size={12} color={token("muted-foreground")} />
                  <Text class="text-xs text-foreground">
                    {groupBy() === "channel"
                      ? t("team.tasks.group_channel")
                      : t("team.tasks.group_parent")}
                  </Text>
                </Button>
              </If>

              <Segmented
                testID="tasks-workspace-view-mode"
                value={viewMode()}
                onChange={(next) => viewMode.set(next)}
                options={[
                  { value: "board", label: t("team.tasks.view.board") },
                  { value: "list", label: t("team.tasks.view.list") },
                ]}
              />

              <Button
                testID="tasks-workspace-create-btn"
                class="flex-row items-center gap-1 rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90"
                onPress={() => openCreateDialog("todo")}
              >
                <Icon name="plus" size={12} color={token("primary-foreground")} />
                <Text class="text-xs font-medium text-primary-foreground">{t("team.tasks.new")}</Text>
              </Button>
            </View>
          </View>

          {/* Scope & Workspace Filter Pills */}
          <Scroll horizontal class="w-full" contentClass="flex-row items-center gap-1.5">
            <Button
              testID="tasks-channel-filter-all"
              selected={channelFilter() === "all" && cwdFilter() === "all"}
              class={`shrink-0 rounded-full border px-2.5 py-0.5 ${
                channelFilter() === "all" && cwdFilter() === "all"
                  ? "border-primary/60 bg-primary/15"
                  : "border-border/70 bg-background hover:bg-muted"
              }`}
              onPress={() => {
                store.tasksWorkspaceChannelFilter.set("all");
                store.tasksWorkspaceCwdFilter.set("all");
              }}
            >
              <Text class={`text-[11px] ${channelFilter() === "all" && cwdFilter() === "all" ? "font-medium text-primary" : "text-muted-foreground"}`}>
                {t("team.tasks.filter_channel_all")}
              </Text>
            </Button>
            <Button
              testID="tasks-channel-filter-standalone"
              selected={channelFilter() === "standalone"}
              class={`shrink-0 flex-row items-center gap-1 rounded-full border px-2.5 py-0.5 ${
                channelFilter() === "standalone"
                  ? "border-primary/60 bg-primary/15"
                  : "border-border/70 bg-background hover:bg-muted"
              }`}
              onPress={() => {
                store.tasksWorkspaceChannelFilter.set("standalone");
                store.tasksWorkspaceCwdFilter.set("all");
              }}
            >
              <Icon name="folder" size={10} color={token(channelFilter() === "standalone" ? "primary" : "muted-foreground")} />
              <Text class={`text-[11px] ${channelFilter() === "standalone" ? "font-medium text-primary" : "text-muted-foreground"}`}>
                {t("team.tasks.standalone_scope")}
              </Text>
            </Button>
            <Each of={channels()} key={(ch) => ch.channel_id}>
              {(ch) => {
                const active = () => channelFilter() === ch().channel_id;
                return (
                  <Button
                    testID={`tasks-channel-filter-${ch().channel_id}`}
                    selected={active()}
                    class={`shrink-0 flex-row items-center gap-1 rounded-full border px-2.5 py-0.5 ${
                      active()
                        ? "border-primary/60 bg-primary/15"
                        : "border-border/70 bg-background hover:bg-muted"
                    }`}
                    onPress={() => {
                      store.tasksWorkspaceChannelFilter.set(ch().channel_id);
                      store.tasksWorkspaceCwdFilter.set("all");
                    }}
                  >
                    <Icon name="users" size={10} color={token(active() ? "primary" : "muted-foreground")} />
                    <Text class={`text-[11px] ${active() ? "font-medium text-primary" : "text-muted-foreground"}`}>
                      {ch().name}
                    </Text>
                  </Button>
                );
              }}
            </Each>
            <Each of={workspaceFilterOptions()} key={(ws) => ws}>
              {(ws, idx) => {
                const active = () => cwdFilter() === ws();
                return (
                  <Button
                    testID={`tasks-workspace-filter-${idx()}`}
                    selected={active()}
                    class={`shrink-0 flex-row items-center gap-1 rounded-full border px-2.5 py-0.5 ${
                      active()
                        ? "border-primary/60 bg-primary/15"
                        : "border-border/70 bg-background hover:bg-muted"
                    }`}
                    onPress={() => {
                      store.tasksWorkspaceChannelFilter.set("all");
                      store.tasksWorkspaceCwdFilter.set(active() ? "all" : ws());
                    }}
                  >
                    <Icon name="folder-open" size={10} color={token(active() ? "primary" : "muted-foreground")} />
                    <Text class={`text-[11px] ${active() ? "font-medium text-primary" : "text-muted-foreground"}`}>
                      {shortTaskWorkspaceName(ws())}
                    </Text>
                  </Button>
                );
              }}
            </Each>
          </Scroll>
        </View>

        {/* Kanban Board View */}
        <If when={viewMode() === "board"}>
          <Scroll horizontal testID="tasks-kanban-board" class="min-h-0 flex-1" contentClass="flex-row gap-3 p-4">
            <Each of={BOARD_COLUMNS} key={(col) => col}>
              {(col) => {
                const colTasks = () => tasksForColumn(col());
                return (
                  <View
                    testID={`tasks-kanban-col-${col()}`}
                    class="h-full w-72 shrink-0 rounded-xl border border-border/70 bg-muted/20"
                  >
                    <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border/60 px-3 py-2.5">
                      <View class="flex-row items-center gap-1.5">
                        <View class={`rounded-full border px-2 py-0.5 ${taskStatusClass(col())}`}>
                          <Text class="text-[11px] font-medium">{t(taskStatusLabelKey(col()))}</Text>
                        </View>
                        <Text class="font-mono text-xs text-muted-foreground">
                          {String(colTasks().length)}
                        </Text>
                      </View>
                      <Button
                        testID={`tasks-kanban-add-${col()}`}
                        accessibilityLabel={t("team.tasks.new")}
                        class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                        onPress={() => openCreateDialog(col())}
                      >
                        <Icon name="plus" size={12} color={token("muted-foreground")} />
                      </Button>
                    </View>
                    <Scroll class="min-h-0 flex-1" contentClass="gap-2 p-2.5">
                      <If when={colTasks().length === 0}>
                        <Text class="py-6 text-center text-[11px] text-muted-foreground">
                          {t("team.tasks.column_empty")}
                        </Text>
                      </If>
                      <Each of={colTasks()} key={(task) => task.task_id}>
                        {(task) => renderTaskCard(task)}
                      </Each>
                    </Scroll>
                  </View>
                );
              }}
            </Each>
          </Scroll>
        </If>

        {/* Grouped List View */}
        <If when={viewMode() === "list"}>
          <Scroll testID="tasks-list-view" class="min-h-0 flex-1" contentClass="gap-4 p-4">
            <If when={filteredTasks().length === 0}>
              <Text class="py-10 text-center text-xs text-muted-foreground">
                {allTasks().length === 0 ? t("team.board.empty") : t("team.board.filter_empty")}
              </Text>
            </If>
            <Each of={groupedListSections()} key={(section) => section.key}>
              {(section) => (
                <View class="overflow-hidden rounded-xl border border-border/80 bg-card">
                  <View class="flex-row items-center gap-2 border-b border-border/70 bg-muted/30 px-3.5 py-2">
                    <Text class="text-xs font-semibold text-foreground">{section().title}</Text>
                    <Text class="font-mono text-[11px] text-muted-foreground">
                      {String(section().tasks.length)}
                    </Text>
                  </View>
                  <Each of={section().tasks} key={(task) => task.task_id}>
                    {(task) => {
                      const chTasks = () => store.teamTasks()[task().channel_id] ?? [];
                      const pendingDeps = () => unsatisfiedDepLabelsForTask(task(), chTasks());
                      const assigneeBot = () => {
                        const id = task().assignee_bot_id;
                        if (!id) return null;
                        return store.botById(id) ?? { bot_id: id, name: id, avatar: null };
                      };
                      const attachmentCount = () => task().attachments?.length ?? 0;
                      const commentCount = () => task().comment_count ?? 0;
                      return (
                        <View
                          testID={`tasks-list-row-${task().task_id}`}
                          class="flex-row items-center gap-2.5 border-b border-border/50 px-3.5 py-2.5 last:border-b-0 hover:bg-muted/30"
                        >
                          <Button
                            class={`shrink-0 rounded-full border px-2 py-0.5 ${taskStatusClass(task().status)}`}
                            onPress={() =>
                              void store.upsertTeamTask({
                                ...task(),
                                status: nextTaskStatus(task().status),
                                updated_at_ms: Date.now(),
                              })
                            }
                          >
                            <Text class="text-[10px] font-medium">{t(taskStatusLabelKey(task().status))}</Text>
                          </Button>
                          <Button
                            testID={`tasks-list-open-${task().task_id}`}
                            class="min-w-0 flex-1 flex-row items-center gap-2"
                            onPress={() => store.openTaskDetail(task().task_id)}
                          >
                            <Text class="shrink-0 font-mono text-xs font-semibold text-primary">
                              {taskRefLabel(task())}
                            </Text>
                            <If when={task().execution_mode === "worktree" || Boolean(task().worktree_id)}>
                              <Icon name="git-branch" size={11} color={token("primary")} />
                            </If>
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs font-medium text-foreground">
                              {task().title}
                            </Text>
                          </Button>
                          <If when={pendingDeps().length > 0}>
                            <Text class="shrink-0 rounded-full border border-warning/35 bg-warning/10 px-1.5 py-0.5 text-[10px] text-warning">
                              {t("team.task.waiting_on", { deps: pendingDeps().join(", ") })}
                            </Text>
                          </If>
                          <If when={attachmentCount() > 0}>
                            <View class="shrink-0 flex-row items-center gap-0.5">
                              <Icon name="paperclip" size={10} color={token("muted-foreground")} />
                              <Text class="text-[10px] text-muted-foreground">{String(attachmentCount())}</Text>
                            </View>
                          </If>
                          <If when={commentCount() > 0}>
                            <View class="shrink-0 flex-row items-center gap-0.5">
                              <Icon name="message-square" size={10} color={token("muted-foreground")} />
                              <Text class="text-[10px] text-muted-foreground">{String(commentCount())}</Text>
                            </View>
                          </If>
                          <If when={assigneeBot() !== null}>
                            <View class="shrink-0 flex-row items-center gap-1">
                              <BotAvatar bot={assigneeBot()!} size="xs" />
                              <Text class="text-[11px] text-muted-foreground">{assigneeBot()!.name}</Text>
                            </View>
                          </If>
                          <Text class="shrink-0 font-mono text-[10px] text-muted-foreground">
                            {formatClock(task().updated_at_ms)}
                          </Text>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              )}
            </Each>
          </Scroll>
        </If>
      </If>

      <TeamTaskDialog
        {...props}
        open={dialogOpen()}
        defaultChannelId={
          channelFilter() === "standalone"
            ? ""
            : channelFilter() !== "all"
              ? channelFilter()
              : null
        }
        defaultWorkspaceCwd={cwdFilter() !== "all" ? cwdFilter() : null}
        defaultStatus={dialogStatus()}
        editingTask={dialogEditing()}
        onClose={() => dialogOpen.set(false)}
      />
    </View>
  );
}
