import { Canvas, Path2D, Text, View, signal, token, type JSX } from "nsh";
import { Button, Popover } from "nsh/base";
import { Arc, Plot } from "nsh/base/plot";
import {
  defineUiExtension,
  type PigUiApi,
  type UiTurnUsageStats,
} from "../../sdk/pig-ui-plugin/mod";

type IconKind = "gauge" | "database" | "circle-gauge";

const EN = {
  turns_steps: "{turns} turns · {steps} steps",
  session_activity: "Session activity",
  completed_turns: "Completed turns",
  api_steps: "API steps",
  model_time: "Model time",
  tool_time: "Tool time",
  tool_exec: "Tool execution",
  tool_wall: "Tool critical path",
  user_wait: "User wait",
  review: "Approval review",
  hook_time: "Hook time",
  compact: "Compaction",
  overhead: "Other overhead",
  recent_ttft: "Recent 5-step TTFT",
  first_token: "Avg first token",
  recent_speed: "Recent 5-step speed",
  decode_speed: "Weighted decode speed",
  cache_suffix: "Cache hit {percent}%",
  token_usage: "Session token usage",
  input: "Input",
  cache_read: "Cache read",
  output: "Output",
  cache_hit: "Cache hit rate",
  context_used: "Context used {percent}%",
  system_prompt: "System prompt (estimated)",
  tool_schema: "Tool schemas (estimated)",
  messages: "Conversation (estimated)",
  turn_speed_title: "Turn speed",
  turn_usage_title: "Turn token usage",
  turn_duration: "Turn duration",
  turn_decode_speed: "Decode speed",
} as const;

type CopyKey = keyof typeof EN;

const ZH_CN: Record<CopyKey, string> = {
  turns_steps: "{turns} 回合 · {steps} 步",
  session_activity: "会话活动",
  completed_turns: "已完成回合",
  api_steps: "API 步数",
  model_time: "模型累计耗时",
  tool_time: "工具累计耗时",
  tool_exec: "纯工具执行累计",
  tool_wall: "工具关键路径累计",
  user_wait: "人工等待累计",
  review: "审批审核累计",
  hook_time: "Hook 累计耗时",
  compact: "上下文压缩累计",
  overhead: "其他开销累计",
  recent_ttft: "最近 5 步首 Token",
  first_token: "首 Token 平均延迟",
  recent_speed: "最近 5 步解码速度",
  decode_speed: "加权解码速度",
  cache_suffix: "缓存命中 {percent}%",
  token_usage: "会话 Token 用量",
  input: "输入",
  cache_read: "缓存读取",
  output: "输出",
  cache_hit: "缓存命中率",
  context_used: "上下文已使用 {percent}%",
  system_prompt: "系统提示（估算）",
  tool_schema: "工具 Schema（估算）",
  messages: "对话（估算）",
  turn_speed_title: "回合速度",
  turn_usage_title: "回合 Token 用量",
  turn_duration: "回合耗时",
  turn_decode_speed: "纯解码速度",
};

const ZH_CN_TURN_TIMING: Partial<Record<CopyKey, string>> = {
  model_time: "模型耗时",
  tool_exec: "纯工具执行",
  tool_wall: "工具关键路径",
  user_wait: "等待人工审批 / 提问",
  review: "审批审核",
  hook_time: "Hook 耗时",
  compact: "上下文压缩",
  overhead: "其他开销",
};

function copy(
  locale: string,
  key: CopyKey,
  vars?: Record<string, string | number>,
  turnScoped = false,
): string {
  const isZh = locale.toLowerCase().startsWith("zh");
  let template = isZh
    ? ((turnScoped && ZH_CN_TURN_TIMING[key]) || ZH_CN[key])
    : EN[key];
  if (vars) {
    for (const [k, v] of Object.entries(vars)) {
      template = template.replaceAll(`{${k}}`, String(v));
    }
  }
  return template;
}

