import { Buffer } from "buffer";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import {
  Clipboard,
  effect,
  Image,
  type PasteEvent,
  Picker,
  Scroll,
  signal,
  Text,
  token,
  Video,
  View,
} from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { t, type MessageKey } from "../i18n";
import type {
  TeamChannel,
  Task,
  TaskAttachment,
  TaskExecutionMode,
  TaskStatus,
} from "../protocol";
import { errorMessage } from "../protocol";
import { sessionWorkspacePath, type UiContext } from "../ui-context";
import { BotAvatar } from "./bot-avatar";
import { DirectoryPicker } from "./directory-picker";
import { Icon } from "./icon";
import { ImageViewer } from "./image-viewer";
import { Segmented } from "./segmented";
import { TaskMarkdownEditor } from "./task-markdown-editor";

export const TASK_STATUS_ORDER: TaskStatus[] = [
  "todo",
  "in_progress",
  "in_review",
  "done",
  "blocked",
];

export const ALL_TASK_STATUSES: TaskStatus[] = [
  "todo",
  "in_progress",
  "in_review",
  "blocked",
  "done",
  "cancelled",
];

export function nextTaskStatus(current: TaskStatus): TaskStatus {
  const idx = TASK_STATUS_ORDER.indexOf(current);
  return TASK_STATUS_ORDER[(idx + 1) % TASK_STATUS_ORDER.length] ?? "todo";
}

export function taskStatusLabelKey(status: TaskStatus): MessageKey {
  switch (status) {
    case "todo":
      return "task.status.todo";
    case "in_progress":
      return "task.status.in_progress";
    case "in_review":
      return "task.status.in_review";
    case "blocked":
      return "task.status.blocked";
    case "done":
      return "task.status.done";
    case "cancelled":
      return "task.status.cancelled";
  }
}

export function taskStatusClass(status: TaskStatus): string {
  switch (status) {
    case "done":
      return "border-success/35 bg-success/10 text-success";
    case "in_review":
      return "border-warning/40 bg-warning/15 text-warning";
    case "in_progress":
      return "border-primary/40 bg-primary/15 text-primary";
    case "blocked":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    default:
      return "border-border/70 bg-muted/60 text-muted-foreground";
  }
}

export function taskRefLabel(task: Task): string {
  return task.number && task.number > 0 ? `#${task.number}` : `[task:${task.task_id}]`;
}

export function isTaskDependencySatisfied(status: TaskStatus): boolean {
  return status === "in_review" || status === "done";
}

export function unsatisfiedDepLabelsForTask(task: Task, channelTasks: readonly Task[]): string[] {
  const deps = task.depends_on ?? [];
  if (deps.length === 0) return [];
  const pending: string[] = [];
  for (const depId of deps) {
    const target = channelTasks.find((candidate) => candidate.task_id === depId);
    if (target && !isTaskDependencySatisfied(target.status)) {
      pending.push(target.number && target.number > 0 ? `#${target.number}` : target.title);
    }
  }
  return pending;
}

export function formatAttachmentSize(bytes: number): string {
  if (!bytes || bytes < 1024) return `${Math.max(0, bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function filePathToUrl(path: string): string {
  const normalized = path.replace(/\\/g, "/");
  if (/^[a-zA-Z]:\//.test(normalized)) {
    return `file:///${encodeURI(normalized)}`;
  }
  return `file://${encodeURI(normalized)}`;
}

export async function pickAndUploadTaskAttachments(
  store: UiContext["store"],
  onAdded: (attachments: TaskAttachment[]) => void,
  onError?: (message: string) => void,
): Promise<void> {
  try {
    const picked = await Picker.pickFiles({
      multiple: true,
      limit: 10,
      maxSize: 32 * 1024 * 1024,
    });
    if (!picked || picked.length === 0) return;
    const uploaded: TaskAttachment[] = [];
    for (const item of picked) {
      if (item.status !== "read" || !item.file) {
        onError?.(t("task.attachment.too_large", { name: item.name }));
        continue;
      }
      const buffer = await item.file.arrayBuffer();
      const base64 = Buffer.from(new Uint8Array(buffer)).toString("base64");
      const saved = await store.uploadTaskAttachment(
        item.name || item.file.name || "attachment",
        item.type || item.file.type || "application/octet-stream",
        base64,
      );
      uploaded.push(saved);
    }
    if (uploaded.length > 0) {
      onAdded(uploaded);
    }
  } catch (err) {
    onError?.(errorMessage(err));
  }
}

