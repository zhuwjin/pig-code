import { Accessor, Clipboard, List, Scroll, Text, token, View } from "nsh";
import { Button, Collapsible } from "nsh/base";
import { t } from "../i18n";
import type { TurnState } from "../protocol";
import { toggleExpanded, type UiContext } from "../ui-context";
import { changeTotals, formatClock, formatCompactDuration, turnDurationMs, turnSpeed, turnTimingBreakdown } from "../conversation";
import { Icon } from "./icon";
import { formatSpeedReading, formatStatDuration, formatTokenReading, StatsPopover } from "./stats";

export function TurnChangesRow(props: UiContext & { turn: Accessor<TurnState> }) {
  const turn = () => props.turn();
  const open = () => props.store.isExpanded(`turn-changes-${turn().id}`);
  const totals = () => changeTotals(turn().changes);
  const changeRow = (change: Accessor<TurnState["changes"][number]>) => (
    <View class="group flex-row items-center gap-2 px-3 py-1.5 hover:bg-accent">
      <Button
        class="min-w-0 flex-1"
        onPress={() => props.store.openFile(change().path)}
      >
        <Text style={{ numberOfLines: 1 }} class="text-left font-mono text-xs text-muted-foreground group-hover:text-info group-hover:underline">
          {change().path}
        </Text>
      </Button>
      <Text class="font-mono text-xs text-success">+{change().additions}</Text>
      <Text class="font-mono text-xs text-destructive">-{change().deletions}</Text>
      <Button
        testID={`revert-${turn().id}-${change().path}`}
        accessibilityLabel={t("turn.restore", { path: change().path })}
        class="rounded px-1.5 py-0.5 opacity-0 hover:bg-muted group-hover:opacity-100"
        onPress={() => props.store.revertFile(change().path)}
      >
        <Icon name="undo-2" size={12} color={token("muted-foreground")} />
      </Button>
    </View>
  );
  return (
    <View class="overflow-hidden rounded-xl border border-border bg-tool-surface">
      <View class="flex-row items-center gap-2 px-3 py-2.5">
        <Icon name="file-pen" size={16} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm font-medium text-muted-foreground">{t("turn.files_changed", { count: turn().changes.length })}</Text>
        <Text class="font-mono text-xs text-success">+{totals().additions}</Text>
        <Text class="font-mono text-xs text-destructive">-{totals().deletions}</Text>
      </View>
      <View class="border-t border-border py-1">
        <Each of={turn().changes.slice(0, 3)} key={(change) => change.path}>
          {changeRow}
        </Each>
        <If when={turn().changes.length > 3}>
          <Collapsible
            open={open()}
            reveal
            class="w-full"
            content={
              <Scroll class="w-full" style={{ maxHeight: 260 }} scrollbar bounces={false}>
                <List
                  viewport="parent"
                  class="w-full"
                  each={turn().changes.slice(3)}
                  keyExtractor={(change) => change.path}
                  estimatedItemSize={28}
                >
                  {changeRow}
                </List>
              </Scroll>
            }
          />
        </If>
      </View>
      <If when={turn().changes.length > 3}>
        <Button
          class="flex-row items-center justify-center gap-1 border-t border-border py-1.5 hover:bg-accent"
          onPress={() => toggleExpanded(props, `turn-changes-${turn().id}`)}
        >
          <Text class="text-xs text-muted-foreground">
            {open() ? t("common.collapse") : t("turn.more_files", { count: turn().changes.length - 3 })}
          </Text>
          <Icon name={open() ? "chevron-up" : "chevron-down"} size={12} color={token("muted-foreground")} />
        </Button>
      </If>
    </View>
  );
}

