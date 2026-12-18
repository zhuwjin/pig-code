import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";
import type { MessageKey } from "../i18n";
import type { UiContext } from "../ui-context";
import { Composer } from "./composer";
import { ExtensionBoundary } from "./extension-boundary";
import { HeroWordmark } from "./wordmark";

const PROJECT_SUGGESTIONS: { labelKey: MessageKey; promptKey: MessageKey }[] = [
  { labelKey: "hero.summarize_label", promptKey: "hero.summarize_prompt" },
  { labelKey: "hero.fix_error_label", promptKey: "hero.fix_error_prompt" },
  { labelKey: "hero.unit_tests_label", promptKey: "hero.unit_tests_prompt" },
];

const BOT_SUGGESTIONS: { labelKey: MessageKey; promptKey: MessageKey }[] = [
  { labelKey: "hero.bot_setup_label", promptKey: "hero.bot_setup_prompt" },
  { labelKey: "hero.bot_memory_label", promptKey: "hero.bot_memory_prompt" },
  { labelKey: "hero.bot_plan_label", promptKey: "hero.bot_plan_prompt" },
];

export function EmptyWorkspace(props: UiContext) {
  const suggestions = () => props.store.workMode() === "bot" ? BOT_SUGGESTIONS : PROJECT_SUGGESTIONS;
  const customHero = () => props.uiExtensions?.activeHero() ?? null;
  const renderDefaultHero = () => <HeroWordmark effect={() => props.store.heroEffect()} />;
  return (
    <View class="flex-1 items-center justify-center gap-5 px-4 py-8">
      <If when={customHero()}>
        {(hero) => (
          <View testID={`extension-hero-${hero().id}`}>
            <ExtensionBoundary
              extensionId={hero().extensionId}
              slot={`hero:${hero().id}`}
              fallback={renderDefaultHero}
              render={() =>
                hero().render({
                  api: props.uiExtensions!.apiFor(hero().extensionId),
                  extensionId: hero().extensionId,
                  compact: false,
                  themeMode: props.themeStore.resolvedMode(),
                })
              }
            />
          </View>
        )}
      </If>
      <If when={!customHero()}>{renderDefaultHero()}</If>
      <View class="w-full max-w-[720px] px-4"><Composer {...props} hero /></View>
      <View class="flex-row flex-wrap items-center justify-center gap-2">
        <Each of={suggestions()} key={(item) => item.labelKey}>
          {(item, index) => (
            <Button
              testID={`empty-suggestion-${index()}`}
              class="rounded-full border border-border px-3 py-1 hover:bg-accent/60"
              onPress={() => props.store.draft.set(t(item().promptKey))}
            >
              <Text class="text-sm text-muted-foreground">{t(item().labelKey)}</Text>
            </Button>
          )}
        </Each>
      </View>
    </View>
  );
}
