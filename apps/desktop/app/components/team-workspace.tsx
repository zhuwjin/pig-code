import { Scroll, Text, View, signal, token } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { t, type MessageKey } from "../i18n";
import type { TeamChannel, TeamMessage, TeamTask, TeamTaskStatus } from "../protocol";
import type { UiContext } from "../ui-context";
import { BotAvatar } from "./bot-quick-create";
import { Icon } from "./icon";

const TASK_STATUS_ORDER: TeamTaskStatus[] = ["todo", "in_progress", "done", "blocked"];

function nextTaskStatus(current: TeamTaskStatus): TeamTaskStatus {
  const idx = TASK_STATUS_ORDER.indexOf(current);
  return TASK_STATUS_ORDER[(idx + 1) % TASK_STATUS_ORDER.length] ?? "todo";
}

function taskStatusLabelKey(status: TeamTaskStatus): MessageKey {
  switch (status) {
    case "todo":
      return "team.task.status.todo";
    case "in_progress":
      return "team.task.status.in_progress";
    case "blocked":
      return "team.task.status.blocked";
    case "done":
      return "team.task.status.done";
    case "cancelled":
      return "team.task.status.cancelled";
  }
}

function taskStatusClass(status: TeamTaskStatus): string {
  switch (status) {
    case "done":
      return "border-primary/40 bg-primary/15 text-primary";
    case "in_progress":
      return "border-border bg-accent text-foreground";
    case "blocked":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    default:
      return "border-border/70 bg-muted/60 text-muted-foreground";
  }
}

function slugifyChannelId(name: string): string {
  const base = name
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 36);
  return base ? `ch-${base}` : `ch-${Date.now().toString(36)}`;
}

