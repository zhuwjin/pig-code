import { Animated, createAnimatedValue, Easing, effect, linkedSignal, PanResponder, reduceMotion, Scroll, signal, Text, token, View } from "nsh";
import { Button, Checkbox, Collapsible, Dialog, Input, NumberInput, Radio, RadioGroup, Switch } from "nsh/base";
import { t } from "../../i18n";
import type { MessageKey } from "../../i18n";
import type { ModelConfig, ModelRegistryInfo, ProviderConfig } from "../../protocol";
import type { UiContext } from "../../ui-context";
import { Icon } from "../icon";
import { defaultReasoningParams, defaultWebSearchTool } from "./provider-presets";

const QUICK_LEVELS = ["disabled", "low", "medium", "high", "max"] as const;

const COMMON_LABELS: Record<string, MessageKey> = {
  none: "settings.models.reasoning.none",
  disabled: "settings.models.reasoning.none",
  enabled: "settings.models.reasoning.enabled",
  minimal: "settings.models.reasoning.minimal",
  low: "settings.models.reasoning.low",
  medium: "settings.models.reasoning.medium",
  high: "settings.models.reasoning.high",
  xhigh: "settings.models.reasoning.xhigh",
  max: "settings.models.reasoning.max",
};

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function CapabilityCheckbox(props: {
  testID: string;
  checked: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  return (
    <Checkbox
      testID={props.testID}
      checked={props.checked}
      onChange={({ checked }) => props.onChange(checked)}
      class="flex-row items-center gap-2"
      indicatorClass="h-4 w-4 items-center justify-center rounded border border-border checked:border-primary checked:bg-primary"
      indicator={props.checked
        ? <Icon testID={`${props.testID}-check`} name="check" size={12} color={token("primary-foreground")} />
        : null}
    >
      <Text class="text-xs text-foreground">{props.label}</Text>
    </Checkbox>
  );
}

type LevelDragState = {
  level: string;
  fromIndex: number;
  targetIndex: number;
  rowHeight: number;
};

function ReasoningLevelRow(props: {
  level: () => string;
  index: () => number;
  count: () => number;
  label: () => string;
  placeholder: () => string;
  dragState: () => LevelDragState | null;
  onLabelChange: (label: string) => void;
  onDragUpdate: (state: LevelDragState | null) => void;
  onReorderBy: (level: string, delta: number) => void;
  onDelete: (level: string) => void;
}) {
  const translateY = createAnimatedValue(0);
  const dragging = signal(false);
  let rowHeight = 40;
  let lastAnimatedOffset = 0;
  const clampDy = (dy: number) => {
    const minDy = -props.index() * rowHeight;
    const maxDy = (props.count() - 1 - props.index()) * rowHeight;
    return Math.max(minDy, Math.min(maxDy, dy));
  };
  const computeDelta = (dy: number) => Math.round(clampDy(dy) / Math.max(rowHeight, 24));
  effect(() => {
    const active = props.dragState();
    if (dragging()) return;
    if (!active) {
      if (lastAnimatedOffset !== 0) {
        lastAnimatedOffset = 0;
        translateY.stop();
        translateY.set(0);
      }
      return;
    }
    const idx = props.index();
    let targetOffset = 0;
    if (active.targetIndex > active.fromIndex && idx > active.fromIndex && idx <= active.targetIndex) {
      targetOffset = -active.rowHeight;
    } else if (active.targetIndex < active.fromIndex && idx >= active.targetIndex && idx < active.fromIndex) {
      targetOffset = active.rowHeight;
    }
    if (targetOffset === lastAnimatedOffset) return;
    lastAnimatedOffset = targetOffset;
    translateY.stop();
    if (reduceMotion()) {
      translateY.set(targetOffset);
    } else {
      Animated.timing(translateY, {
        toValue: targetOffset,
        duration: 150,
        easing: Easing.out(Easing.cubic),
      }).start();
    }
  });
  const pan = PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onMoveShouldSetPanResponder: (_, gesture) => Math.abs(gesture.dy) > 2 && Math.abs(gesture.dy) > Math.abs(gesture.dx),
    onPanResponderGrant: () => {
      const fromIndex = props.index();
      dragging.set(true);
      lastAnimatedOffset = 0;
      translateY.stop();
      translateY.set(0);
      props.onDragUpdate({
        level: props.level(),
        fromIndex,
        targetIndex: fromIndex,
        rowHeight,
      });
    },
    onPanResponderMove: (_, gesture) => {
      const clamped = clampDy(gesture.dy);
      translateY.stop();
      translateY.set(clamped);
      const fromIndex = props.index();
      const targetIndex = Math.max(0, Math.min(props.count() - 1, fromIndex + computeDelta(gesture.dy)));
      const current = props.dragState();
      if (!current || current.targetIndex !== targetIndex || current.rowHeight !== rowHeight) {
        props.onDragUpdate({
          level: props.level(),
          fromIndex,
          targetIndex,
          rowHeight,
        });
      }
    },
    onPanResponderRelease: (_, gesture) => {
      const delta = computeDelta(gesture.dy);
      translateY.stop();
      translateY.set(0);
      lastAnimatedOffset = 0;
      dragging.set(false);
      props.onDragUpdate(null);
      if (delta !== 0) props.onReorderBy(props.level(), delta);
    },
    onPanResponderTerminate: () => {
      translateY.stop();
      translateY.set(0);
      lastAnimatedOffset = 0;
      dragging.set(false);
      props.onDragUpdate(null);
    },
  });
  return (
    <View
      testID={`level-row-${props.level()}`}
      onLayout={({ bounds }) => { if (bounds.size.height > 0) rowHeight = bounds.size.height; }}
      class={dragging()
        ? "relative z-20 flex-row items-center gap-2 rounded-(--radius) bg-accent px-2 py-1.5 opacity-95 shadow-lg"
        : `relative z-0 flex-row items-center gap-2 px-2 py-1.5 ${props.index() > 0 ? "border-t border-border/60" : ""}`}
      style={{ transform: [{ translateY }] }}
    >
      <View
        testID={`drag-level-${props.level()}`}
        accessibilityLabel={t("settings.models.drag_level", { level: props.level() })}
        class={dragging()
          ? "h-6 w-6 shrink-0 cursor-grabbing items-center justify-center rounded bg-accent"
          : "h-6 w-6 shrink-0 cursor-grab items-center justify-center rounded hover:bg-accent"}
        {...pan.panHandlers}
      >
        <Icon name="grip-vertical" size={14} color={token("muted-foreground")} />
      </View>
      <Text class="w-24 shrink-0 rounded bg-muted px-2 py-1 font-mono text-xs text-foreground">
        {props.level()}
      </Text>
      <Input
        testID={`level-label-${props.level()}`}
        accessibilityLabel={t("settings.models.level_label_input", { level: props.level() })}
        value={props.label()}
        placeholder={props.placeholder()}
        onChange={({ value: text }) => props.onLabelChange(text)}
        class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1 selection:bg-foreground text-xs text-foreground placeholder:text-muted-foreground/60"
      />
      <Button
        testID={`del-level-${props.level()}`}
        accessibilityLabel={t("settings.models.delete_level", { level: props.level() })}
        class="h-6 w-6 items-center justify-center rounded hover:bg-destructive/15"
        onPress={() => props.onDelete(props.level())}
      >
        <Icon name="x" size={12} color={token("muted-foreground")} />
      </Button>
    </View>
  );
}

