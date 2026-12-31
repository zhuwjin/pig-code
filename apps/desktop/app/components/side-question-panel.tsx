import { effect, keymap, openUrl, Scroll, signal, Text, token, View, type InputRef, type ScrollRef } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { t } from "../i18n";
import type { SideQuestionToolItem, SideQuestionTurn } from "../protocol";
import type { UiContext } from "../ui-context";
import { FLOATING_GLASS_STYLE } from "../ui/glass";
import { Icon } from "./icon";

function SideToolChip(props: { tool: SideQuestionToolItem }) {
  const label = () => {
    const summary = props.tool.summary.trim();
    return summary ? `${props.tool.tool} · ${summary}` : props.tool.tool;
  };
  return (
    <View
      class={
        props.tool.isError
          ? "flex-row items-center gap-1.5 self-start rounded-md border border-destructive/30 bg-destructive/10 px-2 py-0.5"
          : "flex-row items-center gap-1.5 self-start rounded-md border border-border/70 bg-muted/40 px-2 py-0.5"
      }
    >
      <Icon
        name={props.tool.isError ? "circle-alert" : props.tool.done ? "check" : "loader-circle"}
        size={11}
        color={token(props.tool.isError ? "destructive" : "muted-foreground")}
      />
      <Text class="max-w-96 truncate font-mono text-[11px] text-muted-foreground">
        {label()}
      </Text>
    </View>
  );
}

function SideTurnView(props: UiContext & { turn: SideQuestionTurn }) {
  const { themeStore } = props;
  const turn = () => props.turn;
  return (
    <View class="gap-2">
      <If when={Boolean(turn().quotedText)}>
        <View class="rounded-lg border-l-2 border-primary/70 bg-muted/40 px-2.5 py-1.5">
          <Text class="max-h-16 overflow-hidden font-mono text-[11px] leading-4 text-muted-foreground">
            {turn().quotedText}
          </Text>
        </View>
      </If>
      <If when={Boolean(turn().question)}>
        <View class="self-end rounded-xl bg-accent px-3 py-1.5">
          <Text class="text-xs leading-5 text-foreground">{turn().question}</Text>
        </View>
      </If>
      <If when={turn().tools.length > 0}>
        <View class="gap-1">
          {turn().tools.map((toolItem) => (
            <SideToolChip tool={toolItem} />
          ))}
        </View>
      </If>
      <If when={turn().streaming && !turn().text && Boolean(turn().reasoning)}>
        <Text class="text-xs text-muted-foreground">{t("side_question.thinking")}</Text>
      </If>
      <If when={Boolean(turn().text)}>
        <TextView
          markdown={turn().text}
          options={{ streaming: turn().streaming }}
          selectable
          onLinkPress={({ url }) => { if (url) openUrl(url.trim()); }}
          classes={{
            root: themeStore.classes("chat.markdown", "text-xs leading-5 text-foreground"),
            codeBlock: themeStore.classes("markdown.code-block", "border-border bg-tool-surface"),
            codeBlockHeader: "text-muted-foreground",
            code: themeStore.classes("markdown.inline-code", "rounded bg-muted text-foreground"),
            link: "text-info",
            table: "border-border",
            tableHead: "bg-muted",
            rule: "border-border",
          }}
          codeBlockActions={[{ id: "copy", label: t("common.copy") }]}
        />
      </If>
      <If when={Boolean(turn().aborted)}>
        <Text class="text-[11px] text-muted-foreground">{t("side_question.stopped")}</Text>
      </If>
      <If when={Boolean(turn().error)}>
        <View class="rounded-lg bg-destructive/10 px-2.5 py-1.5">
          <Text class="text-xs text-destructive">{turn().error}</Text>
        </View>
      </If>
    </View>
  );
}