export const MAX_TASK_ATTACHMENT_BYTES = 32 * 1024 * 1024;

function decodeFileUri(uri: string): string {
  try {
    return decodeURIComponent(uri.replace(/^file:\/\//, "").replace(/^\/(?=[A-Za-z]:)/, ""));
  } catch {
    return uri.replace(/^file:\/\//, "").replace(/^\/(?=[A-Za-z]:)/, "");
  }
}

export async function handleTaskPasteEvent(
  store: UiContext["store"],
  event: PasteEvent,
  onAdded: (attachments: TaskAttachment[]) => void,
  onError?: (message: string) => void,
): Promise<void> {
  const uploaded: TaskAttachment[] = [];
  for (const oversized of event.tooLarge ?? []) {
    onError?.(t("task.attachment.too_large", { name: oversized.name }));
  }
  const uploadedImages = new Set<string>();
  for (const file of event.files ?? []) {
    try {
      const buffer = await file.arrayBuffer();
      const mime = file.type || "image/png";
      const ext = mime.includes("jpeg") ? "jpg" : mime.includes("webp") ? "webp" : mime.includes("gif") ? "gif" : "png";
      const name = file.name || `pasted-${Date.now().toString(36)}.${ext}`;
      const base64 = Buffer.from(new Uint8Array(buffer)).toString("base64");
      const saved = await store.uploadTaskAttachment(name, mime, base64);
      uploaded.push(saved);
      if (mime.startsWith("image/")) uploadedImages.add(name.toLowerCase());
    } catch (err) {
      onError?.(errorMessage(err));
    }
  }
  for (const uri of event.uris ?? []) {
    const path = decodeFileUri(uri);
    if (!path) continue;
    const isDuplicateImage = uploadedImages.size > 0 && /\.(avif|bmp|gif|heic|heif|ico|jpe?g|png|svg|tiff?|webp)$/i.test(path);
    if (isDuplicateImage) continue;
    try {
      const saved = await store.importTaskAttachmentPath(path);
      uploaded.push(saved);
    } catch (err) {
      onError?.(errorMessage(err));
    }
  }
  if (uploaded.length > 0) {
    onAdded(uploaded);
  }
}

export async function handleTaskFileDrop(
  store: UiContext["store"],
  event: {
    uris: string[];
    files: Array<{ file: File | null; name: string; type: string; size: number; status: "read" | "tooLarge" }>;
  },
  onAdded: (attachments: TaskAttachment[]) => void,
  onError?: (message: string) => void,
): Promise<void> {
  const uploaded: TaskAttachment[] = [];
  const handledNames = new Set<string>();
  for (const item of event.files ?? []) {
    if (item.status !== "read" || !item.file) {
      onError?.(t("task.attachment.too_large", { name: item.name }));
      continue;
    }
    try {
      const buffer = await item.file.arrayBuffer();
      const name = item.name || item.file.name || "attachment";
      const mime = item.type || item.file.type || "application/octet-stream";
      const base64 = Buffer.from(new Uint8Array(buffer)).toString("base64");
      const saved = await store.uploadTaskAttachment(name, mime, base64);
      uploaded.push(saved);
      handledNames.add(name.toLowerCase());
    } catch (err) {
      onError?.(errorMessage(err));
    }
  }
  if (handledNames.size === 0) {
    for (const uri of event.uris ?? []) {
      const path = decodeFileUri(uri);
      if (!path) continue;
      try {
        const saved = await store.importTaskAttachmentPath(path);
        uploaded.push(saved);
      } catch (err) {
        onError?.(errorMessage(err));
      }
    }
  }
  if (uploaded.length > 0) {
    onAdded(uploaded);
  }
}

export async function pasteImageTaskAttachment(
  store: UiContext["store"],
  onAdded: (attachment: TaskAttachment) => void,
  onError?: (message: string) => void,
): Promise<void> {
  try {
    const img = await Clipboard.readImage();
    if (!img) {
      onError?.(t("task.attachment.no_clipboard_image"));
      return;
    }
    const resp = await fetch(img.url);
    const buffer = await resp.arrayBuffer();
    const mime = resp.headers.get("content-type") || "image/png";
    const ext = mime.includes("jpeg") ? "jpg" : mime.includes("webp") ? "webp" : "png";
    const base64 = Buffer.from(new Uint8Array(buffer)).toString("base64");
    const saved = await store.uploadTaskAttachment(
      `screenshot-${Date.now().toString(36)}.${ext}`,
      mime,
      base64,
    );
    onAdded(saved);
  } catch (err) {
    onError?.(errorMessage(err));
  }
}

export function TaskAttachmentGallery(props: UiContext & {
  attachments: () => TaskAttachment[];
  removable?: boolean;
  onRemove?: (attachmentId: string) => void;
  testIDPrefix?: string;
}) {
  const viewerState = signal<{ images: Array<{ src: string; label: string }>; index: number } | null>(null);
  const images = () => props.attachments().filter((att) => att.kind === "image");
  const videos = () => props.attachments().filter((att) => att.kind === "video");
  const files = () => props.attachments().filter((att) => att.kind === "file");

  const openLightbox = (index: number) => {
    const entries = images()
      .map((att) => ({
        src: props.store.taskAttachmentDataUrl(att.path, att.mime),
        label: att.name,
      }))
      .filter((entry) => Boolean(entry.src));
    if (entries.length > 0) {
      viewerState.set({ images: entries, index: Math.min(index, entries.length - 1) });
    }
  };

  return (
    <If when={props.attachments().length > 0}>
      <View class="gap-2">
        <If when={images().length > 0}>
          <View class="flex-row flex-wrap gap-2">
            <Each of={images()} key={(att) => att.attachment_id}>
              {(att, idx) => {
                const src = () => props.store.taskAttachmentDataUrl(att().path, att().mime);
                return (
                  <View
                    testID={`${props.testIDPrefix ?? "task-att"}-${att().attachment_id}`}
                    class="relative overflow-hidden rounded-lg border border-border bg-muted/40"
                    style={{ width: 120, height: 84 }}
                  >
                    <Button
                      class="h-full w-full items-center justify-center"
                      onPress={() => openLightbox(idx())}
                    >
                      <If
                        when={Boolean(src())}
                        else={
                          <View class="items-center gap-1 px-2">
                            <Icon name="image" size={16} color={token("muted-foreground")} />
                            <Text style={{ numberOfLines: 1 }} class="text-[10px] text-muted-foreground">
                              {att().name}
                            </Text>
                          </View>
                        }
                      >
                        <Image
                          src={src()}
                          style={{ objectFit: "cover", width: 120, height: 84 }}
                        />
                      </If>
                    </Button>
                    <If when={Boolean(props.removable && props.onRemove)}>
                      <Button
                        testID={`remove-att-${att().attachment_id}`}
                        accessibilityLabel={t("common.remove")}
                        class="absolute right-1 top-1 h-5 w-5 items-center justify-center rounded-full bg-background/85 hover:bg-destructive"
                        onPress={() => props.onRemove?.(att().attachment_id)}
                      >
                        <Icon name="x" size={10} color={token("foreground")} />
                      </Button>
                    </If>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>

        <If when={videos().length > 0}>
          <View class="gap-2">
            <Each of={videos()} key={(att) => att.attachment_id}>
              {(att) => (
                <View
                  testID={`${props.testIDPrefix ?? "task-att"}-${att().attachment_id}`}
                  class="max-w-md overflow-hidden rounded-lg border border-border bg-card"
                >
                  <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-2.5 py-1.5">
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Icon name="film" size={12} color={token("primary")} />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                        {att().name}
                      </Text>
                      <Text class="shrink-0 text-[10px] text-muted-foreground">
                        {formatAttachmentSize(att().size_bytes)}
                      </Text>
                    </View>
                    <If when={Boolean(props.removable && props.onRemove)}>
                      <Button
                        testID={`remove-att-${att().attachment_id}`}
                        accessibilityLabel={t("common.remove")}
                        class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                        onPress={() => props.onRemove?.(att().attachment_id)}
                      >
                        <Icon name="x" size={11} color={token("muted-foreground")} />
                      </Button>
                    </If>
                  </View>
                  <Video
                    src={filePathToUrl(att().path)}
                    controls
                    paused
                    style={{ width: "100%", height: 196 }}
                  />
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={files().length > 0}>
          <View class="flex-row flex-wrap gap-1.5">
            <Each of={files()} key={(att) => att.attachment_id}>
              {(att) => {
                const copyKey = () => `att-copy-${att().attachment_id}`;
                const copied = () => props.store.copiedItems()[copyKey()] ?? false;
                return (
                  <View
                    testID={`${props.testIDPrefix ?? "task-att"}-${att().attachment_id}`}
                    class="flex-row items-center gap-1.5 rounded-lg border border-border bg-background/80 px-2.5 py-1.5"
                  >
                    <Icon name="file-text" size={13} color={token("primary")} />
                    <View class="min-w-0">
                      <Text style={{ numberOfLines: 1 }} class="max-w-44 text-xs font-medium text-foreground">
                        {att().name}
                      </Text>
                      <Text class="text-[10px] text-muted-foreground">
                        {formatAttachmentSize(att().size_bytes)}
                      </Text>
                    </View>
                    <Button
                      accessibilityLabel={t("sidebar.copy_path")}
                      class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                      onPress={() => {
                        void Clipboard.writeText(att().path).then(() => props.store.markCopied(copyKey()));
                      }}
                    >
                      <Icon
                        name={copied() ? "check" : "copy"}
                        size={11}
                        color={token(copied() ? "success" : "muted-foreground")}
                      />
                    </Button>
                    <If when={Boolean(props.removable && props.onRemove)}>
                      <Button
                        testID={`remove-att-${att().attachment_id}`}
                        accessibilityLabel={t("common.remove")}
                        class="h-5 w-5 items-center justify-center rounded hover:bg-muted"
                        onPress={() => props.onRemove?.(att().attachment_id)}
                      >
                        <Icon name="x" size={11} color={token("muted-foreground")} />
                      </Button>
                    </If>
                  </View>
                );
              }}
            </Each>
          </View>
        </If>

        <If when={viewerState()}>
          {(viewer) => (
            <ImageViewer
              images={viewer().images}
              index={viewer().index}
              onIndexChange={(index) =>
                viewerState.update((cur) => (cur ? { ...cur, index } : null))
              }
              onClose={() => viewerState.set(null)}
            />
          )}
        </If>
      </View>
    </If>
  );
}

export function shortTaskWorkspaceName(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || normalized;
}

export function TaskDialog(props: UiContext & {
  open: boolean;
  defaultChannelId?: string | null;
  defaultWorkspaceCwd?: string | null;
  defaultTitle?: string | null;
  defaultDescription?: string | null;
  defaultAssigneeBotId?: string | null;
  defaultThreadId?: string | null;
  defaultStatus?: TaskStatus;
  editingTask?: Task | null;
  onClose: () => void;
  onSaved?: (task: Task) => void;
}) {
  const { store } = props;
  const title = signal("");
  const description = signal("");
  const channelId = signal("");
  const workspaceCwd = signal<string>("");
  const workspacePickerOpen = signal(false);
  const executionMode = signal<TaskExecutionMode>("local");
  const baseBranch = signal("");
  const assigneeBotId = signal<string | null>(null);
  const parentTaskId = signal<string | null>(null);
  const dependsOn = signal<string[]>([]);
  const attachments = signal<TaskAttachment[]>([]);
  const startMode = signal<"ready" | "backlog">("backlog");
  const submitting = signal(false);
  const error = signal("");

  const channels = (): TeamChannel[] => store.teamChannels();
  const selectedChannel = () => (channelId() ? (channels().find((ch) => ch.channel_id === channelId()) ?? null) : null);
  const assigneeCandidates = () => {
    const ch = selectedChannel();
    if (ch) {
      return ch.member_bot_ids.map((id) => store.botById(id) ?? { bot_id: id, name: id, avatar: null });
    }
    return store.bots();
  };
  const knownWorkspaces = (): string[] => {
    const seen = new Set<string>();
    const list: string[] = [];
    const push = (raw?: string | null) => {
      const cleaned = raw?.trim() ?? "";
      if (!cleaned || cleaned === "." || seen.has(cleaned)) return;
      seen.add(cleaned);
      list.push(cleaned);
    };
    push(workspaceCwd());
    push(store.activeWorkspacePath());
    for (const ws of store.workspaces()) {
      if (!ws.hidden && !ws.remote_device_id) push(ws.path);
    }
    for (const session of store.sessions()) {
      if (!session.global && !session.bot_id && !session.remote_device_id && session.cwd) {
        push(sessionWorkspacePath(session));
      }
    }
    return list.slice(0, 8);
  };
  const channelTasks = (): Task[] => store.tasks()[channelId()] ?? [];
  const selfTaskId = () => props.editingTask?.task_id ?? null;
  const selectableChannelTasks = () =>
    channelTasks().filter((item) => item.task_id !== selfTaskId());
  const depCandidates = () =>
    selectableChannelTasks().filter((item) => item.task_id !== parentTaskId());

  let hydrateSeq = 0;
  effect(() => {
    if (!props.open) return;
    const seq = ++hydrateSeq;
    const editing = props.editingTask ?? null;
    const defaultTitle = props.defaultTitle;
    const defaultDescription = props.defaultDescription;
    const defaultChannelId = props.defaultChannelId;
    const defaultWorkspaceCwd = props.defaultWorkspaceCwd;
    const defaultAssigneeBotId = props.defaultAssigneeBotId;
    const filterVal = store.tasksWorkspaceChannelFilter();
    const fallbackChannel = defaultChannelId !== undefined && defaultChannelId !== null
      ? defaultChannelId
      : store.activeTeamChannelId()
        || (filterVal !== "all" && filterVal !== "standalone" ? filterVal : "");
    const activeCwd = store.activeWorkspacePath();
    const fallbackCwd = defaultWorkspaceCwd !== undefined && defaultWorkspaceCwd !== null
      ? defaultWorkspaceCwd
      : store.tasksWorkspaceCwdFilter() !== "all"
        ? store.tasksWorkspaceCwdFilter()
        : (!fallbackChannel && store.workMode() === "project" && activeCwd
          ? activeCwd
          : "");
    const ch = fallbackChannel ? store.teamChannels().find((c) => c.channel_id === fallbackChannel) : null;
    const defaultAssignee = defaultAssigneeBotId !== undefined
      ? defaultAssigneeBotId
      : (ch ? (ch.lead_bot_id ?? ch.member_bot_ids[0] ?? null) : null);
    queueMicrotask(() => {
      if (seq !== hydrateSeq) return;
      if (editing) {
        title.set(editing.title);
        description.set(editing.description ?? "");
        channelId.set(editing.channel_id ?? "");
        workspaceCwd.set(editing.workspace_cwd ?? "");
        executionMode.set(editing.execution_mode ?? "local");
        baseBranch.set(editing.base_branch ?? "");
        assigneeBotId.set(editing.assignee_bot_id ?? null);
        parentTaskId.set(editing.parent_task_id ?? null);
        dependsOn.set([...(editing.depends_on ?? [])]);
        attachments.set([...(editing.attachments ?? [])]);
        startMode.set("backlog");
      } else {
        title.set(defaultTitle?.trim() ?? "");
        description.set(defaultDescription?.trim() ?? "");
        channelId.set(fallbackChannel);
        workspaceCwd.set(fallbackCwd);
        executionMode.set("local");
        baseBranch.set("");
        assigneeBotId.set(defaultAssignee ?? null);
        parentTaskId.set(null);
        dependsOn.set([]);
        attachments.set([]);
        startMode.set("backlog");
      }
      workspacePickerOpen.set(false);
      submitting.set(false);
      error.set("");
    });
  });

  const selectChannel = (nextCid: string) => {
    if (nextCid === channelId()) return;
    channelId.set(nextCid);
    parentTaskId.set(null);
    dependsOn.set([]);
    if (!nextCid) return;
    const ch = channels().find((c) => c.channel_id === nextCid);
    if (ch && (!assigneeBotId() || !ch.member_bot_ids.includes(assigneeBotId()!))) {
      assigneeBotId.set(ch.lead_bot_id ?? ch.member_bot_ids[0] ?? null);
    }
  };

  const toggleDep = (depId: string) => {
    dependsOn.update((prev) =>
      prev.includes(depId) ? prev.filter((id) => id !== depId) : [...prev, depId],
    );
  };

  const handleSubmit = async () => {
    const trimmedTitle = title().trim();
    if (!trimmedTitle) {
      error.set(t("task.dialog.error_title_required"));
      return;
    }
    const targetChannelId = channelId().trim();
    const targetWorkspace = workspaceCwd().trim() || null;
    submitting.set(true);
    error.set("");
    try {
      const now = Date.now();
      const editing = props.editingTask ?? null;
      const deps = dependsOn();
      const allInScope = store.tasks()[targetChannelId] ?? [];
      const hasUnsatisfiedDeps = deps.some((depId) => {
        const target = allInScope.find((t) => t.task_id === depId);
        return target ? !isTaskDependencySatisfied(target.status) : false;
      });
      const shouldAutoStart = !editing && startMode() === "ready" && !hasUnsatisfiedDeps;
      const nextStatus: TaskStatus = editing
        ? editing.status
        : shouldAutoStart
          ? "in_progress"
          : (props.defaultStatus ?? "todo");

      const payload: Task = editing
        ? {
            ...editing,
            title: trimmedTitle,
            description: description().trim(),
            workspace_cwd: targetWorkspace,
            execution_mode: executionMode(),
            base_branch: executionMode() === "worktree" ? (baseBranch().trim() || null) : null,
            assignee_bot_id: assigneeBotId(),
            parent_task_id: parentTaskId(),
            depends_on: deps,
            attachments: attachments(),
            updated_at_ms: now,
          }
        : {
            task_id: `task-${now.toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
            channel_id: targetChannelId,
            title: trimmedTitle,
            description: description().trim(),
            assignee_bot_id: assigneeBotId(),
            status: nextStatus,
            result_summary: null,
            assignment_id: null,
            depends_on: deps,
            parent_task_id: parentTaskId(),
            thread_id: props.defaultThreadId ?? null,
            execution_mode: executionMode(),
            base_branch: executionMode() === "worktree" ? (baseBranch().trim() || null) : null,
            workspace_cwd: targetWorkspace,
            active_session_id: null,
            attachments: attachments(),
            creator_name: t("task.creator_me"),
            comment_count: 0,
            created_at_ms: now,
            updated_at_ms: now,
          };

      const saved = await store.upsertTask(payload);
      if (shouldAutoStart) {
        void store.dispatchTask(saved);
      }
      props.onSaved?.(saved);
      props.onClose();
    } catch (err) {
      error.set(errorMessage(err));
    } finally {
      submitting.set(false);
    }
  };

  return (
    <If when={props.open}>
      <Dialog
        open
        animation="fade"
        backdropClass="bg-popover/80"
        backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
        onOpenChange={({ open }) => {
          if (!open) props.onClose();
        }}
        testID="task-dialog"
        class="mx-auto mt-[40px] w-[700px] max-w-[94%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
          <View class="flex-row items-center gap-2">
            <Icon name="list-checks" size={16} color={token("primary")} />
            <Text class="text-base font-semibold text-foreground">
              {props.editingTask ? t("task.dialog.edit_title") : t("task.dialog.create_title")}
            </Text>
          </View>
          <Button
            testID="task-dialog-close"
            accessibilityLabel={t("common.close")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={props.onClose}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </View>

        <Scroll style={{ maxHeight: 540 }} contentClass="gap-4 px-5 py-4">

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("task.dialog.title_label")}</Text>
            <Input
              testID="task-dialog-title"
              autoFocus
              value={title()}
              placeholder={t("task.dialog.title_placeholder")}
              onChange={({ value }) => {
                title.set(value);
                if (error()) error.set("");
              }}
              class="w-full rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("task.dialog.description_label")}</Text>
            <TaskMarkdownEditor
              {...props}
              testID="task-dialog-description"
              value={description}
              onChange={(value) => description.set(value)}
              attachments={attachments}
              onAttachmentsChange={(updater) => attachments.update(updater)}
              onError={(msg) => error.set(msg)}
              placeholder={t("task.dialog.description_placeholder")}
              minHeight={132}
              defaultMode="write"
            />
          </View>

          {/* Optional Project Workspace Binding */}
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-medium text-foreground">{t("task.dialog.workspace_label")}</Text>
              <Button
                testID="task-dialog-workspace-pick"
                class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-0.5 hover:bg-muted"
                onPress={() => workspacePickerOpen.set(true)}
              >
                <Icon name="folder-plus" size={11} color={token("muted-foreground")} />
                <Text class="text-[11px] text-foreground">{t("task.dialog.workspace_pick")}</Text>
              </Button>
            </View>
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Button
                testID="task-dialog-workspace-none"
                selected={workspaceCwd() === ""}
                class={`rounded-full border px-2.5 py-1 ${
                  workspaceCwd() === ""
                    ? "border-primary bg-primary/15"
                    : "border-border bg-background hover:bg-muted"
                }`}
                onPress={() => workspaceCwd.set("")}
              >
                <Text class={`text-xs ${workspaceCwd() === "" ? "text-primary" : "text-muted-foreground"}`}>
                  {t("task.workspace_default")}
                </Text>
              </Button>
              <Each of={knownWorkspaces()} key={(ws) => ws}>
                {(ws) => {
                  const active = () => workspaceCwd() === ws();
                  return (
                    <Button
                      selected={active()}
                      class={`flex-row items-center gap-1 rounded-full border px-2.5 py-1 ${
                        active()
                          ? "border-primary bg-primary/15"
                          : "border-border bg-background hover:bg-muted"
                      }`}
                      onPress={() => workspaceCwd.set(ws())}
                    >
                      <Icon name="folder-open" size={11} color={token(active() ? "primary" : "muted-foreground")} />
                      <Text class={`text-xs ${active() ? "text-primary" : "text-foreground"}`}>
                        {shortTaskWorkspaceName(ws())}
                      </Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          {/* Execution Mode: Local directory vs Isolated Git Worktree */}
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between gap-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-xs font-medium text-foreground">{t("task.execution_mode.label")}</Text>
                <Text class="text-[11px] text-muted-foreground">
                  {executionMode() === "worktree"
                    ? t("task.execution_mode.worktree_hint")
                    : t("task.execution_mode.local_hint")}
                </Text>
              </View>
              <Segmented
                testID="task-dialog-execution-mode"
                class="shrink-0"
                value={executionMode()}
                onChange={(next) => executionMode.set(next)}
                options={[
                  { value: "local", label: t("task.execution_mode.local") },
                  { value: "worktree", label: t("task.execution_mode.worktree") },
                ]}
              />
            </View>
            <If when={executionMode() === "worktree"}>
              <View class="flex-row items-center gap-2 rounded-lg border border-border/70 bg-muted/25 px-2.5 py-1.5">
                <Icon name="git-branch" size={12} color={token("primary")} />
                <Text class="shrink-0 text-[11px] text-muted-foreground">
                  {t("task.execution_mode.base_branch_label")}
                </Text>
                <Input
                  testID="task-dialog-base-branch"
                  value={baseBranch()}
                  placeholder={t("task.execution_mode.base_branch_placeholder")}
                  onChange={({ value }) => baseBranch.set(value)}
                  class="min-w-0 flex-1 bg-transparent font-mono text-xs text-foreground"
                />
              </View>
            </If>
          </View>

          <If when={!props.editingTask}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">{t("task.dialog.channel_label")}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Button
                  testID="task-dialog-channel-none"
                  selected={channelId() === ""}
                  class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${
                    channelId() === ""
                      ? "border-primary bg-primary/15"
                      : "border-border bg-background hover:bg-muted"
                  }`}
                  onPress={() => selectChannel("")}
                >
                  <Icon name="folder" size={11} color={token(channelId() === "" ? "primary" : "muted-foreground")} />
                  <Text class={`text-xs ${channelId() === "" ? "text-primary" : "text-foreground"}`}>
                    {t("task.dialog.channel_none")}
                  </Text>
                </Button>
                <Each of={channels()} key={(ch) => ch.channel_id}>
                  {(ch) => {
                    const active = () => channelId() === ch().channel_id;
                    return (
                      <Button
                        testID={`task-dialog-channel-${ch().channel_id}`}
                        selected={active()}
                        class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${
                          active()
                            ? "border-primary bg-primary/15"
                            : "border-border bg-background hover:bg-muted"
                        }`}
                        onPress={() => selectChannel(ch().channel_id)}
                      >
                        <Icon name="users" size={11} color={token(active() ? "primary" : "muted-foreground")} />
                        <Text class={`text-xs ${active() ? "text-primary" : "text-foreground"}`}>
                          {ch().name}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>
          </If>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("task.dialog.assignee_label")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Button
                testID="task-dialog-assignee-none"
                selected={assigneeBotId() === null}
                class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${
                  assigneeBotId() === null
                    ? "border-primary bg-primary/15"
                    : "border-border bg-background hover:bg-muted"
                }`}
                onPress={() => assigneeBotId.set(null)}
              >
                <View
                  class="items-center justify-center rounded-full bg-muted"
                  style={{ width: 18, height: 18 }}
                >
                  <Icon
                    name={channelId() ? "user" : "terminal"}
                    size={10}
                    color={token(assigneeBotId() === null ? "primary" : "muted-foreground")}
                  />
                </View>
                <Text class="text-xs text-foreground">
                  {channelId() ? t("task.unassigned") : t("task.assignee_project_default")}
                </Text>
              </Button>
              <Each of={assigneeCandidates()} key={(m) => m.bot_id}>
                {(member) => {
                  const active = () => assigneeBotId() === member().bot_id;
                  return (
                    <Button
                      testID={`task-dialog-assignee-${member().bot_id}`}
                      selected={active()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${
                        active()
                          ? "border-primary bg-primary/15"
                          : "border-border bg-background hover:bg-muted"
                      }`}
                      onPress={() => assigneeBotId.set(member().bot_id)}
                    >
                      <BotAvatar bot={member()} size="xs" />
                      <Text class="text-xs text-foreground">{member().name}</Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <If when={selectableChannelTasks().length > 0}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">{t("task.dialog.parent_label")}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Button
                  testID="task-dialog-parent-none"
                  selected={parentTaskId() === null}
                  class={`rounded-full border px-2.5 py-1 ${
                    parentTaskId() === null
                      ? "border-primary bg-primary/15"
                      : "border-border bg-background hover:bg-muted"
                  }`}
                  onPress={() => parentTaskId.set(null)}
                >
                  <Text class="text-xs text-muted-foreground">{t("task.dialog.parent_none")}</Text>
                </Button>
                <Each of={selectableChannelTasks()} key={(item) => item.task_id}>
                  {(item) => {
                    const active = () => parentTaskId() === item().task_id;
                    const label = () => {
                      const cur = item();
                      return cur.number && cur.number > 0 ? `#${cur.number} ${cur.title}` : cur.title;
                    };
                    return (
                      <Button
                        testID={`task-dialog-parent-${item().task_id}`}
                        selected={active()}
                        class={`max-w-full rounded-full border px-2.5 py-1 ${
                          active()
                            ? "border-primary bg-primary/15"
                            : "border-border bg-background hover:bg-muted"
                        }`}
                        onPress={() => {
                          parentTaskId.set(item().task_id);
                          dependsOn.update((prev) => prev.filter((id) => id !== item().task_id));
                        }}
                      >
                        <Text
                          style={{ numberOfLines: 1 }}
                          class={`text-xs ${active() ? "text-primary" : "text-foreground"}`}
                        >
                          {label()}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>
          </If>

          <If when={depCandidates().length > 0}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-foreground">{t("task.dialog.depends_label")}</Text>
              <Text class="text-[11px] text-muted-foreground">{t("task.dialog.depends_hint")}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={depCandidates()} key={(dep) => dep.task_id}>
                  {(dep) => {
                    const active = () => dependsOn().includes(dep().task_id);
                    const label = () => {
                      const cur = dep();
                      return cur.number && cur.number > 0 ? `#${cur.number} ${cur.title}` : cur.title;
                    };
                    return (
                      <Button
                        testID={`task-dialog-dep-${dep().task_id}`}
                        selected={active()}
                        class={`max-w-full flex-row items-center gap-1 rounded-full border px-2.5 py-1 ${
                          active()
                            ? "border-warning/60 bg-warning/15"
                            : "border-border bg-background hover:bg-muted"
                        }`}
                        onPress={() => toggleDep(dep().task_id)}
                      >
                        <Icon
                          name={active() ? "clock" : "plus"}
                          size={10}
                          color={token(active() ? "warning" : "muted-foreground")}
                        />
                        <Text
                          style={{ numberOfLines: 1 }}
                          class={`text-xs ${active() ? "text-warning" : "text-foreground"}`}
                        >
                          {label()}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>
          </If>

          <If when={!props.editingTask}>
            <View class="flex-row items-center justify-between gap-2">
              <View class="gap-0.5">
                <Text class="text-xs font-medium text-foreground">{t("task.dialog.start_label")}</Text>
                <Text class="text-[11px] text-muted-foreground">{t("task.dialog.start_hint")}</Text>
              </View>
              <Segmented
                testID="task-dialog-start-mode"
                value={startMode()}
                onChange={(next) => startMode.set(next)}
                options={[
                  { value: "ready", label: t("task.dialog.start_ready") },
                  { value: "backlog", label: t("task.dialog.start_backlog") },
                ]}
              />
            </View>
          </If>

          <If when={error() !== ""}>
            <View testID="task-dialog-error" class="rounded-(--radius) bg-destructive/10 px-3 py-2">
              <Text class="text-xs text-destructive">{error()}</Text>
            </View>
          </If>
        </Scroll>

        <View class="flex-row items-center justify-end gap-2 border-t border-border px-5 py-3.5">
          <Button
            testID="task-dialog-cancel"
            class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-muted"
            onPress={props.onClose}
          >
            <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
          </Button>
          <Button
            testID="task-dialog-submit"
            disabled={submitting() || title().trim().length === 0}
            class="rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90 disabled:opacity-40"
            onPress={() => void handleSubmit()}
          >
            <Text class="text-xs font-medium text-primary-foreground">
              {props.editingTask ? t("settings.bots.save") : t("task.dialog.submit")}
            </Text>
          </Button>
        </View>
      </Dialog>

      <If when={workspacePickerOpen()}>
        <DirectoryPicker
          {...props}
          initialPath={workspaceCwd() || undefined}
          onSelect={(path) => {
            workspaceCwd.set(path);
            workspacePickerOpen.set(false);
          }}
          onClose={() => workspacePickerOpen.set(false)}
        />
      </If>
    </If>
  );
}
