import {
  batch,
  Clipboard,
  effect,
  Image,
  keymap,
  List,
  type ListRef,
  Scroll,
  Text,
  View,
  signal,
  token,
} from "nsh";
import { Button, Dialog, focus as focusEditor, Input, RichEditor, TextView } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE, FLOATING_INTERACTIVE_GLASS_STYLE } from "../ui/glass";
import {
  buildComposerDocument,
  createComposerEditor,
  insertComposerMention,
  measureComposerEditorHeight,
  measureComposerEditorLineHeight,
  readComposerDocument,
} from "../composer-editor";
import { formatClock, formatCompactDuration } from "../conversation";
import { t, type MessageKey } from "../i18n";
import { composerImage, imageDataUrl } from "../media";
import type {
  Assignment,
  AssignmentStatus,
  BotMemoryFile,
  ComposerImage,
  PendingImage,
  TeamChannel,
  TeamMessage,
  TeamTaskCardEvent,
  Task,
  TaskStatus,
  TeamWorkspaceBinding,
} from "../protocol";
import { toggleExpanded, type UiContext } from "../ui-context";
import { ApprovalCard } from "./approval-card";
import { BotAvatar, GroupAvatarStack } from "./bot-avatar";
import { DirectoryPicker } from "./directory-picker";
import { Disclosure, DisclosureTrigger } from "./disclosure";
import { Icon, type IconName } from "./icon";
import { ImageViewer } from "./image-viewer";
import { QuestionCard } from "./question-card";
import { RoutinesPanel } from "./routines-panel";
import { Segmented } from "./segmented";
import { hasVisibleCompletedProcessSteps, TeamProcessFold } from "./team-process";
import { TaskDialog } from "./task-dialog";

const TASK_STATUS_ORDER: TaskStatus[] = ["todo", "in_progress", "in_review", "done", "blocked"];
type TaskFilter = "all" | "todo" | "in_progress" | "in_review" | "blocked" | "done";
const TASK_FILTERS: TaskFilter[] = ["all", "todo", "in_progress", "in_review", "blocked", "done"];
const MAX_TEAM_IMAGES = 8;
const TEAM_FOLLOW_THRESHOLD = 24;

function assignmentStatusLabelKey(status: AssignmentStatus): MessageKey {
  switch (status) {
    case "queued": return "team.activity.status.queued";
    case "running": return "team.activity.status.running";
    case "waiting": return "team.activity.status.waiting";
    case "needs_input": return "team.activity.status.needs_input";
    case "completed": return "team.activity.status.completed";
    case "failed": return "team.activity.status.failed";
    case "cancelled": return "team.activity.status.cancelled";
  }
}

function assignmentStatusClass(status: AssignmentStatus): string {
  switch (status) {
    case "completed": return "border-success/35 bg-success/10 text-success";
    case "running": return "border-primary/40 bg-primary/15 text-primary";
    case "needs_input":
    case "waiting": return "border-warning/40 bg-warning/15 text-warning";
    case "failed": return "border-destructive/40 bg-destructive/10 text-destructive";
    default: return "border-border/70 bg-muted/60 text-muted-foreground";
  }
}

interface TeamMentionCandidate {
  id: string;
  label: string;
  subtitle: string;
  isAll?: boolean;
  isLead?: boolean;
  bot?: { bot_id: string; name: string; avatar?: string | null };
}

function nextTaskStatus(current: TaskStatus): TaskStatus {
  const idx = TASK_STATUS_ORDER.indexOf(current);
  return TASK_STATUS_ORDER[(idx + 1) % TASK_STATUS_ORDER.length] ?? "todo";
}

