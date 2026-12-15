import {
  Clipboard,
  Image,
  List,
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
  fileComposerImage,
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
  type ToolItem,
} from "../../../../packages/client-core";
import { MobileConversationRow, MobileConversationTail } from "../components/conversation-rows";
import { Icon } from "../components/icon";
import { MarkdownView } from "../components/markdown";
import type { MobileAppController } from "../connection";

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
  const controlsOpen = props.controlsOpen ?? signal(false);
  const selectedTool = signal<ToolItem | null>(null);
  const previewImageSrc = signal<string | null>(null);
  const summarySheetText = signal<string | null>(null);
  const copiedToolOutput = signal(false);

  const items = () => store.items()[sessionId] ?? [];
  const turns = () => store.turns()[sessionId] ?? [];
  const rows = computed(
    () => buildConversationRows(items(), turns()),
    { equals: conversationRowsEqual },
  );

  // Per-item text signals keep streaming markdown/reasoning updates surgical without recreating list rows.
  const itemTextSignals = new Map<string, ReturnType<typeof signal<string>>>();
  const signalForItem = (id: string, initial: string) => {
    let entry = itemTextSignals.get(id);
    if (!entry) {
      entry = signal(initial);
      itemTextSignals.set(id, entry);
    }
    return entry;
  };
  effect(() => {
    const activeIds = new Set<string>();
    for (const item of items()) {
      if (item.kind !== "markdown" && item.kind !== "reasoning") continue;
      activeIds.add(item.id);
      const entry = signalForItem(item.id, item.text);
      if (entry() !== item.text) entry.set(item.text);
    }
    for (const id of itemTextSignals.keys()) {
      if (!activeIds.has(id)) itemTextSignals.delete(id);
    }
  });
  const textFor = (item: MarkdownItem): string => signalForItem(item.id, item.text)() ?? item.text;

  const isRunning = () => Boolean(store.running()[sessionId]);
  const approvals = () => store.approvals()[sessionId] ?? [];
  const pendingQuestion = () => store.questions()[sessionId] ?? null;
  const usage = () => store.contextUsage()[sessionId];
  const totals = () => store.sessionTotals();
  const currentMode = () => modeForPermissions(store.configuration().permissions);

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

  const handleSend = () => {
    const text = draft().trim();
    const images = store.draftImages();
    if (!text && images.length === 0) return;
    controller.hapticImpact("light");
    if (store.current() !== sessionId) {
      store.openSession(sessionId);
    }
    store.draft.set(text);
    store.send(isRunning() ? "queue" : "steer");
    draft.set("");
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

  const kbHeight = () => keyboardFrame().height;
  const bottomInset = () => (kbHeight() > 0 ? kbHeight() : Math.max(8, safeArea().bottom));

  const modes: { id: ExecMode; label: string }[] = [
    { id: "read-only", label: t("mobile.chat.mode_read_only") },
    { id: "auto", label: t("mobile.chat.mode_auto") },
    { id: "guardian", label: t("mobile.chat.mode_approve") },
    { id: "full", label: t("mobile.chat.mode_full") },
  ];

  const allModels = () =>
    store.modelOptions().map(({ provider, model }) => ({
      providerId: provider.id,
      modelId: model.id,
      label: typeof model.display_name === "string" && model.display_name ? model.display_name : model.id,
    }));

  return (
    <View testID="mobile-chat-detail" class="flex-1 bg-background" style={{ paddingBottom: bottomInset() }}>
      {/* Grouped Conversation Timeline */}
      <List<ConversationRow>
        testID="mobile-message-list"
        class="flex-1"
        contentClass="pt-2 pb-2"
        each={rows()}
        keyExtractor={(row) => row.id}
        estimatedItemSize={48}
        initialScrollAtEnd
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
            onImage={(src) => previewImageSrc.set(src)}
            onOpenSummary={(text) => summarySheetText.set(text)}
            onOpenSession={props.onOpenSession}
          />
        )}
      </List>

      {/* Pinned Inline Approvals for this session */}
      <If when={approvals().length > 0}>
        <View testID="mobile-inline-approval" class="mx-3 mb-2 gap-2 rounded-2xl border border-warning/40 bg-card p-3.5 shadow-sm">
          <View class="flex-row items-center gap-2">
            <Icon name="shield-alert" size={14} color={token("warning")} />
            <Text class="text-xs font-semibold text-warning">{toolLabel(approvals()[0].tool, false)}</Text>
          </View>
          <Text class="line-clamp-3 font-mono text-xs text-foreground">
            {approvals()[0].detail}
          </Text>
          <View class="flex-row gap-2 pt-0.5">
            <Button
              testID="mobile-approve-once"
              class="flex-1 items-center rounded-xl bg-primary py-2"
              onPress={() => {
                controller.hapticNotify("success");
                store.answerApprovalForSession(sessionId, "Allow");
              }}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("mobile.inbox.allow_once")}</Text>
            </Button>
            <Button
              testID="mobile-approve-session"
              class="flex-1 items-center rounded-xl border border-border bg-background py-2"
              onPress={() => {
                controller.hapticNotify("success");
                store.answerApprovalForSession(sessionId, "ApprovedForSession");
              }}
            >
              <Text class="text-xs font-medium text-foreground">{t("mobile.inbox.allow_session")}</Text>
            </Button>
            <Button
              testID="mobile-approve-deny"
              class="items-center rounded-xl border border-destructive/40 px-3 py-2"
              onPress={() => {
                controller.hapticNotify("warning");
                store.answerApprovalForSession(sessionId, "Reject");
              }}
            >
              <Text class="text-xs font-medium text-destructive">{t("mobile.inbox.deny")}</Text>
            </Button>
          </View>
        </View>
      </If>

      {/* Pinned Inline Question quick action */}
      <If when={approvals().length === 0 && pendingQuestion() !== null}>
        {() => {
          const req = () => pendingQuestion()!;
          const firstQ = () => req().questions[0];
          return (
            <View testID="mobile-inline-question" class="mx-3 mb-2 gap-2 rounded-2xl border border-info/40 bg-card p-3.5 shadow-sm">
              <Text class="text-xs font-semibold text-info">{firstQ()?.question ?? ""}</Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={firstQ()?.options ?? []} key={(o) => o.label}>
                  {(opt) => (
                    <Button
                      class="rounded-xl border border-border bg-muted/50 px-3 py-1.5"
                      onPress={() => {
                        controller.hapticNotify("success");
                        store.answerQuestionForSession(sessionId, [[opt().label]]);
                      }}
                    >
                      <Text class="text-xs font-medium text-foreground">{opt().label}</Text>
                    </Button>
                  )}
                </Each>
              </View>
            </View>
          );
        }}
      </If>

      {/* Sleek Desktop-Inspired Elevated Composer */}
      <View class="mx-3 mt-1 rounded-3xl border border-border bg-composer px-3 pb-2 pt-2.5">
        {/* Draft photo previews */}
        <If when={store.draftImages().length > 0}>
          <View class="mb-2 flex-row flex-wrap gap-2 px-1">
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
              accessibilityLabel={t("mobile.chat.attach_photo")}
              class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted/60"
              onPress={() => void handlePickPhoto()}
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
              <Icon name="sliders-horizontal" size={12} color={token("muted-foreground")} />
              <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[11px] font-medium text-foreground">
                {store.currentModel() || t("mobile.chat.controls")}
              </Text>
              <If when={store.configuration().planEnabled}>
                <Text class="shrink-0 rounded bg-primary/15 px-1 text-[10px] font-medium text-primary">Plan</Text>
              </If>
            </Button>
          </View>

          <View class="shrink-0 flex-row items-center gap-2">
            <If when={Boolean(usage())}>
              <Button
                class="rounded-full px-1.5 py-1"
                onPress={() => {
                  controller.hapticSelect();
                  controlsOpen.set(true);
                }}
              >
                <Text class="font-mono text-[11px] text-muted-foreground">
                  {`${formatSpeed(recentSpeed() ?? avgSpeed())} · ${contextPercent()}%`}
                </Text>
              </Button>
            </If>

            <If when={isRunning() && draft().trim().length === 0}>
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
            <If when={!isRunning() || draft().trim().length > 0}>
              <Button
                testID="mobile-chat-send"
                accessibilityLabel={t("mobile.chat.send")}
                disabled={draft().trim().length === 0 && store.draftImages().length === 0}
                class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary disabled:opacity-35"
                onPress={handleSend}
              >
                <Icon name="arrow-up" size={16} color={token("primary-foreground")} />
              </Button>
            </If>
          </View>
        </View>
      </View>

      {/* Session Controls & Stats Sheet */}
      <Sheet
        open={controlsOpen()}
        onOpenChange={({ open }) => controlsOpen.set(open)}
        side="bottom"
        closeOnSwipe
        detents={["medium", "large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("mobile.chat.controls")}
      >
        <Scroll class="flex-1">
          <View class="gap-5 pb-4">
            <Text class="text-base font-semibold text-foreground">{t("mobile.chat.controls")}</Text>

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
            <View class="flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-2.5">
              <Text class="text-sm text-foreground">{t("mobile.chat.plan_mode")}</Text>
              <Switch
                checked={store.configuration().planEnabled}
                onChange={({ checked }) => {
                  controller.hapticSelect();
                  store.setPlanMode(checked);
                }}
              />
            </View>

            {/* Model picker */}
            <If when={allModels().length > 0}>
              <View class="gap-2">
                <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chat.model")}</Text>
                <View class="gap-1.5">
                  <Each of={allModels()} key={(m) => `${m.providerId}/${m.modelId}`}>
                    {(m) => {
                      const active = () => store.currentModel() === m().modelId || store.currentModel() === m().label;
                      return (
                        <Button
                          class={active()
                            ? "flex-row items-center justify-between rounded-xl border border-primary bg-primary/10 px-3.5 py-2.5"
                            : "flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-2.5"}
                          onPress={() => {
                            controller.hapticSelect();
                            store.selectModel(m().providerId, m().modelId);
                          }}
                        >
                          <Text class="text-sm text-foreground">{m().label}</Text>
                          <If when={active()}>
                            <Icon name="check" size={16} color={token("primary")} />
                          </If>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </View>
            </If>

            {/* Session Stats */}
            <If when={Boolean(usage())}>
              <View class="gap-2 rounded-xl border border-border bg-background p-3.5">
                <Text class="text-xs font-semibold text-foreground">{t("mobile.chat.stats")}</Text>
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
                <View class="flex-row justify-between">
                  <Text class="text-xs text-muted-foreground">{t("status.context_used", { percent: contextPercent() })}</Text>
                  <Text class="font-mono text-xs text-foreground">
                    {`${formatTokens(usage()?.used ?? 0)} / ${formatTokens(usage()?.total ?? 0)}`}
                  </Text>
                </View>
              </View>
            </If>

            <Button
              testID="mobile-compact-btn"
              class="items-center rounded-xl border border-border py-2.5"
              onPress={() => {
                controller.hapticSelect();
                controlsOpen.set(false);
                store.compactSession(sessionId);
              }}
            >
              <Text class="text-sm font-medium text-foreground">{t("mobile.chat.compact")}</Text>
            </Button>
          </View>
        </Scroll>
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
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("mobile.chat.tool_details")}
      >
        <If when={selectedTool() !== null}>
          {() => {
            const tool = selectedTool()!;
            const copyPayload = tool.edit?.unified_diff || tool.output || tool.detail;
            return (
              <Scroll class="flex-1">
                <View class="gap-4 pb-4">
                  <View class="flex-row items-start justify-between gap-3">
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
                        {(num) => {
                          const src = () => store.sessionImageSource(sessionId, num());
                          return (
                            <If when={src().length > 0}>
                              <Button
                                class="overflow-hidden rounded-xl border border-border"
                                onPress={() => {
                                  selectedTool.set(null);
                                  previewImageSrc.set(src());
                                }}
                              >
                                <Image src={src()} class="h-48 w-full rounded-xl" style={{ objectFit: "contain" }} />
                              </Button>
                            </If>
                          );
                        }}
                      </Each>
                    </View>
                  </If>
                </View>
              </Scroll>
            );
          }}
        </If>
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
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("messages.view_summary")}
      >
        <If when={summarySheetText() !== null}>
          <Scroll class="flex-1">
            <View class="gap-3 pb-4">
              <Text class="text-base font-semibold text-foreground">{t("messages.view_summary")}</Text>
              <MarkdownView markdown={summarySheetText()!} />
            </View>
          </Scroll>
        </If>
      </Sheet>

      {/* Full-Screen Image Viewer Sheet */}
      <Sheet
        open={previewImageSrc() !== null}
        onOpenChange={({ open }) => {
          if (!open) previewImageSrc.set(null);
        }}
        side="bottom"
        closeOnSwipe
        detents={["large"]}
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/80"
        popupClass="rounded-t-2xl bg-background px-4 pb-6 pt-2"
        accessibilityLabel={t("mobile.chat.image_preview")}
      >
        <If when={previewImageSrc() !== null}>
          <View class="flex-1 items-center justify-center gap-3">
            <Image
              src={previewImageSrc()!}
              class="h-full w-full flex-1"
              style={{ objectFit: "contain" }}
            />
          </View>
        </If>
      </Sheet>
    </View>
  );
}