export function TurnActionsRow(props: UiContext & {
  turn: Accessor<TurnState>;
  markdownText: Accessor<string>;
}) {
  const turn = () => props.turn();
  const stats = () => turn().stats;
  const latest = () => {
    const turns = props.store.currentTurns().filter((candidate) => candidate.status !== "running");
    return turns[turns.length - 1]?.id === turn().id;
  };
  const hooksOpen = () => props.store.isExpanded(`hooks-${turn().id}`);
  const copied = () => props.store.copiedItems()[`turn-copy-${turn().id}`] ?? false;
  return (
    <View class="group gap-2">
      <If when={turn().finishReason === "length" || turn().finishReason === "content_filter"}>
        <View class="flex-row items-center gap-1">
          <Icon name="shield-alert" size={12} color={token("warning")} />
          <Text class="text-xs text-warning">
            {t(turn().finishReason === "length" ? "turn.truncated" : "turn.filtered")}
          </Text>
        </View>
      </If>
      <View class={latest() ? "flex-row items-center gap-1" : "flex-row items-center gap-1 opacity-0 group-hover:opacity-100"}>
        <If when={props.markdownText()}>
          <Button
            testID={`copy-turn-${turn().id}`}
            accessibilityLabel={t("turn.copy_answer")}
            class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
            onPress={() => {
              void Clipboard.writeText(props.markdownText()).then(() => props.store.markCopied(`turn-copy-${turn().id}`));
            }}
          >
            <Icon name={copied() ? "check" : "copy"} size={12} color={token(copied() ? "success" : "muted-foreground")} />
          </Button>
        </If>
        <Button
          testID={`fork-${turn().id}`}
          accessibilityLabel={t("turn.fork")}
          class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
          onPress={() => props.store.forkTurn(turn().id)}
        >
          <Icon name="git-fork" size={12} color={token("muted-foreground")} />
        </Button>
        <If when={turn().hooks.length > 0}>
          <Button
            testID={`hooks-${turn().id}`}
            accessibilityLabel={t("turn.hooks_summary")}
            class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
            onPress={() => toggleExpanded(props, `hooks-${turn().id}`)}
          >
            <Icon name="anchor" size={12} color={token("muted-foreground")} />
          </Button>
        </If>
        <If when={stats()}>
          {(value) => {
            const current = value();
            const speed = turnSpeed(current);
            const prompt = current.input + current.cache_read;
            const total = prompt + current.output;
            return (
              <>
                <StatsPopover
                  id={`turn-speed-${turn().id}`}
                  icon="gauge"
                  label={formatSpeedReading(speed)}
                  title={t("turn.speed_title")}
                  rows={[
                    { label: t("turn.duration"), value: formatStatDuration(turnDurationMs(turn()) ?? current.duration_ms) },
                    ...turnTimingBreakdown(current).map((row) => ({
                      label: t(row.key),
                      value: formatStatDuration(row.value),
                    })),
                    ...(current.ttft_ms > 0 && current.ttft_steps > 0 ? [{
                      label: t("turn.first_token"),
                      value: formatStatDuration(current.ttft_ms / current.ttft_steps),
                    }] : []),
                    { label: t("turn.decode_speed"), value: formatSpeedReading(speed) },
                  ]}
                />
                <StatsPopover
                  id={`turn-usage-${turn().id}`}
                  icon="database"
                  label={formatTokenReading(total)}
                  title={t("turn.usage_title")}
                  total={formatTokenReading(total)}
                  rows={[
                    ...(prompt > 0 ? [{
                      label: t("turn.cache_hit"),
                      value: `${(current.cache_read / prompt * 100).toFixed(1)}%`,
                    }] : []),
                    { label: t("turn.input"), value: formatTokenReading(current.input) },
                    { label: t("turn.cache_read"), value: formatTokenReading(current.cache_read) },
                    { label: t("turn.output"), value: formatTokenReading(current.output) },
                  ]}
                />
              </>
            );
          }}
        </If>
        <If when={stats()}>
          <Text class="ml-1 text-xs text-muted-foreground">{formatClock(stats()!.ended_at_ms)}</Text>
        </If>
        <If when={!stats() && turn().durationMs}>
          <Text class="text-xs text-muted-foreground">{t("turn.finished", { duration: formatCompactDuration(turn().durationMs!) })}</Text>
        </If>
      </View>
      <Collapsible
        open={hooksOpen()}
        reveal
        class="w-full"
        content={
          <View class="pt-1">
            <View class="rounded-xl border border-border bg-tool-surface p-3">
              <List
                viewport="parent"
                class="w-full"
                contentClass="gap-2"
                each={turn().hooks}
                keyExtractor={(hook) => hook.id}
                estimatedItemSize={56}
              >
                {(hook) => (
                  <View class="gap-0.5">
                    <View class="flex-row items-center gap-2">
                      <Text class="flex-1 text-xs font-medium text-foreground">{hook().label}</Text>
                      <Text class="text-xs text-muted-foreground">{formatCompactDuration(hook().duration_ms)}</Text>
                      <Text class={hook().state === "failed" || hook().state === "blocked" ? "text-xs text-destructive" : "text-xs text-success"}>
                        {t(hook().state === "finished" ? "turn.hook.finished" : hook().state === "blocked" ? "turn.hook.blocked" : "turn.hook.failed")}
                      </Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">{hook().hook_event}</Text>
                    <If when={hook().reason}><Text class="text-xs text-warning">{hook().reason}</Text></If>
                  </View>
                )}
              </List>
            </View>
          </View>
        }
      />
    </View>
  );
}
