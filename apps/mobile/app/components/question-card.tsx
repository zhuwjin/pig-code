import { Scroll, Text, View, computed, linkedSignal, token } from "nsh";
import { Button, Checkbox, Input, Radio, RadioGroup } from "nsh/base";
import { t, type PendingQuestion, type QuestionOption } from "../../../../packages/client-core";
import type { MobileAppController } from "../connection";
import { Icon } from "./icon";

function isAnswered(selected: string[], other: string): boolean {
  return selected.length > 0 || other.trim().length > 0;
}

const OPTION_ROW_CLASS =
  "group flex-row items-center gap-3 rounded-xl border border-border bg-background/70 px-3 py-2.5 checked:border-primary checked:bg-primary/10";

function OptionContent(props: { option: () => QuestionOption }) {
  return (
    <View class="min-w-0 flex-1 gap-0.5">
      <Text class="text-sm font-medium text-foreground">{props.option().label}</Text>
      <If when={Boolean(props.option().description)}>
        <Text class="text-xs leading-5 text-muted-foreground">{props.option().description}</Text>
      </If>
    </View>
  );
}

/**
 * Full multi-question interactive card matching Desktop's `QuestionCard` semantics:
 * - Multi-page navigation (Previous / Next / Submit)
 * - Single-select (Radio) and multi-select (Checkbox) options with descriptions
 * - Optional custom text answer per question
 * - Skip current question preserves answers from other questions; submits `null` only when all questions are empty
 */
