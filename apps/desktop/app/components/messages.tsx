import {
  Accessor,
  Animated,
  type Bounds,
  Clipboard,
  type CompositeAnimation,
  createAnimatedValue,
  Easing,
  type InputRef,
  List,
  type ListRef,
  Overlay,
  platform,
  reduceMotion,
  Scroll,
  type ScrollRef,
  type ScrollEvent,
  Text,
  View,
  computed,
  effect,
  keymap,
  linkedSignal,
  openUrl,
  signal,
  token,
  untracked,
} from "nsh";
import { appShortcuts } from "../shortcuts";
import { Button, Input, TextView, type TextViewRange, type TextViewRef } from "nsh/base";
import { t, tCount } from "../i18n";
import type { ChatItem, ExpertItem, MarkdownItem, NoteItem, NotificationItem, SessionNotification, UserItem } from "../protocol";
import { toggleExpanded, toggleTurnExpanded, toggleUserExpanded, type UiContext } from "../ui-context";
import {
  activeActivityPreviewItem,
  activitySummary,
  activityToolCount,
  buildConversationRows,
  conversationRowsEqual,
  effectiveToolName,
  groupConversationActivity,
  type ConversationRow,
  formatClock,
  formatDuration,
  formatTokens,
  mentionSegments,
  orbVariantForActiveTurn,
  parseTaskMessageEnvelope,
  parseUiActionEnvelope,
  resolveActiveUserRow,
  taskStatusLabel,
  turnDurationMs,
  userMessageIsLong,
} from "../conversation";
import { ActivityOrb } from "./activity-orb";
import { BotAvatar } from "./bot-avatar";
import { SessionImageTile } from "./session-image";
import { Disclosure, DisclosureTrigger } from "./disclosure";
import {
  applyTrailingFadeToDocument,
  createSmoothStreamingCursor,
} from "../../../../packages/client-core/smooth-stream";
import { Icon } from "./icon";
import { FLOATING_GLASS_STYLE, FLOATING_INTERACTIVE_GLASS_STYLE } from "../ui/glass";
import { ImageViewer } from "./image-viewer";
import { ReasoningView } from "./reasoning-view";
import {
  REASONING_TICKER_INTERVAL_MS,
  REASONING_TICKER_ROLL_MS,
  ReasoningTicker,
  reasoningTickerTail,
} from "./reasoning-ticker";
import { ConfirmDialog } from "../ui/dialog";
import { ShimmerText } from "./shimmer-text";
import { SkinSurface } from "./skin-surface";
import { ToolRow } from "./tool-card";
import { TurnActionsRow, TurnChangesRow } from "./turn-rows";

const FOLLOW_THRESHOLD = 72;
const ACTIVITY_MAX_HEIGHT = 420;

interface ThreadSearchContext {
  query: Accessor<string>;
  caseSensitive: Accessor<boolean>;
  matchesForItem: (itemId: string) => TextViewRange[];
  currentMatchForItem: (itemId: string) => number | null;
  isActiveItem: (itemId: string) => boolean;
  registerTextView: (itemId: string, ref: TextViewRef | undefined) => void;
  onTextSelection?: (text: string, pageBounds: Bounds | null) => void;
}

type SearchHit = {
  rowId: string;
  rowIndex: number;
  itemId: string;
  matchIndexInItem: number;
  range?: TextViewRange;
  expandTurnId?: string;
  expandIds?: string[];
};

function findAllRanges(text: string, needle: string, caseSensitive: boolean): TextViewRange[] {
  if (!needle) return [];
  const hay = caseSensitive ? text : text.toLowerCase();
  const target = caseSensitive ? needle : needle.toLowerCase();
  const ranges: TextViewRange[] = [];
  let from = 0;
  while (from <= hay.length - target.length) {
    const idx = hay.indexOf(target, from);
    if (idx < 0) break;
    ranges.push({ start: idx, end: idx + target.length });
    from = idx + Math.max(target.length, 1);
  }
  return ranges;
}

type HighlightPiece = { text: string; matchIndex: number | null };

function splitHighlightedText(
  text: string,
  needle: string,
  caseSensitive: boolean,
  startMatchIndex: number,
): { pieces: HighlightPiece[]; nextMatchIndex: number } {
  if (!needle) return { pieces: [{ text, matchIndex: null }], nextMatchIndex: startMatchIndex };
  const ranges = findAllRanges(text, needle, caseSensitive);
  if (ranges.length === 0) return { pieces: [{ text, matchIndex: null }], nextMatchIndex: startMatchIndex };
  const pieces: HighlightPiece[] = [];
  let cursor = 0;
  let idx = startMatchIndex;
  for (const range of ranges) {
    if (range.start > cursor) {
      pieces.push({ text: text.slice(cursor, range.start), matchIndex: null });
    }
    pieces.push({ text: text.slice(range.start, range.end), matchIndex: idx });
    idx += 1;
    cursor = range.end;
  }
  if (cursor < text.length) {
    pieces.push({ text: text.slice(cursor), matchIndex: null });
  }
  return { pieces, nextMatchIndex: idx };
}

export type MessageProps = UiContext & {
  textFor: (item: MarkdownItem) => string;
  onImage: (source: string, label: string) => void;
  viewportWidth?: Accessor<number>;
  search?: ThreadSearchContext;
  flat?: boolean;
  activityPreview?: boolean;
  activityListRef?: (list: ListRef) => void;
};

