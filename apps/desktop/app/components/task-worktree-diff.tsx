import { computed, Scroll, Text, View, linkedSignal, signal, token } from "nsh";
import {
  Button,
  DiffView,
  Input,
  type DiffAnnotation,
  type DiffLineRange,
  type DiffViewRef,
} from "nsh/base";
import { t } from "../i18n";
import type { GitFileChange, Task, WorktreeFileDiff, WorktreeStatus } from "../protocol";
import { type UiContext } from "../ui-context";
import {
  diffStatusBadgeClass as statusBadgeClass,
  diffViewClasses,
  extractSnippet,
  formatLineLocation,
  formatReviewFeedbackMarkdown,
  type DiffDraftTarget as DraftTarget,
  type DiffReviewNote as WorktreeReviewNote,
} from "./diff-review";
import { Icon } from "./icon";

export { formatReviewFeedbackMarkdown };
export type { WorktreeReviewNote };

export interface TaskWorktreeDiffProps extends UiContext {
  task: () => Task;
  worktreeStatus: () => WorktreeStatus | null;
  worktreeBusy: () => boolean;
  canWakeSession: () => boolean;
  onSubmitReviewFeedback: (markdown: string) => Promise<void>;
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function TaskWorktreeDiffSection(props: TaskWorktreeDiffProps) {
  const { store, themeStore } = props;
  const taskId = computed(() => props.task().task_id);
  const selectedPath = linkedSignal<string | null>(() => {
    void taskId();
    return null;
  });
  const loadingPath = linkedSignal<string | null>(() => {
    void taskId();
    return null;
  });
  const diffLoadError = linkedSignal<string>(() => {
    void taskId();
    return "";
  });
  const layout = signal<"unified" | "split">("unified");
  const softWrap = signal<boolean>(true);
  const expandedHeight = signal<boolean>(false);
  const reviewNotes = linkedSignal<WorktreeReviewNote[]>(() => {
    void taskId();
    return [];
  });
  const draftTarget = linkedSignal<DraftTarget | null>(() => {
    void taskId();
    return null;
  });
  const draftBody = linkedSignal<string>(() => {
    void taskId();
    return "";
  });
  const sendingReview = linkedSignal<boolean>(() => {
    void taskId();
    return false;
  });

  let diffRef: DiffViewRef | undefined;
  let noteSeq = 0;

  const diffFiles = (): GitFileChange[] => props.worktreeStatus()?.diff_files ?? [];
  const totalAdditions = () => diffFiles().reduce((sum, f) => sum + f.additions, 0);
  const totalDeletions = () => diffFiles().reduce((sum, f) => sum + f.deletions, 0);

  const activeFileDiff = (): WorktreeFileDiff | null => {
    const path = selectedPath();
    if (!path) return null;
    return store.taskWorktreeDiffs()[`${props.task().task_id}:${path}`] ?? null;
  };

  const activeFileChange = (): GitFileChange | null => {
    const path = selectedPath();
    if (!path) return null;
    return diffFiles().find((f) => f.path === path) ?? null;
  };

  const notesForFile = (path: string): WorktreeReviewNote[] =>
    reviewNotes().filter((n) => n.path === path);

  const activeAnnotations = (): DiffAnnotation[] => {
    const path = selectedPath();
    if (!path) return [];
    return reviewNotes()
      .filter((n) => n.path === path && n.side !== "file" && n.endLine !== undefined)
      .map((n) => ({
        id: n.id,
        side: n.side as "old" | "new",
        line: n.endLine!,
      }));
  };

  const diffClasses = () => diffViewClasses(themeStore);

  const selectFile = async (path: string, options?: { toggle?: boolean; force?: boolean }) => {
    if (options?.toggle && selectedPath() === path) {
      selectedPath.set(null);
      diffLoadError.set("");
      if (draftTarget()?.path === path) {
        draftTarget.set(null);
      }
      return;
    }
    const taskId = props.task().task_id;
    selectedPath.set(path);
    diffLoadError.set("");
    loadingPath.set(path);
    try {
      await store.loadTaskWorktreeDiff(taskId, path, Boolean(options?.force));
    } catch (err) {
      if (selectedPath() === path && props.task().task_id === taskId) {
        diffLoadError.set(errorMessage(err));
      }
    } finally {
      if (loadingPath() === path) {
        loadingPath.set(null);
      }
    }
  };

  const refreshAll = async () => {
    const taskId = props.task().task_id;
    const current = selectedPath();
    const status = await store.loadTaskWorktreeStatus(taskId);
    if (current && status?.diff_files.some((f) => f.path === current)) {
      await selectFile(current, { force: true });
    } else if (current) {
      selectedPath.set(null);
    }
  };

  const openLineDraft = (range: DiffLineRange) => {
    const path = selectedPath();
    if (!path) return;
    const snippet = extractSnippet(activeFileDiff(), range.side, range.start, range.end);
    draftTarget.set({
      path,
      side: range.side,
      startLine: range.start,
      endLine: range.end,
      snippet,
    });
    draftBody.set("");
  };

  const openFileDraft = (path: string) => {
    draftTarget.set({ path, side: "file" });
    draftBody.set("");
  };

  const addDraftNote = () => {
    const target = draftTarget();
    const body = draftBody().trim();
    if (!target || !body) return;
    noteSeq += 1;
    const note: WorktreeReviewNote = {
      id: `wt-note-${Date.now()}-${noteSeq}`,
      path: target.path,
      side: target.side,
      startLine: target.startLine,
      endLine: target.endLine,
      snippet: target.snippet,
      body,
    };
    reviewNotes.update((all) => [...all, note]);
    draftTarget.set(null);
    draftBody.set("");
    diffRef?.setSelectedLines(null);
  };

  const removeNote = (id: string) => {
    reviewNotes.update((all) => all.filter((n) => n.id !== id));
  };

  const submitAllNotes = async () => {
    const notes = reviewNotes();
    if (notes.length === 0 || sendingReview()) return;
    sendingReview.set(true);
    try {
      const markdown = formatReviewFeedbackMarkdown(notes);
      await props.onSubmitReviewFeedback(markdown);
      reviewNotes.set([]);
      draftTarget.set(null);
      draftBody.set("");
    } finally {
      sendingReview.set(false);
    }
  };

  return (
    <View testID="task-detail-worktree-card" class="gap-2.5 rounded-xl border border-border/80 bg-card p-4">
      {/* Header */}
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <Icon name="git-branch" size={14} color={token("primary")} />
          <Text class="text-xs font-semibold text-foreground">
            {t("task.worktree.card_title")}
          </Text>
          <If when={props.worktreeStatus() !== null}>
            <Text class="rounded-full border border-primary/40 bg-primary/10 px-2 py-0.5 font-mono text-[11px] text-primary">
              {props.worktreeStatus()!.worktree.branch}
            </Text>
            <Text class="font-mono text-[10px] text-muted-foreground">
              {`← ${props.worktreeStatus()!.worktree.base_branch}`}
            </Text>
          </If>
        </View>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <If when={props.worktreeStatus() !== null}>
            <Button
              testID="task-worktree-refresh"
              disabled={props.worktreeBusy()}
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-muted disabled:opacity-40"
              onPress={() => void refreshAll()}
            >
              <Icon name="refresh-cw" size={10} color={token("muted-foreground")} />
              <Text class="text-[11px] text-foreground">{t("task.worktree.refresh")}</Text>
            </Button>
          </If>
          <If when={diffFiles().length > 0}>
            <Button
              testID="task-worktree-review-toggle"
              class={`flex-row items-center gap-1 rounded-(--radius) border px-2.5 py-1 ${
                selectedPath() !== null
                  ? "border-primary bg-primary/15"
                  : "border-primary/40 bg-primary/10 hover:bg-primary/20"
              }`}
              onPress={() => {
                if (selectedPath() !== null) {
                  selectedPath.set(null);
                  draftTarget.set(null);
                } else {
                  const first = diffFiles()[0];
                  if (first) void selectFile(first.path);
                }
              }}
            >
              <Icon name="file-diff" size={11} color={token("primary")} />
              <Text class="text-[11px] font-medium text-primary">
                {selectedPath() !== null
                  ? t("task.worktree.hide_inline_diff")
                  : t("task.worktree.review_diff_count", { count: diffFiles().length })}
              </Text>
            </Button>
          </If>
          <If when={Boolean(props.task().active_session_id) && props.worktreeStatus() !== null}>
            <Button
              testID="task-worktree-open-diff"
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-muted"
              onPress={() => store.openTaskDiffReview(props.task())}
            >
              <Icon name="external-link" size={10} color={token("muted-foreground")} />
              <Text class="text-[11px] text-muted-foreground">
                {t("task.worktree.open_diff")}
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

      <If when={props.worktreeStatus() === null && props.task().execution_mode === "worktree"}>
        <Text class="text-xs text-muted-foreground">
          {t("task.worktree.pending_hint")}
        </Text>
      </If>

      <If when={props.worktreeStatus() !== null}>
        <View class="gap-2.5">
          {/* Summary Stats Row */}
          <View class="flex-row flex-wrap items-center gap-2">
            <Text class="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground">
              {t("task.worktree.commits_ahead", { count: props.worktreeStatus()!.commits_ahead })}
            </Text>
            <Text class="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground">
              {t("task.worktree.dirty_files", { count: props.worktreeStatus()!.dirty_files })}
            </Text>
            <If when={diffFiles().length > 0}>
              <View class="flex-row items-center gap-1.5 rounded bg-muted px-2 py-0.5">
                <Text class="font-mono text-[11px] text-foreground">
                  {t("task.worktree.files_changed", { count: diffFiles().length })}
                </Text>
                <Text class="font-mono text-[10px] text-success">{`+${totalAdditions()}`}</Text>
                <Text class="font-mono text-[10px] text-destructive">{`-${totalDeletions()}`}</Text>
              </View>
            </If>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[10px] text-muted-foreground">
              {props.worktreeStatus()!.worktree.worktree_path}
            </Text>
          </View>

          {/* Clickable Changed Files List */}
          <If when={diffFiles().length > 0}>
            <View testID="task-worktree-file-list" class="overflow-hidden rounded-lg border border-border/70 bg-background/70">
              <Scroll class={diffFiles().length > 8 ? "max-h-52" : ""} contentClass="p-1.5 gap-0.5">
                <Each of={diffFiles()} key={(f) => f.path}>
                  {(file) => {
                    const isSelected = () => selectedPath() === file().path;
                    const fileNoteCount = () => notesForFile(file().path).length;
                    return (
                      <Button
                        testID={`task-wt-file-${file().path}`}
                        selected={isSelected()}
                        class={`flex-row items-center gap-2 rounded-md px-2 py-1.5 ${
                          isSelected()
                            ? "bg-primary/12"
                            : "hover:bg-muted/70"
                        }`}
                        onPress={() => void selectFile(file().path, { toggle: true })}
                      >
                        <Icon
                          name={isSelected() ? "chevron-down" : "chevron-right"}
                          size={11}
                          color={isSelected() ? token("primary") : token("muted-foreground")}
                        />
                        <View class={`w-5 shrink-0 items-center justify-center rounded border py-0.5 ${statusBadgeClass(file().status)}`}>
                          <Text class="font-mono text-[10px] font-semibold">
                            {file().status}
                          </Text>
                        </View>
                        <Text
                          style={{ numberOfLines: 1 }}
                          class={`min-w-0 flex-1 text-left font-mono text-[11px] ${
                            isSelected() ? "text-primary" : "text-foreground"
                          }`}
                        >
                          {file().path}
                        </Text>
                        <If when={fileNoteCount() > 0}>
                          <View class="flex-row items-center gap-1 rounded-full bg-warning/15 px-1.5 py-0.5">
                            <Icon name="message-square" size={9} color={token("warning")} />
                            <Text class="font-mono text-[10px] font-medium text-warning">
                              {String(fileNoteCount())}
                            </Text>
                          </View>
                        </If>
                        <Text class="shrink-0 font-mono text-[10px] text-success">
                          {`+${file().additions}`}
                        </Text>
                        <Text class="shrink-0 font-mono text-[10px] text-destructive">
                          {`-${file().deletions}`}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </Scroll>
            </View>
          </If>

          {/* Inline Diff Reviewer Panel */}
          <If when={selectedPath() !== null}>
            <View testID="task-worktree-diff-viewer" class="overflow-hidden rounded-lg border border-border bg-background">
              {/* Diff Toolbar */}
              <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border/80 bg-muted/35 px-3 py-1.5">
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Icon name="file-code" size={12} color={token("primary")} />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs font-medium text-foreground">
                    {selectedPath()!}
                  </Text>
                  <If when={activeFileChange() !== null}>
                    <Text class="shrink-0 font-mono text-[10px] text-success">
                      {`+${activeFileChange()!.additions}`}
                    </Text>
                    <Text class="shrink-0 font-mono text-[10px] text-destructive">
                      {`-${activeFileChange()!.deletions}`}
                    </Text>
                  </If>
                </View>

                <View class="shrink-0 flex-row items-center gap-1">
                  <Button
                    testID="task-wt-prev-hunk"
                    accessibilityLabel={t("task.worktree.prev_change")}
                    class="h-6 w-6 items-center justify-center rounded border border-border/70 bg-background hover:bg-muted"
                    onPress={() => void diffRef?.previousHunk()}
                  >
                    <Icon name="chevron-up" size={11} color={token("muted-foreground")} />
                  </Button>
                  <Button
                    testID="task-wt-next-hunk"
                    accessibilityLabel={t("task.worktree.next_change")}
                    class="h-6 w-6 items-center justify-center rounded border border-border/70 bg-background hover:bg-muted"
                    onPress={() => void diffRef?.nextHunk()}
                  >
                    <Icon name="chevron-down" size={11} color={token("muted-foreground")} />
                  </Button>
                  <Button
                    testID="task-wt-layout-toggle"
                    class="rounded border border-border/70 bg-background px-2 py-0.5 hover:bg-muted"
                    onPress={() => layout.update((cur) => (cur === "unified" ? "split" : "unified"))}
                  >
                    <Text class="text-[10px] font-medium text-foreground">
                      {layout() === "unified" ? t("task.worktree.layout_unified") : t("task.worktree.layout_split")}
                    </Text>
                  </Button>
                  <Button
                    testID="task-wt-wrap-toggle"
                    class={`rounded border px-2 py-0.5 ${
                      softWrap()
                        ? "border-primary/50 bg-primary/10"
                        : "border-border/70 bg-background hover:bg-muted"
                    }`}
                    onPress={() => softWrap.update((v) => !v)}
                  >
                    <Text class={`text-[10px] ${softWrap() ? "text-primary" : "text-muted-foreground"}`}>
                      {t("task.worktree.soft_wrap")}
                    </Text>
                  </Button>
                  <Button
                    testID="task-wt-height-toggle"
                    accessibilityLabel={expandedHeight() ? t("task.worktree.compact_height") : t("task.worktree.expand_height")}
                    class="h-6 w-6 items-center justify-center rounded border border-border/70 bg-background hover:bg-muted"
                    onPress={() => expandedHeight.update((v) => !v)}
                  >
                    <Icon name={expandedHeight() ? "minimize-2" : "maximize-2"} size={10} color={token("muted-foreground")} />
                  </Button>
                  <Button
                    testID="task-wt-add-file-note"
                    class="flex-row items-center gap-1 rounded border border-primary/45 bg-primary/10 px-2 py-0.5 hover:bg-primary/20"
                    onPress={() => openFileDraft(selectedPath()!)}
                  >
                    <Icon name="message-square-plus" size={10} color={token("primary")} />
                    <Text class="text-[10px] font-medium text-primary">
                      {t("task.worktree.add_file_note")}
                    </Text>
                  </Button>
                  <Button
                    testID="task-wt-diff-close"
                    accessibilityLabel={t("common.close")}
                    class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                    onPress={() => {
                      selectedPath.set(null);
                      draftTarget.set(null);
                    }}
                  >
                    <Icon name="x" size={11} color={token("muted-foreground")} />
                  </Button>
                </View>
              </View>

              {/* Subtle Reviewer Hint */}
              <View class="border-b border-border/50 bg-muted/15 px-3 py-1">
                <Text class="text-[10px] text-muted-foreground">
                  {t("task.worktree.diff_review_hint")}
                </Text>
              </View>

              {/* Diff Body */}
              <If when={loadingPath() === selectedPath() && activeFileDiff() === null}>
                <View class="h-40 items-center justify-center">
                  <Text class="text-xs text-muted-foreground">{t("right_panel.reading_changes")}</Text>
                </View>
              </If>

              <If when={diffLoadError().length > 0}>
                <View class="p-4">
                  <Text class="text-xs text-destructive">{diffLoadError()}</Text>
                </View>
              </If>

              <If when={activeFileDiff() !== null && diffLoadError().length === 0}>
                {() => {
                  const fileDiff = () => activeFileDiff()!;
                  const hasTextSides = () =>
                    fileDiff().old_content !== undefined
                    && fileDiff().old_content !== null
                    && fileDiff().new_content !== undefined
                    && fileDiff().new_content !== null;
                  return (
                    <View class="gap-0">
                      <If when={Boolean(fileDiff().note)}>
                        <View class="border-b border-border/60 bg-warning/10 px-3 py-1.5">
                          <Text class="text-xs text-warning">
                            {t(
                              fileDiff().note === "Binary"
                                ? "right_panel.diff.binary"
                                : fileDiff().note === "TooLarge"
                                  ? "right_panel.diff.too_large"
                                  : "right_panel.diff.truncated",
                            )}
                          </Text>
                        </View>
                      </If>

                      <If when={hasTextSides() || fileDiff().diff.length > 0}>
                        <View
                          class={themeStore.classes(
                            "diff.root",
                            expandedHeight() ? "h-[640px]" : "h-[400px]",
                          )}
                        >
                          <If when={hasTextSides()}>
                            <DiffView
                              ref={(r) => { diffRef = r; }}
                              oldValue={fileDiff().old_content ?? ""}
                              newValue={fileDiff().new_content ?? ""}
                              language={fileDiff().path}
                              layout={layout()}
                              softWrap={softWrap()}
                              fontSize={12}
                              lineHeight={19}
                              classes={diffClasses()}
                              annotations={activeAnnotations()}
                              renderAnnotation={(annotation) => {
                                const item = () => reviewNotes().find((n) => n.id === annotation.id);
                                return (
                                  <View
                                    testID={`task-wt-inline-note-${annotation.id}`}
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
                                    <Button
                                      testID={`task-wt-inline-note-remove-${annotation.id}`}
                                      accessibilityLabel={t("common.remove")}
                                      class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                                      onPress={() => removeNote(annotation.id)}
                                    >
                                      <Icon name="x" size={10} color={token("muted-foreground")} />
                                    </Button>
                                  </View>
                                );
                              }}
                              renderAddAnnotation={(range) => (
                                <Button
                                  testID={`task-wt-add-note-${range.side}-${range.start}-${range.end}`}
                                  accessibilityLabel={t("task.worktree.add_line_note")}
                                  class="h-4 w-4 items-center justify-center rounded bg-primary hover:opacity-90"
                                  onPress={() => openLineDraft(range)}
                                >
                                  <Text class="text-[11px] font-bold text-primary-foreground">+</Text>
                                </Button>
                              )}
                              class="min-h-0 flex-1"
                            />
                          </If>
                          <If when={!hasTextSides() && fileDiff().diff.length > 0}>
                            <DiffView
                              ref={(r) => { diffRef = r; }}
                              patch={fileDiff().diff}
                              language={fileDiff().path}
                              layout={layout()}
                              softWrap={softWrap()}
                              fontSize={12}
                              lineHeight={19}
                              classes={diffClasses()}
                              class="min-h-0 flex-1"
                            />
                          </If>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </If>

              {/* Inline Review Note Draft Composer */}
              <If when={draftTarget() !== null}>
                <View testID="task-wt-note-composer" class="gap-2 border-t border-primary/35 bg-primary/5 p-3">
                  <View class="flex-row items-center justify-between gap-2">
                    <View class="flex-row items-center gap-1.5">
                      <Icon name="message-square-plus" size={12} color={token("primary")} />
                      <Text class="text-[11px] font-semibold text-foreground">
                        {t("task.worktree.note_composer_title")}
                      </Text>
                      <Text class="rounded bg-primary/15 px-1.5 py-0.5 font-mono text-[10px] font-medium text-primary">
                        {formatLineLocation(draftTarget()!)}
                      </Text>
                    </View>
                    <Button
                      testID="task-wt-note-cancel"
                      class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                      onPress={() => {
                        draftTarget.set(null);
                        draftBody.set("");
                      }}
                    >
                      <Icon name="x" size={11} color={token("muted-foreground")} />
                    </Button>
                  </View>

                  <If when={Boolean(draftTarget()!.snippet)}>
                    <View class="rounded-md border border-border/70 bg-background/80 px-2.5 py-1.5">
                      <Text style={{ numberOfLines: 4 }} class="font-mono text-[10px] leading-4 text-muted-foreground">
                        {draftTarget()!.snippet}
                      </Text>
                    </View>
                  </If>

                  <View class="flex-row items-center gap-2">
                    <Input
                      testID="task-wt-note-input"
                      autoFocus
                      value={draftBody()}
                      onChange={({ value }) => draftBody.set(value)}
                      onSubmit={addDraftNote}
                      placeholder={t("task.worktree.note_placeholder")}
                      class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2.5 py-1.5 text-xs text-foreground"
                    />
                    <Button
                      testID="task-wt-note-add"
                      disabled={draftBody().trim().length === 0}
                      class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                      onPress={addDraftNote}
                    >
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t("task.worktree.add_note_btn")}
                      </Text>
                    </Button>
                  </View>
                </View>
              </If>
            </View>
          </If>

          {/* Pending Review Notes Batch Tray */}
          <If when={reviewNotes().length > 0}>
            <View testID="task-worktree-review-tray" class="gap-2 rounded-lg border border-warning/40 bg-warning/8 p-3">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <View class="flex-row items-center gap-1.5">
                  <Icon name="message-square" size={12} color={token("warning")} />
                  <Text class="text-xs font-semibold text-foreground">
                    {t("task.worktree.pending_notes_title", { count: reviewNotes().length })}
                  </Text>
                </View>
                <View class="flex-row items-center gap-1.5">
                  <Button
                    testID="task-wt-review-clear"
                    disabled={sendingReview()}
                    class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-muted disabled:opacity-40"
                    onPress={() => reviewNotes.set([])}
                  >
                    <Text class="text-[11px] text-muted-foreground">{t("task.worktree.clear_notes")}</Text>
                  </Button>
                  <Button
                    testID="task-wt-review-send"
                    disabled={sendingReview() || props.worktreeBusy()}
                    class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
                    onPress={() => void submitAllNotes()}
                  >
                    <Icon name="send" size={11} color={token("primary-foreground")} />
                    <Text class="text-[11px] font-medium text-primary-foreground">
                      {props.canWakeSession()
                        ? t("task.worktree.send_review_to_agent", { count: reviewNotes().length })
                        : t("task.worktree.post_review_comment", { count: reviewNotes().length })}
                    </Text>
                  </Button>
                </View>
              </View>

              <View class="gap-1.5">
                <Each of={reviewNotes()} key={(n) => n.id}>
                  {(note) => (
                    <View
                      testID={`task-wt-queued-note-${note().id}`}
                      class="flex-row items-start justify-between gap-2 rounded-md border border-border/70 bg-background/90 px-2.5 py-1.5"
                    >
                      <Button
                        class="min-w-0 flex-1 items-start gap-0.5 text-left"
                        onPress={() => void selectFile(note().path)}
                      >
                        <Text class="font-mono text-[10px] font-semibold text-primary">
                          {formatLineLocation(note())}
                        </Text>
                        <Text style={{ numberOfLines: 2 }} class="text-xs text-foreground">
                          {note().body}
                        </Text>
                      </Button>
                      <Button
                        testID={`task-wt-queued-note-remove-${note().id}`}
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
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}