export function TeamWorkspace(props: UiContext & { channel: TeamChannel }) {
  const { store } = props;
  const draft = signal("");
  const boardOpen = signal(true);
  const taskTitle = signal("");
  const taskAssigneeIndex = signal(0);

  const channelId = () => props.channel.channel_id;
  const messages = () => store.teamMessages()[channelId()] ?? [];
  const tasks = () => store.teamTasks()[channelId()] ?? [];
  const sending = () => Boolean(store.teamSending()[channelId()]);
  const members = () =>
    props.channel.member_bot_ids.map((id) => {
      const bot = store.botById(id);
      return bot ?? { bot_id: id, name: id };
    });

  const appendMention = (botId: string) => {
    const tokenText = `@${botId}`;
    draft.update((current) => {
      const trimmed = current.trimEnd();
      if (!trimmed) return `${tokenText} `;
      return `${trimmed} ${tokenText} `;
    });
  };

  const handleSend = () => {
    const text = draft().trim();
    if (!text || sending()) return;
    draft.set("");
    void store.sendTeamMessage(channelId(), text);
  };

  const currentAssignee = () => {
    const list = props.channel.member_bot_ids;
    if (list.length === 0) return null;
    const idx = taskAssigneeIndex() % (list.length + 1);
    return idx === 0 ? null : (list[idx - 1] ?? null);
  };

  const handleAddTask = () => {
    const title = taskTitle().trim();
    if (!title) return;
    const now = Date.now();
    const task: TeamTask = {
      task_id: `task-${now.toString(36)}`,
      channel_id: channelId(),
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
    void store.upsertTeamTask(task);
  };

  const cycleStatus = (task: TeamTask) => {
    void store.upsertTeamTask({
      ...task,
      status: nextTaskStatus(task.status),
      updated_at_ms: Date.now(),
    });
  };

  const renderMessage = (msg: () => TeamMessage) => {
    const kind = () => msg().sender_kind;
    return (
      <View class="w-full">
        <If when={kind() === "human"}>
          <View class="flex-row justify-end">
            <View
              testID={`team-msg-human-${msg().message_id}`}
              class="max-w-[80%] rounded-xl border border-primary/25 bg-primary/10 px-3.5 py-2.5"
            >
              <Text style={{ userSelect: "text" }} class="text-sm text-foreground">
                {msg().content}
              </Text>
            </View>
          </View>
        </If>
        <If when={kind() === "bot"}>
          <View
            testID={`team-msg-from-${msg().sender_id}`}
            class="flex-row items-start gap-2.5"
          >
            <BotAvatar bot={{ bot_id: msg().sender_id, name: msg().sender_name }} size="md" />
            <View class="min-w-0 flex-1 gap-1 rounded-xl border border-border/80 bg-card px-3.5 py-2.5">
              <View class="flex-row items-center gap-2">
                <Text class="text-xs font-semibold text-foreground">{msg().sender_name}</Text>
                <Text class="text-[11px] text-muted-foreground">{`@${msg().sender_id}`}</Text>
                <If when={msg().hop > 0}>
                  <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                    {t("team.message.hop", { hop: String(msg().hop) })}
                  </Text>
                </If>
              </View>
              <Text style={{ userSelect: "text" }} class="text-sm text-foreground">
                {msg().content}
              </Text>
            </View>
          </View>
        </If>
        <If when={kind() === "system"}>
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
      </View>
    );
  };

  return (
    <View testID="team-workspace" class="min-h-0 min-w-0 flex-1 flex-row bg-background">
      <View class="min-h-0 min-w-0 flex-1">
        <View class="shrink-0 flex-row items-center justify-between gap-3 border-b border-border/70 px-4 py-2">
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="flex-row items-center gap-2">
              <Text style={{ numberOfLines: 1 }} class="text-xs font-medium text-muted-foreground">
                {props.channel.description || t("team.header.default_desc")}
              </Text>
            </View>
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Each of={members()} key={(m) => m.bot_id}>
                {(member) => (
                  <View class="flex-row items-center gap-1 rounded-full border border-border/70 bg-muted/40 px-2 py-0.5">
                    <BotAvatar bot={member()} size="sm" />
                    <Text class="text-[11px] text-foreground">{member().name}</Text>
                  </View>
                )}
              </Each>
            </View>
          </View>
          <Button
            testID="team-board-toggle"
            selected={boardOpen()}
            class="shrink-0 flex-row items-center gap-1.5 rounded-(--radius) border border-border px-2.5 py-1 hover:bg-muted selected:bg-accent"
            onPress={() => boardOpen.update((v) => !v)}
          >
            <Icon name="list-checks" size={13} color={token("foreground")} />
            <Text class="text-xs font-medium text-foreground">
              {t("team.board.button", { count: String(tasks().length) })}
            </Text>
          </Button>
        </View>

        <If when={store.teamError() !== ""}>
          <View class="shrink-0 px-4 pt-2">
            <View class="mx-auto w-full max-w-3xl rounded-(--radius) bg-destructive/10 px-3 py-2">
              <Text style={{ userSelect: "text" }} class="text-xs text-destructive">
                {store.teamError()}
              </Text>
            </View>
          </View>
        </If>

        <Scroll
          testID="team-messages"
          class="min-h-0 flex-1"
          contentClass="mx-auto w-full max-w-3xl gap-3 px-4 py-4"
        >
          <If when={messages().length === 0}>
            <View class="items-center gap-2 py-12">
              <Icon name="users" size={28} color={token("muted-foreground")} />
              <Text class="text-sm font-medium text-foreground">
                {t("team.empty.title", { name: props.channel.name })}
              </Text>
              <Text class="max-w-md text-center text-xs text-muted-foreground">
                {t("team.empty.subtitle")}
              </Text>
            </View>
          </If>
          <Each of={messages()} key={(m) => m.message_id}>
            {(m) => renderMessage(m)}
          </Each>
        </Scroll>

        <View class="shrink-0 border-t border-border/70 bg-background px-4 py-3">
          <View class="mx-auto w-full max-w-3xl gap-2">
            <View class="flex-row flex-wrap items-center gap-1.5">
              <Text class="text-[11px] text-muted-foreground">{t("team.composer.mention_label")}</Text>
              <Each of={members()} key={(m) => m.bot_id}>
                {(member) => (
                  <Button
                    testID={`team-mention-chip-${member().bot_id}`}
                    class="rounded-full border border-border/70 bg-muted/50 px-2 py-0.5 hover:bg-accent"
                    onPress={() => appendMention(member().bot_id)}
                  >
                    <Text class="text-[11px] text-foreground">{`@${member().bot_id}`}</Text>
                  </Button>
                )}
              </Each>
            </View>
            <View class="flex-row items-center gap-2">
              <Input
                testID="team-composer-input"
                value={draft()}
                placeholder={t("team.composer.placeholder")}
                onChange={({ value }) => draft.set(value)}
                onSubmit={handleSend}
                class="min-w-0 flex-1 rounded-lg border border-border bg-card px-3 py-2 text-sm text-foreground"
              />
              <Button
                testID="team-composer-send"
                disabled={sending() || draft().trim().length === 0}
                class="h-9 shrink-0 flex-row items-center gap-1.5 rounded-lg bg-primary px-3.5 hover:opacity-90 disabled:opacity-40"
                onPress={handleSend}
              >
                <If when={sending()}>
                  <Icon name="loader-circle" size={14} class="animate-spin" color={token("primary-foreground")} />
                </If>
                <If when={!sending()}>
                  <Icon name="arrow-up" size={14} color={token("primary-foreground")} />
                </If>
                <Text class="text-xs font-medium text-primary-foreground">
                  {t(sending() ? "team.composer.sending" : "team.composer.send")}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      </View>

      <If when={boardOpen()}>
        <View
          testID="team-task-board"
          class="w-72 shrink-0 border-l border-border bg-sidebar/30"
        >
          <View class="shrink-0 flex-row items-center justify-between border-b border-border/70 px-3 py-2.5">
            <View class="flex-row items-center gap-1.5">
              <Icon name="list-checks" size={14} color={token("primary")} />
              <Text class="text-xs font-semibold text-foreground">{t("team.board.title")}</Text>
            </View>
            <Text class="text-[11px] text-muted-foreground">{String(tasks().length)}</Text>
          </View>

          <View class="shrink-0 gap-1.5 border-b border-border/70 p-2.5">
            <Input
              testID="team-task-title-input"
              value={taskTitle()}
              placeholder={t("team.task.placeholder")}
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
                    : t("team.task.unassigned")}
                </Text>
              </Button>
              <Button
                testID="team-task-add-btn"
                disabled={taskTitle().trim().length === 0}
                class="shrink-0 flex-row items-center gap-1 rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90 disabled:opacity-40"
                onPress={handleAddTask}
              >
                <Icon name="plus" size={11} color={token("primary-foreground")} />
                <Text class="text-[11px] font-medium text-primary-foreground">{t("team.task.add")}</Text>
              </Button>
            </View>
          </View>

          <Scroll class="min-h-0 flex-1" contentClass="gap-2 p-2.5">
            <If when={tasks().length === 0}>
              <Text class="py-6 text-center text-xs text-muted-foreground">
                {t("team.board.empty")}
              </Text>
            </If>
            <Each of={tasks()} key={(task) => task.task_id}>
              {(task) => (
                <View
                  testID={`team-task-${task().task_id}`}
                  class="gap-1.5 rounded-lg border border-border/80 bg-card p-2.5"
                >
                  <View class="flex-row items-start justify-between gap-1.5">
                    <Text class="min-w-0 flex-1 text-xs font-medium text-foreground">
                      {task().title}
                    </Text>
                    <Button
                      testID={`team-task-delete-${task().task_id}`}
                      accessibilityLabel={t("team.task.delete")}
                      class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                      onPress={() => void store.deleteTeamTask(channelId(), task().task_id)}
                    >
                      <Icon name="trash" size={11} color={token("muted-foreground")} />
                    </Button>
                  </View>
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
                  </View>
                  <If when={Boolean(task().result_summary)}>
                    <Text class="text-[11px] text-muted-foreground">
                      {task().result_summary}
                    </Text>
                  </If>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </If>
    </View>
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
  const maxHops = signal("4");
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
    maxHops.set("4");
    error.set("");
    initialized.set(false);
  };

  const close = () => {
    reset();
    props.onClose();
  };

  const toggleMember = (botId: string) => {
    ensureDefaultMembers();
    selectedIds.update((list) =>
      list.includes(botId) ? list.filter((id) => id !== botId) : [...list, botId],
    );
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
    const parsedHops = Math.max(1, Math.min(12, Number.parseInt(maxHops(), 10) || 4));
    const cwd = store.cwd();
    const channel: TeamChannel = {
      channel_id: slugifyChannelId(trimmed),
      name: trimmed,
      description: description().trim(),
      member_bot_ids: members,
      workspaces: cwd && cwd !== "." ? [{ device_id: null, cwd }] : [],
      shared_memory_scope: "",
      max_mention_hops: parsedHops,
      max_turns_per_trigger: Math.max(parsedHops * 2, 6),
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
        backdropClass="bg-popover/85"
        onOpenChange={({ open }) => { if (!open) close(); }}
        testID="team-create-dialog"
        class="mx-auto mt-[96px] w-[480px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover p-5 shadow-xl"
      >
        <View class="gap-4">
          <View class="flex-row items-center justify-between gap-2">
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

          <View class="flex-row justify-end gap-2">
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
        </View>
      </Dialog>
    </If>
  );
}
