import { Scroll, signal, Text, token, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { t } from "../../i18n";
import { Icon } from "../icon";
import { ProviderIcon } from "./provider-icon";
import {
  presetMatchesQuery,
  PROVIDER_PRESETS,
  sortProviderPresets,
  type PresetProvider,
} from "./provider-presets";

export function PresetPicker(props: {
  presets?: readonly PresetProvider[] | null;
  loading?: boolean;
  error?: string;
  onRefresh?: () => void;
  onCustom: () => void;
  onSelect: (preset: PresetProvider) => void;
  onClose: () => void;
}) {
  const query = signal("");
  const sortedPresets = () => {
    const source = props.presets && props.presets.length > 0 ? props.presets : PROVIDER_PRESETS;
    return sortProviderPresets(source);
  };
  const presets = () => sortedPresets().filter((preset) => presetMatchesQuery(preset, query()));
  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-black/30"
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      testID="preset-picker"
      class="m-auto max-h-[640px] w-[560px] max-w-[90%] gap-3 rounded-xl border border-border bg-popover p-4 shadow-xl"
    >
      <View class="flex-row items-center gap-1">
        <Text class="flex-1 text-lg font-semibold text-foreground">{t("settings.models.preset.title")}</Text>
        <If when={Boolean(props.onRefresh)}>
          <Button
            testID="preset-picker-refresh"
            accessibilityLabel={t("settings.models.preset.refresh_label")}
            disabled={Boolean(props.loading)}
            class="rounded-(--radius) px-2 py-1 hover:bg-muted disabled:opacity-50"
            onPress={() => props.onRefresh?.()}
          >
            <Text class="text-xs text-muted-foreground">
              {t(props.loading ? "settings.models.preset.refreshing" : "settings.models.preset.refresh")}
            </Text>
          </Button>
        </If>
        <Button testID="preset-picker-close" accessibilityLabel={t("settings.models.preset.close_label")} class="rounded-(--radius) px-2 py-1 hover:bg-muted" onPress={props.onClose}>
          <Text class="text-sm text-muted-foreground">{t("common.close")}</Text>
        </Button>
      </View>
      <Input
        testID="preset-search"
        value={query()}
        onChange={({ value: text }) => query.set(text)}
        autoFocus
        placeholder={t("settings.models.preset.search")}
        class="rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground text-sm text-foreground placeholder:text-muted-foreground"
      />
      <If when={Boolean(props.error)}>
        <Text testID="preset-picker-error" class="text-xs" style={{ color: token("warning") }}>
          {t("settings.models.preset.refresh_failed", { detail: props.error ?? "" })}
        </Text>
      </If>
      <Scroll class="-mr-4 max-h-[480px] pr-4">
        <View class="gap-4 pr-1">
          <Text class="text-sm text-muted-foreground">{t("settings.models.preset.description")}</Text>
          <View class="flex-row flex-wrap gap-2">
            <Button
              testID="preset-custom"
              class="w-[250px] max-w-full rounded-(--radius) border border-dashed border-border px-3 py-2 hover:bg-accent/60"
              onPress={props.onCustom}
            >
              <View class="flex-row items-center gap-2">
                <View class="h-8 w-8 items-center justify-center rounded-lg bg-accent">
                  <Icon name="plus" size={16} />
                </View>
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">{t("settings.models.custom_provider")}</Text>
                  <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">{t("settings.models.preset.custom_description")}</Text>
                </View>
              </View>
            </Button>
            <Each of={presets()} key={(preset) => preset.name}>
              {(preset, index) => (
                <Button
                  testID={`preset-card-${index()}`}
                  class="w-[250px] max-w-full rounded-(--radius) border border-border px-3 py-2 hover:bg-accent/60"
                  onPress={() => props.onSelect(preset())}
                >
                  <View class="flex-row items-center gap-2">
                    <View class="h-8 w-8 items-center justify-center overflow-hidden rounded-lg">
                      <ProviderIcon icon={preset().icon} size={32} />
                    </View>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">{preset().name}</Text>
                      <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">{preset().base_url}</Text>
                    </View>
                    <Icon name="chevron-down" class="-rotate-90" size={14} />
                  </View>
                </Button>
              )}
            </Each>
          </View>
          <If when={presets().length === 0}>
            <Text testID="preset-picker-empty" class="text-sm text-muted-foreground">{t("settings.models.no_matching_providers")}</Text>
          </If>
        </View>
      </Scroll>
      <View class="flex-row justify-end">
        <Button testID="cancel-preset-picker" class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-muted" onPress={props.onClose}>
          <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
        </Button>
      </View>
    </Dialog>
  );
}
