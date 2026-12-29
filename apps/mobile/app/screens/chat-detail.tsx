import {
  Clipboard,
  Image,
  List,
  type ListRef,
  Picker,
  Scroll,
  Text,
  View,
  computed,
  effect,
  keyboardFrame,
  safeArea,
  signal,
  token,
} from "nsh";
import { Button, DiffView, Input, Sheet, Switch } from "nsh/base";
import {
  buildConversationRows,
  conversationRowsEqual,
  effectiveToolName,
  fileComposerImage,
  formatApprovalDangerWarning,
  formatCompactDuration,
  formatTokens,
  modeForPermissions,
  permissionsForMode,
  t,
  toolIcon,
  toolLabel,
  type ConversationRow,
  type ExecMode,
  type MarkdownItem,
  type QueueItem,
  type ToolItem,
} from "../../../../packages/client-core";
import { MobileAttachSheet, MobileAuxStrip, MobileQueuePanel } from "../components/chat-overlays";
import { MobileConversationRow, MobileConversationTail } from "../components/conversation-rows";
import { ActiveBorderBeam } from "../components/activity-orb";
import { Icon } from "../components/icon";
import { MobileImageViewer, type MobileImageViewerItem } from "../components/image-viewer";
import { SessionImageTile } from "../components/session-image";
import { MarkdownView } from "../components/markdown";
import { ProviderIcon } from "../components/provider-icon";
import { MobileQuestionCard } from "../components/question-card";
import type { MobileAppController } from "../connection";

const FOLLOW_THRESHOLD = 24;
const SCROLL_FAB_THRESHOLD = 140;

function formatSpeed(value: number | null): string {
  return value === null ? "—" : `${value.toFixed(0)} tok/s`;
}