export function ModelEditor(props: UiContext & {
  provider: ProviderConfig;
  model?: ModelConfig;
  onClose: () => void;
}) {
  const id = linkedSignal(() => props.model?.id ?? "");
  const name = linkedSignal(() => props.model?.name ?? "");
  const contextWindow = linkedSignal(() => props.model?.context_window ?? 128000);
  const maxOutput = linkedSignal(() => props.model?.max_output_tokens ?? 8192);
  const enabled = linkedSignal(() => props.model?.enabled ?? true);
  const advanced = linkedSignal(() => {
    void props.model;
    return false;
  });
  const inputImage = linkedSignal(() => props.model?.input_image ?? false);
  const inputPdf = linkedSignal(() => props.model?.input_pdf ?? false);
  const capStructured = linkedSignal(() => Boolean(props.model?.cap_structured));
  const capStrictTools = linkedSignal(() => Boolean(props.model?.cap_strict_tools));
  const capWebSearch = linkedSignal(() => Boolean(props.model?.cap_web_search));
  const webSearchJson = linkedSignal(() =>
    props.model?.web_search_tool ? JSON.stringify(props.model.web_search_tool, null, 2) : ""
  );
  const levels = linkedSignal<string[]>(() => [...(props.model?.reasoning_levels ?? [])]);
  const labels = linkedSignal<Record<string, string>>(() => ({ ...(props.model?.reasoning_labels ?? {}) }));
  const defaultLevel = linkedSignal(() => props.model?.default_reasoning_level ?? "");
  const paramsJson = linkedSignal(() => JSON.stringify(props.model?.reasoning_params ?? {}, null, 2));
  const newLevel = linkedSignal(() => {
    void props.model;
    return "";
  });
  const newLabel = linkedSignal(() => {
    void props.model;
    return "";
  });
  const error = linkedSignal(() => {
    void props.model;
    return "";
  });
  const lookupState = linkedSignal<"idle" | "pending" | "notfound">(() => {
    void props.model;
    return "idle";
  });
  let lookedUpId = "";
  let lookupOverwrite = false;
  const initialize = () => {
    const model = props.model;
    id.set(model?.id ?? "");
    name.set(model?.name ?? "");
    contextWindow.set(model?.context_window ?? 128000);
    maxOutput.set(model?.max_output_tokens ?? 8192);
    enabled.set(model?.enabled ?? true);
    advanced.set(false);
    inputImage.set(model?.input_image ?? false);
    inputPdf.set(model?.input_pdf ?? false);
    capStructured.set(Boolean(model?.cap_structured));
    capStrictTools.set(Boolean(model?.cap_strict_tools));
    capWebSearch.set(Boolean(model?.cap_web_search));
    webSearchJson.set(model?.web_search_tool ? JSON.stringify(model.web_search_tool, null, 2) : "");
    levels.set([...(model?.reasoning_levels ?? [])]);
    labels.set({ ...(model?.reasoning_labels ?? {}) });
    defaultLevel.set(model?.default_reasoning_level ?? "");
    paramsJson.set(JSON.stringify(model?.reasoning_params ?? {}, null, 2));
    newLevel.set("");
    newLabel.set("");
    error.set("");
    lookupState.set("idle");
    lookedUpId = "";
    lookupOverwrite = false;
  };
  effect(() => {
    void props.model;
    lookedUpId = "";
    lookupOverwrite = false;
  });
  const lookup = (overwrite = false) => {
    const modelId = id().trim();
    if (!modelId || (!overwrite && lookedUpId === modelId)) return;
    lookedUpId = modelId;
    lookupOverwrite = overwrite;
    lookupState.set("pending");
    props.store.lookupModel(modelId);
  };
  effect(() => {
    if (lookupState() !== "pending" || !lookedUpId || id().trim() !== lookedUpId) return;
    const targetId = lookedUpId;
    const overwrite = lookupOverwrite;
    const info = props.store.modelInfo()[targetId];
    if (info === undefined) return;
    queueMicrotask(() => {
      if (lookupState() !== "pending" || lookedUpId !== targetId || id().trim() !== targetId) return;
      if (info === null) {
        lookedUpId = "";
        lookupState.set("notfound");
        return;
      }
      applyInfo(info, overwrite);
      lookupState.set("idle");
    });
  });
  const applyInfo = (info: ModelRegistryInfo, overwrite: boolean) => {
    const context = info.context ?? info.input;
    if (overwrite || context != null) contextWindow.set(context ?? 128000);
    if (overwrite || info.output != null) maxOutput.set(info.output ?? 8192);
    if (overwrite || info.reasoning_levels.length > 0) {
      const nextLevels = [...info.reasoning_levels];
      const nextLabels = Object.fromEntries(Object.entries(labels()).filter(([level]) => nextLevels.includes(level)));
      for (const level of nextLevels) {
        if (COMMON_LABELS[level]) nextLabels[level] = t(COMMON_LABELS[level]);
      }
      labels.set(nextLabels);
      levels.set(nextLevels);
      if (defaultLevel() && !nextLevels.includes(defaultLevel())) defaultLevel.set("");
    }
    let untouched = true;
    try {
      const parsed: unknown = paramsJson().trim() ? JSON.parse(paramsJson()) : {};
      untouched = isObject(parsed) && Object.keys(parsed).length === 0;
    } catch {
      untouched = true;
    }
    if (overwrite || untouched) {
      paramsJson.set(JSON.stringify(defaultReasoningParams(info.reasoning_levels, props.provider.api_format), null, 2));
      if (info.reasoning_levels.length > 0) advanced.set(true);
    }
    if (overwrite || info.input_modalities.length > 0) {
      inputImage.set(info.input_modalities.includes("image"));
      inputPdf.set(info.input_modalities.includes("pdf"));
    }
    if (overwrite || info.structured_output != null) capStructured.set(info.structured_output ?? false);
    if (overwrite || info.strict_tools != null) capStrictTools.set(info.strict_tools ?? false);
  };
  const defaultSearchDef = defaultWebSearchTool(props.provider.api_format);
  const defaultWebSearchJson = defaultSearchDef ? JSON.stringify(defaultSearchDef, null, 2) : "";
  const availableQuickLevels = () => QUICK_LEVELS.filter((level) => !levels().includes(level));
  const ensureLevelParam = (level: string) => {
    try {
      const parsed: unknown = paramsJson().trim() ? JSON.parse(paramsJson()) : {};
      if (isObject(parsed) && parsed[level] === undefined) {
        parsed[level] = defaultReasoningParams([level], props.provider.api_format)[level];
        paramsJson.set(JSON.stringify(parsed, null, 2));
      }
    } catch {
      // Keep the existing JSON visible so the validation error can be fixed.
    }
  };
  const insertLevel = (rawLevel: string, rawLabel?: string) => {
    const level = rawLevel.trim();
    if (!level) return;
    const explicitLabel = rawLabel?.trim() ?? "";
    const resolvedLabel = explicitLabel || (COMMON_LABELS[level] ? t(COMMON_LABELS[level]) : "");
    if (!levels().includes(level)) levels.update((items) => [...items, level]);
    labels.update((items) => {
      const next = { ...items };
      if (resolvedLabel) next[level] = resolvedLabel;
      else if (explicitLabel === "" && rawLabel !== undefined) delete next[level];
      return next;
    });
    ensureLevelParam(level);
  };
  const setLevelLabel = (level: string, label: string) => {
    labels.update((items) => {
      const next = { ...items };
      if (label.trim()) next[level] = label;
      else delete next[level];
      return next;
    });
  };
  const dragState = signal<LevelDragState | null>(null);
  const reorderLevelBy = (level: string, delta: number) => {
    if (delta === 0) return;
    levels.update((items) => {
      const index = items.indexOf(level);
      if (index < 0) return items;
      const target = Math.max(0, Math.min(items.length - 1, index + delta));
      if (target === index) return items;
      const next = [...items];
      const [moved] = next.splice(index, 1);
      next.splice(target, 0, moved);
      return next;
    });
  };
  const removeLevel = (level: string) => {
    levels.update((items) => items.filter((item) => item !== level));
    labels.update((items) => {
      const next = { ...items };
      delete next[level];
      return next;
    });
    if (defaultLevel() === level) defaultLevel.set("");
    try {
      const parsed: unknown = paramsJson().trim() ? JSON.parse(paramsJson()) : {};
      if (isObject(parsed) && Object.prototype.hasOwnProperty.call(parsed, level)) {
        delete parsed[level];
        paramsJson.set(JSON.stringify(parsed, null, 2));
      }
    } catch {
      // Keep the existing JSON visible so the validation error can be fixed.
    }
  };
  const addLevel = () => {
    const level = newLevel().trim();
    if (!level) return;
    insertLevel(level, newLabel());
    newLevel.set("");
    newLabel.set("");
  };
  const save = () => {
    const modelId = id().trim();
    const context = Number(contextWindow());
    const output = Number(maxOutput());
    if (!modelId) {
      error.set(t("settings.models.error.id_required"));
      return;
    }
    if (props.model?.id !== modelId && props.provider.models.some((item) => item.id === modelId)) {
      error.set(t("settings.models.error.id_exists"));
      return;
    }
    if (!Number.isSafeInteger(context) || context <= 0 || !Number.isSafeInteger(output) || output <= 0) {
      error.set(t("settings.models.error.positive_integers"));
      return;
    }
    if (defaultLevel() && !levels().includes(defaultLevel())) {
      error.set(t("settings.models.error.default_level"));
      return;
    }
    let reasoningParams: Record<string, unknown>;
    try {
      const parsed: unknown = paramsJson().trim() ? JSON.parse(paramsJson()) : {};
      if (!isObject(parsed)) throw new Error("not object");
      reasoningParams = parsed;
    } catch {
      error.set(t("settings.models.error.params_json"));
      return;
    }
    let webSearchTool: unknown = props.model?.web_search_tool ?? null;
    if (props.provider.api_format !== "OpenAiChat") {
      const raw = webSearchJson().trim();
      if (raw) {
        try {
          webSearchTool = JSON.parse(raw);
        } catch {
          error.set(t("settings.models.error.web_search_json"));
          return;
        }
      } else {
        webSearchTool = null;
      }
    }
    const model: ModelConfig = {
      ...(props.model ?? {}),
      id: modelId,
      name: name().trim() || null,
      enabled: enabled(),
      context_window: context,
      max_output_tokens: output,
      input_image: inputImage(),
      input_pdf: inputPdf(),
      cap_structured: capStructured(),
      cap_strict_tools: capStrictTools(),
      cap_web_search: capWebSearch(),
      web_search_tool: webSearchTool,
      reasoning_levels: [...levels()],
      default_reasoning_level: defaultLevel() || null,
      reasoning_labels: { ...labels() },
      reasoning_params: reasoningParams,
      parallel_tool_calls: props.model?.parallel_tool_calls ?? true,
    };
    if (props.store.upsertModel(props.provider.id, model, props.model?.id)) props.onClose();
    else error.set(props.store.globalError() || t("settings.models.error.save_failed"));
  };
  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-black/30"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      testID="model-editor"
      class="m-auto max-h-[640px] w-[560px] max-w-[90%] gap-3 rounded-xl border border-border bg-popover p-4 shadow-xl"
    >
        <View class="flex-row items-center">
          <Text class="flex-1 text-lg font-semibold text-foreground">{t(props.model ? "settings.models.dialog.edit_title" : "settings.models.dialog.add_title")}</Text>
          <Button testID="model-dialog-close" accessibilityLabel={t("settings.models.dialog.close_label")} class="rounded-(--radius) px-2 py-1 hover:bg-muted" onPress={props.onClose}>
            <Text class="text-sm text-muted-foreground">{t("common.close")}</Text>
          </Button>
        </View>
        <Scroll class="-mr-4 max-h-[520px] pr-4">
          <View class="gap-3 pr-2">
            <View class="gap-1">
              <View class="flex-row items-center gap-2">
                <Text class="text-xs text-muted-foreground">{t("settings.models.field.id")}</Text>
                <If when={lookupState() === "pending"}><Text class="text-xs text-muted-foreground">{t("settings.models.lookup.pending")}</Text></If>
                <If when={lookupState() === "notfound"}><Text class="text-xs" style={{ color: token("warning") }}>{t("settings.models.lookup.not_found")}</Text></If>
                <If when={lookupState() === "idle"}><Text class="text-[10px] text-muted-foreground">{t("settings.models.lookup.hint")}</Text></If>
              </View>
              <Input
                testID="model-id"
                value={id()}
                onChange={({ value: text }) => id.set(text)}
                onSubmit={() => lookup()}
                onBlur={() => lookup()}
                placeholder="deepseek-flash"
                class="rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground font-mono text-sm text-foreground"
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("settings.models.field.display_name")}</Text>
              <Input testID="model-name" value={name()} onChange={({ value: text }) => name.set(text)} placeholder="DeepSeek Flash" class="rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground text-sm text-foreground" />
            </View>
            <View class="flex-row gap-3">
              <View class="flex-1 gap-1">
                <Text class="text-xs text-muted-foreground">{t("settings.models.field.context_window")}</Text>
                <NumberInput
                  testID="model-context"
                  value={contextWindow()}
                  min={1}
                  onChange={({ value }) => { if (value !== null) contextWindow.set(value); }}
                  accessibilityLabel={t("settings.models.field.context_window")}
                  class="flex-row rounded-(--radius) border border-border bg-background px-2 py-1"
                  inputClass="flex-1 font-mono text-sm text-foreground"
                  decrementButton={<Text class="px-2 text-sm text-muted-foreground">−</Text>}
                  incrementButton={<Text class="px-2 text-sm text-muted-foreground">+</Text>}
                />
              </View>
              <View class="flex-1 gap-1">
                <Text class="text-xs text-muted-foreground">{t("settings.models.field.max_output")}</Text>
                <NumberInput
                  testID="model-max-output"
                  value={maxOutput()}
                  min={1}
                  onChange={({ value }) => { if (value !== null) maxOutput.set(value); }}
                  accessibilityLabel={t("settings.models.field.max_output")}
                  class="flex-row rounded-(--radius) border border-border bg-background px-2 py-1"
                  inputClass="flex-1 font-mono text-sm text-foreground"
                  decrementButton={<Text class="px-2 text-sm text-muted-foreground">−</Text>}
                  incrementButton={<Text class="px-2 text-sm text-muted-foreground">+</Text>}
                />
              </View>
            </View>
            <View class="flex-row items-center gap-2">
              <Text class="flex-1 text-sm text-foreground">{t("settings.models.field.enabled")}</Text>
              <Switch
                testID="model-enabled"
                checked={enabled()}
                onChange={({ checked }) => enabled.set(checked)}
                trackClass="h-5 w-9 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
              />
            </View>
            <Collapsible open={advanced()} reveal content={
              <View class="gap-3">
                <View class="flex-row flex-wrap gap-3">
                  <CapabilityCheckbox testID="model-vision" checked={inputImage()} onChange={(checked) => inputImage.set(checked)} label={t("settings.models.field.input_image")} />
                  <CapabilityCheckbox testID="model-pdf" checked={inputPdf()} onChange={(checked) => inputPdf.set(checked)} label={t("settings.models.field.input_pdf")} />
                </View>
                <View class="flex-row flex-wrap gap-3">
                  <CapabilityCheckbox testID="cap-structured" checked={capStructured()} onChange={(checked) => capStructured.set(checked)} label={t("settings.models.field.structured_output")} />
                  <CapabilityCheckbox testID="cap-strict-tools" checked={capStrictTools()} onChange={(checked) => capStrictTools.set(checked)} label={t("settings.models.field.strict_tools")} />
                </View>
                <If when={props.provider.api_format !== "OpenAiChat"}>
                  <CapabilityCheckbox testID="cap-web-search" checked={capWebSearch()} onChange={(checked) => capWebSearch.set(checked)} label={t("settings.models.field.web_search")} />
                  <View class="gap-1.5">
                    <View class="flex-row items-center gap-2">
                      <Text class="text-xs text-muted-foreground">{t("settings.models.field.web_search_definition")}</Text>
                      <If when={!webSearchJson().trim() && Boolean(defaultWebSearchJson)}>
                        <Text class="text-[10px] text-muted-foreground">{t("settings.models.field.web_search_default_hint")}</Text>
                      </If>
                      <View class="flex-1" />
                      <If when={!webSearchJson().trim() && Boolean(defaultWebSearchJson)}>
                        <Button
                          testID="web-search-fill-default"
                          class="rounded px-1.5 py-0.5 hover:bg-accent"
                          onPress={() => webSearchJson.set(defaultWebSearchJson)}
                        >
                          <Text class="text-[11px] text-muted-foreground">{t("settings.models.action.fill_default")}</Text>
                        </Button>
                      </If>
                      <If when={Boolean(webSearchJson().trim())}>
                        <Button
                          testID="web-search-reset-default"
                          class="rounded px-1.5 py-0.5 hover:bg-accent"
                          onPress={() => webSearchJson.set("")}
                        >
                          <Text class="text-[11px] text-muted-foreground">{t("settings.models.action.use_default")}</Text>
                        </Button>
                      </If>
                    </View>
                    <Input
                      testID="web-search-json"
                      multiline
                      value={webSearchJson()}
                      placeholder={defaultWebSearchJson}
                      onChange={({ value: text }) => webSearchJson.set(text)}
                      class="min-h-20 rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground font-mono text-xs text-foreground placeholder:text-muted-foreground/60"
                    />
                  </View>
                </If>
                <If when={props.provider.api_format === "OpenAiChat"}>
                  <Text testID="web-search-local-hint" class="text-xs text-muted-foreground">{t("settings.models.field.web_search_local_hint")}</Text>
                </If>
                <View class="gap-2">
                  <View class="flex-row items-center gap-2">
                    <Text class="text-xs text-muted-foreground">{t("settings.models.field.reasoning_levels")}</Text>
                    <View class="flex-1" />
                    <If when={availableQuickLevels().length > 0}>
                      <View class="flex-row flex-wrap items-center gap-1">
                        <Each of={availableQuickLevels()} key={(level) => level}>
                          {(level) => (
                            <Button
                              testID={`quick-add-level-${level()}`}
                              accessibilityLabel={t("settings.models.quick_add_level", { level: level() })}
                              class="flex-row items-center gap-0.5 rounded-full border border-border px-2 py-0.5 hover:bg-accent"
                              onPress={() => insertLevel(level())}
                            >
                              <Icon name="plus" size={10} color={token("muted-foreground")} />
                              <Text class="text-[11px] text-muted-foreground">
                                {COMMON_LABELS[level()] ? t(COMMON_LABELS[level()]) : level()}
                              </Text>
                            </Button>
                          )}
                        </Each>
                      </View>
                    </If>
                  </View>
                  <If when={levels().length > 0}>
                    <View class="rounded-(--radius) border border-border bg-background/50">
                      <Each of={levels()} key={(level) => level}>
                        {(level, index) => (
                          <ReasoningLevelRow
                            level={level}
                            index={index}
                            count={() => levels().length}
                            label={() => labels()[level()] ?? ""}
                            placeholder={() => (COMMON_LABELS[level()] ? t(COMMON_LABELS[level()]) : level())}
                            dragState={dragState}
                            onLabelChange={(text) => setLevelLabel(level(), text)}
                            onDragUpdate={(next) => dragState.set(next)}
                            onReorderBy={reorderLevelBy}
                            onDelete={removeLevel}
                          />
                        )}
                      </Each>
                    </View>
                  </If>
                  <View class="flex-row items-center gap-2">
                    <View class="min-w-0 flex-1">
                      <Input
                        testID="model-reasoning"
                        value={newLevel()}
                        onChange={({ value: text }) => newLevel.set(text)}
                        onSubmit={addLevel}
                        placeholder={t("settings.models.field.level_placeholder")}
                        class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 selection:bg-foreground font-mono text-xs text-foreground"
                      />
                    </View>
                    <View class="min-w-0 flex-1">
                      <Input
                        testID="model-reasoning-label"
                        value={newLabel()}
                        onChange={({ value: text }) => newLabel.set(text)}
                        onSubmit={addLevel}
                        placeholder={t("settings.models.field.label_placeholder")}
                        class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 selection:bg-foreground text-xs text-foreground"
                      />
                    </View>
                    <Button
                      testID="add-level"
                      disabled={!newLevel().trim()}
                      class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-40"
                      onPress={addLevel}
                    >
                      <Icon name="plus" size={12} color={token("foreground")} />
                      <Text class="text-xs text-foreground">{t("settings.models.action.add_level")}</Text>
                    </Button>
                  </View>
                </View>
                <View class="gap-1">
                  <Text class="text-xs text-muted-foreground">{t("settings.models.field.default_level")}</Text>
                  <RadioGroup class="flex-row flex-wrap gap-1">
                    <Radio testID="default-level-unset" checked={!defaultLevel()} onChange={() => defaultLevel.set("")} class="rounded-full px-2 py-0.5 hover:bg-accent selected:bg-accent">
                      <Text class="text-xs text-foreground">{t("settings.models.field.default_level_unset")}</Text>
                    </Radio>
                    <Each of={levels()} key={(level) => level}>
                      {(level) => (
                        <Radio testID={`default-level-${level()}`} checked={defaultLevel() === level()} onChange={() => defaultLevel.set(level())} class="rounded-full px-2 py-0.5 hover:bg-accent selected:bg-accent">
                          <Text class="text-xs text-foreground">{labels()[level()] || level()}</Text>
                        </Radio>
                      )}
                    </Each>
                  </RadioGroup>
                </View>
                <View class="gap-1">
                  <Text class="text-xs text-muted-foreground">{t("settings.models.field.params_json")}</Text>
                  <Input testID="model-params-json" multiline value={paramsJson()} onChange={({ value: text }) => paramsJson.set(text)} class="min-h-24 rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground font-mono text-xs text-foreground" />
                </View>
              </View>
            }>
              <Button testID="advanced-toggle" class="flex-row items-center gap-2 rounded-(--radius) py-1 hover:bg-muted" onPress={() => advanced.update((open) => !open)}>
                <Icon name="chevron-down" class={advanced() ? undefined : "-rotate-90"} size={14} />
                <Text class="text-sm text-foreground">{t("settings.models.field.advanced")}</Text>
              </Button>
            </Collapsible>
            <If when={error()}><Text style={{ userSelect: "text" }} class="text-xs leading-5 text-destructive">{error()}</Text></If>
          </View>
        </Scroll>
        <View class="flex-row items-center gap-2">
          <Button testID="model-reset" disabled={!props.model} class="rounded-(--radius) px-2 py-1.5 hover:bg-muted disabled:opacity-30" onPress={() => { initialize(); lookup(true); }}>
            <Text class="text-xs text-muted-foreground">{t("settings.models.action.reset")}</Text>
          </Button>
          <View class="flex-1" />
          <Button testID="model-cancel" class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-muted" onPress={props.onClose}>
            <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
          </Button>
          <Button testID="model-save" class="rounded-(--radius) bg-primary px-3 py-1.5" onPress={save}>
            <Text class="text-xs text-primary-foreground">{t("settings.models.action.save")}</Text>
          </Button>
        </View>
    </Dialog>
  );
}
