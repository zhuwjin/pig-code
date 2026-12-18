import { Scroll, Text, View, colorScheme, safeArea, signal, token } from "nsh";
import { Button, Input, Sheet } from "nsh/base";
import {
  BUILTIN_THEMES,
  t,
  themePreviewColor,
  type ThemeDefinition,
} from "../../../../packages/client-core";
import type { MobileAppController } from "../connection";
import { Icon } from "./icon";
import { SegmentedControl, SheetHeader } from "./ui";

type ThemeFilter = "all" | "light" | "dark";

function previewModeFor(theme: ThemeDefinition): "light" | "dark" {
  return theme.mode ?? (colorScheme() === "dark" ? "dark" : "light");
}

function ThemeMiniPreview(props: { theme: ThemeDefinition }) {
  const mode = () => previewModeFor(props.theme);
  const bg = () => themePreviewColor(props.theme, "background", mode()) ?? "#fafafa";
  const card = () => themePreviewColor(props.theme, "card", mode()) ?? "#ffffff";
  const fg = () => themePreviewColor(props.theme, "foreground", mode()) ?? "#262626";
  const muted = () => themePreviewColor(props.theme, "muted", mode()) ?? "#f0f0f0";
  const primary = () => themePreviewColor(props.theme, "primary", mode()) ?? "#171717";
  const border = () => themePreviewColor(props.theme, "border", mode()) ?? "#e5e5e5";

  return (
    <View
      class="h-12 w-16 shrink-0 overflow-hidden rounded-xl border p-1.5"
      style={{ backgroundColor: bg(), borderColor: border() }}
    >
      <View class="flex-1 justify-between">
        {/* Simulated user bubble (right-aligned) */}
        <View class="flex-row justify-end">
          <View class="h-2.5 w-8 rounded-full" style={{ backgroundColor: primary() }} />
        </View>
        {/* Simulated assistant card */}
        <View
          class="gap-1 rounded-md border px-1.5 py-1"
          style={{ backgroundColor: card(), borderColor: border() }}
        >
          <View class="h-1 w-9 rounded-full" style={{ backgroundColor: fg(), opacity: 0.7 }} />
          <View class="h-1 w-6 rounded-full" style={{ backgroundColor: muted() }} />
        </View>
      </View>
    </View>
  );
}

/** 3-dot live swatch used inline on the Settings row. */
export function ThemeSwatchDots(props: { theme: () => ThemeDefinition }) {
  const mode = () => previewModeFor(props.theme());
  const bg = () => themePreviewColor(props.theme(), "background", mode()) ?? "#fafafa";
  const primary = () => themePreviewColor(props.theme(), "primary", mode()) ?? "#171717";
  const accent = () => themePreviewColor(props.theme(), "accent", mode()) ?? "#e5e5e5";
  const border = () => themePreviewColor(props.theme(), "border", mode()) ?? "#d4d4d4";

  return (
    <View class="flex-row items-center gap-1">
      <View
        class="h-4 w-4 rounded-full border"
        style={{ backgroundColor: bg(), borderColor: border() }}
      />
      <View
        class="h-4 w-4 rounded-full border"
        style={{ backgroundColor: primary(), borderColor: border() }}
      />
      <View
        class="h-4 w-4 rounded-full border"
        style={{ backgroundColor: accent(), borderColor: border() }}
      />
    </View>
  );
}