export function ChatDetailScreen(props: {
  controller: MobileAppController;
  sessionId: string;
  controlsOpen?: ReturnType<typeof signal<boolean>>;
  onOpenSession?: (sessionId: string) => void;
  onBack?: () => void;
}) {
  const { controller, sessionId } = props;
  const { store } = controller;

  const draft = signal("");
  effect(() => {
    if (!controller.pendingSharedText()) return;
    queueMicrotask(() => {
      const incoming = controller.consumeSharedText();
      if (!incoming) return;
      draft.update((prev) => (prev.trim() ? `${prev.trimEnd()}\n\n${incoming}` : incoming));
    });
  });
  const controlsOpen = props.controlsOpen ?? signal(false);
  const controlsView = signal<"main" | "models">("main");
  const modelQuery = signal("");
  const selectedProviderFilter = signal<string | null>(null);
  const statsOpen = signal(false);
  const attachOpen = signal(false);
  const selectedTool = signal<ToolItem | null>(null);
  const viewerImages = signal<MobileImageViewerItem[]>([]);
  const viewerIndex = signal<number | null>(null);
  const summarySheetText = signal<string | null>(null);

  const openImageViewer = (src: string, label?: string) => {
    const gallery: MobileImageViewerItem[] = [];
    const seen = new Set<string>();
    for (const item of items()) {
      const nums = item.kind === "user" || item.kind === "tool" ? (item.imageNums ?? []) : [];
      for (const num of nums) {
        const itemSrc = store.sessionImageSource(sessionId, num);
        if (!itemSrc || seen.has(itemSrc)) continue;
        seen.add(itemSrc);
        gallery.push({
          src: itemSrc,
          label: item.kind === "tool" ? toolLabel(item.tool, false) : t("messages.image_label", { index: gallery.length + 1 }),
        });
      }
    }
    const existingIdx = gallery.findIndex((entry) => entry.src === src);
    if (existingIdx >= 0) {
      if (label && !gallery[existingIdx].label) gallery[existingIdx].label = label;
      viewerImages.set(gallery);
      viewerIndex.set(existingIdx);
      return;
    }
    viewerImages.set([{ src, label }]);
    viewerIndex.set(0);
  };
  const copiedToolOutput = signal(false);
  const showScrollToBottom = signal(false);

  let listRef: ListRef | undefined;
  let lastContentHeight = 0;
  let lastViewportHeight = 0;
  let distanceFromEnd = 0;

  const items = () => store.items()[sessionId] ?? [];
  const turns = () => store.turns()[sessionId] ?? [];
  const rows = computed(
    () => buildConversationRows(items(), turns(), {
      turnFoldMode: props.controller.turnFoldMode(),
      isProminentTool: (tool) => {
        const target = effectiveToolName(tool);
        return target !== "CallTool" && Boolean(props.controller.uiExtensions.findToolRenderer(target));
      },
    }),
    { equals: conversationRowsEqual },
  );

  // Per-item computed text map keeps streaming markdown/reasoning updates surgical without writing signals in effects.
  const itemTextMap = computed(() => {
    const map = new Map<string, string>();
    for (const item of items()) {
      if (item.kind === "markdown" || item.kind === "reasoning") {
        map.set(item.id, item.text);
      }
    }
    return map;
  });
  const textFor = (item: MarkdownItem): string => itemTextMap().get(item.id) ?? item.text;

  const isRunning = () => Boolean(store.running()[sessionId]);
  const approvals = () => store.approvals()[sessionId] ?? [];
  const pendingQuestion = () => store.questions()[sessionId] ?? null;
  const usage = () => store.contextUsage()[sessionId];
  const totals = () => store.sessionTotals();
  const currentMode = () => modeForPermissions(store.configuration().permissions);
  const reasoningLevel = () => store.configuration().reasoningLevel;
  const reasoningOptions = () => store.reasoningOptions();
  const reasoningLabel = () =>
    reasoningOptions().find((opt) => opt.id === reasoningLevel())?.label ?? "";

  const recentSpeed = () => {
    const u = usage();
    if (!u || !u.recentDecodeMs || !u.recentOutput) return null;
    return u.recentOutput / (u.recentDecodeMs / 1000);
  };
  const avgSpeed = () => {
    const current = totals();
    const liveDecodeMs = usage()?.decodeMs ?? 0;
    const decodeMs = Math.max(current.decodeMs, liveDecodeMs);
    const output = current.decodeMs >= liveDecodeMs ? current.output : Math.max(current.output, usage()?.output ?? 0);
    return decodeMs > 0 && output > 0 ? output / (decodeMs / 1000) : null;
  };
  const recentTtftMs = () => {
    const ms = usage()?.recentTtftMs ?? 0;
    return ms > 0 ? ms : null;
  };
  const contextPercent = () => {
    const u = usage();
    if (!u || !u.total) return 0;
    return Math.round(Math.max(0, Math.min(1, u.used / u.total)) * 100);
  };

  const canSend = () =>
    draft().trim().length > 0
    || store.draftImages().length > 0
    || store.draftSkills().length > 0
    || store.draftFiles().length > 0;

  const handleSend = () => {
    const text = draft().trim();
    const images = store.draftImages();
    const skills = store.draftSkills();
    const files = store.draftFiles();
    if (!text && images.length === 0 && skills.length === 0 && files.length === 0) return;
    controller.hapticImpact("light");
    if (store.current() !== sessionId) {
      store.openSession(sessionId);
    }
    const prefix = [
      ...skills.filter((name) => !text.includes(`/${name}`)).map((name) => `/${name}`),
      ...files.filter((path) => !text.includes(`@${path}`)).map((path) => `@${path}`),
    ].join(" ");
    const fullText = prefix ? (text ? `${prefix} ${text}` : prefix) : text;
    store.draft.set(fullText);
    store.send(isRunning() ? "queue" : "steer");
    draft.set("");
  };

  const handleEditQueued = (item: QueueItem) => {
    store.editQueued(item);
    draft.set(store.draft());
  };

  const handleAddSkill = (name: string) => {
    const current = store.draftSkills();
    if (!current.includes(name)) {
      store.draftSkills.set([...current, name]);
    }
  };

  const handleAddFile = (path: string) => {
    const current = store.draftFiles();
    if (!current.includes(path)) {
      store.draftFiles.set([...current, path]);
    }
  };

  const handlePickPhoto = async () => {
    try {
      const picked = await Picker.pickImages({ multiple: true, maxDimension: 2000, limit: 4 });
      const loaded = [];
      for (const item of picked) {
        if (!item.file) continue;
        loaded.push(await fileComposerImage(item.file));
      }
      if (loaded.length > 0) {
        store.addDraftImages(loaded);
        controller.hapticSelect();
      }
    } catch {
      // Ignore user cancel or picker unavailability in tests.
    }
  };

  const scrollToLatest = () => {
    controller.hapticSelect();
    if (distanceFromEnd > lastViewportHeight && lastContentHeight > lastViewportHeight) {
      listRef?.scrollToOffset({
        offset: Math.max(0, lastContentHeight - lastViewportHeight * 1.5),
        animated: false,
      });
    }
    setTimeout(() => listRef?.scrollToEnd({ animated: true }), 40);
  };

  const kbHeight = () => keyboardFrame().height;
  const bottomInset = () => (kbHeight() > 0 ? kbHeight() : Math.max(8, safeArea().bottom));

  const modes: { id: ExecMode; label: string }[] = [
    { id: "read-only", label: t("mobile.chat.mode_read_only") },
    { id: "auto", label: t("mobile.chat.mode_auto") },
    { id: "guardian", label: t("mobile.chat.mode_approve") },
    { id: "full", label: t("mobile.chat.mode_full") },
  ];

  const selectedModelInfo = () => store.selectedModel();

  const providerGroups = () => {
    const q = modelQuery().trim().toLowerCase();
    const filterId = selectedProviderFilter();
    const options = store.modelOptions();
    const providers = (store.config()?.providers ?? []).filter((p) => p.enabled);
    return providers
      .map((provider) => ({
        provider,
        models: options.filter(({ provider: p, model }) => {
          if (p.id !== provider.id) return false;
          if (!q) return true;
          const displayName = typeof model.display_name === "string" ? model.display_name : "";
          return `${p.name} ${model.name ?? ""} ${displayName} ${model.id}`.toLowerCase().includes(q);
        }),
      }))
      .filter((group) => group.models.length > 0 && (!filterId || group.provider.id === filterId));
  };

  const allProviderTabs = () => {
    const options = store.modelOptions();
    return (store.config()?.providers ?? []).filter(
      (provider) => provider.enabled && options.some((opt) => opt.provider.id === provider.id),
    );
  };

  const closeControls = () => {
    controlsOpen.set(false);
    controlsView.set("main");
    modelQuery.set("");
    selectedProviderFilter.set(null);
  };

  const hasDraftAttachments = () =>
    Boolean(store.draftExpertBotId())
    || store.draftImages().length > 0
    || store.draftSkills().length > 0
    || store.draftFiles().length > 0;
  const dispatchState = () => {
    const state = store.dispatchStates()[sessionId];
    return state?.provenance ? state : null;
  };
  const isExpertRunning = () => Boolean(store.expertStreams()[sessionId]?.running);

  return (
    <View testID="mobile-chat-detail" class="flex-1 bg-background" style={{ paddingBottom: bottomInset() }}>
      <If when={dispatchState() !== null}>
        <View
          testID="mobile-dispatch-banner"
          class={`mx-3 mt-2 flex-row items-center gap-2 rounded-xl border px-3 py-2 ${
            dispatchState()!.human_taken_over
              ? "border-border bg-muted/50"
              : "border-primary/30 bg-primary/10"
          }`}
        >
          <Icon
            name="waypoints"
            size={13}
            color={token(dispatchState()!.human_taken_over ? "muted-foreground" : "primary")}
          />
          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
            {t(
              dispatchState()!.human_taken_over
                ? "needs_you.supervision.taken_over"
                : "needs_you.supervision.active",
              {
                bot:
                  dispatchState()!.provenance!.origin_bot_name
                  ?? dispatchState()!.provenance!.origin_bot_id
                  ?? t("notifications.default_session_name"),
              },
            )}
          </Text>
          <If when={!dispatchState()!.human_taken_over}>
            <Button
              testID="mobile-dispatch-take-over"
              class="shrink-0 rounded-lg bg-primary px-2.5 py-1"
              onPress={() => {
                controller.hapticSelect();
                void store.takeOverDispatch(sessionId);
              }}
            >
              <Text class="text-[11px] font-medium text-primary-foreground">
                {t("needs_you.supervision.take_over")}
              </Text>
            </Button>
          </If>
        </View>
      </If>
      {/* Grouped Conversation Timeline with Smart Follow-Bottom */}
      <View class="relative min-h-0 flex-1">
        <List<ConversationRow>
          ref={(node) => { listRef = node; }}
          testID="mobile-message-list"
          class="flex-1"
          contentClass="pt-2 pb-3"
          each={rows()}
          keyExtractor={(row) => row.id}
          estimatedItemSize={48}
          initialScrollAtEnd
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: FOLLOW_THRESHOLD }}
          onScroll={(event) => {
            lastContentHeight = event.contentSize.height;
            lastViewportHeight = event.size.height;
            distanceFromEnd = event.contentSize.height - event.offset.y - event.size.height;
            showScrollToBottom.set(distanceFromEnd > SCROLL_FAB_THRESHOLD);
          }}
          footer={<MobileConversationTail controller={controller} sessionId={sessionId} />}
          empty={
            <View class="items-center justify-center gap-2.5 px-8 py-20">
              <Icon name="pig" size={36} />
              <Text class="text-center text-sm text-muted-foreground">{t("mobile.chat.empty_chat")}</Text>
            </View>
          }
        >
          {(row) => (
            <MobileConversationRow
              controller={controller}
              sessionId={sessionId}
              row={row}
              textFor={textFor}
              onSelectTool={(tool) => {
                copiedToolOutput.set(false);
                selectedTool.set(tool);
              }}
              onImage={(src, label) => openImageViewer(src, label)}
              onOpenSummary={(text) => summarySheetText.set(text)}
              onOpenSession={props.onOpenSession}
            />
          )}
        </List>

        {/* Floating Scroll-to-Bottom Pill when scrolled up */}
        <If when={showScrollToBottom()}>
          <View class="absolute inset-x-0 bottom-3 items-center" style={{ pointerEvents: "box-none" }}>
            <Button
              testID="mobile-scroll-bottom"
              class="flex-row items-center gap-1.5 rounded-full border border-border bg-popover/90 px-3.5 py-2 shadow-lg"
              style={{ glassEffect: "regular interactive", backdropFilter: "blur(16px)" }}
              onPress={scrollToLatest}
            >
              <Icon name="arrow-down" size={14} color={token("muted-foreground")} />
              <Text class="text-xs font-medium text-foreground">{t("messages.latest")}</Text>
            </Button>
          </View>
        </If>
      </View>

      {/* Pinned Inline Approvals for this session */}
      <If when={approvals().length > 0}>
        {() => {
          const activeApproval = () => approvals()[0]!;
          const dangerWarning = () => formatApprovalDangerWarning(activeApproval().dangerKey);
          const offersSession = () => activeApproval().availableDecisions.includes("ApprovedForSession");
          return (
            <View testID="mobile-inline-approval" class="mx-3 mb-2 gap-2 rounded-2xl border border-warning/40 bg-card p-3.5 shadow-sm">
              <View class="flex-row items-center gap-2">
                <Icon name="shield-alert" size={14} color={token("warning")} />
                <Text class="text-xs font-semibold text-warning">{toolLabel(activeApproval().tool, false)}</Text>
              </View>
              <Text class="line-clamp-3 font-mono text-xs text-foreground">
                {activeApproval().detail}
              </Text>
              <If when={Boolean(dangerWarning())}>
                <View class="rounded-xl border border-destructive/40 bg-destructive/10 px-2.5 py-1.5">
                  <Text class="text-xs font-medium text-destructive">{dangerWarning()!}</Text>
                </View>
              </If>
              <If when={activeApproval().requestedWriteRoots.length > 0}>
                <View class="gap-0.5">
                  <Text class="text-[11px] font-medium text-foreground">{t("approval.write_dirs")}</Text>
                  <Each of={activeApproval().requestedWriteRoots} key={(root) => root}>
                    {(root) => <Text class="font-mono text-[11px] text-muted-foreground">{root()}</Text>}
                  </Each>
                </View>
              </If>
              <View class="flex-row gap-2 pt-0.5">
                <Button
                  testID="mobile-approve-once"
                  class="flex-1 items-center rounded-xl bg-primary py-2"
                  onPress={() => {
                    controller.hapticNotify("success");
                    store.answerApprovalForSession(sessionId, "Allow", undefined, activeApproval().requestId);
                  }}
                >
                  <Text class="text-xs font-medium text-primary-foreground">{t("mobile.inbox.allow_once")}</Text>
                </Button>
                <If when={offersSession()}>
                  <Button
                    testID="mobile-approve-session"
                    class="flex-1 items-center rounded-xl border border-border bg-background py-2"
                    onPress={() => {
                      controller.hapticNotify("success");
                      store.answerApprovalForSession(sessionId, "ApprovedForSession", undefined, activeApproval().requestId);
                    }}
                  >
                    <Text class="text-xs font-medium text-foreground">{t("mobile.inbox.allow_session")}</Text>
                  </Button>
                </If>
                <Button
                  testID="mobile-approve-deny"
                  class="items-center rounded-xl border border-destructive/40 px-3 py-2"
                  onPress={() => {
                    controller.hapticNotify("warning");
                    store.answerApprovalForSession(sessionId, "Reject", undefined, activeApproval().requestId);
                  }}
                >
                  <Text class="text-xs font-medium text-destructive">{t("mobile.inbox.deny")}</Text>
                </Button>
              </View>
            </View>
          );
        }}
      </If>

      {/* Full Multi-Question Card (supports multi-page, multi-select, custom answer, and Skip) */}
      <If when={approvals().length === 0 && pendingQuestion() !== null}>
        {() => (
          <MobileQuestionCard
            controller={controller}
            sessionId={sessionId}
            question={pendingQuestion()!}
          />
        )}
      </If>

      {/* Session Aux Strip (Todos / Cumulative Changes / Background Jobs) */}
      <If when={approvals().length === 0 && pendingQuestion() === null}>
        <MobileAuxStrip controller={controller} sessionId={sessionId} />
      </If>

      {/* Queued Messages Strip */}
      <MobileQueuePanel
        controller={controller}
        sessionId={sessionId}
        onEditQueued={handleEditQueued}
      />

      {/* Sleek Desktop-Inspired Elevated Composer */}
      <View class="relative mx-3 mt-0.5 overflow-hidden rounded-3xl border border-border bg-composer px-3 pb-2 pt-2.5">
        {/* Draft photo, skill, and file attachment chips */}
        <If when={hasDraftAttachments()}>
          <View class="mb-2 gap-2 px-1">
            <If when={Boolean(store.draftExpertBotId())}>
              <View class="flex-row items-center gap-1.5 self-start rounded-full border border-primary/40 bg-primary/10 px-2.5 py-1">
                <Icon name="bot" size={12} color={token("primary")} />
                <Text class="text-xs font-medium text-primary">
                  {`@${store.botById(store.draftExpertBotId()!)?.name ?? store.draftExpertBotId()!}`}
                </Text>
                <Button
                  testID="mobile-clear-expert-chip"
                  accessibilityLabel={t("common.remove")}
                  class="h-4 w-4 items-center justify-center rounded-full"
                  onPress={() => store.draftExpertBotId.set(null)}
                >
                  <Icon name="x" size={10} color={token("primary")} />
                </Button>
              </View>
            </If>
            <If when={store.draftImages().length > 0}>
              <View class="flex-row flex-wrap gap-2">
                <Each of={store.draftImages()} key={(img) => img.id}>
                  {(img) => (
                    <View class="relative">
                      <Image src={img().preview} class="h-14 w-14 rounded-xl border border-border" style={{ objectFit: "cover" }} />
                      <Button
                        class="absolute -right-1 -top-1 h-5 w-5 items-center justify-center rounded-full bg-destructive"
                        onPress={() => store.removeDraftImage(img().id)}
                      >
                        <Icon name="x" size={10} color="#ffffff" />
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            <If when={store.draftSkills().length > 0 || store.draftFiles().length > 0}>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={store.draftSkills()} key={(name) => name}>
                  {(name) => (
                    <Button
                      testID={`mobile-draft-skill-${name()}`}
                      class="flex-row items-center gap-1 rounded-full border border-primary/30 bg-primary/10 px-2.5 py-1"
                      onPress={() => {
                        controller.hapticSelect();
                        store.draftSkills.set(store.draftSkills().filter((item) => item !== name()));
                      }}
                    >
                      <Icon name="sparkles" size={11} color={token("primary")} />
                      <Text class="text-xs font-medium text-primary">{`/${name()}`}</Text>
                      <Icon name="x" size={11} color={token("primary")} />
                    </Button>
                  )}
                </Each>
                <Each of={store.draftFiles()} key={(path) => path}>
                  {(path) => (
                    <Button
                      testID={`mobile-draft-file-${path()}`}
                      class="flex-row items-center gap-1 rounded-full border border-border bg-muted/60 px-2.5 py-1"
                      onPress={() => {
                        controller.hapticSelect();
                        store.draftFiles.set(store.draftFiles().filter((item) => item !== path()));
                      }}
                    >
                      <Icon name="file-text" size={11} color={token("muted-foreground")} />
                      <Text class="text-xs text-foreground">{path().split(/[\\/]/).pop() ?? path()}</Text>
                      <Icon name="x" size={11} color={token("muted-foreground")} />
                    </Button>
                  )}
                </Each>
              </View>
            </If>
          </View>
        </If>

        {/* Input Field */}
        <Input
          testID="mobile-chat-input"
          value={draft()}
          multiline
          placeholder={isRunning() ? t("mobile.chat.queue_placeholder") : t("mobile.chat.placeholder")}
          onChange={({ value }) => draft.set(value)}
          class="max-h-28 min-h-9 w-full bg-transparent px-1.5 py-1 text-sm leading-5 text-foreground"
        />

        {/* Integrated Bottom Action & Status Strip */}
        <View class="mt-1.5 flex-row items-center justify-between gap-2">
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <Button
              testID="mobile-attach-photo"
              accessibilityLabel={t("mobile.chat.attach_menu")}
              class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted/60"
              onPress={() => {
                controller.hapticSelect();
                attachOpen.set(true);
              }}
            >
              <Icon name="plus" size={17} color={token("muted-foreground")} />
            </Button>

            <Button
              testID="mobile-chat-controls-btn"
              class="min-w-0 shrink flex-row items-center gap-1.5 rounded-full bg-muted/60 px-2.5 py-1.5"
              onPress={() => {
                controller.hapticSelect();
                controlsOpen.set(true);
              }}
            >
              <ProviderIcon
                icon={() => selectedModelInfo()?.model.icon ?? selectedModelInfo()?.provider.icon ?? null}
                kind="model"
                size={14}
              />
              <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[11px] font-medium text-foreground">
                {store.currentModel() || t("mobile.chat.controls")}
              </Text>
              <If when={reasoningLabel().length > 0}>
                <Text class="shrink-0 text-[10px] text-muted-foreground">{reasoningLabel()}</Text>
              </If>
              <If when={store.configuration().planEnabled}>
                <Text class="shrink-0 rounded bg-primary/15 px-1 text-[10px] font-medium text-primary">Plan</Text>
              </If>
            </Button>
          </View>

          <View class="shrink-0 flex-row items-center gap-2">
            <If when={Boolean(usage())}>
              <Button
                testID="mobile-chat-stats-btn"
                class="rounded-full px-1.5 py-1"
                onPress={() => {
                  controller.hapticSelect();
                  statsOpen.set(true);
                }}
              >
                <Text class="font-mono text-[11px] text-muted-foreground">
                  {`${formatSpeed(recentSpeed() ?? avgSpeed())} · ${contextPercent()}%`}
                </Text>
              </Button>
            </If>

            <If when={(isRunning() || isExpertRunning()) && !canSend()}>
              <Button
                testID="mobile-chat-stop"
                accessibilityLabel={t("mobile.chat.stop")}
                class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-destructive"
                onPress={() => {
                  controller.hapticImpact("medium");
                  store.stop();
                }}
              >
                <Icon name="square" size={12} color="#ffffff" />
              </Button>
            </If>
            <If when={!isRunning() || canSend()}>
              <Button
                testID="mobile-chat-send"
                accessibilityLabel={t("mobile.chat.send")}
                disabled={!canSend()}
                class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary disabled:opacity-35"
                onPress={handleSend}
              >
                <Icon name="arrow-up" size={16} color={token("primary-foreground")} />
              </Button>
            </If>
          </View>
        </View>
        <If when={isRunning() && controller.borderBeam() !== "off"}>
          <ActiveBorderBeam controller={controller} borderRadius={24} />
        </If>
      </View>

      {/* Composer `+` Attach Menu (Photos / Skills / Workspace Files / Compact) */}
      <MobileAttachSheet
        controller={controller}
        sessionId={sessionId}
        open={() => attachOpen()}
        onOpenChange={(open) => attachOpen.set(open)}
        onPickPhoto={() => void handlePickPhoto()}
        onSelectSkill={handleAddSkill}
        onSelectFile={handleAddFile}
        onSelectExpert={(botId) => store.draftExpertBotId.set(botId)}
        onCompact={() => store.compactSession(sessionId)}
      />

      {/* Session Controls Sheet (Model Picker Drill-Down / Reasoning / Permissions / Plan Mode) */}
      <Sheet
        open={controlsOpen()}
        onOpenChange={({ open }) => {
          if (!open) closeControls();
          else controlsOpen.set(true);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("mobile.chat.controls")}
      >
        {/* Main Controls View */}
        <If when={controlsView() === "main"}>
          <View testID="mobile-controls-sheet" class="flex-1">
            <View class="flex-row items-center justify-between gap-2 px-5 pb-3">
              <Text class="text-base font-semibold text-foreground">{t("mobile.chat.controls")}</Text>
              <Button
                testID="mobile-controls-sheet-close"
                accessibilityLabel={t("mobile.chat.close")}
                class="h-8 w-8 items-center justify-center rounded-full bg-muted"
                onPress={closeControls}
              >
                <Icon name="x" size={14} color={token("foreground")} />
              </Button>
            </View>
            <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 18 }}>
              <View class="gap-5 px-5 pb-8">

              {/* Current Model Selector Row (drills into provider-grouped Model Picker) */}
              <If when={allProviderTabs().length > 0}>
                <View class="gap-2">
                  <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.model")}</Text>
                  <Button
                    testID="mobile-open-model-picker"
                    class="flex-row items-center gap-3 rounded-xl border border-border bg-background px-3.5 py-3"
                    onPress={() => {
                      controller.hapticSelect();
                      controlsView.set("models");
                    }}
                  >
                    <ProviderIcon
                      icon={() => selectedModelInfo()?.model.icon ?? selectedModelInfo()?.provider.icon ?? null}
                      kind="model"
                      size={22}
                    />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">
                        {selectedModelInfo()?.model.name || store.currentModel() || t("composer.select_model")}
                      </Text>
                      <If when={Boolean(selectedModelInfo())}>
                        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">
                          {`${selectedModelInfo()!.provider.name} · ${formatTokens(selectedModelInfo()!.model.context_window)}`}
                        </Text>
                      </If>
                    </View>
                    <Icon name="chevron-right" size={16} color={token("muted-foreground")} />
                  </Button>
                </View>
              </If>

              {/* Reasoning Effort */}
              <If when={reasoningOptions().length > 0}>
                <View class="gap-2">
                  <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.reasoning")}</Text>
                  <View class="flex-row flex-wrap gap-2">
                    <Each of={reasoningOptions()} key={(opt) => opt.id}>
                      {(opt) => {
                        const active = () => reasoningLevel() === opt().id;
                        return (
                          <Button
                            testID={`mobile-reasoning-${opt().id}`}
                            class={active()
                              ? "rounded-xl border border-primary bg-primary/15 px-3 py-2"
                              : "rounded-xl border border-border bg-background px-3 py-2"}
                            onPress={() => {
                              controller.hapticSelect();
                              store.setReasoning(opt().id);
                            }}
                          >
                            <Text class={active() ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                              {opt().label}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </View>
              </If>

              {/* Permissions */}
              <View class="gap-2">
                <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.permissions")}</Text>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={modes} key={(m) => m.id}>
                    {(m) => (
                      <Button
                        class={currentMode() === m().id
                          ? "rounded-xl border border-primary bg-primary/15 px-3 py-2"
                          : "rounded-xl border border-border bg-background px-3 py-2"}
                        onPress={() => {
                          controller.hapticSelect();
                          store.setPermissions(permissionsForMode(m().id));
                        }}
                      >
                        <Text class={currentMode() === m().id ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                          {m().label}
                        </Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </View>

              {/* Plan Mode */}
              <View class="flex-row items-center justify-between gap-3 rounded-xl border border-border bg-background px-3.5 py-2.5">
                <Button
                  class="min-w-0 flex-1"
                  onPress={() => {
                    controller.hapticSelect();
                    store.setPlanMode(!store.configuration().planEnabled);
                  }}
                >
                  <Text class="text-left text-sm text-foreground">{t("mobile.chat.plan_mode")}</Text>
                </Button>
                <Switch
                  testID="mobile-plan-mode-switch"
                  accessibilityLabel={t("mobile.chat.plan_mode")}
                  checked={store.configuration().planEnabled}
                  hitSlop={10}
                  trackClass="h-6 w-11 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary motion-reduce:transition-none"
                  thumbClass="size-6 translate-x-0 scale-[0.8333] rounded-full bg-background shadow-sm transition-transform checked:translate-x-5 motion-reduce:transition-none"
                  onChange={({ checked }) => {
                    controller.hapticSelect();
                    store.setPlanMode(checked);
                  }}
                />
              </View>
            </View>
            </Scroll>
          </View>
        </If>

        {/* Provider-Grouped Model Picker Drill-Down View */}
        <If when={controlsView() === "models"}>
          <View testID="mobile-model-picker-view" class="flex-1 gap-3">
            <View class="flex-row items-center justify-between gap-2 px-5">
              <View class="flex-row items-center gap-2">
                <Button
                  testID="mobile-model-picker-back"
                  class="h-8 w-8 items-center justify-center rounded-full bg-muted"
                  onPress={() => {
                    controller.hapticSelect();
                    controlsView.set("main");
                  }}
                >
                  <Icon name="chevron-left" size={16} color={token("foreground")} />
                </Button>
                <Text class="text-base font-semibold text-foreground">{t("composer.select_model")}</Text>
              </View>
              <Button
                accessibilityLabel={t("mobile.chat.close")}
                class="h-8 w-8 items-center justify-center rounded-full bg-muted"
                onPress={closeControls}
              >
                <Icon name="x" size={14} color={token("foreground")} />
              </Button>
            </View>

            {/* Search Input */}
            <View class="px-5">
              <Input
                testID="mobile-model-search"
                value={modelQuery()}
                placeholder={t("composer.search_models")}
                onChange={({ value }) => modelQuery.set(value)}
                class="rounded-xl border border-border bg-background px-3 py-2 text-sm text-foreground"
              />
            </View>

            {/* Horizontal Provider Filter Chips when 2+ providers exist */}
            <If when={allProviderTabs().length > 1}>
              <Scroll horizontal bounces={false} fadingEdgeLength={20} class="shrink-0">
                <View class="flex-row items-center gap-1.5 px-5 pb-0.5">
                  <Button
                    testID="mobile-provider-filter-all"
                    class={selectedProviderFilter() === null
                      ? "rounded-full border border-primary bg-primary/15 px-3 py-1.5"
                      : "rounded-full border border-border bg-background px-3 py-1.5"}
                    onPress={() => {
                      controller.hapticSelect();
                      selectedProviderFilter.set(null);
                    }}
                  >
                    <Text class={selectedProviderFilter() === null ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                      {t("mobile.chat.all_providers")}
                    </Text>
                  </Button>
                  <Each of={allProviderTabs()} key={(p) => p.id}>
                    {(provider) => {
                      const active = () => selectedProviderFilter() === provider().id;
                      return (
                        <Button
                          testID={`mobile-provider-filter-${provider().id}`}
                          class={active()
                            ? "flex-row items-center gap-1.5 rounded-full border border-primary bg-primary/15 px-3 py-1.5"
                            : "flex-row items-center gap-1.5 rounded-full border border-border bg-background px-3 py-1.5"}
                          onPress={() => {
                            controller.hapticSelect();
                            selectedProviderFilter.set(active() ? null : provider().id);
                          }}
                        >
                          <ProviderIcon icon={provider().icon} kind="provider" size={14} />
                          <Text class={active() ? "text-xs font-medium text-primary" : "text-xs text-foreground"}>
                            {provider().name}
                          </Text>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </Scroll>
            </If>

            {/* Grouped Model List */}
            <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 18 }}>
              <View class="gap-4 px-5 pb-8">
                <If when={providerGroups().length === 0}>
                  <Text class="py-8 text-center text-xs text-muted-foreground">{t("composer.no_models")}</Text>
                </If>
                <Each of={providerGroups()} key={(g) => g.provider.id}>
                  {(group) => (
                    <View class="gap-1.5">
                      <View class="flex-row items-center gap-2 px-1">
                        <ProviderIcon icon={group().provider.icon} kind="provider" size={16} />
                        <Text class="text-xs font-semibold text-muted-foreground">
                          {group().provider.name}
                        </Text>
                      </View>
                      <Each of={group().models} key={(opt) => `${opt.provider.id}/${opt.model.id}`}>
                        {(opt) => {
                          const entry = () => opt();
                          const active = () =>
                            selectedModelInfo()?.provider.id === entry().provider.id
                            && selectedModelInfo()?.model.id === entry().model.id;
                          const displayName = (): string => {
                            const custom = entry().model.display_name;
                            if (typeof custom === "string" && custom) return custom;
                            return entry().model.name || entry().model.id;
                          };
                          return (
                            <Button
                              testID={`mobile-model-opt-${entry().provider.id}-${entry().model.id}`}
                              class={active()
                                ? "flex-row items-center gap-2.5 rounded-xl border border-primary bg-primary/10 px-3.5 py-2.5"
                                : "flex-row items-center gap-2.5 rounded-xl border border-border bg-background px-3.5 py-2.5"}
                              onPress={() => {
                                controller.hapticSelect();
                                store.selectModel(entry().provider.id, entry().model.id);
                                controlsView.set("main");
                              }}
                            >
                              <ProviderIcon
                                icon={entry().model.icon ?? entry().provider.icon}
                                kind="model"
                                size={20}
                              />
                              <View class="min-w-0 flex-1 gap-0.5">
                                <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">
                                  {displayName()}
                                </Text>
                                <Text style={{ numberOfLines: 1 }} class="font-mono text-[11px] text-muted-foreground">
                                  {`${entry().model.id} · ${formatTokens(entry().model.context_window)}`}
                                </Text>
                              </View>
                              <If when={Boolean(entry().model.input_image)}>
                                <Text class="shrink-0 rounded-full bg-muted px-2 py-0.5 text-[10px] text-muted-foreground">
                                  {t("settings.models.vision")}
                                </Text>
                              </If>
                              <If when={active()}>
                                <Icon name="check" size={16} color={token("primary")} />
                              </If>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                  )}
                </Each>
              </View>
            </Scroll>
          </View>
        </If>
      </Sheet>

      {/* Dedicated Session Stats & Context Sheet */}
      <Sheet
        open={statsOpen()}
        onOpenChange={({ open }) => statsOpen.set(open)}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("mobile.chat.stats")}
      >
        <View testID="mobile-stats-sheet" class="flex-1">
          <View class="flex-row items-center justify-between gap-2 px-5 pb-3">
            <Text class="text-base font-semibold text-foreground">{t("mobile.chat.stats")}</Text>
            <Button
              testID="mobile-stats-sheet-close"
              accessibilityLabel={t("mobile.chat.close")}
              class="h-8 w-8 items-center justify-center rounded-full bg-muted"
              onPress={() => statsOpen.set(false)}
            >
              <Icon name="x" size={14} color={token("foreground")} />
            </Button>
          </View>
          <Scroll class="flex-1">
            <View class="gap-4 px-5 pb-8">

            <If when={Boolean(usage())}>
              {() => {
                const u = () => usage()!;
                const promptTokens = () => (u().input ?? 0) + (u().cacheRead ?? 0);
                const cacheHitPct = () =>
                  promptTokens() > 0 ? `${(((u().cacheRead ?? 0) / promptTokens()) * 100).toFixed(1)}%` : "—";
                return (
                  <View class="gap-4">
                    {/* Context Window Progress */}
                    <View class="gap-2 rounded-2xl border border-border bg-background p-3.5">
                      <View class="flex-row items-center justify-between">
                        <Text class="text-xs font-medium text-muted-foreground">
                          {t("status.context_used", { percent: contextPercent() })}
                        </Text>
                        <Text class="font-mono text-xs text-foreground">
                          {`${formatTokens(u().used)} / ${formatTokens(u().total)}`}
                        </Text>
                      </View>
                      <View class="h-2 w-full overflow-hidden rounded-full bg-muted">
                        <View
                          class={contextPercent() >= 85 ? "h-2 rounded-full bg-destructive" : contextPercent() >= 65 ? "h-2 rounded-full bg-warning" : "h-2 rounded-full bg-primary"}
                          style={{ width: `${Math.max(2, Math.min(100, contextPercent()))}%` }}
                        />
                      </View>
                    </View>

                    {/* Speed & Activity */}
                    <View class="gap-2 rounded-2xl border border-border bg-background p-3.5">
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("status.completed_turns")}</Text>
                        <Text class="font-mono text-xs text-foreground">{String(totals().turns)}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("status.api_steps")}</Text>
                        <Text class="font-mono text-xs text-foreground">{String(u().steps || totals().steps)}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("status.recent_ttft")}</Text>
                        <Text class="font-mono text-xs text-foreground">
                          {recentTtftMs() === null ? "—" : formatCompactDuration(recentTtftMs()!)}
                        </Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("status.recent_speed")}</Text>
                        <Text class="font-mono text-xs text-foreground">{formatSpeed(recentSpeed())}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("status.decode_speed")}</Text>
                        <Text class="font-mono text-xs text-foreground">{formatSpeed(avgSpeed())}</Text>
                      </View>
                    </View>

                    {/* Token & Cache Usage */}
                    <View class="gap-2 rounded-2xl border border-border bg-background p-3.5">
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("turn.cache_hit")}</Text>
                        <Text class="font-mono text-xs text-foreground">{cacheHitPct()}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("turn.input")}</Text>
                        <Text class="font-mono text-xs text-foreground">{formatTokens(u().input ?? 0)}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("turn.cache_read")}</Text>
                        <Text class="font-mono text-xs text-foreground">{formatTokens(u().cacheRead ?? 0)}</Text>
                      </View>
                      <View class="flex-row justify-between">
                        <Text class="text-xs text-muted-foreground">{t("turn.output")}</Text>
                        <Text class="font-mono text-xs text-foreground">{formatTokens(u().output ?? 0)}</Text>
                      </View>
                    </View>

                    <Button
                      testID="mobile-compact-btn"
                      class="items-center rounded-xl border border-border py-2.5"
                      onPress={() => {
                        controller.hapticSelect();
                        statsOpen.set(false);
                        store.compactSession(sessionId);
                      }}
                    >
                      <Text class="text-sm font-medium text-foreground">{t("mobile.chat.compact")}</Text>
                    </Button>
                  </View>
                );
              }}
            </If>
            </View>
          </Scroll>
        </View>
      </Sheet>

      {/* Tool Detail & Native Unified Diff Sheet */}
      <Sheet
        open={selectedTool() !== null}
        onOpenChange={({ open }) => {
          if (!open) selectedTool.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("mobile.chat.tool_details")}
      >
        <View testID="mobile-tool-sheet" class="flex-1">
          <If when={selectedTool() !== null}>
            {() => {
              const tool = selectedTool()!;
              const copyPayload = tool.edit?.unified_diff || tool.output || tool.detail;
              return (
                <View class="flex-1">
                <View class="flex-row items-start justify-between gap-3 px-5 pb-3">
                  <View class="min-w-0 flex-1 gap-1">
                    <View class="flex-row items-center gap-2">
                      <Icon name={toolIcon(tool.tool)} size={16} color={token("muted-foreground")} />
                      <Text class="text-base font-semibold text-foreground">
                        {toolLabel(tool.tool, tool.status === "running" || tool.status === "input")}
                      </Text>
                      <If when={Boolean(tool.edit)}>
                        <Text class="font-mono text-xs text-success">+{tool.edit!.additions}</Text>
                        <Text class="font-mono text-xs text-destructive">-{tool.edit!.deletions}</Text>
                      </If>
                    </View>
                    <If when={tool.summary.length > 0}>
                      <Text style={{ userSelect: "text" }} class="font-mono text-xs text-muted-foreground">
                        {tool.summary}
                      </Text>
                    </If>
                  </View>
                  <View class="flex-row items-center gap-1.5">
                    <If when={copyPayload.length > 0}>
                      <Button
                        class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted"
                        onPress={() => {
                          void Clipboard.write({ text: copyPayload }).then(() => {
                            controller.hapticSelect();
                            copiedToolOutput.set(true);
                          });
                        }}
                      >
                        <Icon
                          name={copiedToolOutput() ? "check" : "copy"}
                          size={14}
                          color={token(copiedToolOutput() ? "success" : "foreground")}
                        />
                      </Button>
                    </If>
                    <Button
                      testID="mobile-tool-sheet-close"
                      accessibilityLabel={t("mobile.chat.close")}
                      class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted"
                      onPress={() => selectedTool.set(null)}
                    >
                      <Icon name="x" size={14} color={token("foreground")} />
                    </Button>
                  </View>
                </View>

                <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 18 }}>
                  <View class="gap-4 px-5 pb-8">

                  <If when={Boolean(tool.edit?.unified_diff)}>
                    <View class="gap-1.5">
                      <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.tool_diff")}</Text>
                      <View class="h-72 overflow-hidden rounded-xl border border-border bg-tool-surface">
                        <DiffView
                          patch={tool.edit!.unified_diff}
                          layout="unified"
                          softWrap
                          lineNumbers
                          fontSize={12}
                          lineHeight={18}
                          class="h-full w-full"
                        />
                      </View>
                    </View>
                  </If>

                  <If when={tool.detail.length > 0 && !tool.edit?.unified_diff}>
                    <View class="gap-1.5">
                      <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.tool_input")}</Text>
                      <View class="rounded-xl border border-border bg-tool-surface p-3">
                        <Text style={{ userSelect: "text" }} class="font-mono text-xs leading-5 text-foreground">
                          {tool.detail.length > 4000 ? `${tool.detail.slice(0, 4000)}…` : tool.detail}
                        </Text>
                      </View>
                    </View>
                  </If>

                  <If when={tool.output.length > 0}>
                    <View class="gap-1.5">
                      <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.tool_output")}</Text>
                      <View class={tool.status === "error"
                        ? "rounded-xl border border-destructive/40 bg-destructive/5 p-3"
                        : "rounded-xl border border-border bg-tool-surface p-3"}
                      >
                        <Text
                          style={{ userSelect: "text" }}
                          class={tool.status === "error"
                            ? "font-mono text-xs leading-5 text-destructive"
                            : "font-mono text-xs leading-5 text-foreground"}
                        >
                          {tool.output.length > 6000 ? `${tool.output.slice(0, 6000)}…` : tool.output}
                        </Text>
                      </View>
                    </View>
                  </If>

                  <If when={(tool.imageNums?.length ?? 0) > 0}>
                    <View class="gap-2">
                      <Each of={tool.imageNums ?? []} key={(n) => String(n)}>
                        {(num, index) => (
                          <SessionImageTile
                            store={store}
                            sessionId={sessionId}
                            imageNumber={num()}
                            accessibilityLabel={t("tools.screenshot_label", { index: index() + 1 })}
                            class="h-48 w-full rounded-xl border border-border"
                            imageClass="h-48 w-full"
                            objectFit="contain"
                            iconSize={26}
                            onPress={(src) => {
                              selectedTool.set(null);
                              openImageViewer(src, toolLabel(tool.tool, false));
                            }}
                          />
                        )}
                      </Each>
                    </View>
                  </If>
                  </View>
                </Scroll>
              </View>
            );
          }}
        </If>
        </View>
      </Sheet>

      {/* Compaction Summary Sheet */}
      <Sheet
        open={summarySheetText() !== null}
        onOpenChange={({ open }) => {
          if (!open) summarySheetText.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pt-2"
        accessibilityLabel={t("messages.view_summary")}
      >
        <If when={summarySheetText() !== null}>
          <View class="flex-1">
            <View class="px-5 pb-3">
              <Text class="text-base font-semibold text-foreground">{t("messages.view_summary")}</Text>
            </View>
            <Scroll class="flex-1">
              <View class="gap-3 px-5 pb-8">
                <MarkdownView markdown={summarySheetText()!} />
              </View>
            </Scroll>
          </View>
        </If>
      </Sheet>

      {/* Full-Screen Immersive Image Lightbox */}
      <MobileImageViewer
        controller={controller}
        images={viewerImages()}
        index={viewerIndex()}
        onIndexChange={(next) => viewerIndex.set(next)}
        onClose={() => viewerIndex.set(null)}
      />
    </View>
  );
}
