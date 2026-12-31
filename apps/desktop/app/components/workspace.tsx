import {
  Animated,
  type CompositeAnimation,
  createAnimatedValue,
  Easing,
  effect,
  linkedSignal,
  platform,
  reduceMotion,
  signal,
  Text,
  token,
  View,
} from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { ActivityOrb } from "./activity-orb";
import { Composer } from "./composer";
import { SideQuestionPanel } from "./side-question-panel";
import { HeroHeader, HeroSuggestions } from "./hero";
import { Icon } from "./icon";
import { hasCustomBackground } from "./skin-surface";
import { MessageList } from "./messages";
import { NeedsYouWorkspace } from "./needs-you-workspace";
import { RoutinesWorkspace } from "./routines-workspace";
import { TasksWorkspace } from "./tasks-workspace";
import { TeamWorkspace } from "./team-workspace";

function SessionLoadingView(props: { themeStore: UiContext["themeStore"] }) {
  const pulse = createAnimatedValue(reduceMotion() ? 0.65 : 0.4);
  const enter = createAnimatedValue(reduceMotion() ? 1 : 0);
  if (!reduceMotion()) {
    const enterAnim = Animated.timing(enter, {
      toValue: 1,
      duration: 160,
      easing: Easing.out(Easing.cubic),
    });
    const pulseAnim = Animated.loop(
      Animated.sequence([
        Animated.timing(pulse, { toValue: 0.85, duration: 720, easing: Easing.inOut(Easing.ease) }),
        Animated.timing(pulse, { toValue: 0.35, duration: 720, easing: Easing.inOut(Easing.ease) }),
      ]),
    );
    enterAnim.start();
    pulseAnim.start();
    effect(() => () => {
      enterAnim.stop();
      pulseAnim.stop();
    });
  }
  return (
    <View
      testID="session-loading-view"
      class="min-h-0 flex-1 items-center justify-end px-4 pb-6 pt-8"
      style={{ opacity: enter }}
    >
      <View class="mx-auto w-full max-w-[860px] gap-6 px-4">
        <View class="items-end">
          <View class="h-10 w-52 rounded-2xl bg-accent/70" style={{ opacity: pulse }} />
        </View>
        <View class="gap-2.5">
          <View class="h-3.5 w-[76%] rounded-full bg-muted/75" style={{ opacity: pulse }} />
          <View class="h-3.5 w-[90%] rounded-full bg-muted/65" style={{ opacity: pulse }} />
          <View class="h-3.5 w-[56%] rounded-full bg-muted/60" style={{ opacity: pulse }} />
          <View class="mt-1 h-14 w-[66%] rounded-xl border border-border/40 bg-muted/40" style={{ opacity: pulse }} />
        </View>
        <View class="items-end">
          <View class="h-9 w-36 rounded-2xl bg-accent/65" style={{ opacity: pulse }} />
        </View>
        <View class="gap-2.5">
          <View class="h-3.5 w-[68%] rounded-full bg-muted/70" style={{ opacity: pulse }} />
          <View class="h-3.5 w-[44%] rounded-full bg-muted/55" style={{ opacity: pulse }} />
        </View>
        <View class="flex-row items-center gap-2 pt-1">
          <ActivityOrb variant="connecting" size={18} themeStore={props.themeStore} />
          <Text class="text-sm text-muted-foreground">{t("messages.loading_conversation")}</Text>
        </View>
      </View>
    </View>
  );
}