export function MobileQuestionCard(props: {
  controller: MobileAppController;
  sessionId: string;
  question: PendingQuestion;
  botName?: string;
  compact?: boolean;
}) {
  const { controller, sessionId } = props;
  const { store } = controller;

  const requestId = computed(() => props.question.requestId);
  const page = linkedSignal(() => {
    void requestId();
    return 0;
  });
  const selections = linkedSignal<string[][]>(() => {
    void requestId();
    return [];
  });
  const others = linkedSignal<string[]>(() => {
    void requestId();
    return [];
  });

  const total = () => props.question.questions.length;
  const current = () =>
    props.question.questions[Math.min(page(), Math.max(0, total() - 1))];

  const options = (): QuestionOption[] => {
    const q = current();
    if (!q) return [];
    const seen = new Set<string>();
    return q.options.filter((opt) => {
      if (seen.has(opt.label)) return false;
      seen.add(opt.label);
      return true;
    });
  };

  const selected = () => selections()[page()] ?? [];
  const other = () => others()[page()] ?? "";
  const canContinue = () => (current() ? isAnswered(selected(), other()) : false);
  const isLast = () => page() + 1 >= total();

  const toggle = (label: string) => {
    const index = page();
    const q = current();
    if (!q) return;
    controller.hapticSelect();
    const prev = selections()[index] ?? [];
    const next = q.multi_select
      ? prev.includes(label)
        ? prev.filter((item) => item !== label)
        : [...prev, label]
      : [label];
    selections.update((all) => {
      const copy = [...all];
      copy[index] = next;
      return copy;
    });
  };

  const collectAnswers = (
    nextSelections: string[][] = selections(),
    nextOthers: string[] = others(),
  ): string[][] =>
    props.question.questions.map((_, index) => {
      const labels = [...(nextSelections[index] ?? [])];
      const custom = (nextOthers[index] ?? "").trim();
      if (custom) labels.push(custom);
      return labels;
    });

  const submitAnswers = (answers: string[][] | null) => {
    controller.hapticNotify(answers ? "success" : "warning");
    store.answerQuestionForSession(sessionId, answers);
  };

  const handleAdvance = () => {
    if (!canContinue()) return;
    if (!isLast()) {
      controller.hapticSelect();
      page.update((p) => p + 1);
      return;
    }
    submitAnswers(collectAnswers());
  };

  const handleSkipCurrent = () => {
    const index = page();
    const nextSelections = [...selections()];
    nextSelections[index] = [];
    const nextOthers = [...others()];
    nextOthers[index] = "";
    selections.set(nextSelections);
    others.set(nextOthers);
    if (!isLast()) {
      controller.hapticSelect();
      page.set(index + 1);
      return;
    }
    const answers = collectAnswers(nextSelections, nextOthers);
    if (answers.some((labels) => labels.length > 0)) {
      submitAnswers(answers);
    } else {
      submitAnswers(null);
    }
  };

  const padX = props.compact ? "" : "px-3.5";

  return (
    <View
      testID={`mobile-question-card-${props.question.requestId}`}
      class={props.compact
        ? "gap-2.5"
        : "mx-3 mb-2 gap-3 rounded-2xl border border-info/40 bg-card py-3.5 shadow-sm"}
    >
      <If when={Boolean(props.question.awaitingDispatcher)}>
        <View class={`rounded-xl border border-primary/30 bg-primary/10 px-3 py-2 ${props.compact ? "" : "mx-3.5"}`}>
          <Text class="text-xs text-foreground">
            {t("question.awaiting_dispatcher", {
              bot:
                props.question.dispatchProvenance?.origin_bot_name
                ?? props.question.dispatchProvenance?.origin_bot_id
                ?? "Bot",
            })}
          </Text>
        </View>
      </If>

      <If when={!props.question.awaitingDispatcher && Boolean(props.question.escalatedReason)}>
        <View class={`rounded-xl border border-info/30 bg-info/10 px-3 py-2 ${props.compact ? "" : "mx-3.5"}`}>
          <Text class="text-xs text-foreground">
            {t("question.escalated_by_bot", {
              bot:
                props.question.dispatchProvenance?.origin_bot_name
                ?? props.question.dispatchProvenance?.origin_bot_id
                ?? "Bot",
              reason: props.question.escalatedReason!,
            })}
          </Text>
        </View>
      </If>

      <If when={Boolean(current())}>
        {() => {
          const q = () => current()!;
          return (
            <View class="gap-2.5">
              {/* Header & Progress */}
              <View class={`gap-1 ${padX}`}>
                <View class="flex-row items-center gap-1.5">
                  <Icon name="message-circle-question-mark" size={14} color={token("info")} />
                  <Text class="text-xs font-medium text-muted-foreground">
                    {`${props.botName ? `${props.botName} · ` : ""}${t("question.progress", { current: page() + 1, total: total() })}${q().header ? ` · ${q().header}` : ""}`}
                  </Text>
                </View>
                <Text class="text-sm font-semibold leading-5 text-foreground">{q().question}</Text>
                <If when={Boolean(q().multi_select)}>
                  <Text class="text-xs text-muted-foreground">{t("question.multi_hint")}</Text>
                </If>
              </View>

              {/* Scrollable options list */}
              <Scroll class="max-h-48" bounces={false}>
                <View class={`gap-2 ${padX}`}>
                  <If when={Boolean(q().multi_select)}>
                    <View class="gap-2">
                      <Each of={options()} key={(opt) => opt.label}>
                        {(opt, idx) => (
                          <Checkbox
                            testID={`mobile-question-opt-${page()}-${idx()}`}
                            checked={selected().includes(opt().label)}
                            class={OPTION_ROW_CLASS}
                            indicatorClass="group size-4 shrink-0 items-center justify-center rounded border border-muted-foreground checked:border-primary checked:bg-primary"
                            indicator={<Text class="hidden text-[10px] leading-3 text-primary-foreground group-checked:flex">✓</Text>}
                            onChange={() => toggle(opt().label)}
                          >
                            <OptionContent option={opt} />
                          </Checkbox>
                        )}
                      </Each>
                    </View>
                  </If>

                  <If when={!q().multi_select}>
                    <RadioGroup class="gap-2">
                      <Each of={options()} key={(opt) => opt.label}>
                        {(opt, idx) => (
                          <Radio
                            testID={`mobile-question-opt-${page()}-${idx()}`}
                            checked={selected().includes(opt().label)}
                            class={OPTION_ROW_CLASS}
                            onChange={() => toggle(opt().label)}
                          >
                            <View
                              class="shrink-0 border-muted-foreground group-checked:border-primary"
                              style={{
                                width: 14,
                                height: 14,
                                borderRadius: 7,
                                borderWidth: 1,
                                alignItems: "center",
                                justifyContent: "center",
                              }}
                            >
                              <View
                                class="opacity-0 scale-50 group-checked:opacity-100 group-checked:scale-100 group-checked:bg-primary"
                                style={{ width: 6, height: 6, borderRadius: 3 }}
                              />
                            </View>
                            <OptionContent option={opt} />
                          </Radio>
                        )}
                      </Each>
                    </RadioGroup>
                  </If>
                </View>
              </Scroll>

              {/* Custom Answer Input */}
              <View class={padX}>
                <Input
                  testID={`mobile-question-other-${page()}`}
                  value={other()}
                  placeholder={t("question.other_placeholder")}
                  onChange={({ value }) => {
                    const index = page();
                    others.update((all) => {
                      const copy = [...all];
                      copy[index] = value;
                      return copy;
                    });
                  }}
                  class="rounded-xl border border-border bg-background px-3 py-2 text-xs text-foreground"
                />
              </View>

              {/* Footer Actions */}
              <View class={`flex-row items-center justify-between gap-2 pt-0.5 ${padX}`}>
                <View class="flex-row items-center gap-2">
                  <If when={page() > 0}>
                    <Button
                      testID="mobile-question-prev"
                      class="rounded-xl border border-border bg-background px-3 py-2"
                      onPress={() => {
                        controller.hapticSelect();
                        page.update((p) => Math.max(0, p - 1));
                      }}
                    >
                      <Text class="text-xs font-medium text-foreground">{t("question.previous")}</Text>
                    </Button>
                  </If>
                  <Button
                    testID="mobile-question-skip"
                    class="rounded-xl border border-border px-3 py-2"
                    onPress={handleSkipCurrent}
                  >
                    <Text class="text-xs text-muted-foreground">
                      {total() > 1 ? t("question.skip_current") : t("question.skip")}
                    </Text>
                  </Button>
                </View>

                <Button
                  testID="mobile-question-next"
                  disabled={!canContinue()}
                  class="rounded-xl bg-primary px-4 py-2 disabled:opacity-40"
                  onPress={handleAdvance}
                >
                  <Text class="text-xs font-medium text-primary-foreground">
                    {isLast() ? t("question.submit") : t("question.next")}
                  </Text>
                </Button>
              </View>
            </View>
          );
        }}
      </If>
    </View>
  );
}
