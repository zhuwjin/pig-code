import { Clipboard, Scroll, Text, View, effect, signal, token } from "nsh";
import { Button, Dialog, Input, Menu, MenuItem, Switch } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t, type MessageKey } from "../i18n";
import type { Routine, RoutineChannel, RoutineRun, RoutineRunStatus, RoutineSchedule } from "../protocol";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";
import { Segmented } from "./segmented";

type ScheduleKind = RoutineSchedule["kind"];
type TargetScopeKind = "project" | "bot" | "team";

const REASONING_LEVELS: Array<{ value: string | null; labelKey: MessageKey }> = [
  { value: null, labelKey: "bot.inspector.default_option" },
  { value: "low", labelKey: "composer.reasoning.low" },
  { value: "medium", labelKey: "composer.reasoning.medium" },
  { value: "high", labelKey: "composer.reasoning.high" },
];

export function scheduleSummary(schedule: RoutineSchedule): string {
  switch (schedule.kind) {
    case "cron":
      return `cron: ${schedule.expression}`;
    case "interval": {
      const secs = schedule.every_secs;
      if (secs % 3600 === 0) return t("routines.schedule.every_hours", { count: secs / 3600 });
      if (secs % 60 === 0) return t("routines.schedule.every_minutes", { count: secs / 60 });
      return t("routines.schedule.every_seconds", { count: secs });
    }
    case "once":
      return t("routines.schedule.once_label");
    case "webhook":
      return t("routines.schedule.webhook_label");
  }
}

export function routineStatusLabelKey(status: RoutineRunStatus): MessageKey {
  switch (status) {
    case "running": return "routines.status.running";
    case "succeeded": return "routines.status.succeeded";
    case "quiet": return "routines.status.quiet";
    case "skipped_precheck": return "routines.status.skipped_precheck";
    case "failed": return "routines.status.failed";
    case "timed_out": return "routines.status.timed_out";
    case "cancelled": return "routines.status.cancelled";
  }
}

export function routineStatusColor(status: RoutineRunStatus): string {
  switch (status) {
    case "succeeded": return token("success");
    case "quiet":
    case "skipped_precheck":
      return token("muted-foreground");
    case "running": return token("primary");
    case "timed_out": return token("warning");
    case "failed":
    case "cancelled":
      return token("destructive");
  }
}