function taskStatusLabelKey(status: TaskStatus): MessageKey {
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

function taskStatusClass(status: TaskStatus): string {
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

function taskRefLabel(task: Task): string {
  return task.number && task.number > 0 ? `#${task.number}` : `[task:${task.task_id}]`;
}

function isTaskDependencySatisfied(status: TaskStatus): boolean {
  return status === "in_review" || status === "done";
}

function teamTaskCardEventLabelKey(event: TeamTaskCardEvent): MessageKey {
  switch (event) {
    case "created":
      return "team.task_card.created";
    case "in_review":
      return "team.task_card.in_review";
    case "blocked":
      return "team.task_card.blocked";
    case "done":
      return "team.task_card.done";
  }
}

function teamTaskCardEventIcon(event: TeamTaskCardEvent): IconName {
  switch (event) {
    case "created":
      return "list-todo";
    case "in_review":
      return "eye";
    case "blocked":
      return "triangle-alert";
    case "done":
      return "circle-check";
  }
}

function teamTaskCardEventToken(event: TeamTaskCardEvent): "primary" | "warning" | "destructive" | "success" {
  switch (event) {
    case "created":
      return "primary";
    case "in_review":
      return "warning";
    case "blocked":
      return "destructive";
    case "done":
      return "success";
  }
}

function deriveTaskTitleFromMessage(content: string): string {
  const firstLine = content
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line.length > 0) ?? "";
  let cleaned = firstLine
    .replace(/^[#>*\-\d.\s]+/, "")
    .replace(/`([^`]+)`/g, "$1")
    .trim();
  const withoutMentions = cleaned.replace(/@[\w-]+/g, "").replace(/\s+/g, " ").trim();
  if (withoutMentions.length > 0) {
    cleaned = withoutMentions;
  } else {
    cleaned = cleaned.replace(/\s+/g, " ").trim();
  }
  if (cleaned.length <= 72) return cleaned;
  return `${cleaned.slice(0, 71).trimEnd()}…`;
}

function slugifyChannelId(name: string): string {
  const base = name
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 36);
  return base ? `ch-${base}` : `ch-${Date.now().toString(36)}`;
}

function shortWorkspaceName(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  const parts = normalized.split(/[\\/]/);
  return parts[parts.length - 1] || normalized;
}

function truncateQuote(text: string, maxLen = 72): string {
  const oneLine = text.replace(/\s+/g, " ").trim();
  if (oneLine.length <= maxLen) return oneLine;
  return `${oneLine.slice(0, maxLen)}…`;
}

function markdownClasses(themeStore: UiContext["themeStore"]) {
  return {
    root: themeStore.classes("chat.markdown", "text-sm leading-6 text-foreground"),
    codeBlock: themeStore.classes("markdown.code-block", "border-border bg-tool-surface"),
    codeBlockHeader: "text-muted-foreground",
    code: themeStore.classes("markdown.inline-code", "rounded bg-muted text-foreground"),
    link: "text-info",
    table: "border-border",
    tableHead: "bg-muted",
    rule: "border-border",
    alertNote: "border-info/40 bg-info/10 text-info",
    alertTip: "border-success/40 bg-success/10 text-success",
    alertImportant: "border-primary/40 bg-primary/10 text-foreground",
    alertWarning: "border-warning/40 bg-warning/10 text-warning",
    alertCaution: "border-destructive/40 bg-destructive/10 text-destructive",
  };
}

interface HumanTextSegment {
  id: string;
  kind: "text" | "mention";
  text: string;
}

function splitHumanMentions(
  content: string,
  members: Array<{ bot_id: string; name: string }>,
): HumanTextSegment[] {
  if (!content) return [];
  const labelByToken = new Map<string, string>([
    ["@all", "@all"],
    ["@everyone", "@all"],
  ]);
  for (const m of members) {
    labelByToken.set(`@${m.bot_id.toLowerCase()}`, `@${m.name}`);
    labelByToken.set(`@${m.name.toLowerCase()}`, `@${m.name}`);
  }
  const tokens = [...labelByToken.keys()].sort((a, b) => b.length - a.length);
  const lower = content.toLowerCase();
  const segments: HumanTextSegment[] = [];
  let offset = 0;
  let seq = 0;
  const isWord = (ch: string | undefined) => Boolean(ch && /[a-z0-9_-]/i.test(ch));

  while (offset < content.length) {
    let bestPos = -1;
    let bestLen = 0;
    let bestLabel = "";
    for (const tok of tokens) {
      let searchFrom = offset;
      while (searchFrom < lower.length) {
        const pos = lower.indexOf(tok, searchFrom);
        if (pos < 0) break;
        const beforeOk = pos === 0 || !isWord(lower[pos - 1]);
        const end = pos + tok.length;
        const afterOk = end === lower.length || !isWord(lower[end]);
        if (beforeOk && afterOk) {
          if (bestPos < 0 || pos < bestPos || (pos === bestPos && tok.length > bestLen)) {
            bestPos = pos;
            bestLen = tok.length;
            bestLabel = labelByToken.get(tok) ?? content.slice(pos, end);
          }
          break;
        }
        searchFrom = pos + 1;
      }
    }
    if (bestPos < 0) {
      segments.push({ id: `t-${seq++}`, kind: "text", text: content.slice(offset) });
      break;
    }
    if (bestPos > offset) {
      segments.push({ id: `t-${seq++}`, kind: "text", text: content.slice(offset, bestPos) });
    }
    segments.push({ id: `m-${seq++}`, kind: "mention", text: bestLabel });
    offset = bestPos + bestLen;
  }
  return segments;
}

function TeamMentionCandidates(props: {
  candidates: TeamMentionCandidate[];
  selected: number;
  onSelect: (candidate: TeamMentionCandidate) => void;
  onHover?: (index: number) => void;
}) {
  return (
    <View
      testID="team-mention-candidates"
      class="absolute bottom-full left-0 right-0 z-40 mb-1.5 overflow-hidden rounded-xl border border-border bg-popover p-1 shadow-xl"
    >
      <Scroll class="max-h-64">
        <View>
          <Each of={props.candidates} key={(item) => item.id}>
            {(item, index) => (
              <Button
                testID={`team-mention-option-${item().id}`}
                selected={index() === props.selected}
                class="w-full flex-row items-center gap-2 rounded-lg px-2.5 py-1.5 selected:bg-accent"
                onMouseEnter={() => props.onHover?.(index())}
                onPress={() => props.onSelect(item())}
              >
                <If when={Boolean(item().isAll)}>
                  <View class="h-5 w-5 items-center justify-center rounded-full bg-primary/15">
                    <Icon name="users" size={12} color={token("primary")} />
                  </View>
                </If>
                <If when={!item().isAll && Boolean(item().bot)}>
                  <BotAvatar bot={item().bot!} size="sm" />
                </If>
                <View class="min-w-0 flex-1 flex-row items-center gap-2">
                  <Text style={{ numberOfLines: 1 }} class="shrink-0 text-xs font-semibold text-foreground">
                    {`@${item().label}`}
                  </Text>
                  <If when={Boolean(item().isLead)}>
                    <Icon name="crown" size={10} color={token("primary")} />
                  </If>
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">
                    {item().subtitle}
                  </Text>
                </View>
              </Button>
            )}
          </Each>
          <If when={props.candidates.length === 0}>
            <Text class="px-3 py-2 text-xs text-muted-foreground">
              {t("team.composer.no_matching_bots")}
            </Text>
          </If>
        </View>
      </Scroll>
    </View>
  );
}

export function TeamWorkspace(props: UiContext & { channel: TeamChannel }) {
  const { store, themeStore } = props;
  const draft = signal("");
  const draftImages = signal<ComposerImage[]>([]);
  const replyTo = signal<TeamMessage | null>(null);
  const convertTaskMessage = signal<TeamMessage | null>(null);
  const inputFocused = signal(false);
  const editorRevision = signal(0);
  const dismissedRevision = signal<number | null>(null);
  const mentionIndex = signal(0);
  const editorHeight = signal(40);
  const viewerState = signal<{ images: Array<{ src: string; label: string }>; index: number } | null>(null);
  const latestVisible = signal(false);
  const searchOpen = store.threadSearchOpen;
  const searchQuery = signal("");
  const activeSearchMatch = signal(0);
  const highlightedMessageId = signal<string | null>(null);
  let messagesList: ListRef | undefined;
  let distanceFromEnd = 0;
  let lastContentHeight = 0;
  let lastViewportHeight = 0;
  let highlightTimer: ReturnType<typeof setTimeout> | undefined;
  let editorResizeFrame: number | undefined;
  let editorWidth = 0;
  let editorLineHeight = 0;

  const channelId = () => props.channel.channel_id;
  const threadId = () => store.activeTeamThreadId();
  const roomKey = () => store.teamRoomKey(channelId(), threadId());
  const messages = () => store.teamMessages()[roomKey()] ?? [];
  const sending = () => Boolean(store.teamSending()[roomKey()]);
  const stream = () => store.teamStreams()[roomKey()] ?? null;
  const isCollaborating = () => Boolean(stream()?.running);
  const pendingApprovals = () => store.channelPendingApprovals(channelId());
  const pendingQuestions = () => store.channelPendingQuestions(channelId());

  const members = () =>
    props.channel.member_bot_ids.map((id) => {
      const bot = store.botById(id);
      return bot ?? { bot_id: id, name: id, avatar: null };
    });

  const effectiveLeadId = () => {
    const explicit = props.channel.lead_bot_id;
    if (explicit && props.channel.member_bot_ids.includes(explicit)) return explicit;
    for (const id of props.channel.member_bot_ids) {
      if (store.botById(id)?.capabilities.control_plane) return id;
    }
    return props.channel.member_bot_ids[0] ?? null;
  };

  const convertTaskDraft = () => {
    const msg = convertTaskMessage();
    if (!msg) return null;
    const memberIds = props.channel.member_bot_ids;
    let assigneeBotId: string | null = null;
    if (msg.sender_kind === "bot" && memberIds.includes(msg.sender_id)) {
      assigneeBotId = msg.sender_id;
    } else {
      const mentioned = (msg.mentions ?? []).find((id) => id !== "all" && memberIds.includes(id));
      assigneeBotId = mentioned ?? effectiveLeadId();
    }
    return {
      title: deriveTaskTitleFromMessage(msg.content),
      description: msg.content.trim(),
      assigneeBotId,
    };
  };

  const mention = () => {
    const rev = editorRevision();
    if (dismissedRevision() === rev) return null;
    const state = editor.suggestion("mention");
    return state?.active ? state : null;
  };

  const mentionCandidates = (): TeamMentionCandidate[] => {
    const current = mention();
    if (!current) return [];
    const q = (current.query ?? "").trim().toLowerCase();
    const leadId = effectiveLeadId();
    const all: TeamMentionCandidate[] = [
      {
        id: "all",
        label: "all",
        subtitle: t("team.composer.mention_all_desc"),
        isAll: true,
      },
      ...members().map((m) => ({
        id: m.bot_id,
        label: m.name,
        subtitle: `@${m.bot_id}`,
        isLead: m.bot_id === leadId,
        bot: m,
      })),
    ];
    if (!q) return all;
    return all.filter(
      (c) =>
        c.id.toLowerCase().includes(q) ||
        c.label.toLowerCase().includes(q) ||
        (c.isAll && "everyone".includes(q)),
    );
  };

  const chooseMentionCandidate = (candidate: TeamMentionCandidate) => {
    const current = mention();
    if (!current) return;
    insertComposerMention(editor, "bot", candidate.id, candidate.label, current.range);
    syncDraft();
    editor.focus();
  };

  const insertQuickMention = (id: string, label: string) => {
    insertComposerMention(editor, "bot", id, label);
    syncDraft();
    editor.run(focusEditor("end"));
  };

  const handleSend = () => {
    const currentMention = mention();
    if (currentMention) {
      const list = mentionCandidates();
      if (list.length > 0) {
        chooseMentionCandidate(list[Math.min(mentionIndex(), list.length - 1)]!);
        return;
      }
    }
    syncDraft();
    const text = draft().trim();
    const images = draftImages();
    if ((!text && images.length === 0) || sending()) return;
    const replyId = replyTo()?.message_id ?? null;
    const payloadImages: PendingImage[] = images.map((img) => ({
      bytes: img.bytes,
      mime: img.mime,
    }));
    batch(() => {
      draft.set("");
      draftImages.set([]);
      replyTo.set(null);
      editorHeight.set(40);
    });
    editor.setContent(buildComposerDocument("", [], []));
    void store.sendTeamMessage(channelId(), text, {
      threadId: threadId(),
      replyToMessageId: replyId,
      images: payloadImages,
    });
    setTimeout(() => messagesList?.scrollToEnd({ animated: true }), 40);
  };

  const handlePopupKey = (key: "ArrowUp" | "ArrowDown" | "Tab" | "Escape") => {
    const candidates = mentionCandidates();
    if (key === "Escape") {
      dismissedRevision.set(editorRevision());
      return;
    }
    if (candidates.length === 0) return;
    if (key === "ArrowUp") {
      mentionIndex.update((index) => (index - 1 + candidates.length) % candidates.length);
    } else if (key === "ArrowDown") {
      mentionIndex.update((index) => (index + 1) % candidates.length);
    } else if (key === "Tab") {
      chooseMentionCandidate(candidates[Math.min(mentionIndex(), candidates.length - 1)]);
    }
  };

  const { editor, setPopupOpen } = createComposerEditor(
    () => handleSend(),
    () => store.threadSearchOpen.set(true),
    handlePopupKey,
  );

  const syncDraft = () => {
    const value = readComposerDocument(editor.doc, draftImages());
    batch(() => {
      if (draft() !== value.text) draft.set(value.text);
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
      const maxHeight = editorLineHeight > 0 ? 8 + editorLineHeight * 8 : 176;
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
    draft();
    queueMicrotask(() => mentionIndex.set(0));
  });

  effect(() => {
    setPopupOpen(mention() !== null);
  });

  const searchMatches = () => {
    const q = searchQuery().trim().toLowerCase();
    if (!q) return [];
    return messages().filter((msg) => {
      if (msg.content.toLowerCase().includes(q)) return true;
      if (msg.sender_name.toLowerCase().includes(q)) return true;
      if (msg.sender_id.toLowerCase().includes(q)) return true;
      return (msg.steps ?? []).some(
        (step) =>
          (step.tool ?? "").toLowerCase().includes(q)
          || (step.summary ?? "").toLowerCase().includes(q)
          || (step.detail ?? "").toLowerCase().includes(q)
          || (step.output ?? "").toLowerCase().includes(q),
      );
    });
  };

  const scrollToMessageId = (messageId: string, animated = true) => {
    const index = messages().findIndex((item) => item.message_id === messageId);
    if (index >= 0) {
      messagesList?.scrollToIndex({ index, viewPosition: 0.5, animated });
    }
  };

  const goSearchMatch = (direction: -1 | 1) => {
    const found = searchMatches();
    if (!found.length) return;
    const next = (activeSearchMatch() + direction + found.length) % found.length;
    activeSearchMatch.set(next);
    scrollToMessageId(found[next]!.message_id, true);
  };

  const activeSearchMessageId = () => searchMatches()[activeSearchMatch()]?.message_id ?? null;

  effect(() => {
    const found = searchMatches();
    if (!found.length) return;
    const clamped = Math.min(activeSearchMatch(), found.length - 1);
    if (clamped !== activeSearchMatch()) {
      queueMicrotask(() => activeSearchMatch.set(clamped));
    }
    const targetId = found[clamped]?.message_id;
    if (targetId) {
      requestAnimationFrame(() => scrollToMessageId(targetId, true));
    }
  });

  effect(() => keymap.bind({
    "ctrl+f": () => searchOpen.set(true),
    "cmd+f": () => searchOpen.set(true),
    escape: () => {
      if (viewerState()) viewerState.set(null);
      else if (searchOpen()) searchOpen.set(false);
    },
  }, { when: "always" }));

  // Reset draft attachments, search, and scroll anchor on channel or topic switch.
  effect(() => {
    const key = roomKey();
    queueMicrotask(() => {
      if (roomKey() !== key) return;
      editor.setContent(buildComposerDocument("", [], []));
      replyTo.set(null);
      draftImages.set([]);
      draft.set("");
      latestVisible.set(false);
      searchQuery.set("");
      activeSearchMatch.set(0);
    });
    if (!store.teamHighlightMessageId()) {
      const timer = setTimeout(() => messagesList?.scrollToEnd({ animated: false }), 40);
      return () => clearTimeout(timer);
    }
  });

  // Jump to and temporarily highlight a target message opened from Global Search.
  effect(() => {
    const targetId = store.teamHighlightMessageId();
    if (!targetId) return;
    const list = messages();
    const index = list.findIndex((item) => item.message_id === targetId);
    if (index < 0) return;
    queueMicrotask(() => {
      highlightedMessageId.set(targetId);
      store.clearTeamHighlightMessage();
    });
    const frame = requestAnimationFrame(() => {
      messagesList?.scrollToIndex({ index, viewPosition: 0.5, animated: true });
    });
    if (highlightTimer) clearTimeout(highlightTimer);
    highlightTimer = setTimeout(() => {
      if (highlightedMessageId() === targetId) {
        highlightedMessageId.set(null);
      }
    }, 3500);
    return () => cancelAnimationFrame(frame);
  });

  effect(() => () => {
    if (highlightTimer) clearTimeout(highlightTimer);
  });

  const handleStop = () => {
    void store.stopTeamChannel(channelId(), threadId());
  };

  const removeDraftImage = (id: string) => {
    draftImages.update((prev) => prev.filter((item) => item.id !== id));
  };

  let handledMentionNonce = 0;
  effect(() => {
    const req = store.pendingTeamMention();
    if (!req || req.channelId !== channelId() || req.nonce === handledMentionNonce) return;
    handledMentionNonce = req.nonce;
    insertQuickMention(req.botId, req.label);
  });

  const lookupMessage = (messageId?: string | null): TeamMessage | null => {
    if (!messageId) return null;
    return messages().find((item) => item.message_id === messageId) ?? null;
  };

  const renderQuotedHeader = (msg: TeamMessage) => {
    if (!msg.reply_to_message_id) return null;
    const target = lookupMessage(msg.reply_to_message_id);
    if (!target) return null;
    return (
      <View class="mb-1.5 flex-row items-center gap-1.5 rounded border-l-2 border-primary/60 bg-background/50 px-2 py-1">
        <Icon name="corner-up-left" size={11} color={token("muted-foreground")} />
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-[11px] text-muted-foreground">
          {`${target.sender_name}: ${truncateQuote(target.content)}`}
        </Text>
      </View>
    );
  };

  const renderMessageImages = (images?: PendingImage[]) => {
    if (!images || images.length === 0) return null;
    const urls = images.map((img, idx) => ({
      id: `${idx}-${img.bytes.length}`,
      src: imageDataUrl(img.bytes, img.mime),
      label: t("messages.image_label", { index: idx + 1 }),
    }));
    return (
      <View class="flex-row flex-wrap gap-2 pb-1.5">
        <Each of={urls} key={(item) => item.id}>
          {(item, idx) => (
            <View class="relative h-14 w-14">
              <Button
                class="h-14 w-14 overflow-hidden rounded-lg border border-border"
                onPress={() => viewerState.set({ images: urls, index: idx() })}
              >
                <Image
                  src={item().src}
                  style={{ objectFit: "cover" }}
                  class="h-14 w-14"
                />
              </Button>
              <View
                class="absolute -bottom-1 -right-1 h-5 min-w-5 items-center justify-center rounded-full border border-border bg-background px-1"
                style={{ pointerEvents: "none" }}
              >
                <Text style={{ fontSize: 10, lineHeight: 12 }} class="text-foreground">
                  {idx() + 1}
                </Text>
              </View>
            </View>
          )}
        </Each>
      </View>
    );
  };

  const renderMessage = (msg: () => TeamMessage) => {
    const kind = () => msg().sender_kind;
    const isLead = () => kind() === "bot" && msg().sender_id === effectiveLeadId();
    const copyKey = () => `team-copy-${msg().message_id}`;
    const copied = () => store.copiedItems()[copyKey()] ?? false;
    const humanSegments = () => splitHumanMentions(msg().content, members());

    const isHighlighted = () =>
      msg().message_id === activeSearchMessageId()
      || msg().message_id === highlightedMessageId();

    return (
      <View
        testID={`team-msg-row-${msg().message_id}`}
        class={isHighlighted() ? "w-full rounded-xl bg-warning/10 py-1" : "w-full"}
      >
        <If when={kind() === "human"}>
          <View class="group items-end gap-1 px-1">
            <View
              testID={`team-msg-human-${msg().message_id}`}
              class={themeStore.classes("chat.user", "rounded-2xl bg-accent px-3 py-2")}
              style={{ maxWidth: "80%" }}
            >
              {renderQuotedHeader(msg())}
              {renderMessageImages(msg().images)}
              <If when={msg().content.trim().length > 0}>
                <View selectable class="flex-row flex-wrap items-center">
                  <Each of={humanSegments()} key={(seg) => seg.id}>
                    {(seg) => (
                      <View class="flex-row items-center">
                        <If when={seg().kind === "text"}>
                          <Text class="text-sm leading-6 text-foreground">{seg().text}</Text>
                        </If>
                        <If when={seg().kind === "mention"}>
                          <View class="mx-0.5 flex-row items-center gap-0.5 rounded bg-primary/15 px-1.5 py-0.5">
                            <Icon name="bot" size={11} color={token("primary")} />
                            <Text class="text-xs font-medium text-primary">{seg().text}</Text>
                          </View>
                        </If>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
            <View class="flex-row items-center gap-1 opacity-0 group-hover:opacity-100">
              <If when={msg().created_at_ms > 0}>
                <Text class="mr-1 text-xs text-muted-foreground">{formatClock(msg().created_at_ms)}</Text>
              </If>
              <Button
                testID={`team-msg-copy-${msg().message_id}`}
                accessibilityLabel={t("common.copy")}
                class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                onPress={() => {
                  void Clipboard.writeText(msg().content).then(() => store.markCopied(copyKey()));
                }}
              >
                <Icon name={copied() ? "check" : "copy"} size={12} color={token(copied() ? "success" : "muted-foreground")} />
              </Button>
              <Button
                testID={`team-msg-reply-${msg().message_id}`}
                accessibilityLabel={t("team.message.reply")}
                class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                onPress={() => replyTo.set(msg())}
              >
                <Icon name="reply" size={12} color={token("muted-foreground")} />
              </Button>
              <Button
                testID={`team-msg-to-task-${msg().message_id}`}
                accessibilityLabel={t("team.message.to_task")}
                class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                onPress={() => convertTaskMessage.set(msg())}
              >
                <Icon name="list-todo" size={12} color={token("muted-foreground")} />
              </Button>
            </View>
          </View>
        </If>

        <If when={kind() === "bot"}>
          <View
            testID={`team-msg-from-${msg().sender_id}`}
            class="group gap-1 px-1 py-1"
          >
            <View class="flex-row items-center gap-2">
              <BotAvatar
                bot={store.botById(msg().sender_id) ?? { bot_id: msg().sender_id, name: msg().sender_name }}
                size="sm"
              />
              <Text class="text-xs font-semibold text-foreground">{msg().sender_name}</Text>
              <Text class="text-[11px] text-muted-foreground">{`@${msg().sender_id}`}</Text>
              <If when={isLead()}>
                <View class="flex-row items-center gap-1 rounded-full bg-primary/15 px-1.5 py-0.5">
                  <Icon name="crown" size={10} color={token("primary")} />
                  <Text class="text-[10px] font-medium text-primary">{t("team.lead.badge")}</Text>
                </View>
              </If>
              <If when={msg().hop > 0}>
                <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                  {t("team.message.hop", { hop: String(msg().hop) })}
                </Text>
              </If>
            </View>
            <View class="min-w-0 gap-1 pl-7">
              {renderQuotedHeader(msg())}
              <If when={hasVisibleCompletedProcessSteps(msg().steps)}>
                <TeamProcessFold
                  {...props}
                  id={msg().message_id}
                  botId={msg().sender_id}
                  channelId={channelId()}
                  steps={() => msg().steps ?? []}
                  durationMs={() => msg().duration_ms}
                />
              </If>
              <TextView
                markdown={msg().content}
                selectable
                classes={markdownClasses(themeStore)}
                codeBlockActions={[{ id: "copy", label: t("common.copy") }]}
              />
              {renderMessageImages(msg().images)}
              <View class="flex-row items-center gap-1 pt-0.5 opacity-0 group-hover:opacity-100">
                <Button
                  testID={`team-msg-copy-${msg().message_id}`}
                  accessibilityLabel={t("common.copy")}
                  class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
                  onPress={() => {
                    void Clipboard.writeText(msg().content).then(() => store.markCopied(copyKey()));
                  }}
                >
                  <Icon name={copied() ? "check" : "copy"} size={12} color={token(copied() ? "success" : "muted-foreground")} />
                </Button>
                <Button
                  testID={`team-msg-reply-${msg().message_id}`}
                  accessibilityLabel={t("team.message.reply")}
                  class="flex-row items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent"
                  onPress={() => replyTo.set(msg())}
                >
                  <Icon name="reply" size={11} color={token("muted-foreground")} />
                  <Text class="text-xs text-muted-foreground">{t("team.message.reply")}</Text>
                </Button>
                <Button
                  testID={`team-msg-to-task-${msg().message_id}`}
                  accessibilityLabel={t("team.message.to_task")}
                  class="flex-row items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent"
                  onPress={() => convertTaskMessage.set(msg())}
                >
                  <Icon name="list-todo" size={11} color={token("muted-foreground")} />
                  <Text class="text-xs text-muted-foreground">{t("team.message.to_task")}</Text>
                </Button>
                <If when={msg().created_at_ms > 0}>
                  <Text class="ml-1 text-xs text-muted-foreground">{formatClock(msg().created_at_ms)}</Text>
                </If>
              </View>
            </View>
          </View>
        </If>

        <If when={kind() === "system"}>
          <If when={Boolean(msg().task_card)}>
            {(() => {
              const card = () => msg().task_card!;
              const liveTask = () =>
                (store.tasks()[channelId()] ?? []).find((item) => item.task_id === card().task_id) ?? null;
              const liveStatus = (): TaskStatus => liveTask()?.status ?? card().status;
              const liveTitle = () => liveTask()?.title ?? card().title;
              const liveNumber = () => liveTask()?.number ?? card().number ?? 0;
              const liveAssigneeId = () => liveTask()?.assignee_bot_id ?? card().assignee_bot_id ?? null;
              const liveAssignee = () => {
                const id = liveAssigneeId();
                if (!id) return null;
                return store.botById(id) ?? { bot_id: id, name: id, avatar: null };
              };
              const liveSummary = () => {
                const raw = liveTask()?.result_summary?.trim() || card().summary?.trim() || "";
                return raw;
              };
              const isRunning = () => {
                const task = liveTask();
                return task ? store.isTaskRunning(task) : false;
              };
              return (
                <Button
                  testID={`team-task-card-${card().task_id}`}
                  class="mx-auto w-full max-w-lg gap-2 rounded-xl border border-border bg-card/90 px-3.5 py-2.5 hover:border-primary/40 hover:bg-accent/30"
                  onPress={() => {
                    void store.openTasksWorkspace(channelId(), card().task_id);
                  }}
                >
                  <View class="flex-row items-center justify-between gap-2">
                    <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
                      <Icon
                        name={teamTaskCardEventIcon(card().event)}
                        size={13}
                        color={token(teamTaskCardEventToken(card().event))}
                      />
                      <Text class="text-xs font-semibold text-foreground">
                        {t(teamTaskCardEventLabelKey(card().event))}
                      </Text>
                      <If when={liveNumber() > 0}>
                        <Text class="font-mono text-[11px] text-muted-foreground">
                          {`#${liveNumber()}`}
                        </Text>
                      </If>
                    </View>
                    <View class="shrink-0 flex-row items-center gap-1.5">
                      <If when={isRunning()}>
                        <Icon name="loader-circle" size={11} class="animate-spin" color={token("primary")} />
                      </If>
                      <View class={`rounded-full border px-2 py-0.5 ${taskStatusClass(liveStatus())}`}>
                        <Text class="text-[10px] font-medium">
                          {t(taskStatusLabelKey(liveStatus()))}
                        </Text>
                      </View>
                    </View>
                  </View>
                  <Text style={{ numberOfLines: 2 }} class="text-sm font-medium text-foreground">
                    {liveTitle()}
                  </Text>
                  <If when={liveSummary().length > 0}>
                    <Text style={{ numberOfLines: 2 }} class="text-xs leading-5 text-muted-foreground">
                      {liveSummary()}
                    </Text>
                  </If>
                  <View class="flex-row items-center justify-between gap-2 pt-0.5">
                    <View class="min-w-0 flex-row items-center gap-1.5">
                      <If when={Boolean(liveAssignee())}>
                        <BotAvatar bot={liveAssignee()!} size="xs" />
                        <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
                          {liveAssignee()!.name}
                        </Text>
                      </If>
                      <If when={!liveAssignee()}>
                        <Text class="text-[11px] text-muted-foreground">
                          {t("task.unassigned")}
                        </Text>
                      </If>
                    </View>
                    <View class="shrink-0 flex-row items-center gap-1">
                      <Text class="text-[11px] font-medium text-primary">
                        {t("team.task_card.open_detail")}
                      </Text>
                      <Icon name="arrow-up-right" size={11} color={token("primary")} />
                    </View>
                  </View>
                </Button>
              );
            })()}
          </If>
          <If when={!msg().task_card}>
            <View
              testID={`team-msg-system-${msg().message_id}`}
              class="mx-auto max-w-xl flex-row items-center gap-2 rounded-lg border border-border bg-muted/60 px-3 py-1.5"
            >
              <Icon name="info" size={13} color={token("muted-foreground")} />
              <Text style={{ userSelect: "text" }} class="flex-1 text-xs text-muted-foreground">
                {msg().content}
              </Text>
            </View>
          </If>
        </If>
      </View>
    );
  };

  return (
    <View testID="team-workspace" class="relative min-h-0 min-w-0 flex-1 bg-background">
        <If when={store.teamError() !== ""}>
          <View class="shrink-0 px-4 pt-2">
            <View class="mx-auto w-full flex-row items-start gap-2 rounded-(--radius) bg-destructive/10 px-3 py-2" style={{ maxWidth: 860 }}>
              <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-xs text-destructive">
                {store.teamError()}
              </Text>
              <Button
                testID="team-error-dismiss"
                accessibilityLabel={t("common.close")}
                class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
                onPress={() => store.teamError.set("")}
              >
                <Icon name="x" size={12} color={token("destructive")} />
              </Button>
            </View>
          </View>
        </If>

        <If when={isCollaborating()}>
          <View class="shrink-0 px-4 pt-2">
            <View
              testID="team-handoff-bar"
              class="mx-auto w-full flex-row flex-wrap items-center gap-2 rounded-xl border border-primary/25 bg-primary/5 px-3 py-1.5"
              style={{ maxWidth: 860 }}
            >
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-2">
                <Icon name="loader-circle" size={13} class="animate-spin" color={token("primary")} />
                <BotAvatar
                  bot={store.botById(stream()!.bot_id) ?? { bot_id: stream()!.bot_id, name: stream()!.bot_name }}
                  sizePx={18}
                />
                <Text class="text-xs font-medium text-foreground">
                  {t("team.handoff.working", { name: stream()!.bot_name })}
                </Text>
                <If when={(stream()!.hop ?? 0) > 0}>
                  <Text
                    testID="team-handoff-hop"
                    class="rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary"
                  >
                    {t("team.handoff.hop", { hop: String(stream()!.hop) })}
                  </Text>
                </If>
                <If when={(stream()!.queued_bots?.length ?? 0) > 0}>
                  <Icon name="arrow-right" size={12} color={token("muted-foreground")} />
                  <Text class="text-[11px] text-muted-foreground">{t("team.handoff.queued")}</Text>
                  <Each of={stream()!.queued_bots ?? []} key={(botId) => botId}>
                    {(botId) => {
                      const queuedBot = () => store.botById(botId()) ?? { bot_id: botId(), name: botId() };
                      return (
                        <View
                          testID={`team-handoff-queued-${botId()}`}
                          class="flex-row items-center gap-1 rounded-full border border-border bg-background/80 px-2 py-0.5"
                        >
                          <BotAvatar bot={queuedBot()} sizePx={14} />
                          <Text class="text-[11px] text-foreground">{queuedBot().name}</Text>
                        </View>
                      );
                    }}
                  </Each>
                </If>
              </View>
              <Button
                testID="team-handoff-stop"
                accessibilityLabel={t("team.composer.stop")}
                class="shrink-0 flex-row items-center gap-1 rounded-full border border-destructive/30 bg-destructive/10 px-2 py-0.5 hover:bg-destructive/20"
                onPress={handleStop}
              >
                <Icon name="square" size={9} color={token("destructive")} />
                <Text class="text-[11px] font-medium text-destructive">{t("team.composer.stop")}</Text>
              </Button>
            </View>
          </View>
        </If>

        <View class="relative min-h-0 flex-1">
          <List
            ref={(el) => { messagesList = el; }}
            testID="team-messages"
            each={messages()}
            keyExtractor={(m) => m.message_id}
            estimatedItemSize={96}
            class="min-h-0 min-w-0 flex-1"
            contentClass="gap-4 px-4 py-4"
            alignment="bottom"
            maintainVisibleContentPosition={{ autoscrollToBottomThreshold: TEAM_FOLLOW_THRESHOLD }}
            scrollbar
            header={
              <If when={messages().length === 0 && !isCollaborating()}>
                <View class="mx-auto w-full items-center gap-2 py-12" style={{ maxWidth: 860 }}>
                  <Icon name="users" size={28} color={token("muted-foreground")} />
                  <Text class="text-sm font-medium text-foreground">
                    {t("team.empty.title", { name: props.channel.name })}
                  </Text>
                  <Text class="max-w-md text-center text-xs text-muted-foreground">
                    {t("team.empty.subtitle")}
                  </Text>
                </View>
              </If>
            }
            footer={
              <View class="mx-auto w-full gap-4" style={{ maxWidth: 860 }}>
                <If when={isCollaborating()}>
                  <View
                    testID="team-live-stream"
                    class="gap-1.5 px-1 py-1"
                  >
                    <View class="flex-row items-center gap-2">
                      <BotAvatar
                        bot={store.botById(stream()!.bot_id) ?? { bot_id: stream()!.bot_id, name: stream()!.bot_name }}
                        size="sm"
                      />
                      <Text class="text-xs font-semibold text-foreground">{stream()!.bot_name}</Text>
                      <Text class="text-[11px] text-muted-foreground">{`@${stream()!.bot_id}`}</Text>
                      <If when={(stream()!.steps?.length ?? 0) === 0}>
                        <Icon name="loader-circle" size={12} class="animate-spin" color={token("primary")} />
                        <If when={Boolean(stream()!.tool_status)}>
                          <Text
                            style={{ numberOfLines: 1 }}
                            class="min-w-0 flex-1 rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground"
                          >
                            {stream()!.tool_status}
                          </Text>
                        </If>
                        <If when={!stream()!.tool_status}>
                          <Text class="text-xs text-muted-foreground">
                            {t("team.stream.thinking")}
                          </Text>
                        </If>
                      </If>
                    </View>
                    <If when={(stream()!.steps?.length ?? 0) > 0}>
                      <View class="min-w-0 pl-7">
                        <TeamProcessFold
                          {...props}
                          id={`live-${stream()!.bot_id}`}
                          botId={stream()!.bot_id}
                          channelId={channelId()}
                          steps={() => stream()?.steps ?? []}
                          startedAtMs={() => stream()?.started_at_ms}
                          live
                        />
                      </View>
                    </If>
                    <If when={stream()!.text.trim().length > 0}>
                      <View class="min-w-0 pl-7">
                        <TextView
                          markdown={stream()!.text}
                          options={{ streaming: true }}
                          selectable
                          classes={markdownClasses(themeStore)}
                        />
                      </View>
                    </If>
                  </View>
                </If>
                <If when={pendingApprovals().length > 0 || pendingQuestions().length > 0}>
                  <View testID="team-pending-attention" class="gap-2 pt-1">
                    <Each of={pendingApprovals()} key={(entry) => `${entry.sessionId}:${entry.approval.requestId}`}>
                      {(entry) => {
                        const botName = () => {
                          const id = entry().botId;
                          return id ? (store.botById(id)?.name ?? id) : undefined;
                        };
                        return (
                          <ApprovalCard
                            {...props}
                            approval={entry().approval}
                            sessionId={entry().sessionId}
                            botName={botName()}
                          />
                        );
                      }}
                    </Each>
                    <Each of={pendingQuestions()} key={(entry) => `${entry.sessionId}:${entry.question.requestId}`}>
                      {(entry) => {
                        const botName = () => {
                          const id = entry().botId;
                          return id ? (store.botById(id)?.name ?? id) : undefined;
                        };
                        return (
                          <View class="rounded-xl border border-primary/35 bg-card">
                            <QuestionCard
                              {...props}
                              question={entry().question}
                              sessionId={entry().sessionId}
                              botName={botName()}
                            />
                          </View>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </View>
            }
            onScroll={(event) => {
              lastContentHeight = event.contentSize.height;
              lastViewportHeight = event.size.height;
              distanceFromEnd = event.contentSize.height - event.offset.y - event.size.height;
              const scrolledUp = distanceFromEnd > TEAM_FOLLOW_THRESHOLD;
              if (latestVisible() !== scrolledUp) latestVisible.set(scrolledUp);
            }}
            viewabilityConfig={{ itemVisibleThreshold: 1 }}
            onViewableItemsChange={({ viewableItems }) => {
              const last = messages().length - 1;
              if (last < 0) {
                latestVisible.set(false);
                return;
              }
              const latestInView = viewableItems.some((item) => item.index === last && item.isViewable);
              if (!latestInView) {
                latestVisible.set(true);
              } else if (distanceFromEnd <= TEAM_FOLLOW_THRESHOLD) {
                latestVisible.set(false);
              }
            }}
          >
            {(m) => (
              <View class="mx-auto w-full" style={{ maxWidth: 860 }}>
                {renderMessage(m)}
              </View>
            )}
          </List>

          <If when={latestVisible()}>
            <View class="absolute inset-x-0 bottom-3 items-center" style={{ pointerEvents: "box-none" }}>
              <Button
                testID="team-latest-messages"
                class="h-[38px] flex-row items-center gap-2 rounded-full border border-border bg-popover/85 px-4 shadow-lg hover:bg-accent"
                style={FLOATING_INTERACTIVE_GLASS_STYLE}
                onPress={() => {
                  if (distanceFromEnd > lastViewportHeight) {
                    messagesList?.scrollToOffset({
                      offset: Math.max(0, lastContentHeight - lastViewportHeight * 1.5),
                      animated: false,
                    });
                  }
                  latestVisible.set(false);
                  setTimeout(() => messagesList?.scrollToEnd({ animated: true }), 40);
                }}
              >
                <Icon name="arrow-down" size={15} color={token("muted-foreground")} />
                <Text class="text-sm font-medium text-foreground">{t("messages.latest")}</Text>
              </Button>
            </View>
          </If>

          <If when={searchOpen()}>
            <View
              testID="team-search-bar"
              class="absolute right-3 top-2 z-40 flex-row items-center gap-1 rounded-lg border border-border bg-popover p-1.5 shadow-xl"
            >
              <Input
                testID="team-search-input"
                autoFocus
                value={searchQuery()}
                onChange={({ value }) => {
                  searchQuery.set(value);
                  activeSearchMatch.set(0);
                }}
                onSubmit={() => goSearchMatch(1)}
                placeholder={t("messages.search_placeholder")}
                class="w-64 px-2 text-sm text-foreground"
              />
              <Text testID="team-search-count" class="text-xs text-muted-foreground">
                {searchMatches().length ? activeSearchMatch() + 1 : 0}/{searchMatches().length}
              </Text>
              <Button
                testID="team-search-prev"
                accessibilityLabel={t("messages.prev_result")}
                class="h-7 w-7 items-center justify-center rounded hover:bg-accent"
                onPress={() => goSearchMatch(-1)}
              >
                <Icon name="chevron-up" size={13} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="team-search-next"
                accessibilityLabel={t("messages.next_result")}
                class="h-7 w-7 items-center justify-center rounded hover:bg-accent"
                onPress={() => goSearchMatch(1)}
              >
                <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
              </Button>
              <Button
                testID="team-search-close"
                accessibilityLabel={t("messages.close_search")}
                class="h-7 w-7 items-center justify-center rounded hover:bg-accent"
                onPress={() => searchOpen.set(false)}
              >
                <Icon name="x" size={13} color={token("muted-foreground")} />
              </Button>
            </View>
          </If>
        </View>

        <View class="shrink-0 px-4 pb-3 pt-2">
          <View class="relative mx-auto w-full" style={{ maxWidth: 860 }}>
            <View
              class={themeStore.classes(
                "composer.root",
                inputFocused()
                  ? "gap-2 rounded-2xl border border-ring/40 bg-composer px-2 pb-2 pt-2"
                  : "gap-2 rounded-2xl border border-input bg-composer px-2 pb-2 pt-2",
              )}
            >
              <If when={replyTo() !== null}>
                <View
                  testID="team-reply-banner"
                  class="flex-row items-center gap-2 rounded-xl border border-primary/25 bg-primary/10 px-2.5 py-1.5"
                >
                  <Icon name="corner-up-left" size={12} color={token("primary")} />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                    {t("team.composer.replying_to", {
                      name: replyTo()!.sender_name,
                      snippet: truncateQuote(replyTo()!.content, 56),
                    })}
                  </Text>
                  <Button
                    testID="team-reply-cancel"
                    accessibilityLabel={t("common.cancel")}
                    class="h-5 w-5 items-center justify-center rounded hover:bg-foreground/10"
                    onPress={() => replyTo.set(null)}
                  >
                    <Icon name="x" size={11} color={token("muted-foreground")} />
                  </Button>
                </View>
              </If>

              <If when={draftImages().length > 0}>
                <View class="w-full flex-row flex-wrap gap-2 px-1">
                  <Each of={draftImages()} key={(img) => img.id}>
                    {(img, index) => (
                      <View class="group relative h-14 w-14">
                        <Button
                          class="h-14 w-14 overflow-hidden rounded-lg border border-border"
                          onPress={() => {
                            editor.blur();
                            viewerState.set({
                              images: draftImages().map((item, i) => ({
                                src: item.preview,
                                label: t("messages.image_label", { index: i + 1 }),
                              })),
                              index: index(),
                            });
                          }}
                        >
                          <Image
                            src={img().preview}
                            style={{ objectFit: "cover" }}
                            class="h-14 w-14"
                          />
                        </Button>
                        <Button
                          accessibilityLabel={t("common.remove")}
                          class="absolute -right-1.5 -top-1.5 h-5 w-5 items-center justify-center rounded-full border border-border bg-popover"
                          onPress={() => removeDraftImage(img().id)}
                        >
                          <Icon name="x" size={10} color={token("foreground")} />
                        </Button>
                        <View
                          class="absolute -bottom-1 -right-1 h-5 min-w-5 items-center justify-center rounded-full border border-border bg-background px-1"
                          style={{ pointerEvents: "none" }}
                        >
                          <Text style={{ fontSize: 10, lineHeight: 12 }} class="text-foreground">
                            {index() + 1}
                          </Text>
                        </View>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <View class="relative">
                <RichEditor
                  editor={editor}
                  testID="team-composer-input"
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
                      const remaining = Math.max(0, MAX_TEAM_IMAGES - draftImages().length);
                      const pastedImages = paste.files.filter((file) => file.mime.startsWith("image/"));
                      const chosen = pastedImages.slice(0, remaining);
                      if (chosen.length > 0) {
                        draftImages.update((prev) => [
                          ...prev,
                          ...chosen.map((image) => composerImage({
                            bytes: Array.from(image.data),
                            mime: image.mime || "image/png",
                          })),
                        ]);
                      }
                    })();
                  }}
                  placeholder={t(
                    isCollaborating()
                      ? "team.composer.placeholder_collaborating"
                      : "team.composer.placeholder",
                  )}
                  classes={{
                    content: "min-h-10 p-1 text-sm text-foreground",
                    caret: "bg-foreground",
                    selection: "bg-foreground/20",
                    placeholder: "text-muted-foreground",
                    nodes: {
                      file: "h-[18px] align-text-bottom",
                      image: "h-[18px] align-text-bottom",
                      command: "h-[18px] align-text-bottom",
                      bot: "h-[18px] align-text-bottom",
                      space: "px-0.5",
                    },
                  }}
                  class={themeStore.classes("composer.input", "min-h-10 text-foreground")}
                />
              </View>

              <View class="flex-row items-center gap-1.5 px-1">
                <Scroll horizontal class="min-w-0 flex-1" contentClass="flex-row items-center gap-1">
                  <Button
                    testID="team-mention-chip-all"
                    class="shrink-0 flex-row items-center gap-1 rounded-full border border-border/60 bg-accent/50 px-2 py-0.5 hover:bg-accent"
                    onPress={() => insertQuickMention("all", "all")}
                  >
                    <Text class="text-xs text-muted-foreground">@all</Text>
                  </Button>
                  <Each of={members()} key={(m) => m.bot_id}>
                    {(member) => (
                      <Button
                        testID={`team-mention-chip-${member().bot_id}`}
                        class="shrink-0 flex-row items-center gap-1 rounded-full border border-border/60 bg-accent/50 px-2 py-0.5 hover:bg-accent"
                        onPress={() => insertQuickMention(member().bot_id, member().name)}
                      >
                        <Text class="text-xs text-muted-foreground">{`@${member().name}`}</Text>
                      </Button>
                    )}
                  </Each>
                </Scroll>
                <If when={isCollaborating()}>
                  <Button
                    testID="team-composer-stop"
                    accessibilityLabel={t("team.composer.stop")}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded-full border border-foreground/20 bg-secondary hover:border-destructive/50 hover:bg-destructive/15 active:bg-destructive/25"
                    onPress={handleStop}
                  >
                    <View class="h-2 w-2 rounded-[2px] bg-foreground" />
                  </Button>
                </If>
                <Button
                  testID="team-composer-send"
                  accessibilityLabel={t("team.composer.send")}
                  disabled={sending() || (draft().trim().length === 0 && draftImages().length === 0)}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded-full bg-primary active:bg-primary/90 disabled:opacity-30"
                  onPress={handleSend}
                >
                  <Icon name="arrow-up" size={14} color={token("primary-foreground")} />
                </Button>
              </View>
            </View>
            <If when={mention() !== null}>
              <TeamMentionCandidates
                candidates={mentionCandidates()}
                selected={mentionIndex()}
                onHover={(index) => mentionIndex.set(index)}
                onSelect={chooseMentionCandidate}
              />
            </If>
          </View>
        </View>
      <ImageViewer
        images={viewerState()?.images ?? []}
        index={viewerState()?.index ?? null}
        onIndexChange={(idx) => {
          const current = viewerState();
          if (current) viewerState.set({ ...current, index: idx });
        }}
        onClose={() => viewerState.set(null)}
      />
      <TaskDialog
        {...props}
        open={Boolean(convertTaskMessage())}
        defaultChannelId={channelId()}
        defaultWorkspaceCwd={props.channel.workspaces?.[0]?.cwd ?? null}
        defaultTitle={convertTaskDraft()?.title ?? null}
        defaultDescription={convertTaskDraft()?.description ?? null}
        defaultAssigneeBotId={convertTaskDraft()?.assigneeBotId ?? null}
        defaultThreadId={threadId()}
        onClose={() => convertTaskMessage.set(null)}
      />
    </View>
  );
}

function formatTeamMemoryBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

function normalizeTeamMemoryFilename(raw: string): string {
  const cleaned = raw
    .trim()
    .replace(/\\/g, "")
    .replace(/\//g, "")
    .replace(/\.\./g, "");
  if (!cleaned) return "";
  return cleaned.endsWith(".md") ? cleaned : `${cleaned}.md`;
}

export function TeamChannelPanel(props: UiContext & { channelId: string }) {
  const { store } = props;
  const settingsOpen = signal(false);
  const quickWorkspacePickerOpen = signal(false);
  const taskCreateDialogOpen = signal(false);
  const taskTitle = signal("");
  const taskAssigneeIndex = signal(0);
  const taskFilter = signal<TaskFilter>("all");
  const editingTaskId = signal<string | null>(null);
  const editTitle = signal("");
  const editDescription = signal("");
  const editAssignee = signal<string | null>(null);
  const editDependsOn = signal<string[]>([]);
  const reviewTaskId = signal<string | null>(null);
  const reviewFeedback = signal("");
  const panelTab = () => store.teamPanelTab();

  // Shared memory editor state
  const selectedFile = signal("MEMORY.md");
  const memoryDraft = signal("");
  const memoryDirty = signal(false);
  const memoryBusy = signal(false);
  const memoryNotice = signal("");
  const memoryError = signal("");
  const creatingNote = signal(false);
  const newNoteName = signal("");
  let lastLoadedFileKey = "";

  const channel = () => store.teamChannels().find((c) => c.channel_id === props.channelId) ?? null;
  const tasks = () => store.tasks()[props.channelId] ?? [];
  const assignments = () => store.teamAssignments()[props.channelId] ?? [];
  const filteredTasks = () => {
    const filter = taskFilter();
    if (filter === "all") return tasks();
    return tasks().filter((task) => task.status === filter);
  };
  const taskCountForFilter = (filter: TaskFilter) => {
    if (filter === "all") return tasks().length;
    return tasks().filter((task) => task.status === filter).length;
  };
  const threadId = () => (store.activeTeamChannelId() === props.channelId ? store.activeTeamThreadId() : null);
  const stream = () => store.teamStreams()[store.teamRoomKey(props.channelId, threadId())] ?? null;
  const isCollaborating = () => store.isTeamChannelRunning(props.channelId);

  effect(() => {
    const id = props.channelId;
    const tab = panelTab();
    queueMicrotask(() => {
      if (tab === "memory") {
        void store.inspectTeamMemory(id);
      } else if (tab === "activity") {
        void store.loadTeamAssignments(id);
      } else if (tab === "routines") {
        void store.loadRoutines({ teamChannelId: id });
      }
    });
  });

  const memoryInspection = () => store.teamMemories()[props.channelId] ?? null;
  const memoryFiles = (): BotMemoryFile[] => {
    const files = memoryInspection()?.files ?? [];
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
    if (!target || target.owner !== `team:${props.channelId}`) return;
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
    const key = `${props.channelId}:${match.path}:${match.updated_at_ms}:${match.content.length}`;
    const shouldLoadContent = !memoryDirty() && key !== lastLoadedFileKey;
    if (shouldLoadContent) lastLoadedFileKey = key;
    if (!nextPath && !shouldLoadContent) return;
    const nextContent = match.content;
    queueMicrotask(() => {
      if (nextPath) selectedFile.set(nextPath);
      if (shouldLoadContent && !memoryDirty()) memoryDraft.set(nextContent);
    });
  });

  const selectMemoryFile = (path: string) => {
    selectedFile.set(path);
    memoryDirty.set(false);
    memoryNotice.set("");
    memoryError.set("");
    const match = memoryFiles().find((f) => f.path === path);
    if (match) {
      lastLoadedFileKey = `${props.channelId}:${match.path}:${match.updated_at_ms}:${match.content.length}`;
      memoryDraft.set(match.content);
    }
  };

  const saveTeamMemory = async () => {
    const path = selectedFile();
    if (!path) return;
    memoryBusy.set(true);
    memoryError.set("");
    memoryNotice.set("");
    try {
      const report = await store.saveTeamMemory(props.channelId, path, memoryDraft());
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

  const createTeamMemoryNote = async () => {
    const normalized = normalizeTeamMemoryFilename(newNoteName());
    if (!normalized) return;
    memoryBusy.set(true);
    memoryError.set("");
    try {
      const title = normalized.replace(/\.md$/i, "");
      await store.saveTeamMemory(props.channelId, normalized, `# ${title}\n\n`);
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

  const deleteTeamMemoryFile = async () => {
    const path = selectedFile();
    if (!path) return;
    memoryBusy.set(true);
    memoryError.set("");
    try {
      await store.deleteTeamMemory(props.channelId, path);
      memoryDirty.set(false);
      lastLoadedFileKey = "";
      if (path !== "MEMORY.md") selectedFile.set("MEMORY.md");
      memoryNotice.set(
        path === "MEMORY.md"
          ? t("bot.inspector.memory.cleared")
          : t("bot.inspector.memory.deleted", { path }),
      );
    } catch (error) {
      memoryError.set(error instanceof Error ? error.message : String(error));
    } finally {
      memoryBusy.set(false);
    }
  };

  const members = () => {
    const ch = channel();
    if (!ch) return [];
    return ch.member_bot_ids.map((id) => {
      const bot = store.botById(id);
      return bot ?? { bot_id: id, name: id, avatar: null };
    });
  };

  const effectiveLeadId = () => {
    const ch = channel();
    if (!ch) return null;
    const explicit = ch.lead_bot_id;
    if (explicit && ch.member_bot_ids.includes(explicit)) return explicit;
    for (const id of ch.member_bot_ids) {
      if (store.botById(id)?.capabilities.control_plane) return id;
    }
    return ch.member_bot_ids[0] ?? null;
  };

  const currentAssignee = () => {
    const list = channel()?.member_bot_ids ?? [];
    if (list.length === 0) return null;
    const idx = taskAssigneeIndex() % (list.length + 1);
    return idx === 0 ? null : (list[idx - 1] ?? null);
  };

  const handleAddTask = () => {
    const title = taskTitle().trim();
    if (!title) return;
    const now = Date.now();
    const task: Task = {
      task_id: `task-${now.toString(36)}`,
      channel_id: props.channelId,
      title,
      description: "",
      assignee_bot_id: currentAssignee(),
      status: "todo",
      result_summary: null,
      assignment_id: null,
      created_at_ms: now,
      updated_at_ms: now,
    };
    taskTitle.set("");
    void store.upsertTask(task);
  };

  const cycleStatus = (task: Task) => {
    void store.upsertTask({
      ...task,
      status: nextTaskStatus(task.status),
      updated_at_ms: Date.now(),
    });
  };

  const startEditTask = (task: Task) => {
    reviewTaskId.set(null);
    editingTaskId.set(task.task_id);
    editTitle.set(task.title);
    editDescription.set(task.description ?? "");
    editAssignee.set(task.assignee_bot_id ?? null);
    editDependsOn.set([...(task.depends_on ?? [])]);
  };

  const toggleEditDep = (depTaskId: string) => {
    editDependsOn.update((prev) => (
      prev.includes(depTaskId)
        ? prev.filter((id) => id !== depTaskId)
        : [...prev, depTaskId]
    ));
  };

  const cycleEditAssignee = () => {
    const list = channel()?.member_bot_ids ?? [];
    if (list.length === 0) {
      editAssignee.set(null);
      return;
    }
    const current = editAssignee();
    if (!current) {
      editAssignee.set(list[0] ?? null);
      return;
    }
    const idx = list.indexOf(current);
    editAssignee.set(idx < 0 || idx + 1 >= list.length ? null : (list[idx + 1] ?? null));
  };

  const saveEditTask = (task: Task) => {
    const title = editTitle().trim();
    if (!title) return;
    editingTaskId.set(null);
    void store.upsertTask({
      ...task,
      title,
      description: editDescription().trim(),
      assignee_bot_id: editAssignee(),
      depends_on: editDependsOn(),
      updated_at_ms: Date.now(),
    });
  };

  const unsatisfiedDepLabels = (task: Task): string[] => {
    const deps = task.depends_on ?? [];
    if (deps.length === 0) return [];
    const all = tasks();
    const pending: string[] = [];
    for (const depId of deps) {
      const target = all.find((candidate) => candidate.task_id === depId);
      if (target && !isTaskDependencySatisfied(target.status)) {
        pending.push(target.number && target.number > 0 ? `#${target.number}` : target.title);
      }
    }
    return pending;
  };

  const approveTask = (task: Task) => {
    if (reviewTaskId() === task.task_id) {
      reviewTaskId.set(null);
      reviewFeedback.set("");
    }
    void store.upsertTask({
      ...task,
      status: "done",
      updated_at_ms: Date.now(),
    });
  };

  const submitReviewChanges = (task: Task) => {
    const feedback = reviewFeedback().trim();
    if (!feedback) return;
    reviewTaskId.set(null);
    reviewFeedback.set("");
    void store.sendBackTeamTask(task, feedback);
  };

  const dispatchTask = (task: Task) => {
    void store.dispatchTask(task);
  };

  const renderAssignmentRow = (item: () => Assignment) => {
    const expandKey = () => `team-asgn-${item().assignment_id}`;
    const open = () => store.isExpanded(expandKey());
    const events = () => store.assignmentEvents()[item().assignment_id] ?? [];
    const targetBot = () => {
      const id = item().target_bot_id;
      if (!id) return null;
      return store.botById(id) ?? { bot_id: id, name: id };
    };
    const duration = () => {
      const a = item();
      if (a.ended_at_ms && a.ended_at_ms >= a.created_at_ms) {
        return formatCompactDuration(a.ended_at_ms - a.created_at_ms);
      }
      return null;
    };
    const toggle = () => {
      const willOpen = !open();
      toggleExpanded(props, expandKey());
      if (willOpen) {
        void store.loadAssignmentEvents(item().assignment_id);
      }
    };
    return (
      <View
        testID={`team-assignment-${item().assignment_id}`}
        class="rounded-lg border border-border/80 bg-card px-2.5 py-2"
      >
        <Disclosure
          open={open}
          customTrigger
          contentTestID={`team-assignment-events-${item().assignment_id}`}
          contentClass="mt-2 gap-1.5 border-t border-border/60 pt-2"
          content={
            <View class="gap-1.5">
              <If when={Boolean(item().error)}>
                <Text class="rounded bg-destructive/10 px-2 py-1 text-[11px] text-destructive">
                  {item().error}
                </Text>
              </If>
              <If when={events().length === 0}>
                <Text class="text-[11px] text-muted-foreground">{t("team.activity.no_events")}</Text>
              </If>
              <Each of={events()} key={(ev) => ev.event_id}>
                {(ev) => (
                  <View class="flex-row items-start gap-2">
                    <Text class="shrink-0 font-mono text-[10px] text-muted-foreground">
                      {formatClock(ev().created_at_ms)}
                    </Text>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-[11px] font-medium text-foreground">
                        {ev().from_status
                          ? `${t(assignmentStatusLabelKey(ev().from_status!))} → ${t(assignmentStatusLabelKey(ev().to_status))}`
                          : t(assignmentStatusLabelKey(ev().to_status))}
                      </Text>
                      <If when={ev().detail.trim().length > 0}>
                        <Text class="text-[11px] text-muted-foreground">{ev().detail}</Text>
                      </If>
                    </View>
                  </View>
                )}
              </Each>
            </View>
          }
        >
          <DisclosureTrigger
            role="button"
            testID={`team-assignment-toggle-${item().assignment_id}`}
            accessibilityState={{ expanded: open() }}
            class="group w-full gap-1.5"
            onPress={toggle}
          >
            {(hovered) => (
              <>
                <View class="flex-row items-center gap-1.5">
                  <If when={targetBot() !== null}>
                    <BotAvatar bot={targetBot()!} sizePx={16} />
                  </If>
                  <Text
                    style={{ numberOfLines: 1 }}
                    class={hovered()
                      ? "min-w-0 flex-1 text-left text-xs font-medium text-foreground"
                      : "min-w-0 flex-1 text-left text-xs font-medium text-foreground"}
                  >
                    {targetBot()?.name ?? item().assignment_id}
                  </Text>
                  <View class={`rounded-full border px-1.5 py-0.5 ${assignmentStatusClass(item().status)}`}>
                    <Text class="text-[10px] font-medium">
                      {t(assignmentStatusLabelKey(item().status))}
                    </Text>
                  </View>
                  <Icon
                    name={open() ? "chevron-down" : "chevron-right"}
                    size={12}
                    color={token(hovered() ? "foreground" : "muted-foreground")}
                  />
                </View>
                <View class="flex-row flex-wrap items-center gap-1.5">
                  <Text class="text-[10px] text-muted-foreground">
                    {formatClock(item().created_at_ms)}
                  </Text>
                  <If when={duration() !== null}>
                    <Text class="font-mono text-[10px] text-muted-foreground">{duration()}</Text>
                  </If>
                  <If when={item().hop > 0}>
                    <Text class="rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                      {t("team.handoff.hop", { hop: String(item().hop) })}
                    </Text>
                  </If>
                  <If when={item().has_external_side_effect}>
                    <Text
                      testID={`team-assignment-side-effect-${item().assignment_id}`}
                      class="rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning"
                    >
                      {t("team.activity.side_effect")}
                    </Text>
                  </If>
                </View>
                <If when={item().summary.trim().length > 0}>
                  <Text style={{ numberOfLines: 2 }} class="text-left text-[11px] text-muted-foreground">
                    {item().summary}
                  </Text>
                </If>
              </>
            )}
          </DisclosureTrigger>
        </Disclosure>
      </View>
    );
  };

  return (
    <View testID="team-task-board" class="min-h-0 flex-1 bg-background">
      <If when={channel() !== null}>
        <View class="shrink-0 gap-2.5 border-b border-border/70 px-3 py-3">
          <View class="flex-row items-center gap-2.5">
            <GroupAvatarStack members={members()} size={34} />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text style={{ numberOfLines: 1 }} class="text-sm font-semibold text-foreground">
                {channel()!.name}
              </Text>
              <Text class="text-[11px] text-muted-foreground">
                {isCollaborating()
                  ? t("team.panel.status_running")
                  : t("team.panel.status_idle")}
              </Text>
            </View>
            <Button
              testID="team-settings-btn"
              accessibilityLabel={t("team.settings.title")}
              class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted"
              onPress={() => settingsOpen.set(true)}
            >
              <Icon name="settings" size={14} color={token("muted-foreground")} />
            </Button>
          </View>

          <If when={channel()!.description.trim().length > 0}>
            <Text class="text-xs leading-5 text-muted-foreground">
              {channel()!.description}
            </Text>
          </If>

          <View class="flex-row flex-wrap items-center gap-1.5">
            <Each of={members()} key={(m) => m.bot_id}>
              {(member) => {
                const lead = () => member().bot_id === effectiveLeadId();
                const speaking = () => Boolean(stream()?.running) && stream()?.bot_id === member().bot_id;
                return (
                  <Button
                    testID={`team-header-member-${member().bot_id}`}
                    class={`flex-row items-center gap-1 rounded-full border px-2 py-0.5 hover:bg-accent ${
                      speaking()
                        ? "border-primary/60 bg-primary/15"
                        : "border-border/70 bg-background/60"
                    }`}
                    onPress={() => store.insertTeamMention(props.channelId, member().bot_id, member().name)}
                  >
                    <BotAvatar bot={member()} size="xs" />
                    <Text class="text-[11px] text-foreground">{member().name}</Text>
                    <If when={lead()}>
                      <Icon name="crown" size={10} color={token("primary")} />
                    </If>
                    <If when={speaking()}>
                      <Icon name="loader-circle" size={10} class="animate-spin" color={token("primary")} />
                    </If>
                  </Button>
                );
              }}
            </Each>
          </View>

          <View class="flex-row flex-wrap items-center gap-1.5">
            <Each of={channel()!.workspaces} key={(ws) => `${ws.device_id ?? "local"}:${ws.cwd}`}>
              {(ws, idx) => (
                <View
                  testID={`team-workspace-chip-${idx()}`}
                  class="flex-row items-center gap-1 rounded-full border border-border/70 bg-background/60 pl-2 pr-1 py-0.5"
                >
                  <Icon name="folder-open" size={11} color={token("muted-foreground")} />
                  <Text class="text-[11px] text-muted-foreground">
                    {shortWorkspaceName(ws().cwd)}
                  </Text>
                  <Button
                    testID={`team-workspace-remove-${idx()}`}
                    accessibilityLabel={t("common.remove")}
                    class="h-4 w-4 items-center justify-center rounded-full hover:bg-muted"
                    onPress={() => {
                      const ch = channel();
                      if (!ch) return;
                      const target = ws();
                      const next = ch.workspaces.filter(
                        (item) => !(item.cwd === target.cwd && (item.device_id ?? null) === (target.device_id ?? null)),
                      );
                      void store.upsertTeamChannel({ ...ch, workspaces: next }, false).catch((err) => {
                        store.teamError.set(String(err));
                      });
                    }}
                  >
                    <Icon name="x" size={9} color={token("muted-foreground")} />
                  </Button>
                </View>
              )}
            </Each>
            <Button
              testID="team-bind-workspace-btn"
              class="flex-row items-center gap-1 rounded-full border border-dashed border-border px-2 py-0.5 hover:bg-muted"
              onPress={() => quickWorkspacePickerOpen.set(true)}
            >
              <Icon name="folder-plus" size={11} color={token("muted-foreground")} />
              <Text class="text-[11px] text-muted-foreground">{t("team.workspace.bind")}</Text>
            </Button>
          </View>

          <Segmented
            testID="team-panel-tabs"
            class="w-full"
            tabClass="flex-1"
            value={panelTab()}
            onChange={(next) => {
              store.teamPanelTab.set(next);
              if (next === "memory") void store.inspectTeamMemory(props.channelId);
              else if (next === "activity") void store.loadTeamAssignments(props.channelId);
              else if (next === "routines") void store.loadRoutines({ teamChannelId: props.channelId });
            }}
            options={[
              { value: "board", label: t("team.panel.tab.board") },
              { value: "activity", label: t("team.panel.tab.activity") },
              { value: "routines", label: t("team.panel.tab.routines") },
              { value: "memory", label: t("team.panel.tab.memory") },
            ]}
          />
        </View>

        <If when={panelTab() === "board"}>
          <View class="shrink-0 flex-row items-center justify-between gap-1.5 border-b border-border/70 px-3 py-2">
            <View class="flex-row items-center gap-1.5">
              <Icon name="list-checks" size={13} color={token("primary")} />
              <Text class="text-xs font-semibold text-foreground">{t("team.board.title")}</Text>
              <Text class="text-[11px] text-muted-foreground">{String(tasks().length)}</Text>
            </View>
            <View class="flex-row items-center gap-1">
              <Button
                testID="team-task-open-dialog-btn"
                accessibilityLabel={t("task.dialog.create_title")}
                class="flex-row items-center gap-1 rounded-(--radius) border border-border/80 bg-background px-2 py-0.5 hover:bg-muted"
                onPress={() => taskCreateDialogOpen.set(true)}
              >
                <Icon name="plus" size={10} color={token("primary")} />
                <Text class="text-[10px] font-medium text-foreground">{t("team.tasks.new")}</Text>
              </Button>
              <Button
                testID="team-board-expand-btn"
                accessibilityLabel={t("team.board.expand_full")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                onPress={() => void store.openTasksWorkspace(props.channelId)}
              >
                <Icon name="maximize-2" size={11} color={token("muted-foreground")} />
              </Button>
            </View>
          </View>

          <View class="shrink-0 gap-1.5 border-b border-border/70 p-2.5">
            <Input
              testID="team-task-title-input"
              value={taskTitle()}
              placeholder={t("task.placeholder")}
              onChange={({ value }) => taskTitle.set(value)}
              onSubmit={handleAddTask}
              class="w-full rounded-(--radius) border border-border bg-background px-2.5 py-1.5 text-xs text-foreground"
            />
            <View class="flex-row items-center justify-between gap-1.5">
              <Button
                testID="team-task-assignee-btn"
                class="min-w-0 flex-1 flex-row items-center gap-1 rounded-(--radius) border border-border/70 bg-background px-2 py-1 hover:bg-muted"
                onPress={() => taskAssigneeIndex.update((n) => n + 1)}
              >
                <Icon name="bot" size={11} color={token("muted-foreground")} />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-[11px] text-muted-foreground">
                  {currentAssignee()
                    ? `@${currentAssignee()}`
                    : t("task.unassigned")}
                </Text>
              </Button>
              <Button
                testID="team-task-add-btn"
                disabled={taskTitle().trim().length === 0}
                class="shrink-0 flex-row items-center gap-1 rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90 disabled:opacity-40"
                onPress={handleAddTask}
              >
                <Icon name="plus" size={11} color={token("primary-foreground")} />
                <Text class="text-[11px] font-medium text-primary-foreground">{t("task.add")}</Text>
              </Button>
            </View>
            <If when={tasks().length > 0}>
              <Scroll horizontal class="w-full" contentClass="flex-row items-center gap-1 pt-0.5">
                <Each of={TASK_FILTERS} key={(f) => f}>
                  {(filter) => {
                    const active = () => taskFilter() === filter();
                    const count = () => taskCountForFilter(filter());
                    const label = () => filter() === "all"
                      ? t("task.filter.all")
                      : t(taskStatusLabelKey(filter() as TaskStatus));
                    return (
                      <Button
                        testID={`team-task-filter-${filter()}`}
                        selected={active()}
                        class={`shrink-0 rounded-full border px-2 py-0.5 ${
                          active()
                            ? "border-primary/60 bg-primary/15"
                            : "border-border/70 bg-background/60 hover:bg-muted"
                        }`}
                        onPress={() => taskFilter.set(filter())}
                      >
                        <Text class={`text-[10px] ${active() ? "text-primary" : "text-muted-foreground"}`}>
                          {`${label()} ${count()}`}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </Scroll>
            </If>
          </View>

          <Scroll class="min-h-0 flex-1" contentClass="gap-2 p-2.5">
            <If when={filteredTasks().length === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">
                {tasks().length === 0 ? t("team.board.empty") : t("team.board.filter_empty")}
              </Text>
            </If>
            <Each of={filteredTasks()} key={(task) => task.task_id}>
              {(task) => {
                const isEditing = () => editingTaskId() === task().task_id;
                const isReviewing = () => reviewTaskId() === task().task_id;
                const canDispatch = () => task().status !== "done" && task().status !== "cancelled" && task().status !== "in_review";
                const pendingDeps = () => unsatisfiedDepLabels(task());
                const hasDeps = () => (task().depends_on?.length ?? 0) > 0;
                const depCandidates = () => tasks().filter((candidate) => candidate.task_id !== task().task_id);
                return (
                  <View
                    testID={`team-task-${task().task_id}`}
                    class="gap-1.5 rounded-lg border border-border/80 bg-card p-2.5"
                  >
                    <If when={!isEditing()}>
                      <View class="flex-row items-start justify-between gap-1.5">
                        <Button
                          testID={`team-task-open-detail-${task().task_id}`}
                          class="min-w-0 flex-1 flex-row items-start gap-1.5"
                          onPress={() => void store.openTasksWorkspace(props.channelId, task().task_id)}
                        >
                          <If when={(task().number ?? 0) > 0}>
                            <Text
                              testID={`team-task-number-${task().task_id}`}
                              class="mt-0.5 shrink-0 rounded bg-muted px-1 py-0.25 font-mono text-[10px] font-semibold text-muted-foreground"
                            >
                              {`#${task().number}`}
                            </Text>
                          </If>
                          <Text class="min-w-0 flex-1 text-left text-xs font-medium text-foreground hover:underline">
                            {task().title}
                          </Text>
                        </Button>
                        <View class="shrink-0 flex-row items-center gap-0.5">
                          <If when={canDispatch()}>
                            <Button
                              testID={`team-task-dispatch-${task().task_id}`}
                              accessibilityLabel={t("task.dispatch")}
                              class="h-5 flex-row items-center gap-0.5 rounded px-1.5 hover:bg-primary/15"
                              onPress={() => dispatchTask(task())}
                            >
                              <Icon name="play" size={10} color={token("primary")} />
                              <Text class="text-[10px] font-medium text-primary">{t("task.dispatch")}</Text>
                            </Button>
                          </If>
                          <Button
                            testID={`team-task-edit-${task().task_id}`}
                            accessibilityLabel={t("task.edit")}
                            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                            onPress={() => startEditTask(task())}
                          >
                            <Icon name="pencil" size={10} color={token("muted-foreground")} />
                          </Button>
                          <Button
                            testID={`team-task-delete-${task().task_id}`}
                            accessibilityLabel={t("task.delete")}
                            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                            onPress={() => void store.deleteTask(props.channelId, task().task_id)}
                          >
                            <Icon name="trash" size={11} color={token("muted-foreground")} />
                          </Button>
                        </View>
                      </View>
                      <If when={task().description.trim().length > 0}>
                        <Text class="text-[11px] leading-4 text-muted-foreground">
                          {task().description}
                        </Text>
                      </If>
                      <View class="flex-row flex-wrap items-center gap-1.5">
                        <Button
                          testID={`team-task-status-${task().task_id}`}
                          class={`rounded-full border px-2 py-0.5 ${taskStatusClass(task().status)}`}
                          onPress={() => cycleStatus(task())}
                        >
                          <Text class="text-[10px] font-medium">
                            {t(taskStatusLabelKey(task().status))}
                          </Text>
                        </Button>
                        <If when={Boolean(task().assignee_bot_id)}>
                          <Text class="text-[10px] text-muted-foreground">
                            {`@${task().assignee_bot_id}`}
                          </Text>
                        </If>
                        <If when={(task().attachments?.length ?? 0) > 0}>
                          <View class="flex-row items-center gap-0.5">
                            <Icon name="paperclip" size={9} color={token("muted-foreground")} />
                            <Text class="text-[10px] text-muted-foreground">
                              {String(task().attachments!.length)}
                            </Text>
                          </View>
                        </If>
                        <If when={(task().comment_count ?? 0) > 0}>
                          <View class="flex-row items-center gap-0.5">
                            <Icon name="message-square" size={9} color={token("muted-foreground")} />
                            <Text class="text-[10px] text-muted-foreground">
                              {String(task().comment_count)}
                            </Text>
                          </View>
                        </If>
                        <If when={pendingDeps().length > 0}>
                          <View
                            testID={`team-task-waiting-${task().task_id}`}
                            class="flex-row items-center gap-1 rounded-full border border-warning/35 bg-warning/10 px-1.5 py-0.5"
                          >
                            <Icon name="clock" size={9} color={token("warning")} />
                            <Text class="text-[10px] font-medium text-warning">
                              {t("task.waiting_on", { deps: pendingDeps().join(", ") })}
                            </Text>
                          </View>
                        </If>
                        <If when={hasDeps() && pendingDeps().length === 0 && task().status === "todo"}>
                          <View
                            testID={`team-task-ready-${task().task_id}`}
                            class="flex-row items-center gap-1 rounded-full border border-success/35 bg-success/10 px-1.5 py-0.5"
                          >
                            <Icon name="check" size={9} color={token("success")} />
                            <Text class="text-[10px] font-medium text-success">
                              {t("task.ready")}
                            </Text>
                          </View>
                        </If>
                      </View>
                      <If when={Boolean(task().result_summary)}>
                        <Text class="text-[11px] text-muted-foreground">
                          {task().result_summary}
                        </Text>
                      </If>
                      <If when={task().status === "in_review"}>
                        <View class="gap-1.5 border-t border-border/60 pt-1.5">
                          <View class="flex-row items-center gap-1.5">
                            <Button
                              testID={`team-task-approve-${task().task_id}`}
                              class="flex-row items-center gap-1 rounded-(--radius) border border-success/40 bg-success/10 px-2 py-1 hover:bg-success/20"
                              onPress={() => approveTask(task())}
                            >
                              <Icon name="check" size={10} color={token("success")} />
                              <Text class="text-[10px] font-medium text-success">{t("task.approve")}</Text>
                            </Button>
                            <Button
                              testID={`team-task-reject-${task().task_id}`}
                              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-muted"
                              onPress={() => {
                                if (isReviewing()) {
                                  reviewTaskId.set(null);
                                  reviewFeedback.set("");
                                } else {
                                  reviewTaskId.set(task().task_id);
                                  reviewFeedback.set("");
                                }
                              }}
                            >
                              <Icon name="reply" size={10} color={token("muted-foreground")} />
                              <Text class="text-[10px] font-medium text-foreground">{t("task.request_changes")}</Text>
                            </Button>
                          </View>
                          <If when={isReviewing()}>
                            <View class="flex-row items-center gap-1.5">
                              <Input
                                testID={`team-task-review-input-${task().task_id}`}
                                autoFocus
                                value={reviewFeedback()}
                                placeholder={t("task.review_placeholder")}
                                onChange={({ value }) => reviewFeedback.set(value)}
                                onSubmit={() => submitReviewChanges(task())}
                                class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1 text-xs text-foreground"
                              />
                              <Button
                                testID={`team-task-review-send-${task().task_id}`}
                                disabled={reviewFeedback().trim().length === 0}
                                class="shrink-0 rounded-(--radius) bg-primary px-2 py-1 hover:opacity-90 disabled:opacity-40"
                                onPress={() => submitReviewChanges(task())}
                              >
                                <Text class="text-[10px] font-medium text-primary-foreground">
                                  {t("task.review_send")}
                                </Text>
                              </Button>
                            </View>
                          </If>
                        </View>
                      </If>
                    </If>

                    <If when={isEditing()}>
                      <View class="gap-1.5">
                        <Input
                          testID={`team-task-edit-title-${task().task_id}`}
                          autoFocus
                          value={editTitle()}
                          placeholder={t("task.placeholder")}
                          onChange={({ value }) => editTitle.set(value)}
                          onSubmit={() => saveEditTask(task())}
                          class="w-full rounded-(--radius) border border-border bg-background px-2 py-1 text-xs text-foreground"
                        />
                        <Input
                          testID={`team-task-edit-desc-${task().task_id}`}
                          multiline
                          value={editDescription()}
                          placeholder={t("task.description_placeholder")}
                          onChange={({ value }) => editDescription.set(value)}
                          class="min-h-14 w-full rounded-(--radius) border border-border bg-background px-2 py-1 text-xs text-foreground"
                        />
                        <If when={depCandidates().length > 0}>
                          <View class="gap-1">
                            <Text class="text-[10px] font-medium text-muted-foreground">
                              {t("task.depends_on")}
                            </Text>
                            <View class="flex-row flex-wrap items-center gap-1">
                              <Each of={depCandidates()} key={(dep) => dep.task_id}>
                                {(dep) => {
                                  const selected = () => editDependsOn().includes(dep().task_id);
                                  const label = () => {
                                    const current = dep();
                                    return current.number && current.number > 0
                                      ? `#${current.number} ${current.title}`
                                      : current.title;
                                  };
                                  return (
                                    <Button
                                      testID={`team-task-edit-dep-${task().task_id}-${dep().task_id}`}
                                      selected={selected()}
                                      class={`max-w-full rounded-full border px-2 py-0.5 ${
                                        selected()
                                          ? "border-primary/60 bg-primary/15"
                                          : "border-border/70 bg-background hover:bg-muted"
                                      }`}
                                      onPress={() => toggleEditDep(dep().task_id)}
                                    >
                                      <Text
                                        style={{ numberOfLines: 1 }}
                                        class={`text-[10px] ${selected() ? "text-primary" : "text-muted-foreground"}`}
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
                        <View class="flex-row items-center justify-between gap-1.5">
                          <Button
                            testID={`team-task-edit-assignee-${task().task_id}`}
                            class="min-w-0 flex-1 flex-row items-center gap-1 rounded-(--radius) border border-border/70 bg-background px-2 py-1 hover:bg-muted"
                            onPress={cycleEditAssignee}
                          >
                            <Icon name="bot" size={11} color={token("muted-foreground")} />
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-[11px] text-muted-foreground">
                              {editAssignee() ? `@${editAssignee()}` : t("task.unassigned")}
                            </Text>
                          </Button>
                          <Button
                            testID={`team-task-edit-cancel-${task().task_id}`}
                            class="rounded-(--radius) border border-border px-2 py-1 hover:bg-muted"
                            onPress={() => editingTaskId.set(null)}
                          >
                            <Text class="text-[11px] text-muted-foreground">{t("common.cancel")}</Text>
                          </Button>
                          <Button
                            testID={`team-task-edit-save-${task().task_id}`}
                            disabled={editTitle().trim().length === 0}
                            class="rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90 disabled:opacity-40"
                            onPress={() => saveEditTask(task())}
                          >
                            <Text class="text-[11px] font-medium text-primary-foreground">{t("settings.bots.save")}</Text>
                          </Button>
                        </View>
                      </View>
                    </If>
                  </View>
                );
              }}
            </Each>
          </Scroll>
        </If>

        <If when={panelTab() === "activity"}>
          <View testID="team-activity-panel" class="min-h-0 flex-1">
            <View class="shrink-0 flex-row items-center justify-between border-b border-border/70 px-3 py-2">
              <View class="flex-row items-center gap-1.5">
                <Icon name="clock" size={13} color={token("primary")} />
                <Text class="text-xs font-semibold text-foreground">{t("team.activity.title")}</Text>
                <Text class="text-[11px] text-muted-foreground">{String(assignments().length)}</Text>
              </View>
              <Button
                testID="team-activity-refresh"
                accessibilityLabel={t("bot.inspector.memory.refresh")}
                class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                onPress={() => void store.loadTeamAssignments(props.channelId)}
              >
                <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
              </Button>
            </View>
            <List
              class="min-h-0 flex-1"
              contentClass="gap-2 p-2.5"
              each={assignments()}
              keyExtractor={(item) => item.assignment_id}
              estimatedItemSize={76}
              scrollbar
              header={
                <If when={assignments().length === 0}>
                  <Text class="py-6 text-center text-xs text-muted-foreground">
                    {t("team.activity.empty")}
                  </Text>
                </If>
              }
            >
              {(item) => renderAssignmentRow(item)}
            </List>
          </View>
        </If>

        <If when={panelTab() === "routines"}>
          <View testID="team-routines-panel" class="min-h-0 flex-1">
            <RoutinesPanel
              {...props}
              teamChannelId={props.channelId}
              teamThreadId={threadId()}
              cwd={channel()?.workspaces?.[0]?.cwd ?? null}
            />
          </View>
        </If>

        <If when={panelTab() === "memory"}>
          <View testID="team-memory-panel" class="min-h-0 flex-1 gap-2 p-3">
            <If when={memoryInspection() !== null}>
              <View testID="team-memory-budget" class="flex-row flex-wrap items-center gap-2 rounded-lg border border-border bg-muted/30 px-2.5 py-1.5">
                <Text class="text-[11px] text-muted-foreground">
                  {t("bot.inspector.memory.budget", {
                    lines: memoryInspection()!.budget.lines,
                    maxLines: memoryInspection()!.budget.max_lines,
                    size: formatTeamMemoryBytes(memoryInspection()!.budget.bytes),
                    maxSize: formatTeamMemoryBytes(memoryInspection()!.budget.max_bytes),
                  })}
                </Text>
                <If when={memoryInspection()!.budget.over_budget}>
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
                        testID={`team-memory-file-${file().path}`}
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
                testID="team-memory-new"
                accessibilityLabel={t("bot.inspector.memory.new_note")}
                class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
                onPress={() => creatingNote.update((v) => !v)}
              >
                <Icon name="plus" size={12} color={token("foreground")} />
              </Button>
              <Button
                testID="team-memory-refresh"
                accessibilityLabel={t("bot.inspector.memory.refresh")}
                class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
                onPress={() => {
                  memoryDirty.set(false);
                  lastLoadedFileKey = "";
                  void store.inspectTeamMemory(props.channelId);
                }}
              >
                <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
              </Button>
            </View>
            <If when={creatingNote()}>
              <View class="flex-row items-center gap-1.5">
                <Input
                  testID="team-memory-new-name"
                  autoFocus
                  value={newNoteName()}
                  placeholder={t("bot.inspector.memory.new_placeholder")}
                  onChange={({ value }) => newNoteName.set(value)}
                  onSubmit={() => void createTeamMemoryNote()}
                  class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1 font-mono text-xs text-foreground"
                />
                <Button
                  testID="team-memory-new-confirm"
                  class="rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90"
                  onPress={() => void createTeamMemoryNote()}
                >
                  <Text class="text-xs font-medium text-primary-foreground">{t("common.confirm")}</Text>
                </Button>
              </View>
            </If>
            <Input
              testID="team-memory-editor"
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
              <Text testID="team-memory-error" class="text-xs text-destructive">{memoryError()}</Text>
            </If>
            <If when={memoryNotice().length > 0}>
              <Text testID="team-memory-notice" class="text-xs text-muted-foreground">{memoryNotice()}</Text>
            </If>
            <View class="flex-row items-center justify-between gap-2">
              <Button
                testID="team-memory-save"
                disabled={memoryBusy()}
                class="rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90 disabled:opacity-40"
                onPress={() => void saveTeamMemory()}
              >
                <Text class="text-xs font-medium text-primary-foreground">{t("settings.bots.save")}</Text>
              </Button>
              <Button
                testID="team-memory-delete"
                disabled={memoryBusy()}
                class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-destructive/10 disabled:opacity-40"
                onPress={() => void deleteTeamMemoryFile()}
              >
                <Text class="text-xs text-destructive">
                  {t(selectedFile() === "MEMORY.md" ? "bot.inspector.memory.clear" : "settings.bots.delete")}
                </Text>
              </Button>
            </View>
          </View>
        </If>

        <TeamSettingsDialog
          {...props}
          channel={channel()!}
          open={settingsOpen()}
          onClose={() => settingsOpen.set(false)}
        />

        <TaskDialog
          {...props}
          open={taskCreateDialogOpen()}
          defaultChannelId={props.channelId}
          onClose={() => taskCreateDialogOpen.set(false)}
        />

        <If when={quickWorkspacePickerOpen()}>
          <DirectoryPicker
            {...props}
            onSelect={(path, remoteDeviceId) => {
              quickWorkspacePickerOpen.set(false);
              const ch = channel();
              if (!ch) return;
              const binding: TeamWorkspaceBinding = {
                device_id: remoteDeviceId ?? null,
                cwd: path,
              };
              const existing = ch.workspaces.some(
                (ws) => ws.cwd === binding.cwd && (ws.device_id ?? null) === (binding.device_id ?? null),
              );
              if (!existing) {
                void store.upsertTeamChannel(
                  { ...ch, workspaces: [...ch.workspaces, binding] },
                  false,
                ).catch((err) => {
                  store.teamError.set(String(err));
                });
              }
            }}
            onClose={() => quickWorkspacePickerOpen.set(false)}
          />
        </If>
      </If>
    </View>
  );
}

export function TeamSettingsDialog(props: UiContext & {
  channel: TeamChannel;
  open: boolean;
  onClose: () => void;
}) {
  const { store } = props;
  const name = signal("");
  const description = signal("");
  const selectedIds = signal<string[]>([]);
  const leadBotId = signal<string | null>(null);
  const workspaces = signal<TeamWorkspaceBinding[]>([]);
  const maxHops = signal("2");
  const error = signal("");
  const pickerOpen = signal(false);

  effect(() => {
    if (!props.open) return;
    const ch = props.channel;
    queueMicrotask(() => {
      name.set(ch.name);
      description.set(ch.description);
      selectedIds.set([...ch.member_bot_ids]);
      leadBotId.set(ch.lead_bot_id ?? null);
      workspaces.set([...ch.workspaces]);
      maxHops.set(String(ch.max_mention_hops || 2));
      error.set("");
    });
  });

  const toggleMember = (botId: string) => {
    selectedIds.update((list) => {
      const next = list.includes(botId) ? list.filter((id) => id !== botId) : [...list, botId];
      if (leadBotId() && !next.includes(leadBotId()!)) {
        leadBotId.set(next[0] ?? null);
      }
      return next;
    });
  };

  const removeWorkspace = (target: TeamWorkspaceBinding) => {
    workspaces.update((list) =>
      list.filter((ws) => !(ws.cwd === target.cwd && (ws.device_id ?? null) === (target.device_id ?? null))),
    );
  };

  const save = async () => {
    const trimmed = name().trim();
    if (!trimmed) {
      error.set(t("team.create.error_name_required"));
      return;
    }
    const members = selectedIds();
    if (members.length === 0) {
      error.set(t("team.create.error_members_required"));
      return;
    }
    const parsedHops = Math.max(1, Math.min(8, Number.parseInt(maxHops(), 10) || 2));
    const chosenLead = leadBotId() && members.includes(leadBotId()!) ? leadBotId() : null;
    const updated: TeamChannel = {
      ...props.channel,
      name: trimmed,
      description: description().trim(),
      member_bot_ids: members,
      lead_bot_id: chosenLead,
      workspaces: workspaces(),
      max_mention_hops: parsedHops,
      max_turns_per_trigger: Math.max(parsedHops * 2, 4),
    };
    try {
      await store.upsertTeamChannel(updated, false);
      props.onClose();
    } catch (err) {
      error.set(String(err));
    }
  };

  const removeChannel = async () => {
    await store.deleteTeamChannel(props.channel.channel_id);
    props.onClose();
  };

  return (
    <If when={props.open}>
      <Dialog
        open
        animation="fade"
        backdropClass="bg-popover/80"
        backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
        onOpenChange={({ open }) => { if (!open) props.onClose(); }}
        testID="team-settings-dialog"
        class="mx-auto mt-[64px] w-[520px] max-w-[94%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
          <View class="flex-row items-center gap-2">
            <Icon name="sliders-horizontal" size={16} color={token("primary")} />
            <Text class="text-base font-semibold text-foreground">{t("team.settings.title")}</Text>
          </View>
          <Button
            testID="team-settings-close"
            accessibilityLabel={t("common.close")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={props.onClose}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </View>

        <Scroll style={{ maxHeight: 480 }} contentClass="gap-4 px-5 py-4">

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.name_label")}</Text>
            <Input
              testID="team-settings-name"
              value={name()}
              placeholder={t("team.create.name_placeholder")}
              onChange={({ value }) => {
                name.set(value);
                if (error()) error.set("");
              }}
              class="w-full rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.desc_label")}</Text>
            <Input
              testID="team-settings-description"
              value={description()}
              placeholder={t("team.create.desc_placeholder")}
              onChange={({ value }) => description.set(value)}
              class="w-full rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.members_label")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Each of={store.bots()} key={(b) => b.bot_id}>
                {(bot) => {
                  const chosen = () => selectedIds().includes(bot().bot_id);
                  return (
                    <Button
                      testID={`team-settings-member-${bot().bot_id}`}
                      selected={chosen()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${chosen() ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                      onPress={() => toggleMember(bot().bot_id)}
                    >
                      <BotAvatar bot={bot()} size="sm" />
                      <Text class="text-xs text-foreground">{bot().name}</Text>
                      <If when={chosen()}>
                        <Icon name="check" size={11} color={token("primary")} />
                      </If>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.lead.label")}</Text>
            <Text class="text-[11px] text-muted-foreground">{t("team.lead.hint")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Button
                testID="team-settings-lead-auto"
                selected={leadBotId() === null}
                class={`rounded-full border px-2.5 py-1 ${leadBotId() === null ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                onPress={() => leadBotId.set(null)}
              >
                <Text class="text-xs text-foreground">{t("team.lead.auto")}</Text>
              </Button>
              <Each of={selectedIds()} key={(id) => id}>
                {(id) => {
                  const bot = () => store.botById(id()) ?? { bot_id: id(), name: id() };
                  const active = () => leadBotId() === id();
                  return (
                    <Button
                      testID={`team-settings-lead-${id()}`}
                      selected={active()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${active() ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                      onPress={() => leadBotId.set(id())}
                    >
                      <Icon name="crown" size={11} color={active() ? token("primary") : token("muted-foreground")} />
                      <Text class="text-xs text-foreground">{bot().name}</Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-medium text-foreground">{t("team.workspace.label")}</Text>
              <Button
                testID="team-settings-add-workspace"
                class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2 py-1 hover:bg-muted"
                onPress={() => pickerOpen.set(true)}
              >
                <Icon name="folder-plus" size={12} color={token("foreground")} />
                <Text class="text-[11px] text-foreground">{t("team.workspace.add")}</Text>
              </Button>
            </View>
            <If when={workspaces().length === 0}>
              <Text class="text-[11px] text-muted-foreground">{t("team.workspace.empty")}</Text>
            </If>
            <Each of={workspaces()} key={(ws) => `${ws.device_id ?? "local"}:${ws.cwd}`}>
              {(ws) => (
                <View class="flex-row items-center gap-2 rounded-(--radius) border border-border/80 bg-background px-2.5 py-1.5">
                  <Icon name="folder-open" size={13} color={token("muted-foreground")} />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                    {ws().cwd}
                  </Text>
                  <Button
                    accessibilityLabel={t("common.remove")}
                    class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                    onPress={() => removeWorkspace(ws())}
                  >
                    <Icon name="x" size={12} color={token("muted-foreground")} />
                  </Button>
                </View>
              )}
            </Each>
          </View>

          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-foreground">{t("team.create.max_hops")}</Text>
            <Input
              testID="team-settings-hops"
              value={maxHops()}
              onChange={({ value }) => maxHops.set(value)}
              class="w-20 rounded-(--radius) border border-border bg-background px-2.5 py-1 text-center font-mono text-xs text-foreground"
            />
          </View>

          <If when={error() !== ""}>
            <Text class="text-xs text-destructive">{error()}</Text>
          </If>
        </Scroll>

        <View class="flex-row items-center justify-between gap-2 border-t border-border px-5 py-3.5">
          <Button
            testID="team-settings-delete"
            class="flex-row items-center gap-1.5 rounded-(--radius) border border-destructive/40 px-3 py-1.5 hover:bg-destructive/10"
            onPress={() => void removeChannel()}
          >
            <Icon name="trash" size={12} color={token("destructive")} />
            <Text class="text-xs text-destructive">{t("team.channel.delete")}</Text>
          </Button>
          <View class="flex-row items-center gap-2">
            <Button
              testID="team-settings-cancel"
              class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-muted"
              onPress={props.onClose}
            >
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="team-settings-save"
              class="rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90"
              onPress={() => void save()}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("common.save")}</Text>
            </Button>
          </View>
        </View>
      </Dialog>

      <If when={pickerOpen()}>
        <DirectoryPicker
          {...props}
          onSelect={(path, remoteDeviceId) => {
            pickerOpen.set(false);
            const binding: TeamWorkspaceBinding = { device_id: remoteDeviceId ?? null, cwd: path };
            workspaces.update((list) =>
              list.some((ws) => ws.cwd === binding.cwd && (ws.device_id ?? null) === (binding.device_id ?? null))
                ? list
                : [...list, binding],
            );
          }}
          onClose={() => pickerOpen.set(false)}
        />
      </If>
    </If>
  );
}

export function TeamCreateDialog(props: UiContext & {
  open: boolean;
  onClose: () => void;
}) {
  const { store } = props;
  const name = signal("");
  const description = signal("");
  const selectedIds = signal<string[]>([]);
  const leadBotId = signal<string | null>(null);
  const workspaces = signal<TeamWorkspaceBinding[]>([]);
  const pickerOpen = signal(false);
  const maxHops = signal("2");
  const error = signal("");
  const initialized = signal(false);

  const defaultMemberIds = () => {
    const bots = store.bots();
    if (bots.length === 0) return [];
    const preferred = ["pig-coder", "pig-architect"].filter((id) =>
      bots.some((b) => b.bot_id === id),
    );
    if (preferred.length > 0) return preferred;
    return bots.slice(0, 2).map((b) => b.bot_id);
  };

  const ensureDefaultMembers = () => {
    if (initialized()) return;
    const defaults = defaultMemberIds();
    if (defaults.length > 0) {
      selectedIds.set(defaults);
      initialized.set(true);
    }
  };

  const reset = () => {
    name.set("");
    description.set("");
    selectedIds.set([]);
    leadBotId.set(null);
    workspaces.set([]);
    pickerOpen.set(false);
    maxHops.set("2");
    error.set("");
    initialized.set(false);
  };

  const removeWorkspace = (target: TeamWorkspaceBinding) => {
    workspaces.update((list) =>
      list.filter((ws) => !(ws.cwd === target.cwd && (ws.device_id ?? null) === (target.device_id ?? null))),
    );
  };

  const close = () => {
    reset();
    props.onClose();
  };

  const toggleMember = (botId: string) => {
    ensureDefaultMembers();
    selectedIds.update((list) => {
      const next = list.includes(botId) ? list.filter((id) => id !== botId) : [...list, botId];
      if (leadBotId() && !next.includes(leadBotId()!)) {
        leadBotId.set(null);
      }
      return next;
    });
  };

  const effectiveSelected = () => {
    if (!initialized() && selectedIds().length === 0) {
      return defaultMemberIds();
    }
    return selectedIds();
  };

  const submit = async () => {
    const trimmed = name().trim();
    if (!trimmed) {
      error.set(t("team.create.error_name_required"));
      return;
    }
    const members = effectiveSelected();
    if (members.length === 0) {
      error.set(t("team.create.error_members_required"));
      return;
    }
    const parsedHops = Math.max(1, Math.min(8, Number.parseInt(maxHops(), 10) || 2));
    const chosenLead = leadBotId() && members.includes(leadBotId()!) ? leadBotId() : null;
    const channel: TeamChannel = {
      channel_id: slugifyChannelId(trimmed),
      name: trimmed,
      description: description().trim(),
      member_bot_ids: members,
      lead_bot_id: chosenLead,
      workspaces: workspaces(),
      shared_memory_scope: "",
      max_mention_hops: parsedHops,
      max_turns_per_trigger: Math.max(parsedHops * 2, 4),
      created_at_ms: 0,
      updated_at_ms: 0,
    };
    try {
      await store.upsertTeamChannel(channel, true);
      close();
    } catch (err) {
      error.set(String(err));
    }
  };

  return (
    <If when={props.open}>
      <Dialog
        open
        animation="fade"
        backdropClass="bg-popover/80"
        backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
        onOpenChange={({ open }) => { if (!open) close(); }}
        testID="team-create-dialog"
        class="mx-auto mt-[64px] w-[480px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
          <View class="flex-row items-center gap-2">
            <Icon name="users" size={16} color={token("primary")} />
            <Text class="text-base font-semibold text-foreground">{t("team.create.title")}</Text>
          </View>
          <Button
            testID="team-create-close"
            accessibilityLabel={t("common.cancel")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={close}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </View>

        <Scroll style={{ maxHeight: 500 }} contentClass="gap-4 px-5 py-4">
          <Text class="text-xs text-muted-foreground">{t("team.create.subtitle")}</Text>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.name_label")}</Text>
            <Input
              testID="team-create-name"
              autoFocus
              value={name()}
              placeholder={t("team.create.name_placeholder")}
              onChange={({ value }) => {
                name.set(value);
                if (error()) error.set("");
              }}
              onSubmit={() => void submit()}
              class="w-full rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.desc_label")}</Text>
            <Input
              testID="team-create-description"
              value={description()}
              placeholder={t("team.create.desc_placeholder")}
              onChange={({ value }) => description.set(value)}
              class="w-full rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.create.members_label")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Each of={store.bots()} key={(b) => b.bot_id}>
                {(bot) => {
                  const chosen = () => effectiveSelected().includes(bot().bot_id);
                  return (
                    <Button
                      testID={`team-create-member-${bot().bot_id}`}
                      selected={chosen()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${chosen() ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                      onPress={() => toggleMember(bot().bot_id)}
                    >
                      <BotAvatar bot={bot()} size="sm" />
                      <Text class="text-xs text-foreground">{bot().name}</Text>
                      <If when={chosen()}>
                        <Icon name="check" size={11} color={token("primary")} />
                      </If>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-foreground">{t("team.lead.label")}</Text>
            <View class="flex-row flex-wrap gap-1.5">
              <Button
                testID="team-create-lead-auto"
                selected={leadBotId() === null}
                class={`rounded-full border px-2.5 py-1 ${leadBotId() === null ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                onPress={() => leadBotId.set(null)}
              >
                <Text class="text-xs text-foreground">{t("team.lead.auto")}</Text>
              </Button>
              <Each of={effectiveSelected()} key={(id) => id}>
                {(id) => {
                  const bot = () => store.botById(id()) ?? { bot_id: id(), name: id() };
                  const active = () => leadBotId() === id();
                  return (
                    <Button
                      testID={`team-create-lead-${id()}`}
                      selected={active()}
                      class={`flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${active() ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted"}`}
                      onPress={() => leadBotId.set(id())}
                    >
                      <Icon name="crown" size={11} color={active() ? token("primary") : token("muted-foreground")} />
                      <Text class="text-xs text-foreground">{bot().name}</Text>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>

          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs font-medium text-foreground">{t("team.workspace.label")}</Text>
              <Button
                testID="team-create-add-workspace"
                class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2 py-1 hover:bg-muted"
                onPress={() => pickerOpen.set(true)}
              >
                <Icon name="folder-plus" size={12} color={token("foreground")} />
                <Text class="text-[11px] text-foreground">{t("team.workspace.add")}</Text>
              </Button>
            </View>
            <If when={workspaces().length === 0}>
              <Text class="text-[11px] text-muted-foreground">{t("team.workspace.empty")}</Text>
            </If>
            <Each of={workspaces()} key={(ws) => `${ws.device_id ?? "local"}:${ws.cwd}`}>
              {(ws) => (
                <View class="flex-row items-center gap-2 rounded-(--radius) border border-border/80 bg-background px-2.5 py-1.5">
                  <Icon name="folder-open" size={13} color={token("muted-foreground")} />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                    {ws().cwd}
                  </Text>
                  <Button
                    accessibilityLabel={t("common.remove")}
                    class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                    onPress={() => removeWorkspace(ws())}
                  >
                    <Icon name="x" size={12} color={token("muted-foreground")} />
                  </Button>
                </View>
              )}
            </Each>
          </View>

          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-foreground">{t("team.create.max_hops")}</Text>
            <Input
              testID="team-create-hops"
              value={maxHops()}
              onChange={({ value }) => maxHops.set(value)}
              class="w-20 rounded-(--radius) border border-border bg-background px-2.5 py-1 text-center font-mono text-xs text-foreground"
            />
          </View>

          <If when={error() !== ""}>
            <Text class="text-xs text-destructive">{error()}</Text>
          </If>
        </Scroll>

        <View class="flex-row justify-end gap-2 border-t border-border px-5 py-3.5">
          <Button
            testID="team-create-cancel"
            class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-muted"
            onPress={close}
          >
            <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
          </Button>
          <Button
            testID="team-create-submit"
            class="rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90"
            onPress={() => void submit()}
          >
            <Text class="text-xs font-medium text-primary-foreground">{t("team.create.submit")}</Text>
          </Button>
        </View>
      </Dialog>
      <If when={pickerOpen()}>
        <DirectoryPicker
          {...props}
          onSelect={(path, remoteDeviceId) => {
            pickerOpen.set(false);
            const binding: TeamWorkspaceBinding = { device_id: remoteDeviceId ?? null, cwd: path };
            workspaces.update((list) =>
              list.some((ws) => ws.cwd === binding.cwd && (ws.device_id ?? null) === (binding.device_id ?? null))
                ? list
                : [...list, binding],
            );
          }}
          onClose={() => pickerOpen.set(false)}
        />
      </If>
    </If>
  );
}