export function SideQuestionPanel(props: UiContext) {
  const { store } = props;
  const side = () => store.currentSideQuestion();
  const input = signal("");
  let inputRef: InputRef | undefined;
  let scrollRef: ScrollRef | undefined;

  // Focus input whenever the side panel opens or receives a fresh quote.
  effect(() => {
    const state = side();
    if (!state?.open) return;
    void state.draftQuote;
    queueMicrotask(() => {
      inputRef?.focus();
    });
  });

  // Auto-scroll to bottom as new deltas arrive.
  effect(() => {
    const state = side();
    if (!state?.open) return;
    const count = state.turns.length;
    const last = state.turns[count - 1];
    void count;
    void last?.text.length;
    void last?.tools.length;
    queueMicrotask(() => {
      scrollRef?.scrollToEnd({ animated: false });
    });
  });

  // Esc closes the side question panel (interrupting first if running).
  effect(() => {
    if (!side()?.open) return;
    return keymap.bind(
      {
        escape: () => {
          store.closeSideQuestion();
        },
      },
      { when: "always", overFocused: true },
    );
  });

  const submit = () => {
    const state = side();
    if (!state || state.running) return;
    const text = input().trim();
    if (!text) return;
    if (store.sendSideQuestion(text)) {
      input.set("");
    }
  };

  return (
    <If when={Boolean(side()?.open)}>
      {() => {
        const state = () => side()!;
        return (
          <View
            testID="side-question-panel"
            style={FLOATING_GLASS_STYLE}
            class="mx-auto mb-2 w-full max-w-[752px] overflow-hidden rounded-2xl border border-border/90 bg-popover/96 shadow-2xl"
          >
            <View class="flex-row items-center justify-between gap-2 border-b border-border/80 px-3.5 py-2">
              <View class="min-w-0 flex-row items-center gap-2">
                <Icon name="message-square" size={13} color={token("primary")} />
                <Text class="text-xs font-semibold text-foreground">
                  {t("side_question.title")}
                </Text>
                <View class="rounded-full bg-muted px-2 py-0.5">
                  <Text class="text-[10px] text-muted-foreground">
                    {t("side_question.badge")}
                  </Text>
                </View>
              </View>
              <View class="flex-row items-center gap-1">
                <If when={state().running}>
                  <Button
                    testID="side-question-stop"
                    accessibilityLabel={t("side_question.stop")}
                    class="h-6 flex-row items-center gap-1 rounded-md border border-border px-2 hover:bg-accent"
                    onPress={() => store.interruptSideQuestion()}
                  >
                    <Icon name="square" size={10} color={token("destructive")} />
                    <Text class="text-[11px] text-foreground">{t("side_question.stop")}</Text>
                  </Button>
                </If>
                <Button
                  testID="side-question-close"
                  accessibilityLabel={t("side_question.close")}
                  class="h-6 w-6 items-center justify-center rounded-md hover:bg-accent"
                  onPress={() => store.closeSideQuestion()}
                >
                  <Icon name="x" size={13} color={token("muted-foreground")} />
                </Button>
              </View>
            </View>

            <Scroll
              ref={(node) => { scrollRef = node; }}
              class="max-h-72"
              fadingEdgeLength={{ start: 8, end: 12 }}
            >
              <View class="gap-3 p-3.5">
                <If when={state().turns.length === 0}>
                  <Text class="text-xs leading-5 text-muted-foreground">
                    {t("side_question.empty")}
                  </Text>
                </If>
                {state().turns.map((turn) => (
                  <SideTurnView {...props} turn={turn} />
                ))}
              </View>
            </Scroll>

            <View class="gap-2 border-t border-border/80 bg-background/70 px-3 py-2.5">
              <If when={Boolean(state().draftQuote)}>
                <View
                  testID="side-question-quote-chip"
                  class="flex-row items-start gap-2 rounded-lg border border-border/80 bg-muted/40 px-2.5 py-1.5"
                >
                  <Text class="min-w-0 flex-1 truncate font-mono text-[11px] text-muted-foreground">
                    {state().draftQuote}
                  </Text>
                  <Button
                    testID="side-question-clear-quote"
                    accessibilityLabel={t("side_question.clear_quote")}
                    class="h-4 w-4 shrink-0 items-center justify-center rounded hover:bg-accent"
                    onPress={() => store.clearSideQuestionQuote()}
                  >
                    <Icon name="x" size={10} color={token("muted-foreground")} />
                  </Button>
                </View>
              </If>

              <View class="flex-row items-center gap-2">
                <Input
                  ref={(node) => { inputRef = node; }}
                  testID="side-question-input"
                  value={input()}
                  placeholder={t("side_question.placeholder")}
                  onChange={({ value }) => input.set(value)}
                  onSubmit={submit}
                  class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-3 py-1.5 text-xs text-foreground placeholder:text-muted-foreground"
                />
                <Button
                  testID="side-question-send"
                  disabled={state().running || !input().trim()}
                  accessibilityLabel={t("side_question.send")}
                  class="h-8 shrink-0 flex-row items-center gap-1 rounded-(--radius) bg-primary px-3 hover:opacity-90 disabled:opacity-40"
                  onPress={submit}
                >
                  <Icon name="arrow-up" size={13} color={token("primary-foreground")} />
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("side_question.send")}
                  </Text>
                </Button>
              </View>
            </View>
          </View>
        );
      }}
    </If>
  );
}
