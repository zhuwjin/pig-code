import { Scroll, Text, View } from "nsh";
import { t } from "../../i18n";
import type { UiContext } from "../../ui-context";
import { ArchivedSessionsCard } from "./archived-sessions-card";

export function ArchivedSettings(
  props: UiContext & {
    onCloseSettings?: () => void;
  },
) {
  const archivedCount = () =>
    props.store.archivedSessions().filter((session) => !session.channel_id).length;

  return (
    <View testID="archived-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="flex-row items-baseline justify-between gap-4 border-b border-border pb-4">
            <View class="min-w-0 flex-1 gap-2">
              <Text class="text-xl font-semibold text-foreground">
                {t("settings.general.archived.title")}
              </Text>
              <Text class="text-sm text-muted-foreground">
                {t("settings.general.archived.description")}
              </Text>
            </View>
            <If when={archivedCount() > 0}>
              <Text class="shrink-0 font-mono text-xs text-muted-foreground">
                {t("settings.general.archived.count", { count: String(archivedCount()) })}
              </Text>
            </If>
          </View>

          <ArchivedSessionsCard {...props} fullPage onCloseSettings={props.onCloseSettings} />
        </View>
      </Scroll>
    </View>
  );
}