function formatTokens(value: number): string {
  if (value >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(1).replace(/\.0$/, "")}B`;
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  if (value >= 1000) return `${(value / 1000).toFixed(1).replace(/\.0$/, "")}K`;
  return String(Math.round(value));
}

function formatTokenReading(value: number): string {
  return `${formatTokens(value)} tok`;
}

function formatSpeedReading(value: number | null, digits = 1): string {
  return value === null ? "—" : `${value.toFixed(digits)} tok/s`;
}

function formatCompactDuration(ms: number): string {
  const seconds = Math.max(0, ms) / 1000;
  if (seconds < 10) return `${seconds.toFixed(1)}s`;
  return `${Math.round(seconds)}s`;
}

function formatStatDuration(ms: number): string {
  const seconds = Math.max(0, ms) / 1000;
  if (seconds < 60) return formatCompactDuration(ms);
  const whole = Math.floor(seconds);
  return `${Math.floor(whole / 60)}m ${whole % 60}s`;
}

function turnSpeed(stats: UiTurnUsageStats): number | null {
  const decodeMs = stats.api_ms - stats.ttft_ms;
  return stats.ttft_ms > 0 && decodeMs > 0 && stats.output > 0
    ? stats.output / (decodeMs / 1000)
    : null;
}

function turnTimingBreakdown(stats: UiTurnUsageStats): { key: CopyKey; value: number }[] {
  const rows: { key: CopyKey; value: number }[] = [{ key: "model_time", value: stats.api_ms }];
  const toolExec = stats.tool_exec_ms ?? 0;
  const toolWall = stats.tool_wall_ms ?? 0;
  const userWait = stats.user_wait_ms ?? 0;
  const review = stats.review_ms ?? 0;
  const hook = stats.hook_ms ?? 0;
  const compact = stats.compact_ms ?? 0;
  const overhead = stats.overhead_ms ?? 0;
  const hasBreakdown =
    toolExec > 0 || toolWall > 0 || userWait > 0 || review > 0 || hook > 0 || compact > 0 || overhead > 0;
  if (!hasBreakdown) {
    if (stats.tool_ms > 0) rows.push({ key: "tool_time", value: stats.tool_ms });
    return rows;
  }
  const optional: { key: CopyKey; value: number }[] = [
    { key: "tool_exec", value: toolExec },
    { key: "tool_wall", value: toolWall },
    { key: "user_wait", value: userWait },
    { key: "review", value: review },
    { key: "hook_time", value: hook },
    { key: "compact", value: compact },
    { key: "overhead", value: overhead },
  ];
  rows.push(...optional.filter((row) => row.value > 0));
  return rows;
}

function VectorIcon(props: { name: IconKind; size?: number; color?: string }) {
  const size = props.size ?? 12;
  return (
    <Canvas
      class="shrink-0"
      style={{ width: size, height: size }}
      draw={(cx, { width, height }) => {
        const stroke = props.color ?? token("muted-foreground");
        cx.clearRect(0, 0, width, height);
        cx.save();
        cx.scale(width / 24, height / 24);
        cx.strokeStyle = stroke;
        cx.lineWidth = 2;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        if (props.name === "gauge") {
          cx.stroke(new Path2D("m12 14 4-4"));
          cx.stroke(new Path2D("M3.34 19a10 10 0 1 1 17.32 0"));
        } else if (props.name === "database") {
          cx.beginPath();
          cx.ellipse(12, 5, 9, 3, 0, 0, Math.PI * 2);
          cx.stroke();
          cx.stroke(new Path2D("M3 5V19A9 3 0 0 0 21 19V5"));
          cx.stroke(new Path2D("M3 12A9 3 0 0 0 21 12"));
        } else {
          cx.stroke(new Path2D("M15.6 2.7a10 10 0 1 0 5.7 5.7"));
          cx.beginPath();
          cx.arc(12, 12, 2, 0, Math.PI * 2);
          cx.stroke();
          cx.stroke(new Path2D("M13.4 10.6 19 5"));
        }
        cx.restore();
      }}
    />
  );
}

function StatsPopover(props: {
  id: string;
  icon: IconKind;
  label: string;
  title: string;
  total?: string;
  rows: { label: string; value: string }[];
  leading?: JSX.Element;
  align?: "start" | "center" | "end";
}) {
  const open = signal(false);
  return (
    <Popover
      open={open()}
      onOpenChange={({ open: value }) => open.set(value)}
      placement="top"
      align={props.align ?? "end"}
      offset={6}
      margin={8}
      popupMacos={{ backdrop: { material: "popover", blending: "behindWindow" } }}
      popupWindows={{ backdrop: { material: "blur" } }}
      popupStyle={{ backdropFilter: "blur(18px)" }}
      popupClass="w-auto min-w-72 overflow-hidden rounded-xl border border-border bg-popover/85 shadow-xl"
      trigger={
        <Button
          testID={props.id}
          accessibilityLabel={props.title}
          selected={open()}
          class="h-5 shrink-0 flex-row items-center gap-1.5 rounded px-1.5 hover:bg-accent selected:bg-accent"
        >
          {props.leading ?? <VectorIcon name={props.icon} size={12} color={token("muted-foreground")} />}
          <Text class="shrink-0 text-xs text-muted-foreground">{props.label}</Text>
        </Button>
      }
    >
      <View testID={`${props.id}-panel`} class="gap-2 p-3">
        <View class="w-full flex-row items-center gap-2">
          <VectorIcon name={props.icon} size={16} color={token("muted-foreground")} />
          <Text class="shrink-0 text-sm font-medium text-foreground">{props.title}</Text>
          <View class="flex-1" />
          <If when={props.total}>
            <Text class="shrink-0 font-mono text-sm font-medium text-foreground">{props.total}</Text>
          </If>
        </View>
        <View class="h-px w-full bg-border" />
        <Each of={props.rows} key={(row) => row.label}>
          {(row) => (
            <View class="w-full flex-row items-center gap-2">
              <Text class="shrink-0 text-xs text-muted-foreground">{row().label}</Text>
              <View class="flex-1" />
              <Text class="shrink-0 font-mono text-xs text-foreground">{row().value}</Text>
            </View>
          )}
        </Each>
      </View>
    </Popover>
  );
}

function ContextRing(props: { ratio: number; label: string }) {
  const ratio = () => Math.max(0, Math.min(1, props.ratio));
  return (
    <Plot
      testID="context-usage-ring"
      data={[]}
      class="h-3.5 w-3.5 shrink-0"
      interactive={false}
      accessibilityLabel={props.label}
      accessibilityValue={{ min: 0, max: 100, now: ratio() * 100 }}
    >
      <Arc innerRadius="65%" style={{ fill: token("border") }} />
      <If when={ratio() > 0}>
        <Arc
          innerRadius="65%"
          endAngle={ratio() * Math.PI * 2}
          cornerRadius={1}
          style={{ fill: token(ratio() > 0.8 ? "warning" : "muted-foreground") }}
        />
      </If>
    </Plot>
  );
}

function SessionStatsStrip(props: { api: PigUiApi }) {
  const snapshot = () => props.api.sessionStats();
  const locale = () => props.api.locale();
  const totals = () => snapshot().totals;
  const usage = () => snapshot().usage;
  const breakdown = () => snapshot().breakdown;

  const totalSteps = () => Math.max(totals().steps, usage()?.steps ?? 0);
  const totalOutput = () => Math.max(totals().output, usage()?.output ?? 0);
  const avgSpeed = () => {
    const current = totals();
    const liveDecodeMs = usage()?.decodeMs ?? 0;
    const decodeMs = Math.max(current.decodeMs, liveDecodeMs);
    const output = current.decodeMs >= liveDecodeMs ? current.output : totalOutput();
    return decodeMs > 0 && output > 0 ? output / (decodeMs / 1000) : null;
  };
  const recentSpeed = () => {
    const current = usage();
    const decodeMs = current?.recentDecodeMs ?? 0;
    const output = current?.recentOutput ?? 0;
    return decodeMs > 0 && output > 0 ? output / (decodeMs / 1000) : null;
  };
  const recentTtftMs = () => {
    const ms = usage()?.recentTtftMs ?? 0;
    return ms > 0 ? ms : null;
  };
  const displaySpeed = () => recentSpeed() ?? avgSpeed();

  const activityLabel = () => {
    const current = totals();
    const activity = copy(locale(), "turns_steps", { turns: current.turns, steps: totalSteps() });
    return displaySpeed() === null ? activity : `${activity} · ${formatSpeedReading(displaySpeed(), 0)}`;
  };
  const activityRows = () => {
    const current = totals();
    const loc = locale();
    const hasBreakdown =
      current.toolExecMs > 0 || current.toolWallMs > 0 || current.userWaitMs > 0 ||
      current.compactMs > 0 || current.hookMs > 0 || current.reviewMs > 0 || current.overheadMs > 0;
    const timingRows = hasBreakdown
      ? ([
          { key: "tool_exec" as const, value: current.toolExecMs },
          { key: "tool_wall" as const, value: current.toolWallMs },
          { key: "user_wait" as const, value: current.userWaitMs },
          { key: "review" as const, value: current.reviewMs },
          { key: "hook_time" as const, value: current.hookMs },
          { key: "compact" as const, value: current.compactMs },
          { key: "overhead" as const, value: current.overheadMs },
        ]
          .filter((row) => row.value > 0)
          .map((row) => ({ label: copy(loc, row.key), value: formatStatDuration(row.value) })))
      : (current.toolMs > 0 ? [{ label: copy(loc, "tool_time"), value: formatStatDuration(current.toolMs) }] : []);
    return [
      { label: copy(loc, "completed_turns"), value: String(current.turns) },
      { label: copy(loc, "api_steps"), value: String(totalSteps()) },
      { label: copy(loc, "model_time"), value: formatStatDuration(current.apiMs) },
      ...timingRows,
      ...(recentTtftMs() === null
        ? []
        : [{ label: copy(loc, "recent_ttft"), value: formatStatDuration(recentTtftMs()!) }]),
      {
        label: copy(loc, "first_token"),
        value: current.ttftMs > 0 && current.ttftSteps > 0
          ? formatStatDuration(current.ttftMs / current.ttftSteps)
          : "—",
      },
      ...(recentSpeed() === null
        ? []
        : [{ label: copy(loc, "recent_speed"), value: formatSpeedReading(recentSpeed(), 0) }]),
      { label: copy(loc, "decode_speed"), value: formatSpeedReading(avgSpeed(), 0) },
    ];
  };

  const promptTokens = () => {
    const current = usage();
    return current ? current.cacheRead + current.input : 0;
  };
  const cacheHit = () => {
    const current = usage();
    const prompt = promptTokens();
    return current && prompt > 0 ? (current.cacheRead / prompt) * 100 : null;
  };
  const usageLabel = () => {
    const total = formatTokenReading(promptTokens() + totalOutput());
    return cacheHit() === null
      ? total
      : `${total} · ${copy(locale(), "cache_suffix", { percent: cacheHit()!.toFixed(1) })}`;
  };
  const usageRows = () => {
    const current = usage()!;
    const loc = locale();
    return [
      ...(cacheHit() === null ? [] : [{ label: copy(loc, "cache_hit"), value: `${cacheHit()!.toFixed(1)}%` }]),
      { label: copy(loc, "input"), value: formatTokenReading(current.input) },
      { label: copy(loc, "cache_read"), value: formatTokenReading(current.cacheRead) },
      { label: copy(loc, "output"), value: formatTokenReading(totalOutput()) },
    ];
  };

  const contextRatio = () => {
    const current = usage();
    return current ? Math.max(0, Math.min(1, current.used / Math.max(1, current.total))) : 0;
  };
  const contextPercent = () => Math.round(contextRatio() * 100);
  const contextRows = () => {
    const current = breakdown();
    if (!current) return [];
    const loc = locale();
    return [
      { label: copy(loc, "system_prompt"), value: formatTokenReading(current.system) },
      { label: copy(loc, "tool_schema"), value: formatTokenReading(current.tools) },
      { label: copy(loc, "messages"), value: formatTokenReading(current.messages) },
    ];
  };

  return (
    <If when={totals().turns > 0 || usage()}>
      <View class="flex-row flex-wrap items-center justify-center gap-2">
        <If when={totals().turns > 0 || totalSteps() > 0}>
          <StatsPopover
            id="session-activity"
            icon="gauge"
            label={activityLabel()}
            title={copy(locale(), "session_activity")}
            rows={activityRows()}
            align="center"
          />
        </If>
        <If when={usage()}>
          <StatsPopover
            id="session-usage"
            icon="database"
            label={usageLabel()}
            title={copy(locale(), "token_usage")}
            total={formatTokenReading(promptTokens() + totalOutput())}
            rows={usageRows()}
            align="center"
          />
        </If>
        <If when={usage()}>
          {(current) => (
            <StatsPopover
              id="context-usage"
              icon="circle-gauge"
              label={`${contextPercent()}%`}
              title={copy(locale(), "context_used", { percent: contextPercent() })}
              total={`~${formatTokens(current().used)} / ${formatTokens(current().total)} tok`}
              rows={contextRows()}
              leading={
                <ContextRing
                  ratio={contextRatio()}
                  label={copy(locale(), "context_used", { percent: contextPercent() })}
                />
              }
              align="center"
            />
          )}
        </If>
      </View>
    </If>
  );
}

export const tokenStatsExtension = defineUiExtension((api) => {
  const disposeTurn = api.registerTurnFooterWidget({
    id: "com.pigcode.ext.token-stats:turn",
    order: 10,
    render: ({ turn }) => {
      const currentTurn = () => turn();
      const stats = () => currentTurn().stats;
      const loc = () => api.locale();
      return (
        <If when={stats()}>
          {(value) => {
            const current = value();
            const speed = turnSpeed(current);
            const prompt = current.input + current.cache_read;
            const total = prompt + current.output;
            return (
              <>
                <StatsPopover
                  id={`turn-speed-${currentTurn().id}`}
                  icon="gauge"
                  label={formatSpeedReading(speed)}
                  title={copy(loc(), "turn_speed_title")}
                  rows={[
                    {
                      label: copy(loc(), "turn_duration"),
                      value: formatStatDuration(currentTurn().durationMs ?? current.duration_ms),
                    },
                    ...turnTimingBreakdown(current).map((row) => ({
                      label: copy(loc(), row.key, undefined, true),
                      value: formatStatDuration(row.value),
                    })),
                    ...(current.ttft_ms > 0 && current.ttft_steps > 0
                      ? [
                          {
                            label: copy(loc(), "first_token"),
                            value: formatStatDuration(current.ttft_ms / current.ttft_steps),
                          },
                        ]
                      : []),
                    { label: copy(loc(), "turn_decode_speed"), value: formatSpeedReading(speed) },
                  ]}
                />
                <StatsPopover
                  id={`turn-usage-${currentTurn().id}`}
                  icon="database"
                  label={formatTokenReading(total)}
                  title={copy(loc(), "turn_usage_title")}
                  total={formatTokenReading(total)}
                  rows={[
                    ...(prompt > 0
                      ? [
                          {
                            label: copy(loc(), "cache_hit"),
                            value: `${((current.cache_read / prompt) * 100).toFixed(1)}%`,
                          },
                        ]
                      : []),
                    { label: copy(loc(), "input"), value: formatTokenReading(current.input) },
                    { label: copy(loc(), "cache_read"), value: formatTokenReading(current.cache_read) },
                    { label: copy(loc(), "output"), value: formatTokenReading(current.output) },
                  ]}
                />
              </>
            );
          }}
        </If>
      );
    },
  });

  const disposeStatus = api.registerStatusWidget({
    id: "com.pigcode.ext.token-stats:session",
    order: 10,
    render: () => <SessionStatsStrip api={api} />,
  });

  return () => {
    disposeTurn();
    disposeStatus();
  };
});

export default tokenStatsExtension;
