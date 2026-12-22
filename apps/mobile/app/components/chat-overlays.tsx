import { Scroll, Text, View, signal, token } from "nsh";
import { Button, DiffView, Input, Sheet } from "nsh/base";
import {
  changeTotals,
  formatDuration,
  sessionWorkspacePath,
  t,
  taskStatusLabel,
  type EditDiff,
  type JobStatus,
  type JobSummary,
  type PluginScope,
  type QueueItem,
  type TodoItem,
} from "../../../../packages/client-core";
import type { MobileAppController } from "../connection";
import { Icon, type IconName } from "./icon";

function jobStatusIcon(status: JobStatus): { name: IconName; color: string; spin?: boolean } {
  switch (status) {
    case "queued": return { name: "clock", color: token("muted-foreground") };
    case "running": return { name: "loader-circle", color: token("info"), spin: true };
    case "completed": return { name: "circle-check", color: token("success") };
    case "failed": return { name: "circle-x", color: token("destructive") };
    case "timed_out": return { name: "circle-alert", color: token("warning") };
    case "killed": return { name: "ban", color: token("muted-foreground") };
    case "lost": return { name: "circle-alert", color: token("warning") };
  }
}

export function MobileQueuePanel(props: {
  controller: MobileAppController;
  sessionId: string;
  onEditQueued: (item: QueueItem) => void;
}) {
  const { controller, sessionId } = props;
  const { store } = controller;

  const queue = () => store.queues()[sessionId] ?? { steer: [], pending: [], paused: null, held: null };
  const allItems = () => [
    ...queue().steer.map((item) => ({ item, steer: true })),
    ...queue().pending.map((item) => ({ item, steer: false })),
  ];
  const visible = () => allItems().length > 0 || Boolean(queue().paused);

  const pausedLabel = () => {
    switch (queue().paused) {
      case "stopped": return t("queue.pause.stopped");
      case "restarted": return t("queue.pause.restarted");
      case "error": return t("queue.pause.error");
      default: return "";
    }
  };

  return (
    <If when={visible()}>
      <View
        testID="mobile-queue-panel"
        class="mx-3 mb-1.5 gap-1.5 rounded-2xl border border-border bg-tool-surface py-2"
      >
        <View class="flex-row items-center justify-between gap-2 px-3">
          <Text class="text-[11px] font-medium text-muted-foreground">
            {queue().paused ? pausedLabel() : t("mobile.chat.queue_title", { count: allItems().length })}
          </Text>
          <If when={Boolean(queue().paused)}>
            <Button
              testID="mobile-queue-resume"
              class="rounded-full bg-primary px-2.5 py-0.5"
              onPress={() => {
                controller.hapticSelect();
                store.resumeQueue();
              }}
            >
              <Text class="text-[11px] font-medium text-primary-foreground">{t("mobile.chat.queue_resume")}</Text>
            </Button>
          </If>
        </View>

        <Scroll class="max-h-28" bounces={false}>
          <View class="gap-1 px-3">
            <Each of={allItems()} key={(entry) => entry.item.id}>
              {(entry) => {
                const item = () => entry().item;
                const steer = () => entry().steer;
                return (
                  <View
                    testID={`mobile-queue-row-${item().id}`}
                    class="flex-row items-center gap-1.5 rounded-xl bg-background/70 px-2.5 py-1.5"
                  >
                    <Icon
                      name={steer() ? "send" : "list-ordered"}
                      size={13}
                      color={token("muted-foreground")}
                    />
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                      {item().text}
                    </Text>
                    <Button
                      testID={`mobile-queue-lane-${item().id}`}
                      accessibilityLabel={t(steer() ? "queue.move_to_queue" : "queue.convert_to_steer")}
                      class="h-6 w-6 items-center justify-center rounded-md"
                      onPress={() => {
                        controller.hapticSelect();
                        store.moveQueuedLane(item().id, !steer());
                      }}
                    >
                      <Icon name="arrow-right-left" size={12} color={token("muted-foreground")} />
                    </Button>
                    <Button
                      testID={`mobile-queue-send-${item().id}`}
                      accessibilityLabel={t("queue.send_now")}
                      class="h-6 w-6 items-center justify-center rounded-md"
                      onPress={() => {
                        controller.hapticImpact("light");
                        store.sendQueuedNow(item().id);
                      }}
                    >
                      <Icon name="arrow-up" size={12} color={token("foreground")} />
                    </Button>
                    <Button
                      testID={`mobile-queue-edit-${item().id}`}
                      accessibilityLabel={t("queue.edit")}
                      class="h-6 w-6 items-center justify-center rounded-md"
                      onPress={() => {
                        controller.hapticSelect();
                        props.onEditQueued(item());
                      }}
                    >
                      <Icon name="square-pen" size={12} color={token("muted-foreground")} />
                    </Button>
                    <Button
                      testID={`mobile-queue-cancel-${item().id}`}
                      accessibilityLabel={t("queue.cancel")}
                      class="h-6 w-6 items-center justify-center rounded-md"
                      onPress={() => {
                        controller.hapticSelect();
                        store.cancelQueued(item().id);
                      }}
                    >
                      <Icon name="trash" size={12} color={token("destructive")} />
                    </Button>
                  </View>
                );
              }}
            </Each>
          </View>
        </Scroll>
      </View>
    </If>
  );
}