function UserRow(props: MessageProps & { item: Accessor<UserItem> }) {
  const item = () => props.item();
  const taskMsg = () => parseTaskMessageEnvelope(item().text);
  const uiAction = () => (taskMsg() === null ? parseUiActionEnvelope(item().text) : null);
  const displayText = () => taskMsg()?.content ?? item().text;
  const long = () => userMessageIsLong(displayText());
  const open = () => props.store.isExpanded(`user-${item().id}`);
  const copied = () => props.store.copiedItems()[`user-copy-${item().id}`] ?? false;
  const segments = () => mentionSegments(displayText(), item().files, item().imageNums.length, item().skills ?? []);
  const unmatched = () => item().files.filter((file) => !displayText().includes(`@${file}`));
  const rewindTurnsCount = () => props.store.rewindTurnsCountForUserItem(item().id);
  const canRecall = () => {
    if (props.store.optimisticUser()?.tempId === item().id) return false;
    const id = props.store.current();
    if (!id || props.store.running()[id]) return false;
    return rewindTurnsCount() > 0;
  };
  const rewindConfirmOpen = signal(false);

  // Restrained vertical settle on the bubble itself (zero horizontal flight across the thread);
  // metadata/actions fade in cleanly once the bubble lands.
  const launch = untracked(() => props.store.consumeBubbleLaunch(item().id));
  let bubbleLaunchStyle: {
    opacity: ReturnType<typeof createAnimatedValue>;
    translate: [number, ReturnType<typeof createAnimatedValue>];
    scale: ReturnType<typeof createAnimatedValue>;
    transformOrigin: string;
  } | undefined;
  let metaLaunchStyle: {
    opacity: ReturnType<typeof createAnimatedValue>;
  } | undefined;
  let launchAnim: CompositeAnimation | undefined;
  if (launch && !reduceMotion()) {
    const startY = launch.fromHero ? 26 : 18;
    const ty = createAnimatedValue(startY);
    const sc = createAnimatedValue(0.96);
    const op = createAnimatedValue(0);
    const metaOp = createAnimatedValue(0);
    bubbleLaunchStyle = {
      opacity: op,
      translate: [0, ty],
      scale: sc,
      transformOrigin: "bottom right",
    };
    metaLaunchStyle = { opacity: metaOp };
    launchAnim = Animated.parallel([
      Animated.timing(op, { toValue: 1, duration: 130, easing: Easing.out(Easing.cubic) }),
      Animated.spring(ty, { toValue: 0, stiffness: 380, damping: 36, mass: 0.85 }),
      Animated.spring(sc, { toValue: 1, stiffness: 380, damping: 36, mass: 0.85 }),
      Animated.sequence([
        Animated.delay(85),
        Animated.timing(metaOp, { toValue: 1, duration: 130, easing: Easing.out(Easing.cubic) }),
      ]),
    ]);
    launchAnim.start();
    effect(() => () => launchAnim?.stop());
  }

  return (
    <View class="group items-end gap-1 px-1">
      <View class="w-full items-end gap-1" style={bubbleLaunchStyle}>
      <If when={uiAction() !== null}>
        {() => {
          const action = () => uiAction()!;
          const previewFields = () => (open() ? action().fields : action().fields.slice(0, 4));
          const hasHiddenDetails = () => action().fields.length > 4 || action().rawJson.length > 0;
          return (
            <View class="w-full items-end gap-1">
              <View class="flex-row items-center gap-1">
                <Icon name="sparkles" size={12} color={token("primary")} />
                <Text class="text-xs text-muted-foreground">
                  {action().ui
                    ? t("messages.ui_action.source", { ui: action().ui })
                    : t("messages.ui_action.source_plain")}
                </Text>
              </View>
              <View
                testID={`user-ui-action-${item().id}`}
                class="max-w-[460px] gap-2 rounded-2xl border border-border bg-accent/60 px-3.5 py-2.5"
              >
                <Button
                  testID={`user-ui-action-toggle-${item().id}`}
                  class="flex-row items-center justify-between gap-3"
                  onPress={() => toggleUserExpanded(props, item().id)}
                >
                  <View class="flex-row items-center gap-2">
                    <View class="rounded-md bg-primary/15 px-2 py-0.5">
                      <Text class="font-mono text-xs font-medium text-primary">
                        {action().action}
                      </Text>
                    </View>
                    <If when={action().fields.length > 0}>
                      <Text class="text-xs text-muted-foreground">
                        {t("messages.ui_action.params_count", { count: String(action().fields.length) })}
                      </Text>
                    </If>
                  </View>
                  <If when={hasHiddenDetails()}>
                    <Icon
                      name={open() ? "chevron-up" : "chevron-down"}
                      size={13}
                      color={token("muted-foreground")}
                    />
                  </If>
                </Button>
                <If when={previewFields().length > 0}>
                  <View class="flex-row flex-wrap gap-1.5">
                    <Each of={previewFields()} key={(field) => field.key}>
                      {(field) => (
                        <View class="max-w-full flex-row items-center gap-1 rounded-lg border border-border/70 bg-background/70 px-2 py-0.5">
                          <Text class="font-mono text-[11px] text-muted-foreground">{`${field().key}:`}</Text>
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs text-foreground">
                            {field().value || t("messages.ui_action.empty_value")}
                          </Text>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
                <If when={open()}>
                  <View class="rounded-lg border border-border/70 bg-background/60 p-2.5">
                    <Text style={{ userSelect: "text" }} class="font-mono text-[11px] leading-4 text-muted-foreground">
                      {action().rawJson}
                    </Text>
                  </View>
                </If>
              </View>
            </View>
          );
        }}
      </If>
      <If when={uiAction() === null}>
      <If when={taskMsg() !== null}>
        <Button
          testID={`user-task-source-${taskMsg()!.taskId}`}
          class="flex-row items-center gap-1 rounded px-1 py-0.5 hover:bg-accent"
          onPress={() => {
            void props.store.openTasksWorkspace();
            props.store.openTaskDetail(taskMsg()!.taskId);
          }}
        >
          <Icon name="list-checks" size={12} color={token("primary")} />
          <Text class="text-xs text-muted-foreground">
            {t(
              taskMsg()!.kind === "dispatch"
                ? "messages.task_source.dispatch"
                : "messages.task_source.comment",
              { ref: taskMsg()!.ref, title: taskMsg()!.title },
            )}
          </Text>
        </Button>
      </If>
      <If when={unmatched().length > 0}>
        <View class="max-w-[80%] flex-row flex-wrap justify-end gap-1">
          <Each of={unmatched()} key={(path) => path}>
            {(path) => (
              <Button
                class="flex-row items-center gap-1 rounded bg-accent px-2 py-0.5"
                onPress={() => props.store.openFile(path())}
              >
                <Icon name="file-text" size={12} color={token("muted-foreground")} />
                <Text class="text-xs text-foreground">{path()}</Text>
              </Button>
            )}
          </Each>
        </View>
      </If>
      <SkinSurface ui={props} target="chat.user" style={{ maxWidth: "80%" }}>
        <View
          testID={`user-bubble-${item().id}`}
          class={props.themeStore.classes(
            "chat.user",
            "rounded-2xl bg-accent px-3 py-2",
          )}
          style={props.themeStore.styles("chat.user")}
        >
        <If when={item().imageNums.length > 0}>
          <View class="flex-row flex-wrap gap-2 pb-2">
            <Each of={item().imageNums} key={(number) => number}>
              {(number, index) => (
                <View class="relative h-14 w-14">
                  <SessionImageTile
                    store={props.store}
                    sessionId={() => props.store.current()}
                    imageNumber={number}
                    testID={`user-image-${item().id}-${number()}`}
                    accessibilityLabel={t("messages.image_label", { index: index() + 1 })}
                    class="h-14 w-14 rounded-lg border border-border"
                    imageClass="h-14 w-14"
                    iconSize={16}
                    onPress={(src) => props.onImage(src, t("messages.image_label", { index: index() + 1 }))}
                  />
                  <View
                    testID={`user-image-badge-${item().id}-${number()}`}
                    class="absolute -bottom-1 -right-1 h-5 min-w-5 items-center justify-center rounded-full border border-border bg-background px-1"
                    style={{ pointerEvents: "none" }}
                  >
                    <Text style={{ fontSize: 10, lineHeight: 12 }} class="text-foreground">{index() + 1}</Text>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </If>
        <View selectable class={long() && !open() ? "max-h-28 overflow-hidden" : ""}>
          <Text testID={`user-text-${item().id}`} class="text-sm leading-6 text-foreground">
            <Each of={(() => {
              const needle = props.search?.query() ?? "";
              const cs = props.search?.caseSensitive() ?? false;
              let matchCursor = 0;
              return segments().map((seg, idx) => {
                if (seg.type !== "text" || !needle) {
                  return { seg, idx, pieces: null as HighlightPiece[] | null };
                }
                const split = splitHighlightedText(seg.text, needle, cs, matchCursor);
                matchCursor = split.nextMatchIndex;
                return { seg, idx, pieces: split.pieces };
              });
            })()} key={(entry) => `${entry.seg.type}-${entry.seg.text}-${entry.seg.index ?? entry.idx}`}>
              {(entry) => {
                const segment = () => entry().seg;
                const pieces = () => entry().pieces;
                const activeIdx = () => props.search?.currentMatchForItem(item().id) ?? null;
                return (
                <>
                  <If when={segment().type === "text" && pieces() === null}>
                    <Text>{segment().text}</Text>
                  </If>
                  <If when={segment().type === "text" && pieces() !== null}>
                    <Each of={pieces()!} key={(p, i) => `${i}-${p.matchIndex ?? "n"}-${p.text.length}`}>
                      {(piece) => (
                        <Text
                          class={
                            piece().matchIndex === null
                              ? undefined
                              : piece().matchIndex === activeIdx()
                                ? "rounded-sm bg-warning/75 text-foreground"
                                : "rounded-sm bg-warning/35 text-foreground"
                          }
                        >
                          {piece().text}
                        </Text>
                      )}
                    </Each>
                  </If>
                  <If when={segment().type === "skill"}>
                    <View
                      testID={`user-skill-${segment().text}`}
                      copyText={`/${segment().text}`}
                      class="px-0.5 align-middle"
                    >
                      <View class="flex-row items-center gap-1 rounded-md border border-primary/25 bg-background/70 px-1.5 py-0.5">
                        <Icon name="sparkles" size={12} color={token("primary")} />
                        <Text class="text-xs font-medium text-primary">{segment().text}</Text>
                      </View>
                    </View>
                  </If>
                  <If when={segment().type === "file" || segment().type === "image"}>
                    <View
                      copyText={segment().type === "file" ? `@${segment().text}` : segment().text}
                      class="px-0.5 align-middle"
                    >
                      <Button
                        class="flex-row items-center gap-1 rounded bg-background/60 px-1.5 py-0.5 hover:bg-accent"
                        onPress={() => {
                          if (segment().type === "file") props.store.openFile(segment().text);
                          else if (props.store.current()) {
                            const number = item().imageNums[segment().index ?? 0];
                            props.onImage(props.store.sessionImageSource(props.store.current()!, number), segment().text);
                          }
                        }}
                      >
                        <Icon name={segment().type === "file" ? "file-text" : "image"} size={12} color={token("muted-foreground")} />
                        <Text class="text-xs text-foreground underline">
                          {segment().type === "file" ? segment().text.split(/[\\/]/).pop() : segment().text}
                        </Text>
                      </Button>
                    </View>
                  </If>
                </>
                );
              }}
            </Each>
          </Text>
        </View>
        <If when={long()}>
          <View class="items-center pt-1">
            <Button
              testID={`user-${open() ? "collapse" : "expand"}-${item().id}`}
              accessibilityLabel={t(open() ? "messages.collapse" : "messages.expand")}
              class="h-6 w-6 items-center justify-center rounded-full border border-border bg-background"
              onPress={() => toggleUserExpanded(props, item().id)}
            >
              <Icon name={open() ? "chevron-up" : "chevron-down"} size={13} color={token("muted-foreground")} />
            </Button>
          </View>
        </If>
      </View>
      </SkinSurface>
      </If>
      </View>
      <View style={metaLaunchStyle}>
      <View class="flex-row items-center gap-1 opacity-0 group-hover:opacity-100">
        <If when={item().sentAtMs > 0}>
          <Text class="mr-1 text-xs text-muted-foreground">{formatClock(item().sentAtMs)}</Text>
        </If>
        <Button
          testID={`copy-user-${item().id}`}
          accessibilityLabel={t("messages.copy_user")}
          class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
          onPress={() => {
            void Clipboard.writeText(displayText()).then(() => props.store.markCopied(`user-copy-${item().id}`));
          }}
        >
          <Icon name={copied() ? "check" : "copy"} size={12} color={token(copied() ? "success" : "muted-foreground")} />
        </Button>
        <If when={canRecall()}>
          <Button
            testID={`recall-${item().id}`}
            accessibilityLabel={t(rewindTurnsCount() > 1 ? "messages.rewind_here" : "messages.retract_edit")}
            class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
            onPress={() => {
              if (rewindTurnsCount() > 1) {
                rewindConfirmOpen.set(true);
              } else {
                props.store.rewindToUserMessage(item().id);
              }
            }}
          >
            <Icon name="undo-2" size={12} color={token("muted-foreground")} />
          </Button>
        </If>
      </View>
      </View>
      <If when={rewindConfirmOpen()}>
        <ConfirmDialog
          testID={`rewind-confirm-${item().id}`}
          title={t("messages.rewind_confirm_title", { count: rewindTurnsCount() })}
          description={t("messages.rewind_confirm_detail", { later: Math.max(0, rewindTurnsCount() - 1) })}
          cancelLabel={t("common.cancel")}
          confirmLabel={t("messages.rewind_confirm_action")}
          onCancel={() => rewindConfirmOpen.set(false)}
          onConfirm={() => {
            rewindConfirmOpen.set(false);
            props.store.rewindToUserMessage(item().id);
          }}
        />
      </If>
    </View>
  );
}

function ReasoningRow(props: MessageProps & { item: Accessor<MarkdownItem> }) {
  const item = () => props.item();
  const open = () => !props.activityPreview && props.store.isExpanded(item().id);
  const roll = new ReasoningTicker();
  const tickerCurrent = signal(reasoningTickerTail(props.textFor(item()))?.text ?? "");
  const tickerPrevious = signal<{ text: string } | null>(null);
  const tickerProgress = createAnimatedValue(1);
  const fadeLeft = signal(false);
  const fadeRight = signal(false);
  let tickerAnimation: ReturnType<typeof Animated.timing> | undefined;
  let tickerTimer: ReturnType<typeof setTimeout> | undefined;
  let tickerScrollFrame: number | undefined;
  let tickerScroll: ScrollRef | undefined;

  let tickerSyncSeq = 0;
  const syncTicker = () => {
    tickerCurrent.set(roll.displayed?.text ?? "");
    tickerPrevious.set(roll.exiting ? { text: roll.exiting.text } : null);
  };
  const scheduleSyncTicker = () => {
    const seq = ++tickerSyncSeq;
    queueMicrotask(() => {
      if (seq === tickerSyncSeq) syncTicker();
    });
  };
  const scrollTickerToEnd = () => {
    if (tickerScrollFrame !== undefined) cancelAnimationFrame(tickerScrollFrame);
    tickerScrollFrame = requestAnimationFrame(() => {
      tickerScrollFrame = undefined;
      tickerScroll?.scrollToEnd({ animated: false });
    });
  };
  const playTicker = () => {
    tickerAnimation?.stop();
    if (reduceMotion()) {
      tickerProgress.set(1);
      tickerPrevious.set(null);
      return;
    }
    tickerProgress.set(0);
    tickerAnimation = Animated.timing(tickerProgress, {
      toValue: 1,
      duration: REASONING_TICKER_ROLL_MS,
      easing: Easing.bezier(0.4, 0, 0.2, 1),
    });
    tickerAnimation.start(({ finished }) => {
      if (finished) tickerPrevious.set(null);
    });
  };
  const armTicker = () => {
    if (tickerTimer !== undefined) clearTimeout(tickerTimer);
    const generation = roll.generation;
    tickerTimer = setTimeout(() => {
      tickerTimer = undefined;
      if (roll.fire(generation, Date.now())) {
        syncTicker();
        playTicker();
        armTicker();
        scrollTickerToEnd();
      } else {
        syncTicker();
        tickerProgress.set(1);
      }
    }, REASONING_TICKER_INTERVAL_MS);
  };
  effect(() => {
    if (!item().streaming || open()) {
      if (tickerTimer !== undefined) clearTimeout(tickerTimer);
      tickerTimer = undefined;
      tickerAnimation?.stop();
      roll.reset(null);
      tickerProgress.set(1);
      scheduleSyncTicker();
      return;
    }
    const target = reasoningTickerTail(props.textFor(item()));
    if (!target) {
      if (tickerTimer !== undefined) clearTimeout(tickerTimer);
      tickerTimer = undefined;
      tickerAnimation?.stop();
      roll.reset(null);
      tickerProgress.set(1);
      scheduleSyncTicker();
      return;
    }
    const promoted = roll.feed(target);
    scheduleSyncTicker();
    if (promoted) {
      playTicker();
      armTicker();
    }
    scrollTickerToEnd();
  });
  effect(() => {
    scrollTickerToEnd();
    return () => {
      if (tickerTimer !== undefined) clearTimeout(tickerTimer);
      if (tickerScrollFrame !== undefined) cancelAnimationFrame(tickerScrollFrame);
      tickerAnimation?.stop();
    };
  });
  const ticker = () => (
    <View class="min-w-0 shrink flex-row items-center gap-2">
      <Text class="shrink-0 text-sm leading-5 text-muted-foreground">·</Text>
      <View class="relative min-w-0 shrink">
        <Scroll
          ref={(node) => { tickerScroll = node; }}
          testID={`thinking-ticker-${item().id}`}
          horizontal
          class="w-full min-w-0"
          scrollbar={{ horizontal: { class: "hidden" } }}
          bounces={false}
          onScroll={(event) => {
            const max = Math.max(0, event.contentSize.width - event.size.width);
            fadeLeft.set(event.offset.x > 1);
            fadeRight.set(event.offset.x < max - 1);
          }}
        >
          <View class="relative h-5 overflow-hidden">
            <If when={tickerPrevious()}>
              {(previous) => (
                <View
                  class="absolute inset-x-0 top-0 h-5 overflow-hidden"
                  style={{
                    opacity: tickerProgress.interpolate({ inputRange: [0, 1], outputRange: [1, 0] }),
                    transform: [{ translateY: tickerProgress.interpolate({ inputRange: [0, 1], outputRange: [0, -11] }) }],
                  }}
                >
                  <Text class="shrink-0 text-sm leading-5 text-muted-foreground">{previous().text}</Text>
                </View>
              )}
            </If>
            <View
              class="h-5 overflow-hidden"
              style={{
                opacity: tickerProgress,
                transform: [{ translateY: tickerProgress.interpolate({ inputRange: [0, 1], outputRange: [11, 0] }) }],
              }}
            >
              <Text class="shrink-0 text-sm leading-5 text-muted-foreground">{tickerCurrent()}</Text>
            </View>
          </View>
        </Scroll>
        <If when={fadeLeft()}>
          <View
            class="absolute left-0 top-0 h-5 w-4"
            style={{ pointerEvents: "none", backgroundImage: `linear-gradient(to right, ${token("background")}, transparent)` }}
          />
        </If>
        <If when={fadeRight()}>
          <View
            class="absolute right-0 top-0 h-5 w-4"
            style={{ pointerEvents: "none", backgroundImage: `linear-gradient(to right, transparent, ${token("background")})` }}
          />
        </If>
      </View>
    </View>
  );
  const label = () => item().streaming
    ? t("messages.thinking")
    : item().durationMs != null
      ? formatDuration(item().durationMs!, t("messages.thought_for"))
      : t("messages.thought_process");
  return (
    <Disclosure
      open={open}
      onToggle={() => toggleExpanded(props, item().id)}
      testID={`thinking-${item().id}`}
      contentTestID={`thinking-${item().id}-content`}
      rail
      content={<ReasoningView text={() => props.textFor(item())} accessibilityLabel={label()} />}
    >
      <DisclosureTrigger class="group w-full flex-row items-center gap-2 py-1">
        {(hovered) => (
          <>
            <If when={item().streaming}>
              <ActivityOrb variant="solving" size={18} themeStore={props.themeStore} />
            </If>
            <If when={!item().streaming}>
              <Icon name="brain" size={16} color={token(hovered() ? "foreground" : "muted-foreground")} />
            </If>
            <If when={item().streaming}>
              <ShimmerText active baseOpacity={0.6} class="shrink-0" textClass="text-sm leading-5">
                {label()}
              </ShimmerText>
            </If>
            <If when={!item().streaming}>
              <Text class={hovered() ? "shrink-0 text-sm leading-5 text-foreground" : "shrink-0 text-sm leading-5 text-muted-foreground"}>
                {label()}
              </Text>
            </If>
            <If when={item().streaming && !open() && tickerCurrent().length > 0}>{ticker()}</If>
            <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
          </>
        )}
      </DisclosureTrigger>
    </Disclosure>
  );
}

function MarkdownRow(props: MessageProps & { item: Accessor<MarkdownItem> }) {
  const item = () => props.item();
  const { themeStore } = props;
  const stream = createSmoothStreamingCursor(
    () => props.textFor(item()),
    () => item().streaming,
  );
  const fadingDoc = computed(() => {
    const fade = stream.fadeChars();
    if (fade <= 0 || !item().streaming || reduceMotion()) return null;
    const source = stream.text();
    if (!source) return null;
    try {
      const parsed = TextView.parse(source, { streaming: true });
      return applyTrailingFadeToDocument(parsed, fade, themeStore.foregroundColor());
    } catch {
      return null;
    }
  });
  const searchMatches = () => props.search?.matchesForItem(item().id) ?? [];
  const currentSearchMatch = () => props.search?.currentMatchForItem(item().id) ?? null;
  effect(() => {
    const id = item().id;
    return () => props.search?.registerTextView(id, undefined);
  });
  return (
    <SkinSurface ui={props} target="chat.assistant" streaming={item().streaming}>
      <View
        testID={`assistant-bubble-${item().id}`}
        style={themeStore.styles("chat.assistant")}
        class={themeStore.classes("chat.assistant", "gap-1 py-1")}
      >
        <TextView
        ref={(node) => props.search?.registerTextView(item().id, node)}
        markdown={fadingDoc() ? undefined : stream.text()}
        document={fadingDoc()}
        options={{ streaming: item().streaming }}
        selectable
        onSelectionChange={({ text, pageBounds }) => {
          props.search?.onTextSelection?.(text, pageBounds ?? null);
        }}
        searchMatches={searchMatches()}
        currentSearchMatch={currentSearchMatch()}
        classes={{
          root: themeStore.classes("chat.markdown", "text-sm leading-6 text-foreground"),
          codeBlock: themeStore.classes("markdown.code-block", "border-border bg-tool-surface"),
          codeBlockHeader: "text-muted-foreground",
          code: themeStore.classes("markdown.inline-code", "rounded bg-muted text-foreground"),
          link: "text-info",
          table: "border-border",
          tableHead: "bg-muted",
          rule: "border-border",
          searchMatch: "rounded-sm bg-warning/35",
          currentSearchMatch: "rounded-sm bg-warning/75",
          alertNote: "border-info/40 bg-info/10 text-info",
          alertTip: "border-success/40 bg-success/10 text-success",
          alertImportant: "border-primary/40 bg-primary/10 text-foreground",
          alertWarning: "border-warning/40 bg-warning/10 text-warning",
          alertCaution: "border-destructive/40 bg-destructive/10 text-destructive",
        }}
        codeBlockActions={[{ id: "copy", label: t("common.copy") }]}
      />
      <If when={(item().sources?.length ?? 0) > 0}>
        <View class="flex-row flex-wrap items-center gap-2">
          <Text class="text-xs text-muted-foreground">{t("messages.sources")}</Text>
          <Each of={item().sources ?? []} key={(source) => source.url}>
            {(source) => (
              <Button
                class="rounded px-1 py-0.5 hover:bg-accent"
                onPress={() => openUrl(source().url.trim())}
                tooltip={source().snippet ?? source().url}
              >
                <Text class="text-xs text-info underline">{source().title || source().url}</Text>
              </Button>
            )}
          </Each>
        </View>
      </If>
    </View>
    </SkinSurface>
  );
}

function NoteRow(props: UiContext & { item: Accessor<NoteItem> }) {
  const item = () => props.item();
  if (item().noteKind === "compacting" || item().noteKind === "compacted" || item().noteKind === "cleared") {
    const label = () => item().noteKind === "compacting"
      ? t("store.compacting")
      : item().noteKind === "cleared"
        ? t("messages.context_cleared")
        : item().usedBefore != null && item().usedAfter != null
          ? t("messages.compacted", { before: formatTokens(item().usedBefore!), after: formatTokens(item().usedAfter!) })
          : t("messages.compacted_plain");
    return (
      <View class="w-full flex-row items-center gap-3 py-2">
        <View class="h-px flex-1 bg-border" />
        <Text class={item().noteKind === "compacting" ? "text-sm text-foreground animate-pulse" : "text-sm text-muted-foreground"}>{label()}</Text>
        <If when={item().noteKind === "compacted"}>
          <Button onPress={() => props.store.openCompactSummary(item().summary ?? item().text)}>
            <Text class="text-sm text-info hover:underline">{t("messages.view_summary")}</Text>
          </Button>
        </If>
        <View class="h-px flex-1 bg-border" />
      </View>
    );
  }
  return (
    <View class="w-full items-center px-1 py-2">
      <Text style={{ userSelect: "text" }} class={item().error ? "text-center text-xs text-muted-foreground" : "text-center text-xs text-muted-foreground"}>
        {item().error ? `⚠ ${item().text}` : item().text}
      </Text>
    </View>
  );
}

function notificationFailed(notification: SessionNotification): boolean {
  return notification.status === "failed"
    || notification.status === "timed_out"
    || notification.status === "lost";
}

function notificationTitle(notification: SessionNotification): string {
  const description = notification.description
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find(Boolean);
  return description || notification.title;
}

function notificationStatusLine(notification: SessionNotification): string {
  const status = taskStatusLabel(notification.status);
  return notification.duration_ms != null
    ? `${status} · ${t("messages.notification.duration", { duration: formatDuration(notification.duration_ms) })}`
    : status;
}

function notificationSourceLabel(notification: SessionNotification): string {
  if (notification.source.kind === "dispatched_session") {
    return t("messages.notification.sent_by_session");
  }
  if (notification.source.kind === "dispatched_session_question") {
    return t("messages.notification.sent_by_session_question");
  }
  if (notification.source.kind === "background_job") {
    return t(notification.source.job_kind === "subagent" ? "messages.notification.sent_by_agent" : "messages.notification.sent_by_shell");
  }
  return t("messages.notification.sent_by_external");
}

function NotificationRow(props: UiContext & { item: Accessor<NotificationItem> }) {
  const item = () => props.item();
  return (
    <View class="w-full items-end gap-2">
      <Each of={item().notifications} key={(notification) => notification.id}>
        {(notification) => {
          const failed = () => notificationFailed(notification());
          const dispatched = () =>
            notification().source.kind === "dispatched_session"
              ? notification().source as Extract<SessionNotification["source"], { kind: "dispatched_session" }>
              : null;
          const dispatchedQuestion = () =>
            notification().source.kind === "dispatched_session_question"
              ? notification().source as Extract<SessionNotification["source"], { kind: "dispatched_session_question" }>
              : null;
          const bgJob = () =>
            notification().source.kind === "background_job"
              ? notification().source as Extract<SessionNotification["source"], { kind: "background_job" }>
              : null;
          return (
            <View class="w-full items-end gap-1">
              <View class="flex-row items-center gap-1">
                <Icon
                  name={dispatched() ? "git-branch" : dispatchedQuestion() ? "message-square" : (failed() ? "circle-x" : "circle-check")}
                  size={12}
                  color={token(failed() ? "destructive" : dispatchedQuestion() ? "info" : "success")}
                />
                <Text class={failed() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
                  {notificationSourceLabel(notification())}
                </Text>
              </View>
              <If when={dispatchedQuestion() !== null}>
                <View
                  testID={`notification-${notification().id}`}
                  class="max-w-[560px] gap-2 rounded-2xl border border-info/40 bg-accent/60 px-3.5 py-2.5"
                >
                  <View class="flex-row items-center justify-between gap-2">
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm font-medium leading-5 text-foreground">
                      {notificationTitle(notification())}
                    </Text>
                    <If when={Boolean(dispatchedQuestion()!.worktree_branch)}>
                      <View class="shrink-0 flex-row items-center gap-1 rounded-full bg-background/70 px-2 py-0.5">
                        <Icon name="git-branch" size={11} color={token("primary")} />
                        <Text class="font-mono text-[11px] text-foreground">{dispatchedQuestion()!.worktree_branch}</Text>
                      </View>
                    </If>
                  </View>
                  <Text style={{ numberOfLines: 4 }} class="text-left text-xs leading-5 text-muted-foreground">
                    {notification().description}
                  </Text>
                  <View class="flex-row items-center gap-2 pt-0.5">
                    <Button
                      testID={`notification-open-session-${dispatchedQuestion()!.target_session_id}`}
                      class="flex-row items-center gap-1.5 rounded-full bg-primary px-3 py-1 hover:opacity-90"
                      onPress={() => props.store.openDispatchedSession(dispatchedQuestion()!.target_session_id, false)}
                    >
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t("messages.notification.open_session")}
                      </Text>
                    </Button>
                  </View>
                </View>
              </If>
              <If when={dispatched() !== null}>
                <View
                  testID={`notification-${notification().id}`}
                  class="max-w-[560px] gap-2 rounded-2xl border border-border bg-accent/60 px-3.5 py-2.5"
                >
                  <View class="flex-row items-center justify-between gap-2">
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm font-medium leading-5 text-foreground">
                      {notificationTitle(notification())}
                    </Text>
                    <If when={Boolean(dispatched()!.worktree_branch)}>
                      <View class="shrink-0 flex-row items-center gap-1 rounded-full bg-background/70 px-2 py-0.5">
                        <Icon name="git-branch" size={11} color={token("primary")} />
                        <Text class="font-mono text-[11px] text-foreground">{dispatched()!.worktree_branch}</Text>
                      </View>
                    </If>
                  </View>
                  <View class="flex-row flex-wrap items-center gap-2">
                    <Text class={failed() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
                      {notificationStatusLine(notification())}
                    </Text>
                    <If when={dispatched()!.changed_files != null}>
                      <Text class="font-mono text-xs text-muted-foreground">
                        {t("messages.notification.diff_summary", {
                          files: dispatched()!.changed_files ?? 0,
                          additions: dispatched()!.additions ?? 0,
                          deletions: dispatched()!.deletions ?? 0,
                        })}
                      </Text>
                    </If>
                  </View>
                  <If when={notification().output?.type === "preview"}>
                    <Text style={{ numberOfLines: 3 }} class="text-left text-xs leading-5 text-muted-foreground">
                      {(notification().output as { text?: string } | null | undefined)?.text ?? ""}
                    </Text>
                  </If>
                  <View class="flex-row items-center gap-2 pt-0.5">
                    <Button
                      testID={`notification-open-session-${dispatched()!.target_session_id}`}
                      class="flex-row items-center gap-1.5 rounded-full bg-primary px-3 py-1 hover:opacity-90"
                      onPress={() => props.store.openDispatchedSession(dispatched()!.target_session_id, true)}
                    >
                      <Icon name="git-compare" size={12} color={token("primary-foreground")} />
                      <Text class="text-xs font-medium text-primary-foreground">
                        {t("messages.notification.open_session_diff")}
                      </Text>
                    </Button>
                  </View>
                </View>
              </If>
              <If when={dispatched() === null && dispatchedQuestion() === null}>
                <Button
                  testID={`notification-${notification().id}`}
                  class="max-w-[520px] items-start gap-1 rounded-2xl bg-accent px-3 py-2 hover:bg-accent active:opacity-90"
                  onPress={() => {
                    const jobSource = bgJob();
                    if (!jobSource) return;
                    if (jobSource.job_kind === "subagent" && jobSource.agent_id) {
                      props.store.openSubagent(jobSource.agent_id);
                      return;
                    }
                    const job = props.store.currentJobs().find((candidate) => candidate.id === jobSource.task_id);
                    if (job) props.store.openJob(job);
                  }}
                >
                  <Text
                    style={{ numberOfLines: 1 }}
                    class={bgJob()?.job_kind === "shell"
                      ? "text-left font-mono text-sm leading-5 text-foreground"
                      : "text-left text-sm font-medium leading-5 text-foreground"}
                  >
                    {notificationTitle(notification())}
                  </Text>
                  <Text class={failed() ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
                    {notificationStatusLine(notification())}
                  </Text>
                  <If when={notification().output?.type === "preview"}>
                    <Text style={{ numberOfLines: 3 }} class="text-left font-mono text-xs leading-5 text-muted-foreground">
                      {(notification().output as { text?: string } | null | undefined)?.text ?? ""}
                    </Text>
                  </If>
                </Button>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

function ExpertRow(props: MessageProps & { item: Accessor<ExpertItem> }) {
  const item = () => props.item();
  const bot = () => props.store.botById(item().botId);
  const copied = signal(false);
  const searchMatches = () => props.search?.matchesForItem(item().id) ?? [];
  const currentSearchMatch = () => props.search?.currentMatchForItem(item().id) ?? null;
  effect(() => {
    const id = item().id;
    return () => props.search?.registerTextView(id, undefined);
  });
  return (
    <View testID={`expert-reply-${item().id}`} class="w-full gap-2 rounded-2xl border border-border/80 bg-card/50 px-4 py-3">
      <View class="flex-row items-center gap-2">
        <BotAvatar bot={{ bot_id: item().botId, name: item().botName, avatar: bot()?.avatar }} size="xs" />
        <Text class="text-xs font-semibold text-foreground">{item().botName}</Text>
        <If when={Boolean(item().model)}>
          <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
            {item().model}
          </Text>
        </If>
        <View class="flex-1" />
        <Button
          testID={`expert-followup-${item().id}`}
          accessibilityLabel={`@${item().botName}`}
          class="flex-row items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent"
          onPress={() => {
            props.store.draftExpertBotId.set(item().botId);
            const cur = props.store.draft().trim();
            if (!cur) {
              props.store.draft.set(`@${item().botName} `);
            }
          }}
        >
          <Icon name="reply" size={11} color={token("muted-foreground")} />
          <Text class="text-[11px] text-muted-foreground">{`@${item().botName}`}</Text>
        </Button>
        <Button
          testID={`expert-copy-${item().id}`}
          accessibilityLabel={t("common.copy")}
          class="h-6 w-6 items-center justify-center rounded hover:bg-accent"
          onPress={() => {
            void Clipboard.writeText(item().text);
            copied.set(true);
            setTimeout(() => copied.set(false), 1500);
          }}
        >
          <Icon name={copied() ? "check" : "copy"} size={11} color={token(copied() ? "success" : "muted-foreground")} />
        </Button>
        <If when={item().sentAtMs > 0}>
          <Text class="text-[11px] text-muted-foreground">{formatClock(item().sentAtMs)}</Text>
        </If>
      </View>
      <TextView
        ref={(node) => props.search?.registerTextView(item().id, node)}
        markdown={item().text}
        selectable
        onSelectionChange={({ text, pageBounds }) => {
          props.search?.onTextSelection?.(text, pageBounds ?? null);
        }}
        searchMatches={searchMatches()}
        currentSearchMatch={currentSearchMatch()}
        onLinkPress={({ url }) => { if (url) openUrl(url.trim()); }}
        classes={{
          root: props.themeStore.classes("chat.markdown", "text-sm leading-6 text-foreground"),
          codeBlock: props.themeStore.classes("markdown.code-block", "border-border bg-tool-surface"),
          codeBlockHeader: "text-muted-foreground",
          code: props.themeStore.classes("markdown.inline-code", "rounded bg-muted text-foreground"),
          link: "text-info",
          table: "border-border",
          tableHead: "bg-muted",
          rule: "border-border",
          searchMatch: "rounded-sm bg-warning/35",
          currentSearchMatch: "rounded-sm bg-warning/75",
        }}
      />
    </View>
  );
}

function ActivityRow(props: MessageProps & { row: Accessor<Extract<ConversationRow, { type: "activity" }>> }) {
  const row = () => props.row();
  const open = () => props.store.isExpanded(row().id);
  const active = () => activeActivityPreviewItem(row().items);
  const toolCount = () => activityToolCount(row().items);
  const preview = () => open() ? undefined : active();
  const toggle = () => toggleExpanded(props, row().id);
  const header = () => (
    <DisclosureTrigger class="group w-full min-w-0 flex-row items-center gap-2 py-1">
      {(hovered) => (
        <>
          <Icon name="list-collapse" size={16} color={token(hovered() ? "foreground" : "muted-foreground")} />
          <Text
            style={{ numberOfLines: 1 }}
            class={hovered() ? "min-w-0 shrink text-sm leading-5 text-foreground" : "min-w-0 shrink text-sm leading-5 text-muted-foreground"}
          >
            {activitySummary(row().items)}
          </Text>
          <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
        </>
      )}
    </DisclosureTrigger>
  );
  const body = () => (
    <Scroll
      testID={`${row().id}-body`}
      class="w-full"
      style={{ maxHeight: ACTIVITY_MAX_HEIGHT }}
      scrollbar
      bounces={false}
    >
      <List
        ref={props.activityListRef}
        viewport="parent"
        class="w-full"
        contentClass="gap-2 pr-4"
        each={row().items}
        keyExtractor={(item) => item.id}
        estimatedItemSize={28}
      >
        {(item) => <ItemMessageRow {...props} item={item} />}
      </List>
    </Scroll>
  );
  return (
    <Disclosure
      open={open}
      onToggle={toggle}
      testID={row().id}
      contentTestID={`${row().id}-content`}
      rail
      content={body()}
    >
      <If when={preview()} else={header()}>
        {(item) => (
          <View class="w-full min-w-0 flex-row items-center gap-2" style={{ pointerEvents: "none" }}>
            <View class="min-w-0 flex-1">
              <ItemMessageRow {...props} item={item} activityPreview />
            </View>
            <If when={item().kind === "tool" && toolCount() > 1}>
              <Text
                testID={`${row().id}-call-count`}
                class="shrink-0 rounded-full bg-muted/70 px-2 py-0.5 text-xs text-muted-foreground"
              >
                {tCount("messages.activity.calls_in_group", toolCount())}
              </Text>
            </If>
          </View>
        )}
      </If>
    </Disclosure>
  );
}

function WorkRow(props: MessageProps & { row: Accessor<Extract<ConversationRow, { type: "work" }>> }) {
  const row = () => props.row();
  const turn = () => row().turn;
  const open = () => props.store.isTurnExpanded(turn().id);
  const grouped = computed(() => groupConversationActivity(row().items));
  return (
    <Disclosure
      open={open}
      onToggle={() => toggleTurnExpanded(props, turn().id)}
      testID={`work-${turn().id}`}
      contentTestID={`work-${turn().id}-content`}
      rail
      content={
        <List
          viewport="parent"
          class="w-full"
          contentClass="gap-2"
          each={grouped()}
          keyExtractor={(child) => child.id}
          estimatedItemSize={32}
        >
          {(child) => (
            <If
              when={child().type === "activity"}
              else={<ItemMessageRow {...props} item={() => (child() as Extract<ConversationRow, { type: "item" }>).item} />}
            >
              <ActivityRow {...props} row={() => child() as Extract<ConversationRow, { type: "activity" }>} />
            </If>
          )}
        </List>
      }
    >
      <DisclosureTrigger class="group flex-row items-center gap-1.5 self-start py-1">
        {(hovered) => (
          <>
            <Text class={hovered() ? "text-sm leading-5 text-foreground" : "text-sm leading-5 text-muted-foreground"}>
              {turn().status === "stopped"
                ? t("turn.stopped")
                : (turnDurationMs(turn()) ?? 0) > 0
                  ? formatDuration(turnDurationMs(turn())!, t("turn.worked_for"))
                  : t("turn.processed")}
            </Text>
            <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
          </>
        )}
      </DisclosureTrigger>
    </Disclosure>
  );
}

function ItemMessageRow(props: MessageProps & { item: Accessor<ChatItem> }) {
  const item = () => props.item();
  const rowProps = props;
  const isAccentActive = () => {
    const kind = item().kind;
    if (kind === "markdown" || kind === "expert" || kind === "user") return false;
    return Boolean(props.search?.isActiveItem(item().id));
  };
  return (
    <View class={isAccentActive() ? "border-l-2 border-warning pl-2" : undefined}>
      <If when={item().kind === "user"}>
        <UserRow {...rowProps} item={() => item() as UserItem} />
      </If>
      <If when={item().kind === "reasoning"}>
        <ReasoningRow {...rowProps} item={() => item() as MarkdownItem} />
      </If>
      <If when={item().kind === "markdown"}>
        <MarkdownRow {...rowProps} item={() => item() as MarkdownItem} />
      </If>
      <If when={item().kind === "tool"}>
        <ToolRow {...rowProps} item={() => item() as Extract<ChatItem, { kind: "tool" }>} />
      </If>
      <If when={item().kind === "note"}>
        <NoteRow {...rowProps} item={() => item() as NoteItem} />
      </If>
      <If when={item().kind === "notification"}>
        <NotificationRow {...rowProps} item={() => item() as NotificationItem} />
      </If>
      <If when={item().kind === "expert"}>
        <ExpertRow {...rowProps} item={() => item() as ExpertItem} />
      </If>
    </View>
  );
}

export function MessageRow(props: MessageProps & { row: Accessor<ConversationRow>; active: boolean; navEligible: boolean }) {
  const row = () => props.row();
  const rowProps = props;
  return (
    <View class={`w-full ${props.navEligible ? "px-12" : ""}`}>
      <View class="mx-auto w-full max-w-[860px] px-4">
        <If when={row().type === "item"}>
          <ItemMessageRow {...rowProps} item={() => (row() as Extract<ConversationRow, { type: "item" }>).item} />
        </If>
        <If when={row().type === "activity"}>
          <ActivityRow {...rowProps} row={() => row() as Extract<ConversationRow, { type: "activity" }>} />
        </If>
        <If when={row().type === "work"}>
          <WorkRow {...rowProps} row={() => row() as Extract<ConversationRow, { type: "work" }>} />
        </If>
        <If when={row().type === "changes"}>
          <TurnChangesRow {...rowProps} turn={() => (row() as Extract<ConversationRow, { type: "changes" }>).turn} />
        </If>
        <If when={row().type === "actions"}>
          <TurnActionsRow
            {...rowProps}
            turn={() => (row() as Extract<ConversationRow, { type: "actions" }>).turn}
            markdownText={() => (row() as Extract<ConversationRow, { type: "actions" }>).markdown.map((item) => item.text).join("\n\n")}
          />
        </If>
      </View>
    </View>
  );
}

function retryLabel(
  status: NonNullable<ReturnType<UiContext["store"]["retrying"]>[string]>,
  remainingSecs: number,
): string {
  const reason = Object.keys(status.reason)[0] ?? "Network";
  const label = t(reason === "RateLimit" ? "messages.retry.rate_limit" : reason === "Server" ? "messages.retry.server" : reason === "EmptyCompletion" ? "messages.retry.empty_completion" : "messages.retry.network");
  if (remainingSecs <= 0) {
    return `${t("messages.retry.in_progress", { attempt: status.attempt, max: status.max_attempts })} · ${label}`;
  }
  const waitText = t("messages.retry.wait", { secs: remainingSecs });
  return `${t("messages.retry.progress", { attempt: status.attempt, max: status.max_attempts })}${waitText} · ${label}`;
}

function TailRows(props: UiContext & { navEligible: boolean }) {
  const id = () => props.store.current();
  const running = () => (id() ? (props.store.running()[id()!] ?? false) : false)
    || props.store.hasOptimisticSendForCurrent();
  const turn = () => props.store.currentTurns().findLast((candidate) => candidate.status === "running");
  const retry = () => id() ? props.store.retrying()[id()!] : null;
  const hook = () => id() ? props.store.hookRunning()[id()!] : null;
  const expertStream = () => id() ? props.store.expertStreams()[id()!] : null;
  const activeOrbVariant = () => {
    const sid = id();
    const list = sid ? (props.store.items()[sid] ?? []) : [];
    return orbVariantForActiveTurn(list);
  };
  const now = linkedSignal(() => {
    void retry();
    return Date.now();
  });
  const fallbackStarted = new WeakMap<object, number>();
  effect(() => {
    const intervalMs = retry() ? 250 : 1000;
    const timer = setInterval(() => now.set(Date.now()), intervalMs);
    return () => clearInterval(timer);
  });
  const retryRemainingSecs = (status: NonNullable<ReturnType<UiContext["store"]["retrying"]>[string]>): number => {
    if (status.retrying_now || status.delay_ms <= 0) return 0;
    let startedAt = status.started_at_ms;
    if (startedAt === undefined) {
      startedAt = fallbackStarted.get(status);
      if (startedAt === undefined) {
        startedAt = Date.now();
        fallbackStarted.set(status, startedAt);
      }
    }
    const remainingMs = Math.max(0, status.delay_ms - Math.max(0, now() - startedAt));
    return Math.ceil(remainingMs / 1000);
  };
  return (
    <View class={`w-full pb-4 pt-2 ${props.navEligible ? "px-12" : ""}`}>
      <View class="mx-auto w-full max-w-[860px] gap-4 px-4">
        <If when={expertStream()}>
          {(stream) => {
            const bot = () => props.store.botById(stream().bot_id);
            return (
              <View testID="expert-stream-card" class="w-full gap-2 rounded-2xl border border-border/80 bg-card/50 px-4 py-3">
                <View class="flex-row items-center gap-2">
                  <BotAvatar bot={{ bot_id: stream().bot_id, name: stream().bot_name, avatar: bot()?.avatar }} size="xs" />
                  <Text class="text-xs font-semibold text-foreground">{stream().bot_name}</Text>
                  <If when={Boolean(stream().model)}>
                    <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                      {stream().model}
                    </Text>
                  </If>
                  <ActivityOrb
                    variant={stream().text.trim().length > 0 ? "composing" : "solving"}
                    size={14}
                    themeStore={props.themeStore}
                  />
                  <If when={Boolean(stream().tool_status)}>
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-[11px] text-muted-foreground">
                      {stream().tool_status!}
                    </Text>
                  </If>
                  <If when={!stream().tool_status}>
                    <View class="flex-1" />
                  </If>
                  <If when={Boolean(stream().expert_session_id)}>
                    <Button
                      testID="expert-stream-stop"
                      accessibilityLabel={t("composer.stop")}
                      class="h-6 w-6 shrink-0 items-center justify-center rounded-full border border-border hover:border-destructive/50 hover:bg-destructive/10"
                      onPress={() => void props.store.cancelProjectExpert(id())}
                    >
                      <View class="h-2 w-2 rounded-[2px] bg-foreground" />
                    </Button>
                  </If>
                </View>
                <If when={stream().text.trim().length > 0}>
                  <TextView
                    markdown={stream().text}
                    options={{ streaming: true }}
                    selectable
                    classes={{
                      root: props.themeStore.classes("chat.markdown", "text-sm leading-6 text-foreground"),
                    }}
                  />
                </If>
                <If when={stream().text.trim().length === 0}>
                  <Text class="text-xs text-muted-foreground animate-pulse">
                    {t("messages.expert.thinking", { name: stream().bot_name })}
                  </Text>
                </If>
              </View>
            );
          }}
        </If>
        <If when={running() && !retry()}>
          <View class="flex-row items-center gap-2">
            <ActivityOrb variant={activeOrbVariant()} size={18} themeStore={props.themeStore} />
            <Text class="text-sm leading-5 text-muted-foreground animate-pulse">
              {formatDuration(turn() ? now() - turn()!.startedAt : 0, t("messages.working_for"))}
            </Text>
          </View>
        </If>
        <If when={retry()}>
          {(value) => {
            const remaining = () => retryRemainingSecs(value());
            return (
              <View class="flex-row items-center gap-2">
                <ActivityOrb variant="connecting" size={14} themeStore={props.themeStore} />
                <If when={remaining() > 0}>
                  <Button testID="retry-now" class="rounded-full border border-border px-2 py-0.5" onPress={() => props.store.retryNow()}>
                    <Text class="text-xs text-foreground">{t("messages.retry_now")}</Text>
                  </Button>
                </If>
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{retryLabel(value(), remaining())}</Text>
              </View>
            );
          }}
        </If>
        <If when={hook()}>
          {(value) => (
            <View class="flex-row items-center gap-2">
              <ActivityOrb variant="connecting" size={14} themeStore={props.themeStore} />
              <Text class="text-xs text-muted-foreground">{t("messages.hook_running", { event: value().event, label: value().label })}</Text>
            </View>
          )}
        </If>
      </View>
    </View>
  );
}

export function MessageList(props: UiContext & { items: ChatItem[]; navFoot?: number; onScroll?: (event: ScrollEvent) => void; onLatestVisibleChange?: (visible: boolean) => void; activityListRef?: (list: ListRef) => void }) {
  const rows = computed(
    () => buildConversationRows(
      props.items,
      props.store.currentTurns(),
      {
        turnFoldMode: props.themeStore.turnFoldMode(),
        ...(props.uiExtensions
          ? {
            isProminentTool: (tool) => {
              const target = effectiveToolName(tool);
              return target !== "CallTool" && Boolean(props.uiExtensions?.findToolRenderer(target));
            },
          }
          : {}),
      },
    ),
    { equals: conversationRowsEqual },
  );
  const itemTextById = computed<Record<string, string>>(
    () => {
      const next: Record<string, string> = {};
      for (const item of props.items) {
        if (item.kind === "markdown" || item.kind === "reasoning") {
          next[item.id] = item.text;
        }
      }
      return next;
    },
    {
      equals: (a, b) => {
        const keysA = Object.keys(a);
        const keysB = Object.keys(b);
        if (keysA.length !== keysB.length) return false;
        for (const key of keysA) {
          if (a[key] !== b[key]) return false;
        }
        return true;
      },
    },
  );
  const textFor = (item: MarkdownItem): string => itemTextById()[item.id] ?? item.text;
  const userRows = () => rows().flatMap((row, index) => row.type === "item" && row.item.kind === "user"
    ? [{ row, index, user: row.item }]
    : []);
  const latestVisible = signal(false);
  const setLatestVisible = (visible: boolean) => {
    if (latestVisible() === visible) return;
    latestVisible.update(() => visible);
    props.onLatestVisibleChange?.(visible);
  };
  let distanceFromEnd = 0;
  let lastContentHeight = 0;
  let lastViewportHeight = 0;
  let visibleRowIndices: number[] = [];
  const activeTurn = linkedSignal<number>(() =>
    resolveActiveUserRow(
      userRows().map((entry) => entry.index),
      visibleRowIndices,
      !latestVisible(),
    ) ?? 0,
  );
  const hoveredTurn = signal<string | null>(null);
  const navFocus = signal<number | null>(null);
  const searchOpen = props.store.threadSearchOpen;
  const query = signal("");
  const caseSensitive = signal(false);
  const activeMatch = linkedSignal(() => {
    void searchOpen();
    void query();
    void caseSensitive();
    return 0;
  });
  const viewportWidth = signal(0);
  const lightbox = signal<{ src: string; label: string } | null>(null);
  let list: ListRef | undefined;
  let searchInputRef: InputRef | undefined;
  const textViews = new Map<string, TextViewRef>();
  const plainTextCache = new Map<string, { source: string; plain: string }>();
  const markdownPlainText = (itemId: string, source: string): string => {
    const cached = plainTextCache.get(itemId);
    if (cached && cached.source === source) return cached.plain;
    let plain = source;
    try {
      plain = TextView.plainText(TextView.parse(source));
    } catch {
      plain = source;
    }
    plainTextCache.set(itemId, { source, plain });
    return plain;
  };
  let followedSession: string | null = null;
  effect(() => {
    const session = props.store.current();
    if (session === followedSession) return;
    followedSession = session;
    queueMicrotask(() => setLatestVisible(false));
    const timer = setTimeout(() => list?.scrollToEnd({ animated: false }), 40);
    return () => clearTimeout(timer);
  });
  let lastOptimisticId: string | null = null;
  effect(() => {
    const opt = props.store.optimisticUser();
    if (!opt || opt.tempId === lastOptimisticId) return;
    lastOptimisticId = opt.tempId;
    if (opt.sessionId !== null && opt.sessionId === props.store.current()) {
      queueMicrotask(() => setLatestVisible(false));
      const timer = setTimeout(() => list?.scrollToEnd({ animated: true }), 16);
      return () => clearTimeout(timer);
    }
  });
  const updateActiveTurn = () => {
    const next = resolveActiveUserRow(
      userRows().map((entry) => entry.index),
      visibleRowIndices,
      !latestVisible(),
    );
    if (next !== null) activeTurn.set(next);
  };
  const searchIndex = computed(() => {
    const empty = {
      hits: [] as SearchHit[],
      rangesByItem: new Map<string, TextViewRange[]>(),
    };
    if (!searchOpen()) return empty;
    const needle = query().trim();
    if (!needle) return empty;
    const cs = caseSensitive();
    const hits: SearchHit[] = [];
    const rangesByItem = new Map<string, TextViewRange[]>();

    const collectItem = (
      item: ChatItem,
      rowId: string,
      rowIndex: number,
      expandTurnId?: string,
      expandIds?: string[],
    ) => {
      if (item.kind === "markdown" || item.kind === "expert") {
        const source = item.kind === "markdown" ? textFor(item) : item.text;
        const plain = markdownPlainText(item.id, source);
        const ranges = findAllRanges(plain, needle, cs);
        if (ranges.length === 0) return;
        rangesByItem.set(item.id, ranges);
        ranges.forEach((range, idx) => {
          hits.push({ rowId, rowIndex, itemId: item.id, matchIndexInItem: idx, range, expandTurnId, expandIds });
        });
        return;
      }
      if (item.kind === "user") {
        const taskMsg = parseTaskMessageEnvelope(item.text);
        const display = taskMsg?.content ?? item.text;
        const ranges = findAllRanges(display, needle, cs);
        if (ranges.length === 0) return;
        rangesByItem.set(item.id, ranges);
        const userExpand = userMessageIsLong(display)
          ? [...(expandIds ?? []), `user-${item.id}`]
          : expandIds;
        ranges.forEach((range, idx) => {
          hits.push({ rowId, rowIndex, itemId: item.id, matchIndexInItem: idx, range, expandTurnId, expandIds: userExpand });
        });
        return;
      }
      if (item.kind === "reasoning") {
        const text = textFor(item);
        const ranges = findAllRanges(text, needle, cs);
        if (ranges.length === 0) return;
        hits.push({
          rowId,
          rowIndex,
          itemId: item.id,
          matchIndexInItem: 0,
          expandTurnId,
          expandIds: [...(expandIds ?? []), item.id],
        });
        return;
      }
      if (item.kind === "tool") {
        const hay = `${item.tool} ${item.summary} ${item.output}`;
        if (findAllRanges(hay, needle, cs).length === 0) return;
        hits.push({
          rowId,
          rowIndex,
          itemId: item.id,
          matchIndexInItem: 0,
          expandTurnId,
          expandIds: [...(expandIds ?? []), item.id],
        });
        return;
      }
      if (item.kind === "note") {
        if (findAllRanges(item.text, needle, cs).length === 0) return;
        hits.push({ rowId, rowIndex, itemId: item.id, matchIndexInItem: 0, expandTurnId, expandIds });
        return;
      }
      if (item.kind === "notification") {
        const matched = item.notifications.some((n) =>
          findAllRanges(`${n.title} ${n.body}`, needle, cs).length > 0,
        );
        if (!matched) return;
        hits.push({ rowId, rowIndex, itemId: item.id, matchIndexInItem: 0, expandTurnId, expandIds });
      }
    };

    const currentRows = rows();
    for (let rowIndex = 0; rowIndex < currentRows.length; rowIndex += 1) {
      const row = currentRows[rowIndex]!;
      if (row.type === "item") {
        collectItem(row.item, row.id, rowIndex);
      } else if (row.type === "activity") {
        for (const item of row.items) {
          collectItem(item, row.id, rowIndex, undefined, [row.id]);
        }
      } else if (row.type === "work") {
        const nested = groupConversationActivity(row.items);
        for (const inner of nested) {
          if (inner.type === "item") {
            collectItem(inner.item, row.id, rowIndex, row.turn.id);
          } else {
            for (const item of inner.items) {
              collectItem(item, row.id, rowIndex, row.turn.id, [inner.id]);
            }
          }
        }
      }
    }

    return { hits, rangesByItem };
  });

  const matches = () => searchIndex().hits;
  const activeHit = () => {
    const found = matches();
    if (!found.length) return null;
    const idx = Math.max(0, Math.min(activeMatch(), found.length - 1));
    return found[idx] ?? null;
  };

  let revealTimer: ReturnType<typeof setTimeout> | undefined;
  const revealHit = (hitIndex: number) => {
    const found = matches();
    if (!found.length) return;
    const clamped = ((hitIndex % found.length) + found.length) % found.length;
    const hit = found[clamped]!;
    let expandedFold = false;
    if (hit.expandTurnId && !props.store.isTurnExpanded(hit.expandTurnId)) {
      props.store.expandedTurns.update((all) => ({ ...all, [hit.expandTurnId!]: true }));
      expandedFold = true;
    }
    if (hit.expandIds && hit.expandIds.length > 0) {
      for (const id of hit.expandIds) {
        if (!props.store.isExpanded(id)) {
          props.store.expandedItems.update((all) => ({ ...all, [id]: true }));
          expandedFold = true;
        }
      }
    }
    list?.scrollToIndex({ index: hit.rowIndex, viewPosition: 0.45, animated: true });
    if (hit.range) {
      if (revealTimer) clearTimeout(revealTimer);
      const targetItemId = hit.itemId;
      const targetRange = hit.range;
      revealTimer = setTimeout(() => {
        revealTimer = undefined;
        textViews.get(targetItemId)?.revealRange(targetRange);
      }, expandedFold ? 120 : 24);
    }
  };

  const goMatch = (direction: -1 | 1) => {
    const found = matches();
    if (!found.length) return;
    const next = (activeMatch() + direction + found.length) % found.length;
    activeMatch.set(next);
    revealHit(next);
  };

  const closeSearch = () => {
    if (revealTimer) {
      clearTimeout(revealTimer);
      revealTimer = undefined;
    }
    searchOpen.set(false);
  };

  const openOrFocusSearch = () => {
    if (searchOpen()) {
      searchInputRef?.focus();
      const len = query().length;
      if (len > 0) searchInputRef?.setSelection(0, len);
      return;
    }
    searchOpen.set(true);
  };

  // Auto-jump to the first match as the user types or toggles case sensitivity.
  let lastAutoSearchKey = "";
  effect(() => {
    const open = searchOpen();
    const needle = query().trim();
    const cs = caseSensitive();
    const key = open ? `${cs ? "1" : "0"}:${needle}` : "";
    if (key === lastAutoSearchKey) return;
    lastAutoSearchKey = key;
    if (!open || !needle) return;
    if (matches().length > 0) {
      queueMicrotask(() => {
        if (matches().length > 0) revealHit(0);
      });
    }
  });

  const activeSelection = signal<{ text: string; pageBounds: Bounds | null } | null>(null);
  const shortcutPrefix = platform.os === "macos" ? "⌘" : "Ctrl+";

  const triggerQuoteSelection = () => {
    const sel = activeSelection();
    if (!sel?.text.trim()) return;
    props.store.quoteIntoComposer(sel.text);
    activeSelection.set(null);
  };

  const triggerSideQuestionSelection = () => {
    const sel = activeSelection();
    const text = sel?.text.trim() || null;
    props.store.openSideQuestion(text);
    activeSelection.set(null);
  };

  const searchContext: ThreadSearchContext = {
    query: () => (searchOpen() ? query().trim() : ""),
    caseSensitive,
    matchesForItem: (itemId) => searchIndex().rangesByItem.get(itemId) ?? [],
    currentMatchForItem: (itemId) => {
      const hit = activeHit();
      return hit && hit.itemId === itemId ? hit.matchIndexInItem : null;
    },
    isActiveItem: (itemId) => activeHit()?.itemId === itemId,
    registerTextView: (itemId, ref) => {
      if (ref) textViews.set(itemId, ref);
      else textViews.delete(itemId);
    },
    onTextSelection: (text, pageBounds) => {
      const trimmed = text.trim();
      if (!trimmed) {
        activeSelection.set(null);
        return;
      }
      activeSelection.set({ text: trimmed, pageBounds });
    },
  };

  effect(() => {
    if (appShortcuts.recording()) return;
    const binding = appShortcuts.bindingFor("thread_search");
    return keymap.bind({
      [binding]: openOrFocusSearch,
      "mod+l": () => {
        if (activeSelection()?.text.trim()) triggerQuoteSelection();
      },
      "mod+e": () => {
        if (props.store.current()) triggerSideQuestionSelection();
      },
    }, { when: "always", overFocused: true });
  });
  effect(() => {
    if (!searchOpen() && !lightbox()) return;
    return keymap.bind({
      ...(searchOpen() ? { "shift+enter": () => goMatch(-1) } : {}),
      escape: () => {
        if (lightbox()) lightbox.set(null);
        else if (searchOpen()) closeSearch();
      },
    }, { when: "always", overFocused: true });
  });
  const activeSearchRow = () => activeHit()?.rowId;
  const hovered = () => userRows().find((entry) => entry.user.id === hoveredTurn());
  const navBarTops = new Map<string, number>();
  const previewText = (userId: string) => {
    const start = props.items.findIndex((item) => item.id === userId);
    if (start < 0) return "";
    const nextUser = props.items.findIndex((item, index) => index > start && item.kind === "user");
    return props.items.slice(start + 1, nextUser < 0 ? undefined : nextUser)
      .flatMap((item) => item.kind === "markdown" ? [item.text] : [])
      .join("\n")
      .slice(0, 300);
  };
  let hoverOpenTimer: ReturnType<typeof setTimeout> | undefined;
  let hoverCloseTimer: ReturnType<typeof setTimeout> | undefined;
  const hoverIn = (id: string) => {
    if (hoverCloseTimer) clearTimeout(hoverCloseTimer);
    if (hoverOpenTimer) clearTimeout(hoverOpenTimer);
    hoverOpenTimer = setTimeout(() => hoveredTurn.set(id), 120);
  };
  const hoverOut = () => {
    if (hoverOpenTimer) clearTimeout(hoverOpenTimer);
    hoverCloseTimer = setTimeout(() => hoveredTurn.set(null), 80);
  };
  effect(() => () => {
    if (hoverOpenTimer) clearTimeout(hoverOpenTimer);
    if (hoverCloseTimer) clearTimeout(hoverCloseTimer);
    if (revealTimer) clearTimeout(revealTimer);
  });
  return (
    <View
      class="relative min-h-0 min-w-0 flex-1"
      onLayout={({ bounds }) => viewportWidth.set(bounds.size.width)}
    >
      <List
        ref={(node) => { list = node; }}
        testID="message-list"
        each={rows()}
        keyExtractor={(row) => props.store.stableRowKey(row.id)}
        estimatedItemSize={28}
        class="min-h-0 min-w-0 flex-1"
        contentClass="gap-4"
        alignment="bottom"
        maintainVisibleContentPosition={{ autoscrollToBottomThreshold: FOLLOW_THRESHOLD }}
        scrollbar
        header={<View class="h-4" />}
        footer={<TailRows {...props} navEligible={userRows().length >= 2} />}
        onScroll={(event) => {
          props.onScroll?.(event);
          lastContentHeight = event.contentSize.height;
          lastViewportHeight = event.size.height;
          distanceFromEnd = event.contentSize.height - event.offset.y - event.size.height;
          const last = rows().length - 1;
          const scrollable = lastContentHeight > lastViewportHeight + 4;
          setLatestVisible(last >= 0 && scrollable && distanceFromEnd > FOLLOW_THRESHOLD);
        }}
        viewabilityConfig={{ itemVisibleThreshold: 1 }}
        onViewableItemsChange={({ viewableItems }) => {
          visibleRowIndices = viewableItems.filter((item) => item.isViewable).map((item) => item.index);
          const last = rows().length - 1;
          const latestItemVisible = last >= 0 && viewableItems.some((item) => item.index === last && item.isViewable);
          const nearBottom = lastContentHeight <= lastViewportHeight + 4 || distanceFromEnd <= FOLLOW_THRESHOLD;
          setLatestVisible(last >= 0 && !latestItemVisible && !nearBottom);
          updateActiveTurn();
        }}
      >
        {(row) => (
          <MessageRow
            {...props}
            row={row}
            textFor={textFor}
            viewportWidth={viewportWidth}
            search={searchContext}
            active={row().id === activeSearchRow()}
            navEligible={userRows().length >= 2}
            onImage={(src, label) => lightbox.set({ src, label })}
          />
        )}
      </List>
      <If when={latestVisible()}>
        <View class="absolute inset-x-0 bottom-3 items-center" style={{ pointerEvents: "box-none" }}>
          <Button
            testID="latest-messages"
            class="h-[38px] flex-row items-center gap-2 rounded-full border border-border bg-popover/85 px-4 shadow-lg hover:bg-accent"
            style={FLOATING_INTERACTIVE_GLASS_STYLE}
            onPress={() => {
              if (distanceFromEnd > lastViewportHeight) {
                list?.scrollToOffset({
                  offset: Math.max(0, lastContentHeight - lastViewportHeight * 1.5),
                  animated: false,
                });
              }
              setTimeout(() => list?.scrollToEnd({ animated: true }), 40);
            }}
          >
            <Icon name="arrow-down" size={15} color={token("muted-foreground")} />
            <Text class="text-sm font-medium text-foreground">{t("messages.latest")}</Text>
          </Button>
        </View>
      </If>
      <If when={userRows().length >= 2 && viewportWidth() >= 720}>
        <View
          class="absolute left-2 top-0 z-20 justify-center"
          style={{ bottom: -(props.navFoot ?? 0) }}
        >
          <Each of={userRows()} key={(entry) => entry.user.id}>
            {(entry, index) => {
              const distance = () => {
                const focus = navFocus();
                return focus === null ? null : Math.abs(focus - index());
              };
              const scale = () => {
                const value = distance();
                return value === 0 ? 2.6 : value === 1 ? 1.7 : value === 2 ? 1.25 : 1;
              };
              const highlighted = () => distance() === 0 || (navFocus() === null && activeTurn() === index());
              const opacity = () => {
                const value = distance();
                if (value === 0) return 1;
                if (value === 1) return 0.86;
                if (value === 2) return 0.72;
                return navFocus() === null && activeTurn() === index() ? 0.9 : 0.58;
              };
              const barScale = createAnimatedValue(scale());
              const barOpacity = createAnimatedValue(opacity());
              let targetScale = scale();
              let targetOpacity = opacity();
              let wasReduceMotion = reduceMotion();
              let wasFocused = navFocus() !== null;
              effect(() => {
                const nextScale = scale();
                const nextOpacity = opacity();
                const reduced = reduceMotion();
                if (reduced === wasReduceMotion && nextScale === targetScale && nextOpacity === targetOpacity) return;
                const focused = navFocus() !== null;
                const animate = focused || wasFocused;
                wasReduceMotion = reduced;
                wasFocused = focused;
                targetScale = nextScale;
                targetOpacity = nextOpacity;
                if (reduced || !animate) {
                  barScale.set(nextScale);
                  barOpacity.set(nextOpacity);
                  return;
                }
                void barScale.spring(nextScale, { stiffness: 260, damping: 30, mass: 1 });
                void barOpacity.spring(nextOpacity, { stiffness: 260, damping: 30, mass: 1 });
              });
              effect(() => () => {
                void barScale.stop();
                void barOpacity.stop();
              });
              return (
                <View
                  class="relative"
                  onLayout={({ bounds }) => navBarTops.set(entry().user.id, bounds.origin.y)}
                  onMouseEnter={() => {
                    navFocus.set(index());
                    hoverIn(entry().user.id);
                  }}
                  onMouseLeave={() => {
                    if (navFocus() === index()) navFocus.set(null);
                    hoverOut();
                  }}
                >
                  <Button
                    testID={`turn-nav-${entry().user.id}`}
                    accessibilityLabel={t("messages.jump_turn", { index: index() + 1 })}
                    class="h-2.5 w-8 flex-row items-center"
                    onPress={() => list?.scrollToIndex({ index: entry().index, viewPosition: 0, animated: true })}
                  >
                    <View
                      class={highlighted() ? "h-0.5 rounded-full bg-foreground" : "h-0.5 rounded-full bg-muted-foreground/60"}
                      style={{ width: 12, opacity: barOpacity, scale: [barScale, 1], transformOrigin: "left" }}
                    />
                  </Button>
                </View>
              );
            }}
          </Each>
        </View>
      </If>
      <If when={hovered()}>
        {(value) => (
          <View
            testID="turn-nav-card"
            class="absolute left-12 z-30 w-80 gap-2 rounded-xl border border-border bg-popover p-3 shadow-xl pointer-events-none"
            style={{ top: navBarTops.get(value().user.id) ?? 0 }}
          >
            <Text style={{ numberOfLines: 2 }} class="text-sm text-foreground">{value().user.text}</Text>
            <Text style={{ numberOfLines: 3 }} class="text-sm text-muted-foreground">
              {previewText(value().user.id) || t("messages.no_text_reply")}
            </Text>
          </View>
        )}
      </If>
      <If when={searchOpen()}>
        <View
          testID="thread-search-bar"
          style={FLOATING_GLASS_STYLE}
          class="absolute right-3 top-2 z-40 flex-row items-center gap-1 rounded-xl border border-border/80 bg-popover/95 px-2 py-1 shadow-xl"
        >
          <Icon name="search" size={13} color={token("muted-foreground")} class="ml-0.5 shrink-0" />
          <Input
            ref={(node) => { searchInputRef = node; }}
            testID="thread-search-input"
            autoFocus
            value={query()}
            onChange={({ value }) => {
              query.set(value);
              activeMatch.set(0);
            }}
            onSubmit={() => goMatch(1)}
            placeholder={t("messages.search_placeholder")}
            class="h-7 w-56 px-1.5 text-sm text-foreground placeholder:text-muted-foreground"
          />
          <Text
            testID="thread-search-count"
            style={{ fontVariant: ["tabular-nums"] }}
            class={`min-w-8 text-right text-xs ${
              query().trim() && matches().length === 0
                ? "text-destructive"
                : "text-muted-foreground"
            }`}
          >
            {`${matches().length ? Math.min(activeMatch() + 1, matches().length) : 0}/${matches().length}`}
          </Text>
          <Button
            testID="thread-search-case"
            selected={caseSensitive()}
            accessibilityLabel={t("messages.match_case")}
            class="h-6 min-w-6 items-center justify-center rounded-md px-1 hover:bg-accent selected:bg-primary/15"
            onPress={() => {
              caseSensitive.update((v) => !v);
              activeMatch.set(0);
            }}
          >
            <Text class={`font-mono text-[11px] font-semibold ${caseSensitive() ? "text-primary" : "text-muted-foreground"}`}>
              Aa
            </Text>
          </Button>
          <View class="mx-0.5 h-4 w-px bg-border/80" />
          <Button
            testID="thread-search-prev"
            disabled={matches().length === 0}
            accessibilityLabel={t("messages.prev_result")}
            class="h-6 w-6 items-center justify-center rounded-md hover:bg-accent disabled:opacity-35"
            onPress={() => goMatch(-1)}
          >
            <Icon name="chevron-up" size={13} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="thread-search-next"
            disabled={matches().length === 0}
            accessibilityLabel={t("messages.next_result")}
            class="h-6 w-6 items-center justify-center rounded-md hover:bg-accent disabled:opacity-35"
            onPress={() => goMatch(1)}
          >
            <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="thread-search-close"
            accessibilityLabel={t("messages.close_search")}
            class="h-6 w-6 items-center justify-center rounded-md hover:bg-accent"
            onPress={closeSearch}
          >
            <Icon name="x" size={13} color={token("muted-foreground")} />
          </Button>
        </View>
      </If>
      <If when={Boolean(activeSelection()?.text && activeSelection()?.pageBounds)}>
        <Overlay
          anchor={activeSelection()!.pageBounds!}
          placement="bottom"
          align="center"
          offset={8}
          margin={10}
          onPressOutside={() => activeSelection.set(null)}
          onCancel={() => activeSelection.set(null)}
        >
          <View
            testID="selection-action-toolbar"
            style={FLOATING_INTERACTIVE_GLASS_STYLE}
            class="flex-row items-center overflow-hidden rounded-full border border-border/90 bg-popover/96 p-0.5 shadow-xl"
          >
            <Button
              testID="selection-action-quote"
              class="h-7 flex-row items-center gap-1.5 rounded-full px-3 hover:bg-accent"
              onPress={triggerQuoteSelection}
            >
              <Text class="text-xs font-medium text-foreground">
                {t("side_question.quote")}
              </Text>
              <Text class="font-mono text-[11px] text-muted-foreground">
                {`${shortcutPrefix}L`}
              </Text>
            </Button>
            <View class="h-3.5 w-px bg-border/80" />
            <Button
              testID="selection-action-side-question"
              class="h-7 flex-row items-center gap-1.5 rounded-full px-3 hover:bg-accent"
              onPress={triggerSideQuestionSelection}
            >
              <Text class="text-xs font-medium text-foreground">
                {t("side_question.side_question")}
              </Text>
              <Text class="font-mono text-[11px] text-muted-foreground">
                {`${shortcutPrefix}E`}
              </Text>
            </Button>
          </View>
        </Overlay>
      </If>
      <ImageViewer
        images={lightbox() ? [lightbox()!] : []}
        index={lightbox() ? 0 : null}
        onIndexChange={() => {}}
        onClose={() => lightbox.set(null)}
      />
    </View>
  );
}