export function formatRoutineDurationMs(run: RoutineRun): string {
  if (!run.ended_at_ms || run.ended_at_ms < run.started_at_ms) return "…";
  const ms = run.ended_at_ms - run.started_at_ms;
  if (ms < 1000) return `${ms}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

export function formatNextRunLabel(routine: Routine): string | null {
  if (!routine.enabled) return t("routines.next_run.paused");
  if (routine.schedule.kind === "webhook") return null;
  const next = routine.next_run_at_ms;
  if (!next) return null;
  const deltaMs = next - Date.now();
  if (deltaMs <= 60_000) return t("routines.next_run.soon");
  const mins = Math.round(deltaMs / 60_000);
  if (mins < 60) return t("routines.next_run.in_minutes", { count: mins });
  const hours = Math.round(mins / 60);
  if (hours < 48) return t("routines.next_run.in_hours", { count: hours });
  const days = Math.round(hours / 24);
  return t("routines.next_run.in_days", { count: days });
}

export function buildWebhookCurlCommand(origin: string, routine: Routine): string {
  const tokenVal = routine.schedule.kind === "webhook" ? routine.schedule.secret_token : "";
  const url = `${origin}/webhooks/routines/${routine.routine_id}`;
  return `curl -X POST "${url}" -H "Authorization: Bearer ${tokenVal}" -H "Content-Type: application/json" -d '{"event":"manual_trigger"}'`;
}

export function buildWebhookPowerShellCommand(origin: string, routine: Routine): string {
  const tokenVal = routine.schedule.kind === "webhook" ? routine.schedule.secret_token : "";
  const url = `${origin}/webhooks/routines/${routine.routine_id}`;
  return `Invoke-RestMethod -Method Post -Uri "${url}" -Headers @{ Authorization = "Bearer ${tokenVal}" } -ContentType "application/json" -Body '{"event":"manual_trigger"}'`;
}

export function WebhookCopyMenu(props: UiContext & { routine: Routine }) {
  const open = signal(false);
  const copied = signal(false);
  let clearTimer: ReturnType<typeof setTimeout> | null = null;

  const copyCommand = (kind: "curl" | "ps") => {
    const origin = props.store.daemonHttpOrigin() ?? "http://127.0.0.1:0";
    const cmd = kind === "curl"
      ? buildWebhookCurlCommand(origin, props.routine)
      : buildWebhookPowerShellCommand(origin, props.routine);
    Clipboard.writeText(cmd);
    open.set(false);
    copied.set(true);
    if (clearTimer) clearTimeout(clearTimer);
    clearTimer = setTimeout(() => copied.set(false), 1800);
  };

  return (
    <Menu
      open={open()}
      onOpenChange={({ open: next }) => open.set(next)}
      placement="bottom"
      align="start"
      popupClass="w-48 rounded-xl border border-border bg-popover p-1 shadow-xl"
      trigger={
        <View
          role="button"
          testID={`routine-copy-webhook-${props.routine.routine_id}`}
          class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2 py-1 hover:bg-accent"
        >
          <Icon
            name={copied() ? "check" : "copy"}
            size={11}
            color={copied() ? token("success") : token("foreground")}
          />
          <Text class="text-[11px] text-foreground">
            {t(copied() ? "routines.webhook.copied" : "routines.webhook.copy")}
          </Text>
        </View>
      }
    >
      <MenuItem
        testID={`routine-copy-curl-${props.routine.routine_id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
        onSelect={() => copyCommand("curl")}
      >
        <Icon name="terminal" size={12} color={token("muted-foreground")} />
        <Text class="text-xs text-foreground">{t("routines.webhook.copy_curl")}</Text>
      </MenuItem>
      <MenuItem
        testID={`routine-copy-ps-${props.routine.routine_id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
        onSelect={() => copyCommand("ps")}
      >
        <Icon name="terminal" size={12} color={token("muted-foreground")} />
        <Text class="text-xs text-foreground">{t("routines.webhook.copy_ps")}</Text>
      </MenuItem>
    </Menu>
  );
}

export function RoutineEditorDialog(props: UiContext & {
  open: boolean;
  editingRoutine: Routine | null;
  fixedScope?: {
    botId?: string | null;
    cwd?: string | null;
    teamChannelId?: string | null;
    teamThreadId?: string | null;
    projectOnly?: boolean;
  };
  onClose: () => void;
}) {
  const { store } = props;
  const allowScopeSelection = () => !props.fixedScope;

  const targetScopeKind = signal<TargetScopeKind>("project");
  const targetWorkspaceCwd = signal("");
  const name = signal("");
  const prompt = signal("");
  const scheduleKind = signal<ScheduleKind>("cron");
  const scheduleValue = signal("0 9 * * *");
  const channel = signal<RoutineChannel>("alongside");
  const precheckCommand = signal("");
  const providerId = signal<string | null>(null);
  const modelId = signal<string | null>(null);
  const reasoningLevel = signal<string | null>(null);
  const selectedTeamChannelId = signal<string | null>(null);
  const selectedBotId = signal<string | null>(null);
  const modelMenuOpen = signal(false);
  const reasoningMenuOpen = signal(false);
  const teamDeliveryMenuOpen = signal(false);
  const runnerBotMenuOpen = signal(false);
  const quiet = signal(true);
  const formError = signal("");
  const saving = signal(false);
  let hydratedSessionKey = "";

  effect(() => {
    if (!props.open) {
      hydratedSessionKey = "";
      return;
    }
    const routine = props.editingRoutine;
    const fixed = props.fixedScope;
    const sessionKey = routine
      ? `edit:${routine.routine_id}:${routine.updated_at_ms}`
      : `create:${fixed?.teamChannelId ?? ""}:${fixed?.botId ?? ""}:${fixed?.cwd ?? ""}`;
    if (sessionKey === hydratedSessionKey) return;
    hydratedSessionKey = sessionKey;
    queueMicrotask(() => {
      if (hydratedSessionKey !== sessionKey) return;
      formError.set("");
      if (routine) {
        name.set(routine.name);
        prompt.set(routine.prompt);
        scheduleKind.set(routine.schedule.kind);
        switch (routine.schedule.kind) {
          case "cron":
            scheduleValue.set(routine.schedule.expression);
            break;
          case "interval":
            scheduleValue.set(String(Math.max(1, Math.round(routine.schedule.every_secs / 60))));
            break;
          case "once":
            scheduleValue.set(String(Math.max(1, Math.round((routine.schedule.run_at_ms - Date.now()) / 60_000))));
            break;
          case "webhook":
            scheduleValue.set(routine.schedule.secret_token);
            break;
        }
        channel.set(routine.channel);
        precheckCommand.set(routine.precheck_command ?? "");
        providerId.set(routine.provider_id ?? null);
        modelId.set(routine.model_id ?? null);
        reasoningLevel.set(routine.reasoning_level ?? null);
        selectedTeamChannelId.set(routine.team_channel_id ?? fixed?.teamChannelId ?? null);
        selectedBotId.set(routine.bot_id ?? null);
        targetWorkspaceCwd.set(routine.cwd ?? fixed?.cwd ?? store.activeWorkspacePath());
        if (routine.team_channel_id) targetScopeKind.set("team");
        else if (routine.bot_id) targetScopeKind.set("bot");
        else targetScopeKind.set("project");
        quiet.set(routine.quiet_when_no_update);
      } else {
        name.set("");
        prompt.set("");
        scheduleKind.set("cron");
        scheduleValue.set("0 9 * * *");
        channel.set("alongside");
        precheckCommand.set("");
        providerId.set(null);
        modelId.set(null);
        reasoningLevel.set(null);
        selectedTeamChannelId.set(fixed?.teamChannelId ?? null);
        selectedBotId.set(fixed?.teamChannelId ? null : (fixed?.botId ?? null));
        const fallbackWorkspace = store.activeWorkspacePath()
          || store.workspaces().find((w) => !w.hidden)?.path
          || "";
        targetWorkspaceCwd.set(fixed?.cwd ?? fallbackWorkspace);
        if (fixed?.teamChannelId) {
          targetScopeKind.set("team");
        } else if (fixed?.botId) {
          targetScopeKind.set("bot");
        } else if (!fallbackWorkspace && store.bots().length > 0) {
          targetScopeKind.set("bot");
          selectedBotId.set(store.activeBot()?.bot_id ?? store.bots()[0]!.bot_id);
        } else {
          targetScopeKind.set("project");
        }
        quiet.set(true);
      }
    });
  });

  const activeTeamChannel = () => {
    const cid = props.fixedScope?.teamChannelId ?? selectedTeamChannelId();
    return cid ? (store.teamChannels().find((c) => c.channel_id === cid) ?? null) : null;
  };

  const channelMemberBots = () => {
    const ch = activeTeamChannel();
    if (!ch) return [];
    const allBots = store.bots();
    return ch.member_bot_ids
      .map((id) => allBots.find((b) => b.bot_id === id))
      .filter((b): b is NonNullable<typeof b> => Boolean(b));
  };

  const modelOptions = () => {
    const providers = store.config()?.providers ?? [];
    const options: Array<{ providerId: string; modelId: string; label: string }> = [];
    for (const provider of providers) {
      for (const model of provider.models) {
        options.push({
          providerId: provider.id,
          modelId: model.id,
          label: `${provider.name} / ${model.name || model.id}`,
        });
      }
    }
    return options;
  };

  const selectedModelLabel = () => {
    const pid = providerId();
    const mid = modelId();
    if (!pid || !mid) return t("bot.inspector.default_option");
    return modelOptions().find((o) => o.providerId === pid && o.modelId === mid)?.label ?? `${pid} / ${mid}`;
  };

  const selectedReasoningLabel = () => {
    const value = reasoningLevel();
    const match = REASONING_LEVELS.find((item) => item.value === value);
    return t(match ? match.labelKey : "bot.inspector.default_option");
  };

  const selectedTeamChannelLabel = () => {
    const cid = selectedTeamChannelId();
    if (!cid) return t("routines.field.team_delivery_none");
    const found = store.teamChannels().find((c) => c.channel_id === cid);
    return found ? `#${found.name}` : `#${cid}`;
  };

  const selectedRunnerBotLabel = () => {
    const bid = selectedBotId();
    if (!bid) {
      return targetScopeKind() === "team" || Boolean(props.fixedScope?.teamChannelId)
        ? t("routines.field.team_bot_default")
        : t("routines.field.select_bot");
    }
    const found = store.bots().find((b) => b.bot_id === bid);
    return found ? found.name : bid;
  };

  const selectScheduleKind = (next: ScheduleKind) => {
    scheduleKind.set(next);
    if (next === "cron") scheduleValue.set("0 9 * * *");
    else if (next === "interval") scheduleValue.set("30");
    else if (next === "once") scheduleValue.set("60");
    else scheduleValue.set(`whsec_${Math.random().toString(36).slice(2, 14)}`);
  };

  const buildSchedule = (): RoutineSchedule | null => {
    const raw = scheduleValue().trim();
    switch (scheduleKind()) {
      case "cron":
        if (!raw) return null;
        return { kind: "cron", expression: raw };
      case "interval": {
        const mins = Number(raw);
        if (!Number.isFinite(mins) || mins < 1) return null;
        return { kind: "interval", every_secs: Math.round(mins * 60) };
      }
      case "once": {
        const mins = Number(raw);
        if (!Number.isFinite(mins) || mins < 1) return null;
        return { kind: "once", run_at_ms: Date.now() + Math.round(mins * 60_000) };
      }
      case "webhook":
        if (raw.length < 8) return null;
        return { kind: "webhook", secret_token: raw };
    }
  };

  const scheduleInputHint = () => {
    switch (scheduleKind()) {
      case "cron": return t("routines.schedule.hint_cron");
      case "interval": return t("routines.schedule.hint_interval");
      case "once": return t("routines.schedule.hint_once");
      case "webhook": return t("routines.schedule.hint_webhook");
    }
  };

  const saveRoutine = async () => {
    const trimmedName = name().trim();
    const trimmedPrompt = prompt().trim();
    if (!trimmedName) {
      formError.set(t("routines.error.name_required"));
      return;
    }
    if (!trimmedPrompt) {
      formError.set(t("routines.error.prompt_required"));
      return;
    }
    const schedule = buildSchedule();
    if (!schedule) {
      formError.set(t("routines.error.schedule_invalid"));
      return;
    }
    const existing = props.editingRoutine;
    const fixed = props.fixedScope;
    const now = Date.now();
    const trimmedPrecheck = precheckCommand().trim();

    let resolvedTeamChannelId: string | null = null;
    let resolvedTeamThreadId: string | null = null;
    let resolvedBotId: string | null = null;
    let resolvedCwd: string | null = null;

    if (fixed) {
      resolvedTeamChannelId = fixed.teamChannelId ?? selectedTeamChannelId() ?? null;
      resolvedTeamThreadId = resolvedTeamChannelId
        ? (fixed.teamChannelId
            ? (existing?.team_thread_id ?? fixed.teamThreadId ?? null)
            : (existing?.team_channel_id === resolvedTeamChannelId ? (existing?.team_thread_id ?? null) : null))
        : null;
      resolvedBotId = fixed.teamChannelId ? selectedBotId() : (fixed.botId ?? null);
      resolvedCwd = fixed.teamChannelId
        ? (existing?.cwd ?? fixed.cwd ?? null)
        : fixed.botId
          ? (existing?.cwd ?? null)
          : (fixed.cwd ?? (store.activeWorkspacePath() || null));
    } else {
      const kind = targetScopeKind();
      if (kind === "team") {
        resolvedTeamChannelId = selectedTeamChannelId() ?? store.teamChannels()[0]?.channel_id ?? null;
        resolvedBotId = selectedBotId();
        resolvedCwd = activeTeamChannel()?.workspaces?.[0]?.cwd ?? existing?.cwd ?? null;
      } else if (kind === "bot") {
        resolvedBotId = selectedBotId() ?? store.bots()[0]?.bot_id ?? null;
        resolvedTeamChannelId = selectedTeamChannelId();
        resolvedCwd = existing?.cwd ?? null;
      } else {
        resolvedCwd = targetWorkspaceCwd().trim() || store.activeWorkspacePath() || null;
        resolvedTeamChannelId = selectedTeamChannelId();
      }
      if (resolvedTeamChannelId && existing?.team_channel_id === resolvedTeamChannelId) {
        resolvedTeamThreadId = existing.team_thread_id ?? null;
      }
    }

    saving.set(true);
    formError.set("");
    try {
      await store.upsertRoutine(
        {
          routine_id: existing?.routine_id ?? "",
          name: trimmedName,
          prompt: trimmedPrompt,
          bot_id: resolvedBotId,
          cwd: resolvedCwd,
          team_channel_id: resolvedTeamChannelId,
          team_thread_id: resolvedTeamThreadId,
          target_session_id: existing?.target_session_id ?? null,
          schedule,
          channel: resolvedTeamChannelId ? "alongside" : channel(),
          precheck_command: trimmedPrecheck.length > 0 ? trimmedPrecheck : null,
          provider_id: providerId(),
          model_id: modelId(),
          reasoning_level: reasoningLevel(),
          quiet_when_no_update: quiet(),
          approval_timeout_secs: existing?.approval_timeout_secs ?? 1800,
          expires_at_ms: existing?.expires_at_ms ?? null,
          enabled: existing?.enabled ?? true,
          next_run_at_ms: null,
          last_run_at_ms: existing?.last_run_at_ms ?? null,
          last_status: existing?.last_status ?? null,
          created_at_ms: existing?.created_at_ms ?? now,
          updated_at_ms: now,
        },
        fixed,
      );
      props.onClose();
    } catch (error) {
      formError.set(error instanceof Error ? error.message : String(error));
    } finally {
      saving.set(false);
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
        testID="routine-editor"
        class="mx-auto mt-[48px] w-[540px] max-w-[94%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
          <View class="flex-row items-center gap-2">
            <Icon name="clock" size={16} color={token("primary")} />
            <Text class="text-base font-semibold text-foreground">
              {t(props.editingRoutine ? "routines.edit_title" : "routines.create_title")}
            </Text>
          </View>
          <Button
            testID="routine-dialog-close"
            accessibilityLabel={t("common.cancel")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={props.onClose}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </View>

        <Scroll style={{ maxHeight: 520 }} contentClass="gap-3.5 px-5 py-4">
          <If when={formError().length > 0}>
            <Text testID="routine-form-error" class="rounded-lg bg-destructive/10 px-3 py-2 text-xs text-destructive">
              {formError()}
            </Text>
          </If>

          <If when={allowScopeSelection()}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.target_scope")}</Text>
              <Segmented
                testID="routine-target-scope"
                class="w-full"
                tabClass="flex-1"
                value={targetScopeKind()}
                onChange={(next) => {
                  targetScopeKind.set(next);
                  if (next === "bot" && !selectedBotId() && store.bots().length > 0) {
                    selectedBotId.set(store.bots()[0]!.bot_id);
                  } else if (next === "team" && !selectedTeamChannelId() && store.teamChannels().length > 0) {
                    selectedTeamChannelId.set(store.teamChannels()[0]!.channel_id);
                    selectedBotId.set(null);
                  } else if (next === "project") {
                    selectedBotId.set(null);
                  }
                }}
                options={[
                  { value: "project", label: t("routines.field.scope_project_option") },
                  { value: "bot", label: t("routines.field.scope_bot_option") },
                  { value: "team", label: t("routines.field.scope_team_option") },
                ]}
              />
              <If when={targetScopeKind() === "project"}>
                <Input
                  testID="routine-workspace-input"
                  value={targetWorkspaceCwd()}
                  placeholder={t("routines.field.workspace_placeholder")}
                  onChange={({ value }) => targetWorkspaceCwd.set(value)}
                  class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground"
                />
              </If>
              <If when={targetScopeKind() === "bot" && store.bots().length > 0}>
                <Menu
                  open={runnerBotMenuOpen()}
                  onOpenChange={({ open }) => runnerBotMenuOpen.set(open)}
                  placement="bottom"
                  align="start"
                  popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
                  trigger={
                    <View
                      role="button"
                      testID="routine-scope-bot-select"
                      class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {selectedRunnerBotLabel()}
                      </Text>
                      <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                    </View>
                  }
                >
                  <Each of={store.bots()} key={(b) => b.bot_id}>
                    {(b) => (
                      <MenuItem
                        testID={`routine-scope-bot-${b().bot_id}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                        onSelect={() => {
                          selectedBotId.set(b().bot_id);
                          runnerBotMenuOpen.set(false);
                        }}
                      >
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                          {b().name}
                        </Text>
                        <If when={selectedBotId() === b().bot_id}>
                          <Icon name="check" size={13} color={token("foreground")} />
                        </If>
                      </MenuItem>
                    )}
                  </Each>
                </Menu>
              </If>
              <If when={targetScopeKind() === "team" && store.teamChannels().length > 0}>
                <Menu
                  open={teamDeliveryMenuOpen()}
                  onOpenChange={({ open }) => teamDeliveryMenuOpen.set(open)}
                  placement="bottom"
                  align="start"
                  popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
                  trigger={
                    <View
                      role="button"
                      testID="routine-scope-channel-select"
                      class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {selectedTeamChannelLabel()}
                      </Text>
                      <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                    </View>
                  }
                >
                  <Each of={store.teamChannels()} key={(ch) => ch.channel_id}>
                    {(ch) => (
                      <MenuItem
                        testID={`routine-scope-channel-${ch().channel_id}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                        onSelect={() => {
                          selectedTeamChannelId.set(ch().channel_id);
                          teamDeliveryMenuOpen.set(false);
                        }}
                      >
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                          #{ch().name}
                        </Text>
                        <If when={selectedTeamChannelId() === ch().channel_id}>
                          <Icon name="check" size={13} color={token("foreground")} />
                        </If>
                      </MenuItem>
                    )}
                  </Each>
                </Menu>
              </If>
            </View>
          </If>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.name")}</Text>
            <Input
              testID="routine-name-input"
              value={name()}
              placeholder={t("routines.field.name_placeholder")}
              onChange={({ value }) => name.set(value)}
              class="rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.prompt")}</Text>
            <Input
              testID="routine-prompt-input"
              multiline
              value={prompt()}
              placeholder={t("routines.field.prompt_placeholder")}
              onChange={({ value }) => prompt.set(value)}
              class="min-h-24 rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.schedule")}</Text>
            <Segmented
              testID="routine-schedule-kind"
              class="w-full"
              tabClass="flex-1"
              value={scheduleKind()}
              onChange={selectScheduleKind}
              options={[
                { value: "cron", label: t("routines.schedule.cron") },
                { value: "interval", label: t("routines.schedule.interval") },
                { value: "once", label: t("routines.schedule.once") },
                { value: "webhook", label: t("routines.schedule.webhook") },
              ]}
            />
            <Input
              testID="routine-schedule-input"
              value={scheduleValue()}
              placeholder={scheduleInputHint()}
              onChange={({ value }) => scheduleValue.set(value)}
              class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground"
            />
            <Text class="text-[11px] text-muted-foreground">{scheduleInputHint()}</Text>
          </View>

          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.precheck")}</Text>
            <Input
              testID="routine-precheck-input"
              value={precheckCommand()}
              placeholder={t("routines.field.precheck_placeholder")}
              onChange={({ value }) => precheckCommand.set(value)}
              class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground"
            />
            <Text class="text-[11px] text-muted-foreground">{t("routines.field.precheck_hint")}</Text>
          </View>

          <If when={!props.fixedScope?.teamChannelId && !(allowScopeSelection() && targetScopeKind() === "team")}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.channel")}</Text>
              <Segmented
                testID="routine-channel"
                class="w-full"
                tabClass="flex-1"
                value={channel()}
                onChange={(next) => channel.set(next)}
                options={[
                  { value: "alongside", label: t("routines.channel.alongside") },
                  { value: "in_chat", label: t("routines.channel.in_chat") },
                ]}
              />
            </View>
          </If>

          <If when={(Boolean(props.fixedScope?.teamChannelId) || (allowScopeSelection() && targetScopeKind() === "team")) && channelMemberBots().length > 0}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.team_bot")}</Text>
              <Menu
                open={runnerBotMenuOpen()}
                onOpenChange={({ open }) => runnerBotMenuOpen.set(open)}
                placement="bottom"
                align="start"
                popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
                trigger={
                  <View
                    role="button"
                    testID="routine-runner-bot"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {selectedRunnerBotLabel()}
                    </Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <MenuItem
                  testID="routine-runner-bot-default"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                  onSelect={() => {
                    selectedBotId.set(null);
                    runnerBotMenuOpen.set(false);
                  }}
                >
                  <Text class="flex-1 text-sm text-foreground">{t("routines.field.team_bot_default")}</Text>
                  <If when={!selectedBotId()}>
                    <Icon name="check" size={13} color={token("foreground")} />
                  </If>
                </MenuItem>
                <Each of={channelMemberBots()} key={(b) => b.bot_id}>
                  {(b) => (
                    <MenuItem
                      testID={`routine-runner-bot-${b().bot_id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                      onSelect={() => {
                        selectedBotId.set(b().bot_id);
                        runnerBotMenuOpen.set(false);
                      }}
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {b().name}
                      </Text>
                      <If when={selectedBotId() === b().bot_id}>
                        <Icon name="check" size={13} color={token("foreground")} />
                      </If>
                    </MenuItem>
                  )}
                </Each>
              </Menu>
            </View>
          </If>

          <If when={!props.fixedScope?.teamChannelId && !(allowScopeSelection() && targetScopeKind() === "team") && store.teamChannels().length > 0}>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.team_delivery")}</Text>
              <Menu
                open={teamDeliveryMenuOpen()}
                onOpenChange={({ open }) => teamDeliveryMenuOpen.set(open)}
                placement="bottom"
                align="start"
                popupClass="w-64 rounded-xl border border-border bg-popover p-1 shadow-xl"
                trigger={
                  <View
                    role="button"
                    testID="routine-team-delivery"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {selectedTeamChannelLabel()}
                    </Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <MenuItem
                  testID="routine-team-delivery-none"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                  onSelect={() => {
                    selectedTeamChannelId.set(null);
                    teamDeliveryMenuOpen.set(false);
                  }}
                >
                  <Text class="flex-1 text-sm text-foreground">{t("routines.field.team_delivery_none")}</Text>
                  <If when={!selectedTeamChannelId()}>
                    <Icon name="check" size={13} color={token("foreground")} />
                  </If>
                </MenuItem>
                <Each of={store.teamChannels()} key={(ch) => ch.channel_id}>
                  {(ch) => (
                    <MenuItem
                      testID={`routine-team-delivery-${ch().channel_id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                      onSelect={() => {
                        selectedTeamChannelId.set(ch().channel_id);
                        teamDeliveryMenuOpen.set(false);
                      }}
                    >
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        #{ch().name}
                      </Text>
                      <If when={selectedTeamChannelId() === ch().channel_id}>
                        <Icon name="check" size={13} color={token("foreground")} />
                      </If>
                    </MenuItem>
                  )}
                </Each>
              </Menu>
            </View>
          </If>

          <View class="flex-row gap-3">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.model")}</Text>
              <Menu
                open={modelMenuOpen()}
                onOpenChange={({ open }) => modelMenuOpen.set(open)}
                placement="bottom"
                align="start"
                popupClass="w-72 rounded-xl border border-border bg-popover p-1 shadow-xl"
                trigger={
                  <View
                    role="button"
                    testID="routine-model-select"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {selectedModelLabel()}
                    </Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <Scroll class="max-h-56">
                  <MenuItem
                    testID="routine-model-default"
                    class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                    onSelect={() => {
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
                        testID={`routine-model-${item().providerId}-${item().modelId}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                        onSelect={() => {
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
            <View class="w-36 shrink-0 gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">{t("routines.field.reasoning")}</Text>
              <Menu
                open={reasoningMenuOpen()}
                onOpenChange={({ open }) => reasoningMenuOpen.set(open)}
                placement="bottom"
                align="end"
                popupClass="w-40 rounded-xl border border-border bg-popover p-1 shadow-xl"
                trigger={
                  <View
                    role="button"
                    testID="routine-reasoning-select"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 hover:bg-accent/50"
                  >
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {selectedReasoningLabel()}
                    </Text>
                    <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
                  </View>
                }
              >
                <Each of={REASONING_LEVELS} key={(item) => item.value ?? "default"}>
                  {(item) => (
                    <MenuItem
                      testID={`routine-reasoning-${item().value ?? "default"}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                      onSelect={() => {
                        reasoningLevel.set(item().value);
                        reasoningMenuOpen.set(false);
                      }}
                    >
                      <Text class="flex-1 text-sm text-foreground">{t(item().labelKey)}</Text>
                      <If when={reasoningLevel() === item().value}>
                        <Icon name="check" size={13} color={token("foreground")} />
                      </If>
                    </MenuItem>
                  )}
                </Each>
              </Menu>
            </View>
          </View>

          <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border/70 bg-muted/20 px-3 py-2.5">
            <View class="min-w-0 flex-1">
              <Text class="text-xs font-medium text-foreground">{t("routines.field.quiet")}</Text>
              <Text class="text-[11px] text-muted-foreground">{t("routines.field.quiet_desc")}</Text>
            </View>
            <Switch
              testID="routine-quiet-switch"
              checked={quiet()}
              accessibilityLabel={t("routines.field.quiet")}
              onChange={({ checked }) => quiet.set(checked)}
              trackClass="h-5 w-9 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
              thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
            />
          </View>
        </Scroll>

        <View class="flex-row items-center justify-end gap-2 border-t border-border px-5 py-3.5">
          <Button
            testID="routine-cancel"
            class="rounded-(--radius) border border-border px-3.5 py-1.5 hover:bg-accent"
            onPress={props.onClose}
          >
            <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
          </Button>
          <Button
            testID="routine-save"
            disabled={saving()}
            class="rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90 disabled:opacity-40"
            onPress={() => void saveRoutine()}
          >
            <Text class="text-xs font-medium text-primary-foreground">{t("routines.save")}</Text>
          </Button>
        </View>
      </Dialog>
    </If>
  );
}

export function RoutinesPanel(props: UiContext & {
  botId?: string | null;
  cwd?: string | null;
  teamChannelId?: string | null;
  teamThreadId?: string | null;
  projectOnly?: boolean;
}) {
  const { store } = props;
  const scope = () => ({
    botId: props.teamChannelId ? null : (props.botId ?? null),
    cwd: props.teamChannelId || props.botId ? null : (props.cwd ?? store.cwd()),
    teamChannelId: props.teamChannelId ?? null,
    teamThreadId: props.teamThreadId ?? null,
    projectOnly: Boolean(props.projectOnly),
  });
  const routines = () => store.routinesForScope(scope());

  const editorOpen = signal(false);
  const editingRoutine = signal<Routine | null>(null);
  const expandedRuns = signal<Record<string, boolean>>({});
  const runError = signal("");

  effect(() => {
    const current = scope();
    queueMicrotask(() => {
      void store.loadRoutines(current);
    });
  });

  const startCreate = () => {
    editingRoutine.set(null);
    editorOpen.set(true);
  };

  const startEdit = (routine: Routine) => {
    editingRoutine.set(routine);
    editorOpen.set(true);
  };

  const toggleHistory = (routineId: string) => {
    const next = !(expandedRuns()[routineId] ?? false);
    expandedRuns.update((all) => ({ ...all, [routineId]: next }));
    if (next) {
      store.markRoutineRead(routineId);
      void store.loadRoutineRuns(routineId);
    }
  };

  const triggerRunNow = async (routineId: string) => {
    runError.set("");
    store.markRoutineRead(routineId);
    expandedRuns.update((all) => ({ ...all, [routineId]: true }));
    try {
      await store.runRoutineNow(routineId, scope());
    } catch (error) {
      runError.set(error instanceof Error ? error.message : String(error));
    }
  };

  const headerTitleKey = (): MessageKey => {
    if (props.teamChannelId) return "routines.header.team";
    if (props.botId) return "routines.header.bot";
    return "routines.header.project";
  };

  const teamChannelName = (cid: string | null | undefined): string | null => {
    if (!cid) return null;
    const found = store.teamChannels().find((c) => c.channel_id === cid);
    return found ? found.name : cid;
  };

  return (
    <View testID="routines-panel" class="min-h-0 flex-1 bg-background">
      <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border px-3 py-2">
        <View class="min-w-0 flex-1">
          <Text class="text-xs font-medium text-foreground">
            {t(headerTitleKey())}
          </Text>
          <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
            {t("routines.subtitle")}
          </Text>
        </View>
        <View class="flex-row items-center gap-1">
          <Button
            testID="routines-open-center"
            accessibilityLabel={t("routines.workspace.open_center")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
            onPress={() => void store.openRoutinesWorkspace()}
          >
            <Icon name="arrow-up-right" size={12} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="routines-refresh"
            accessibilityLabel={t("routines.refresh")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
            onPress={() => void store.loadRoutines(scope())}
          >
            <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="routines-create"
            class="flex-row items-center gap-1 rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90"
            onPress={startCreate}
          >
            <Icon name="plus" size={12} color={token("primary-foreground")} />
            <Text class="text-xs font-medium text-primary-foreground">{t("routines.create")}</Text>
          </Button>
        </View>
      </View>

      <Scroll class="min-h-0 flex-1" contentClass="gap-3 p-3">
        <If when={runError().length > 0}>
          <Text testID="routines-error" class="rounded-lg bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
            {runError()}
          </Text>
        </If>

        <If when={routines().length === 0}>
          <View testID="routines-empty" class="items-center justify-center gap-2 py-8">
            <Icon name="clock" size={20} color={token("muted-foreground")} />
            <Text class="text-center text-xs text-muted-foreground">{t("routines.empty")}</Text>
          </View>
        </If>

        <Each of={routines()} key={(r) => r.routine_id}>
          {(routine) => {
            const isRunning = () => store.routineRunning()[routine().routine_id] ?? false;
            const hasUnread = () => Boolean(store.unreadRoutines()[routine().routine_id]);
            const runs = () => store.routineRuns()[routine().routine_id] ?? [];
            const showRuns = () => expandedRuns()[routine().routine_id] ?? false;
            const deliveredChannel = () => teamChannelName(routine().team_channel_id);
            const hasPrecheck = () => Boolean(routine().precheck_command?.trim());
            const nextRun = () => formatNextRunLabel(routine());
            const modelChip = () => {
              const mid = routine().model_id;
              const rl = routine().reasoning_level;
              if (!mid && !rl) return null;
              if (mid && rl) return `${mid} (${rl})`;
              return mid || rl;
            };
            return (
              <View
                testID={`routine-card-${routine().routine_id}`}
                class="gap-2 rounded-lg border border-border p-3"
              >
                <View class="flex-row items-start justify-between gap-2">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <View class="flex-row items-center gap-1.5">
                      <If when={hasUnread()}>
                        <View
                          testID={`routine-unread-${routine().routine_id}`}
                          class="h-2 w-2 shrink-0 rounded-full"
                          style={{ backgroundColor: token("primary") }}
                        />
                      </If>
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
                        {routine().name}
                      </Text>
                      <If when={routine().last_status != null}>
                        <Text
                          testID={`routine-status-${routine().routine_id}`}
                          class="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium"
                          style={{ color: routineStatusColor(routine().last_status!) }}
                        >
                          {t(routineStatusLabelKey(routine().last_status!))}
                        </Text>
                      </If>
                    </View>
                    <Text class="font-mono text-[11px] text-muted-foreground">
                      {scheduleSummary(routine().schedule)} · {t(routine().channel === "alongside" ? "routines.channel.alongside" : "routines.channel.in_chat")}
                      {nextRun() ? ` · ${nextRun()}` : ""}
                    </Text>
                    <If when={hasPrecheck() || Boolean(modelChip()) || (!props.teamChannelId && Boolean(deliveredChannel()))}>
                      <View class="flex-row flex-wrap items-center gap-1 pt-0.5">
                        <If when={hasPrecheck()}>
                          <View class="flex-row items-center gap-1 rounded bg-muted/70 px-1.5 py-0.5">
                            <Icon name="terminal" size={10} color={token("muted-foreground")} />
                            <Text class="text-[10px] text-muted-foreground">{t("routines.badge.precheck")}</Text>
                          </View>
                        </If>
                        <If when={Boolean(modelChip())}>
                          <View class="flex-row items-center gap-1 rounded bg-muted/70 px-1.5 py-0.5">
                            <Icon name="cpu" size={10} color={token("muted-foreground")} />
                            <Text class="font-mono text-[10px] text-muted-foreground">{modelChip()}</Text>
                          </View>
                        </If>
                        <If when={!props.teamChannelId && Boolean(deliveredChannel())}>
                          <View class="flex-row items-center gap-1 rounded bg-primary/10 px-1.5 py-0.5">
                            <Icon name="hash" size={10} color={token("primary")} />
                            <Text class="text-[10px] text-primary">
                              {t("routines.badge.channel", { name: deliveredChannel()! })}
                            </Text>
                          </View>
                        </If>
                      </View>
                    </If>
                  </View>
                  <Switch
                    testID={`routine-toggle-${routine().routine_id}`}
                    checked={routine().enabled}
                    accessibilityLabel={routine().name}
                    onChange={({ checked }) => void store.toggleRoutine(routine().routine_id, checked, scope())}
                    trackClass="h-5 w-9 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                    thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                  />
                </View>

                <Text style={{ numberOfLines: 2 }} class="text-xs text-muted-foreground">
                  {routine().prompt}
                </Text>

                <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
                  <Button
                    testID={`routine-run-${routine().routine_id}`}
                    disabled={isRunning()}
                    class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2 py-1 hover:bg-accent disabled:opacity-40"
                    onPress={() => void triggerRunNow(routine().routine_id)}
                  >
                    <Icon name={isRunning() ? "loader-circle" : "play"} size={11} color={token("foreground")} />
                    <Text class="text-[11px] text-foreground">
                      {t(isRunning() ? "routines.running" : "routines.run_now")}
                    </Text>
                  </Button>
                  <If when={routine().schedule.kind === "webhook"}>
                    <WebhookCopyMenu {...props} routine={routine()} />
                  </If>
                  <Button
                    testID={`routine-history-${routine().routine_id}`}
                    class="rounded-(--radius) border border-border px-2 py-1 hover:bg-accent"
                    onPress={() => toggleHistory(routine().routine_id)}
                  >
                    <Text class="text-[11px] text-foreground">{t("routines.history")}</Text>
                  </Button>
                  <Button
                    testID={`routine-edit-${routine().routine_id}`}
                    class="rounded-(--radius) border border-border px-2 py-1 hover:bg-accent"
                    onPress={() => startEdit(routine())}
                  >
                    <Text class="text-[11px] text-foreground">{t("common.edit")}</Text>
                  </Button>
                  <Button
                    testID={`routine-delete-${routine().routine_id}`}
                    class="rounded-(--radius) border border-destructive/40 px-2 py-1 hover:bg-destructive/10"
                    onPress={() => void store.deleteRoutine(routine().routine_id, scope())}
                  >
                    <Text class="text-[11px] text-destructive">{t("common.delete")}</Text>
                  </Button>
                </View>

                <If when={showRuns()}>
                  <View testID={`routine-runs-${routine().routine_id}`} class="gap-1.5 border-t border-border pt-2">
                    <If when={runs().length === 0}>
                      <Text class="text-[11px] text-muted-foreground">{t("routines.no_runs")}</Text>
                    </If>
                    <Each of={runs()} key={(run) => run.run_id}>
                      {(run) => (
                        <View class="gap-0.5 rounded bg-muted/40 px-2 py-1.5">
                          <View class="flex-row items-center justify-between gap-2">
                            <View class="flex-row items-center gap-1.5">
                              <Text
                                class="text-[11px] font-medium"
                                style={{ color: routineStatusColor(run().status) }}
                              >
                                {t(routineStatusLabelKey(run().status))} · {run().trigger}
                              </Text>
                              <If when={Boolean(run().delivered_message_id)}>
                                <Text class="rounded bg-primary/10 px-1 py-0.5 text-[9px] text-primary">
                                  {t("routines.delivered")}
                                </Text>
                              </If>
                            </View>
                            <Text class="text-[10px] text-muted-foreground">
                              {formatRoutineDurationMs(run())}
                            </Text>
                          </View>
                          <If when={run().summary.length > 0}>
                            <Text style={{ numberOfLines: 3 }} class="text-[11px] text-foreground">
                              {run().summary}
                            </Text>
                          </If>
                          <If when={Boolean(run().error)}>
                            <Text style={{ numberOfLines: 2 }} class="text-[11px] text-destructive">
                              {run().error}
                            </Text>
                          </If>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
              </View>
            );
          }}
        </Each>
      </Scroll>

      <RoutineEditorDialog
        {...props}
        open={editorOpen()}
        editingRoutine={editingRoutine()}
        fixedScope={scope()}
        onClose={() => editorOpen.set(false)}
      />
    </View>
  );
}