export function MobileAuxStrip(props: {
  controller: MobileAppController;
  sessionId: string;
}) {
  const { controller, sessionId } = props;
  const { store } = controller;

  const activeSheet = signal<"todos" | "changes" | "jobs" | null>(null);
  const expandedDiffPath = signal<string | null>(null);

  const todos = (): TodoItem[] => store.todos()[sessionId] ?? [];
  const changes = (): EditDiff[] => Object.values(store.sessionChanges()[sessionId] ?? {});
  const jobs = (): JobSummary[] => store.jobs()[sessionId] ?? [];

  const doneTodos = () => todos().filter((item) => item.status === "done").length;
  const totals = () => changeTotals(changes());
  const activeJobs = () => jobs().filter((job) => job.status === "queued" || job.status === "running").length;

  const hasAny = () => todos().length > 0 || changes().length > 0 || jobs().length > 0;

  return (
    <>
      <If when={hasAny()}>
        <View testID="mobile-aux-strip" class="mx-3 mb-1.5 flex-row flex-wrap items-center gap-1.5">
          <If when={todos().length > 0}>
            <Button
              testID="mobile-aux-todos"
              class="flex-row items-center gap-1.5 rounded-full border border-border/80 bg-tool-surface px-2.5 py-1"
              onPress={() => {
                controller.hapticSelect();
                activeSheet.set("todos");
              }}
            >
              <Icon name="list-todo" size={13} color={token("muted-foreground")} />
              <Text class="text-[11px] font-medium text-muted-foreground">
                {t("tasks.todo_count", { done: doneTodos(), total: todos().length })}
              </Text>
            </Button>
          </If>

          <If when={changes().length > 0}>
            <Button
              testID="mobile-aux-changes"
              class="flex-row items-center gap-1.5 rounded-full border border-border/80 bg-tool-surface px-2.5 py-1"
              onPress={() => {
                controller.hapticSelect();
                expandedDiffPath.set(changes()[0]?.path ?? null);
                activeSheet.set("changes");
              }}
            >
              <Icon name="diff" size={13} color={token("muted-foreground")} />
              <Text class="text-[11px] font-medium text-muted-foreground">{t("tasks.changes")}</Text>
              <Text class="font-mono text-[11px] text-success">+{totals().additions}</Text>
              <Text class="font-mono text-[11px] text-destructive">-{totals().deletions}</Text>
            </Button>
          </If>

          <If when={jobs().length > 0}>
            <Button
              testID="mobile-aux-jobs"
              class="flex-row items-center gap-1.5 rounded-full border border-border/80 bg-tool-surface px-2.5 py-1"
              onPress={() => {
                controller.hapticSelect();
                activeSheet.set("jobs");
              }}
            >
              <Icon name="square-terminal" size={13} color={token("muted-foreground")} />
              <Text class="text-[11px] font-medium text-muted-foreground">{t("tasks.background_terminal")}</Text>
              <If when={activeJobs() > 0}>
                <View class="h-1.5 w-1.5 rounded-full bg-info" />
                <Text class="text-[11px] text-muted-foreground">{activeJobs()}</Text>
              </If>
            </Button>
          </If>
        </View>
      </If>

      {/* Todos Sheet */}
      <Sheet
        open={activeSheet() === "todos"}
        onOpenChange={({ open }) => {
          if (!open) activeSheet.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("tasks.todos")}
      >
        <View testID="mobile-todos-sheet" class="flex-1">
          <View class="flex-row items-center justify-between gap-2 px-5 pb-3">
            <View class="flex-row items-center gap-2">
              <Text class="text-base font-semibold text-foreground">{t("tasks.todos")}</Text>
              <Text class="text-xs text-muted-foreground">
                {t("tasks.todo_count", { done: doneTodos(), total: todos().length })}
              </Text>
            </View>
            <Button
              testID="mobile-todos-sheet-close"
              accessibilityLabel={t("mobile.chat.close")}
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => activeSheet.set(null)}
            >
              <Icon name="x" size={14} color={token("foreground")} />
            </Button>
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-2 px-5 pb-8">
              <Each of={todos()} key={(todo, idx) => `${idx}-${todo.content}-${todo.status}`}>
                {(todo) => (
                  <View class="flex-row items-start gap-2.5 rounded-xl border border-border/70 bg-background px-3 py-2.5">
                    <Icon
                      name={todo().status === "done" ? "check" : todo().status === "in_progress" ? "loader-circle" : "square"}
                      size={14}
                      class={todo().status === "in_progress" ? "mt-0.5 shrink-0 animate-spin" : "mt-0.5 shrink-0"}
                      color={token(todo().status === "done" ? "success" : todo().status === "in_progress" ? "primary" : "muted-foreground")}
                    />
                    <Text class={todo().status === "done" ? "flex-1 text-sm text-muted-foreground line-through" : "flex-1 text-sm text-foreground"}>
                      {todo().content}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </Scroll>
        </View>
      </Sheet>

      {/* Cumulative Changes Diff Sheet */}
      <Sheet
        open={activeSheet() === "changes"}
        onOpenChange={({ open }) => {
          if (!open) activeSheet.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("tasks.changes")}
      >
        <View testID="mobile-changes-sheet" class="flex-1">
          <View class="flex-row items-center justify-between gap-2 px-5 pb-3">
            <View class="flex-row items-center gap-2">
              <Text class="text-base font-semibold text-foreground">
                {t("turn.files_changed", { count: changes().length })}
              </Text>
              <Text class="font-mono text-xs text-success">+{totals().additions}</Text>
              <Text class="font-mono text-xs text-destructive">-{totals().deletions}</Text>
            </View>
            <Button
              testID="mobile-changes-sheet-close"
              accessibilityLabel={t("mobile.chat.close")}
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => activeSheet.set(null)}
            >
              <Icon name="x" size={14} color={token("foreground")} />
            </Button>
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-2 px-5 pb-8">
              <Each of={changes()} key={(file) => file.path}>
                {(file) => {
                  const open = () => expandedDiffPath() === file().path;
                  return (
                    <View class="overflow-hidden rounded-xl border border-border bg-background">
                      <Button
                        testID={`mobile-change-file-${file().path}`}
                        class="flex-row items-center gap-2 px-3 py-2.5"
                        onPress={() => {
                          controller.hapticSelect();
                          expandedDiffPath.set(open() ? null : file().path);
                        }}
                      >
                        <Icon name="file-pen" size={14} color={token("muted-foreground")} />
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                          {file().path}
                        </Text>
                        <Text class="font-mono text-xs text-success">+{file().additions}</Text>
                        <Text class="font-mono text-xs text-destructive">-{file().deletions}</Text>
                        <Icon name={open() ? "chevron-down" : "chevron-right"} size={13} color={token("muted-foreground")} />
                      </Button>
                      <If when={open() && Boolean(file().unified_diff)}>
                        <View class="h-64 border-t border-border bg-tool-surface">
                          <DiffView
                            patch={file().unified_diff}
                            language={file().path}
                            layout="unified"
                            softWrap
                            lineNumbers
                            fontSize={12}
                            lineHeight={18}
                            classes={{
                              gutter: "bg-tool-surface",
                              lineAdded: "bg-diff-added",
                              lineDeleted: "bg-diff-deleted",
                              wordAdded: "bg-diff-added-word",
                              wordDeleted: "bg-diff-deleted-word",
                              indicatorAdded: "bg-success",
                              indicatorDeleted: "bg-destructive",
                              separator: "bg-muted text-muted-foreground",
                              fileHeader: "bg-secondary text-secondary-foreground",
                            }}
                            class="h-full w-full"
                          />
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </Scroll>
        </View>
      </Sheet>

      {/* Background Jobs Sheet */}
      <Sheet
        open={activeSheet() === "jobs"}
        onOpenChange={({ open }) => {
          if (!open) activeSheet.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("tasks.background_terminal")}
      >
        <View testID="mobile-jobs-sheet" class="flex-1">
          <View class="flex-row items-center justify-between gap-2 px-5 pb-3">
            <Text class="text-base font-semibold text-foreground">{t("tasks.background_terminal")}</Text>
            <Button
              testID="mobile-jobs-sheet-close"
              accessibilityLabel={t("mobile.chat.close")}
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => activeSheet.set(null)}
            >
              <Icon name="x" size={14} color={token("foreground")} />
            </Button>
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-2 px-5 pb-8">
              <Each of={jobs()} key={(job) => job.id}>
                {(job) => {
                  const icon = () => jobStatusIcon(job().status);
                  const duration = () => formatDuration(Math.max(0, (job().ended_at_ms ?? Date.now()) - job().started_at_ms));
                  return (
                    <View class="gap-1 rounded-xl border border-border bg-background px-3 py-2.5">
                      <View class="flex-row items-center gap-2">
                        <Icon
                          name={icon().name}
                          size={14}
                          color={icon().color}
                          class={icon().spin ? "shrink-0 animate-spin" : "shrink-0"}
                        />
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                          {job().command}
                        </Text>
                        <Text class="shrink-0 font-mono text-[11px] text-muted-foreground">{duration()}</Text>
                      </View>
                      <Text class="pl-6 text-[11px] text-muted-foreground">{taskStatusLabel(job().status)}</Text>
                    </View>
                  );
                }}
              </Each>
            </View>
          </Scroll>
        </View>
      </Sheet>
    </>
  );
}

export function MobileAttachSheet(props: {
  controller: MobileAppController;
  sessionId: string;
  open: () => boolean;
  onOpenChange: (open: boolean) => void;
  onPickPhoto: () => void;
  onSelectSkill: (name: string) => void;
  onSelectFile: (path: string) => void;
  onSelectExpert?: (botId: string) => void;
  onCompact: () => void;
}) {
  const { controller, sessionId } = props;
  const { store } = controller;

  const mode = signal<"menu" | "skills" | "files" | "experts">("menu");
  const skillQuery = signal("");
  const fileQuery = signal("");
  let fileTimer: ReturnType<typeof setTimeout> | undefined;

  const sessionMeta = () => store.sessions().find((s) => s.id === sessionId);
  const skillScope = (): PluginScope => {
    const meta = sessionMeta();
    if (!meta || meta.global) return "user";
    const path = sessionWorkspacePath(meta);
    return path ? { project: { workspace: path } } : "user";
  };

  const availableSkills = () => {
    const q = skillQuery().trim().toLowerCase();
    const snapshot = store.skillSnapshot(skillScope()) ?? store.skillSnapshot("user");
    const trusted = snapshot?.skills.project_trusted ?? false;
    const byName = new Map<string, { name: string; description: string }>();
    for (const skill of snapshot?.skills.skills ?? []) {
      if (!skill.enabled) continue;
      if (skill.scope !== "user" && !trusted) continue;
      byName.set(skill.name, {
        name: skill.name,
        description: skill.description || t("settings.skills.no_description"),
      });
    }
    return [...byName.values()]
      .filter((item) => !q || item.name.toLowerCase().includes(q) || item.description.toLowerCase().includes(q))
      .sort((a, b) => a.name.localeCompare(b.name));
  };

  const fileMatches = () => store.fileSearchResults().results;

  const close = () => {
    mode.set("menu");
    skillQuery.set("");
    fileQuery.set("");
    props.onOpenChange(false);
  };

  const triggerFileSearch = (q: string) => {
    fileQuery.set(q);
    if (fileTimer) clearTimeout(fileTimer);
    fileTimer = setTimeout(() => {
      store.searchFiles(q);
    }, 120);
  };

  return (
    <Sheet
      open={props.open()}
      onOpenChange={({ open }) => {
        if (!open) close();
        else props.onOpenChange(true);
      }}
      side="bottom"
      closeOnSwipe
      detents={["medium", "large"]}
      grabber
      grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
      backdropClass="bg-black/50"
      popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
      accessibilityLabel={t("mobile.chat.attach_menu")}
    >
      {/* Main Menu View */}
      <If when={mode() === "menu"}>
        <View testID="mobile-attach-sheet" class="gap-3 px-5 pb-6">
          <Text class="text-base font-semibold text-foreground">{t("mobile.chat.attach_menu")}</Text>
          <View class="gap-2">
            <Button
              testID="mobile-attach-pick-photo"
              class="flex-row items-center gap-3 rounded-2xl border border-border bg-background px-3.5 py-3"
              onPress={() => {
                controller.hapticSelect();
                close();
                props.onPickPhoto();
              }}
            >
              <View class="h-9 w-9 items-center justify-center rounded-xl bg-muted">
                <Icon name="image" size={18} color={token("foreground")} />
              </View>
              <View class="min-w-0 flex-1">
                <Text class="text-sm font-medium text-foreground">{t("mobile.chat.attach_photo")}</Text>
                <Text class="text-xs text-muted-foreground">{t("mobile.chat.attach_photo_desc")}</Text>
              </View>
              <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
            </Button>

            <Button
              testID="mobile-attach-pick-skill"
              class="flex-row items-center gap-3 rounded-2xl border border-border bg-background px-3.5 py-3"
              onPress={() => {
                controller.hapticSelect();
                void store.refreshSkills(skillScope()).catch(() => {});
                mode.set("skills");
              }}
            >
              <View class="h-9 w-9 items-center justify-center rounded-xl bg-muted">
                <Icon name="sparkles" size={18} color={token("foreground")} />
              </View>
              <View class="min-w-0 flex-1">
                <Text class="text-sm font-medium text-foreground">{t("mobile.chat.attach_skill")}</Text>
                <Text class="text-xs text-muted-foreground">{t("mobile.chat.attach_skill_desc")}</Text>
              </View>
              <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
            </Button>

            <Button
              testID="mobile-attach-pick-file"
              class="flex-row items-center gap-3 rounded-2xl border border-border bg-background px-3.5 py-3"
              onPress={() => {
                controller.hapticSelect();
                store.searchFiles("");
                mode.set("files");
              }}
            >
              <View class="h-9 w-9 items-center justify-center rounded-xl bg-muted">
                <Icon name="file-text" size={18} color={token("foreground")} />
              </View>
              <View class="min-w-0 flex-1">
                <Text class="text-sm font-medium text-foreground">{t("mobile.chat.attach_file")}</Text>
                <Text class="text-xs text-muted-foreground">{t("mobile.chat.attach_file_desc")}</Text>
              </View>
              <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
            </Button>

            <If when={Boolean(props.onSelectExpert) && !sessionMeta()?.bot_id && store.bots().length > 0}>
              <Button
                testID="mobile-attach-pick-expert"
                class="flex-row items-center gap-3 rounded-2xl border border-border bg-background px-3.5 py-3"
                onPress={() => {
                  controller.hapticSelect();
                  mode.set("experts");
                }}
              >
                <View class="h-9 w-9 items-center justify-center rounded-xl bg-muted">
                  <Icon name="bot" size={18} color={token("primary")} />
                </View>
                <View class="min-w-0 flex-1">
                  <Text class="text-sm font-medium text-foreground">{t("mobile.chat.attach_expert")}</Text>
                  <Text class="text-xs text-muted-foreground">{t("mobile.chat.attach_expert_desc")}</Text>
                </View>
                <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
              </Button>
            </If>

            <Button
              testID="mobile-attach-compact"
              class="flex-row items-center gap-3 rounded-2xl border border-border bg-background px-3.5 py-3"
              onPress={() => {
                controller.hapticSelect();
                close();
                props.onCompact();
              }}
            >
              <View class="h-9 w-9 items-center justify-center rounded-xl bg-muted">
                <Icon name="minimize-2" size={18} color={token("foreground")} />
              </View>
              <View class="min-w-0 flex-1">
                <Text class="text-sm font-medium text-foreground">{t("mobile.chat.compact")}</Text>
              </View>
              <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
            </Button>
          </View>
        </View>
      </If>

      {/* Skills Picker View */}
      <If when={mode() === "skills"}>
        <View testID="mobile-skill-picker" class="flex-1 gap-3">
          <View class="flex-row items-center gap-2 px-5">
            <Button
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => mode.set("menu")}
            >
              <Icon name="chevron-left" size={16} color={token("foreground")} />
            </Button>
            <Text class="text-base font-semibold text-foreground">{t("mobile.chat.attach_skill")}</Text>
          </View>
          <View class="px-5">
            <Input
              testID="mobile-skill-search"
              value={skillQuery()}
              placeholder={t("mobile.chat.search_skills")}
              onChange={({ value }) => skillQuery.set(value)}
              class="rounded-xl border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-1.5 px-5 pb-8">
              <If when={availableSkills().length === 0}>
                <Text class="py-8 text-center text-xs text-muted-foreground">{t("mobile.chat.no_skills")}</Text>
              </If>
              <Each of={availableSkills()} key={(s) => s.name}>
                {(skill) => (
                  <Button
                    testID={`mobile-skill-item-${skill().name}`}
                    class="gap-0.5 rounded-xl border border-border bg-background px-3.5 py-2.5"
                    onPress={() => {
                      controller.hapticSelect();
                      const name = skill().name;
                      close();
                      props.onSelectSkill(name);
                    }}
                  >
                    <View class="flex-row items-center gap-1.5">
                      <Icon name="sparkles" size={13} color={token("primary")} />
                      <Text class="text-sm font-medium text-foreground">{`/${skill().name}`}</Text>
                    </View>
                    <Text style={{ numberOfLines: 2 }} class="text-xs text-muted-foreground">
                      {skill().description}
                    </Text>
                  </Button>
                )}
              </Each>
            </View>
          </Scroll>
        </View>
      </If>

      {/* Workspace Files Picker View */}
      <If when={mode() === "files"}>
        <View testID="mobile-file-picker" class="flex-1 gap-3">
          <View class="flex-row items-center gap-2 px-5">
            <Button
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => mode.set("menu")}
            >
              <Icon name="chevron-left" size={16} color={token("foreground")} />
            </Button>
            <Text class="text-base font-semibold text-foreground">{t("mobile.chat.attach_file")}</Text>
          </View>
          <View class="px-5">
            <Input
              testID="mobile-file-search"
              value={fileQuery()}
              placeholder={t("mobile.chat.search_files")}
              onChange={({ value }) => triggerFileSearch(value)}
              class="rounded-xl border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-1.5 px-5 pb-8">
              <If when={fileMatches().length === 0}>
                <Text class="py-8 text-center text-xs text-muted-foreground">{t("mobile.chat.no_files")}</Text>
              </If>
              <Each of={fileMatches()} key={(path) => path}>
                {(path) => (
                  <Button
                    testID={`mobile-file-item-${path()}`}
                    class="flex-row items-center gap-2 rounded-xl border border-border bg-background px-3 py-2.5"
                    onPress={() => {
                      controller.hapticSelect();
                      const picked = path();
                      close();
                      props.onSelectFile(picked);
                    }}
                  >
                    <Icon name="file-text" size={14} color={token("muted-foreground")} />
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                      {path()}
                    </Text>
                  </Button>
                )}
              </Each>
            </View>
          </Scroll>
        </View>
      </If>

      {/* Expert Bot Picker Sub-view */}
      <If when={mode() === "experts"}>
        <View class="h-[340px] gap-2.5">
          <View class="flex-row items-center gap-2 px-5">
            <Button
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => mode.set("menu")}
            >
              <Icon name="chevron-left" size={15} color={token("foreground")} />
            </Button>
            <Text class="flex-1 text-base font-semibold text-foreground">{t("mobile.chat.attach_expert")}</Text>
          </View>
          <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
            <View class="gap-1.5 px-5 pb-8">
              <Each of={store.bots()} key={(b) => b.bot_id}>
                {(bot) => (
                  <Button
                    testID={`mobile-expert-item-${bot().bot_id}`}
                    class="flex-row items-center gap-2.5 rounded-xl border border-border bg-background px-3 py-2.5"
                    onPress={() => {
                      controller.hapticSelect();
                      const picked = bot().bot_id;
                      close();
                      props.onSelectExpert?.(picked);
                    }}
                  >
                    <Icon name="bot" size={15} color={token("primary")} />
                    <View class="min-w-0 flex-1">
                      <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">
                        {`@${bot().name}`}
                      </Text>
                      <If when={(bot().description || "").length > 0}>
                        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">
                          {bot().description}
                        </Text>
                      </If>
                    </View>
                  </Button>
                )}
              </Each>
            </View>
          </Scroll>
        </View>
      </If>
    </Sheet>
  );
}