export function Workspace(props: UiContext) {
  const { store } = props;
  const composerHeight = signal(132);
  const tasksOpen = () => store.tasksWorkspaceOpen();
  const routinesOpen = () => store.routinesWorkspaceOpen();
  const needsYouOpen = () => store.needsYouOpen();
  const activeChannel = () => (tasksOpen() || routinesOpen() || needsYouOpen() ? null : store.activeTeamChannel());
  const items = () => store.currentItems();
  const error = () => {
    const id = store.current();
    return (id && store.errors()[id]) || store.globalError();
  };
  const setupBanner = () => {
    const banner = store.botSetupBanner();
    if (!banner) return null;
    const activeBot = store.activeBot();
    return activeBot?.bot_id === banner.botId ? banner : null;
  };
  const dispatchState = () => {
    const id = store.current();
    if (!id) return null;
    const state = store.dispatchStates()[id];
    return state?.provenance ? state : null;
  };
  const loadingSession = () => store.loadingSessionId() !== null;
  const hero = () => {
    if (loadingSession()) return false;
    const id = store.current();
    return items().length === 0 && !(id && store.running()[id]);
  };
  const nativeGlass = () =>
    props.themeStore.windowGlass() &&
    !hasCustomBackground(props) &&
    (platform.os === "windows" || platform.os === "macos");

  // Smooth Hero <-> Chat transition state (no abrupt unmount of wordmark,
  // suggestions, or composer).
  let prevHeroForExit = hero();
  const heroExiting = linkedSignal(() => {
    const nextHero = hero();
    const exiting = prevHeroForExit && !nextHero && !reduceMotion();
    prevHeroForExit = nextHero;
    return exiting;
  });
  const heroOverlayMounted = () => hero() || heroExiting();
  const heroTitleOpacity = createAnimatedValue(hero() ? 1 : 0);
  const heroTitleY = createAnimatedValue(0);
  const heroTitleScale = createAnimatedValue(1);
  const heroSuggestionsOpacity = createAnimatedValue(hero() ? 1 : 0);
  const heroSuggestionsY = createAnimatedValue(0);
  const threadOpacity = createAnimatedValue(hero() ? 0 : 1);
  const composerSlideY = createAnimatedValue(0);

  let lastHero = hero();
  let lastComposerY: number | null = null;
  let pendingComposerFlip = false;
  let flipFromY: number | null = null;
  let heroAnim: CompositeAnimation | undefined;
  let threadAnim: CompositeAnimation | undefined;
  let composerAnim: CompositeAnimation | undefined;
  let exitTimer: ReturnType<typeof setTimeout> | undefined;

  const stopTransitionAnimations = () => {
    if (exitTimer) {
      clearTimeout(exitTimer);
      exitTimer = undefined;
    }
    heroAnim?.stop();
    threadAnim?.stop();
    composerAnim?.stop();
  };

  effect(() => {
    const nextHero = hero();
    if (nextHero === lastHero) return;
    const prevHero = lastHero;
    lastHero = nextHero;
    if (exitTimer) {
      clearTimeout(exitTimer);
      exitTimer = undefined;
    }
    heroAnim?.stop();
    threadAnim?.stop();

    if (reduceMotion()) {
      pendingComposerFlip = false;
      flipFromY = null;
      composerAnim?.stop();
      composerSlideY.set(0);
      heroTitleOpacity.set(nextHero ? 1 : 0);
      heroTitleY.set(0);
      heroTitleScale.set(1);
      heroSuggestionsOpacity.set(nextHero ? 1 : 0);
      heroSuggestionsY.set(0);
      threadOpacity.set(nextHero ? 0 : 1);
      return;
    }

    if (lastComposerY !== null) {
      pendingComposerFlip = true;
      flipFromY = lastComposerY;
    }

    if (prevHero && !nextHero) {
      // Hero -> Chat: gently lift & fade wordmark, drift & fade suggestions,
      // fade in message thread while composer glides from center to bottom.
      threadOpacity.set(0);
      threadAnim = Animated.timing(threadOpacity, {
        toValue: 1,
        duration: 210,
        easing: Easing.out(Easing.cubic),
      });
      threadAnim.start();

      heroAnim = Animated.parallel([
        Animated.timing(heroTitleOpacity, {
          toValue: 0,
          duration: 220,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.timing(heroTitleY, {
          toValue: -28,
          duration: 240,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.timing(heroTitleScale, {
          toValue: 0.95,
          duration: 240,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.timing(heroSuggestionsOpacity, {
          toValue: 0,
          duration: 170,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.timing(heroSuggestionsY, {
          toValue: 16,
          duration: 190,
          easing: Easing.out(Easing.cubic),
        }),
      ]);
      heroAnim.start();
      exitTimer = setTimeout(() => {
        exitTimer = undefined;
        heroExiting.set(false);
      }, 260);
    } else if (!prevHero && nextHero) {
      // Chat -> Hero (e.g. New Task): smoothly float wordmark & suggestions in
      // while composer glides back up to the center.
      heroExiting.set(false);
      heroTitleOpacity.set(0);
      heroTitleY.set(18);
      heroTitleScale.set(0.96);
      heroSuggestionsOpacity.set(0);
      heroSuggestionsY.set(14);
      threadOpacity.set(0);

      heroAnim = Animated.parallel([
        Animated.timing(heroTitleOpacity, {
          toValue: 1,
          duration: 240,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.spring(heroTitleY, {
          toValue: 0,
          stiffness: 260,
          damping: 26,
          mass: 1,
        }),
        Animated.spring(heroTitleScale, {
          toValue: 1,
          stiffness: 260,
          damping: 26,
          mass: 1,
        }),
        Animated.timing(heroSuggestionsOpacity, {
          toValue: 1,
          duration: 240,
          delay: 40,
          easing: Easing.out(Easing.cubic),
        }),
        Animated.spring(heroSuggestionsY, {
          toValue: 0,
          stiffness: 260,
          damping: 26,
          mass: 1,
        }),
      ]);
      heroAnim.start();
    }
  });

  effect(() => () => stopTransitionAnimations());

  let wasLoadingSession = loadingSession();
  effect(() => {
    const isLoading = loadingSession();
    if (isLoading === wasLoadingSession) return;
    wasLoadingSession = isLoading;
    if (!isLoading && !hero() && !reduceMotion()) {
      threadAnim?.stop();
      threadOpacity.set(0);
      threadAnim = Animated.timing(threadOpacity, {
        toValue: 1,
        duration: 190,
        easing: Easing.out(Easing.cubic),
      });
      threadAnim.start();
    }
  });

  const handleComposerLayout = (originY: number) => {
    if (pendingComposerFlip && flipFromY !== null) {
      const deltaY = flipFromY - originY;
      pendingComposerFlip = false;
      flipFromY = null;
      lastComposerY = originY;
      if (Math.abs(deltaY) > 4 && !reduceMotion()) {
        composerAnim?.stop();
        composerSlideY.set(deltaY);
        composerAnim = Animated.spring(composerSlideY, {
          toValue: 0,
          stiffness: 250,
          damping: 27,
          mass: 1,
        });
        composerAnim.start();
        return;
      }
    }
    lastComposerY = originY;
  };

  return (
    <View class={`relative min-h-0 min-w-0 flex-1 ${nativeGlass() ? "bg-transparent" : "bg-background"}`}>
      <If when={needsYouOpen()}>
        <NeedsYouWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && tasksOpen()}>
        <TasksWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && routinesOpen()}>
        <RoutinesWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && !routinesOpen() && activeChannel() !== null}>
        <TeamWorkspace {...props} channel={activeChannel()!} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && !routinesOpen() && activeChannel() === null}>
      <If when={dispatchState() !== null}>
        <View class="shrink-0 px-4 pt-2">
          <View
            testID="dispatch-supervision-banner"
            class={`mx-auto w-full max-w-3xl flex-row items-center gap-2 rounded-lg border px-3 py-1.5 ${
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
              {dispatchState()!.provenance!.task_summary
                ? ` · ${dispatchState()!.provenance!.task_summary}`
                : ""}
            </Text>
            <Button
              testID="dispatch-open-parent"
              class="shrink-0 rounded-(--radius) border border-border bg-background px-2 py-0.5 hover:bg-accent"
              onPress={() => store.openSession(dispatchState()!.provenance!.origin_session_id)}
            >
              <Text class="text-[11px] text-foreground">{t("needs_you.supervision.open_parent")}</Text>
            </Button>
            <If when={!dispatchState()!.human_taken_over}>
              <Button
                testID="dispatch-take-over"
                class="shrink-0 rounded-(--radius) bg-primary px-2 py-0.5 hover:opacity-90"
                onPress={() => void store.takeOverDispatch(store.current())}
              >
                <Text class="text-[11px] font-medium text-primary-foreground">
                  {t("needs_you.supervision.take_over")}
                </Text>
              </Button>
            </If>
          </View>
        </View>
      </If>
      <If when={setupBanner() !== null}>
        <View class="shrink-0 px-4 pt-2">
          <View
            testID="bot-setup-banner"
            class="mx-auto w-full max-w-3xl flex-row items-center gap-2 rounded-lg border border-primary/30 bg-primary/10 px-3 py-2"
          >
            <Icon name="sparkles" size={14} color={token("primary")} />
            <Text class="min-w-0 flex-1 text-xs text-foreground">
              {t("bot.setup.updated_banner", { name: setupBanner()!.botName })}
            </Text>
            <Button
              testID="bot-setup-undo"
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
              onPress={() => {
                const current = setupBanner();
                if (current) store.undoBotPrompt(current.botId);
              }}
            >
              <Icon name="undo-2" size={11} color={token("foreground")} />
              <Text class="text-xs font-medium text-foreground">{t("bot.setup.undo")}</Text>
            </Button>
            <Button
              testID="bot-setup-inspector"
              class="rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
              onPress={() => {
                const current = setupBanner();
                if (current) store.openBotInspector(current.botId);
              }}
            >
              <Text class="text-xs text-foreground">{t("bot.inspector.open")}</Text>
            </Button>
            <Button
              testID="bot-setup-dismiss"
              accessibilityLabel={t("common.cancel")}
              class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-foreground/10"
              onPress={() => store.dismissBotSetupBanner()}
            >
              <Icon name="x" size={12} color={token("muted-foreground")} />
            </Button>
          </View>
        </View>
      </If>
      <If when={Boolean(error()) && !(props.desktopConn && store.connectionState() !== "connected")}>
        <View class="mx-auto mt-3 flex-row items-start gap-2 max-w-3xl rounded-(--radius) bg-destructive/10 px-3 py-2">
          <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-sm text-destructive">{error()}</Text>
          <Button
            testID="workspace-error-dismiss"
            accessibilityLabel={t("common.close")}
            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
            onPress={() => store.dismissError(store.current())}
          >
            <Icon name="x" size={12} color={token("destructive")} />
          </Button>
        </View>
      </If>
      <View class="relative min-h-0 flex-1 overflow-hidden">
        <View class="min-h-0 flex-1">
          <If when={loadingSession()}>
            <SessionLoadingView themeStore={props.themeStore} />
          </If>
          <If when={!hero() && !loadingSession()}>
            <View class="min-h-0 flex-1" style={{ opacity: threadOpacity }}>
              <MessageList {...props} items={items()} navFoot={composerHeight()} />
            </View>
          </If>
        </View>
        <If when={heroOverlayMounted()}>
          <View
            class="absolute inset-0 items-center justify-center px-4"
            style={{ pointerEvents: hero() ? "box-none" : "none" }}
          >
            <View class="w-full flex-1 items-center justify-end pb-5" style={{ pointerEvents: hero() ? "box-none" : "none" }}>
              <View
                style={{
                  opacity: heroTitleOpacity,
                  translate: [0, heroTitleY],
                  scale: heroTitleScale,
                  pointerEvents: hero() ? "auto" : "none",
                }}
              >
                <HeroHeader {...props} interactive={hero} />
              </View>
            </View>
            <View style={{ height: Math.max(composerHeight(), 120), width: 1, pointerEvents: "none" }} />
            <View class="w-full flex-1 items-center justify-start pt-5" style={{ pointerEvents: hero() ? "box-none" : "none" }}>
              <View
                style={{
                  opacity: heroSuggestionsOpacity,
                  translate: [0, heroSuggestionsY],
                  pointerEvents: hero() ? "auto" : "none",
                }}
              >
                <HeroSuggestions {...props} interactive={hero} />
              </View>
            </View>
          </View>
        </If>
        <View
          testID="workspace-composer-dock"
          class="w-full shrink-0 items-center"
          style={{ translate: [0, composerSlideY] }}
          onLayout={({ bounds }) => handleComposerLayout(bounds.origin.y)}
        >
          <If when={!hero()}>
            <View class="w-full px-4">
              <SideQuestionPanel {...props} />
            </View>
          </If>
          <View class={hero() ? "w-full max-w-[752px] px-4" : "w-full"}>
            <Composer
              {...props}
              hero={hero}
              onHeightChange={(height) => {
                if (height > 0) composerHeight.set(height);
              }}
            />
          </View>
        </View>
        <If when={hero()}>
          <View class="flex-1" style={{ pointerEvents: "none" }} />
        </If>
      </View>
      </If>
    </View>
  );
}
