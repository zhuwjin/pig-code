import { Text, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";
import type { MessageKey } from "../i18n";
import type { UiContext } from "../ui-context";
import { Composer } from "./composer";
import { ExtensionBoundary } from "./extension-boundary";
import { SkinSurface } from "./skin-surface";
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

export function HeroHeader(props: UiContext & { interactive?: () => boolean }) {
  const customHero = () => props.uiExtensions?.activeHero() ?? null;
  const isInteractive = () => (props.interactive ? props.interactive() : true);
  const renderDefaultHero = () => (
    <HeroWordmark
      effect={() => props.store.heroEffect()}
      testID={isInteractive() ? "hero-pig-code-wordmark" : null}
    />
  );
  return (
    <View class="items-center justify-center">
      <If when={customHero()}>
        {(hero) => (
          <View testID={isInteractive() ? `extension-hero-${hero().id}` : undefined}>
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
    </View>
  );
}

export function HeroSuggestions(props: UiContext & { interactive?: () => boolean }) {
  const suggestions = () => props.store.workMode() === "bot" ? BOT_SUGGESTIONS : PROJECT_SUGGESTIONS;
  const isInteractive = () => (props.interactive ? props.interactive() : true);
  return (
    <View class="flex-row flex-wrap items-center justify-center gap-2">
      <Each of={suggestions()} key={(item) => item.labelKey}>
        {(item, index) => (
          <SkinSurface ui={props} target="composer.suggestion">
            <Button
              testID={isInteractive() ? `empty-suggestion-${index()}` : undefined}
              style={props.themeStore.styles("composer.suggestion")}
              class={props.themeStore.classes(
                "composer.suggestion",
                "rounded-full border border-border px-3 py-1 hover:bg-accent/60",
              )}
              onPress={() => props.store.draft.set(t(item().promptKey))}
            >
              <Text class="text-sm text-muted-foreground">{t(item().labelKey)}</Text>
            </Button>
          </SkinSurface>
        )}
      </Each>
    </View>
  );
}

export function EmptyWorkspace(props: UiContext) {
  return (
    <View class="flex-1 items-center justify-center gap-5 px-4 py-8">
      <HeroHeader {...props} />
      <View class="w-full max-w-[720px] px-4"><Composer {...props} hero /></View>
      <HeroSuggestions {...props} />
    </View>
  );
}