export function ThemePickerSheet(props: {
  controller: MobileAppController;
  open: () => boolean;
  onClose: () => void;
}) {
  const { controller } = props;
  const query = signal("");
  const filter = signal<ThemeFilter>("all");

  const close = () => {
    query.set("");
    filter.set("all");
    props.onClose();
  };

  const filteredThemes = (): ThemeDefinition[] => {
    const q = query().trim().toLowerCase();
    const f = filter();
    return BUILTIN_THEMES.filter((item) => {
      if (f === "light" && item.mode === "dark") return false;
      if (f === "dark" && item.mode === "light") return false;
      if (!q) return true;
      return (
        item.name.toLowerCase().includes(q)
        || item.id.toLowerCase().includes(q)
        || (item.description ?? "").toLowerCase().includes(q)
      );
    });
  };

  const modeBadgeLabel = (theme: ThemeDefinition): string => {
    if (theme.mode === "light") return t("settings.appearance.badge.light");
    if (theme.mode === "dark") return t("settings.appearance.badge.dark");
    return t("mobile.settings.theme_adaptive");
  };

  return (
    <Sheet
      open={props.open()}
      onOpenChange={({ open }) => {
        if (!open) close();
      }}
      side="bottom"
      closeOnSwipe
      detents={["medium", "large"]}
      grabber
      grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
      backdropClass="bg-black/50"
      popupClass="rounded-t-3xl border-t border-border bg-popover pt-2"
      popupStyle={{ paddingBottom: Math.max(18, safeArea().bottom + 10) }}
      accessibilityLabel={t("mobile.settings.theme_preset")}
    >
      <View testID="mobile-theme-picker-sheet" class="flex-1 gap-3">
        <View class="gap-3 px-4">
          <SheetHeader
            title={t("mobile.settings.theme_preset")}
            subtitle={t("mobile.settings.theme_preset_count", { count: BUILTIN_THEMES.length })}
            onClose={close}
            closeTestID="mobile-theme-picker-close"
          />

          {/* Search input */}
          <View class="flex-row items-center gap-2 rounded-xl border border-border bg-background px-3 py-2">
            <Icon name="search" size={15} color={token("muted-foreground")} />
            <Input
              testID="mobile-theme-search"
              value={query()}
              placeholder={t("settings.appearance.search")}
              onChange={({ value }) => query.set(value)}
              class="flex-1 bg-transparent text-sm text-foreground"
            />
            <If when={query().length > 0}>
              <Button
                accessibilityLabel={t("mobile.chat.close")}
                class="h-5 w-5 items-center justify-center rounded-full bg-muted"
                onPress={() => query.set("")}
              >
                <Icon name="x" size={12} color={token("muted-foreground")} />
              </Button>
            </If>
          </View>

          {/* All / Light / Dark filter */}
          <SegmentedControl<ThemeFilter>
            options={[
              { id: "all", label: t("settings.appearance.filter.all"), testID: "mobile-theme-filter-all" },
              { id: "light", label: t("settings.appearance.filter.light"), icon: "sun", testID: "mobile-theme-filter-light" },
              { id: "dark", label: t("settings.appearance.filter.dark"), icon: "moon", testID: "mobile-theme-filter-dark" },
            ]}
            value={filter}
            onChange={(next) => {
              controller.hapticSelect();
              filter.set(next);
            }}
          />
        </View>

        {/* Theme list */}
        <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
          <View class="gap-2 px-4 pb-2">
            <If when={filteredThemes().length === 0}>
              <View class="items-center py-10">
                <Text class="text-xs text-muted-foreground">{t("settings.appearance.no_matches")}</Text>
              </View>
            </If>
            <Each of={filteredThemes()} key={(theme) => theme.id}>
              {(theme) => {
                const selected = () => controller.themeId() === theme().id;
                return (
                  <Button
                    testID={`mobile-theme-option-${theme().id}`}
                    class={selected()
                      ? "flex-row items-center gap-3 rounded-2xl border border-primary bg-primary/10 px-3 py-2.5"
                      : "flex-row items-center gap-3 rounded-2xl border border-border/80 bg-background px-3 py-2.5"}
                    onPress={() => {
                      controller.hapticSelect();
                      controller.applyTheme(theme().id);
                    }}
                  >
                    <ThemeMiniPreview theme={theme()} />
                    <View class="min-w-0 flex-1 gap-0.5">
                      <View class="flex-row items-center gap-1.5">
                        <Text
                          style={{ numberOfLines: 1 }}
                          class={selected() ? "min-w-0 shrink text-sm font-semibold text-foreground" : "min-w-0 shrink text-sm font-medium text-foreground"}
                        >
                          {theme().name}
                        </Text>
                        <View class="rounded-md bg-muted px-1.5 py-0.5">
                          <Text class="text-[10px] text-muted-foreground">{modeBadgeLabel(theme())}</Text>
                        </View>
                      </View>
                      <If when={Boolean(theme().description)}>
                        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">
                          {theme().description ?? ""}
                        </Text>
                      </If>
                    </View>
                    <If when={selected()}>
                      <View class="h-6 w-6 shrink-0 items-center justify-center rounded-full bg-primary">
                        <Icon name="check" size={13} color={token("primary-foreground")} />
                      </View>
                    </If>
                  </Button>
                );
              }}
            </Each>
          </View>
        </Scroll>
      </View>
    </Sheet>
  );
}
