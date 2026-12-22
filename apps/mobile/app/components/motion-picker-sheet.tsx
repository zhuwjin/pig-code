import { Scroll, Text, View, safeArea, token } from "nsh";
import { Button, Sheet } from "nsh/base";
import {
  BORDER_BEAM_OPTIONS,
  ORB_PREFERENCE_OPTIONS,
  t,
  type BorderBeamPreference,
  type MessageKey,
  type OrbPreference,
  type OrbVariant,
} from "../../../../packages/client-core";
import { ActiveBorderBeam, ActivityOrb } from "./activity-orb";
import { Icon } from "./icon";
import { SheetHeader } from "./ui";
import type { MobileAppController } from "../connection";

const AUTO_PREVIEW_ORBS: readonly OrbVariant[] = ["solving", "searching", "working", "composing"];

function orbLabelKey(pref: OrbPreference): MessageKey {
  return `settings.appearance.activity_motion.orb.${pref}` as MessageKey;
}

function beamLabelKey(pref: BorderBeamPreference): MessageKey {
  return `settings.appearance.activity_motion.beam.${pref}` as MessageKey;
}

export function MotionPickerSheet(props: {
  controller: MobileAppController;
  open: () => boolean;
  onClose: () => void;
}) {
  const { controller } = props;

  return (
    <Sheet
      open={props.open()}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      side="bottom"
      closeOnSwipe
      detents={["medium", "large"]}
      grabber
      grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
      backdropClass="bg-black/50"
      popupClass="rounded-t-3xl border-t border-border bg-popover pt-2"
      popupStyle={{ paddingBottom: Math.max(18, safeArea().bottom + 10) }}
      accessibilityLabel={t("settings.appearance.activity_motion.title")}
    >
      <View testID="mobile-motion-picker-sheet" class="flex-1 gap-3">
        <View class="gap-3 px-4">
          <SheetHeader
            title={t("settings.appearance.activity_motion.title")}
            onClose={props.onClose}
            closeTestID="mobile-motion-picker-close"
          />

          {/* Live preview stage */}
          <View
            testID="mobile-motion-preview"
            class="relative flex-row items-center gap-3.5 overflow-hidden rounded-2xl border border-border bg-background px-4 py-3.5"
          >
            <If when={controller.orbStyle() === "auto"}>
              <ActivityOrb variant="solving" size={40} controller={controller} ignorePreference />
            </If>
            <If when={controller.orbStyle() === "classic"}>
              <View class="h-10 w-10 items-center justify-center">
                <Icon name="loader-circle" size={22} class="animate-spin" color={token("muted-foreground")} />
              </View>
            </If>
            <If when={controller.orbStyle() !== "auto" && controller.orbStyle() !== "classic"}>
              <ActivityOrb
                variant={controller.orbStyle() as OrbVariant}
                size={40}
                controller={controller}
                ignorePreference
              />
            </If>
            <View class="min-w-0 flex-1 gap-1">
              <Text class="text-sm font-semibold text-foreground">
                {t(orbLabelKey(controller.orbStyle()))}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {controller.orbStyle() === "auto"
                  ? t("settings.appearance.activity_motion.preview_auto_hint")
                  : t("settings.appearance.activity_motion.preview_status")}
              </Text>
              <If when={controller.orbStyle() === "auto"}>
                <View class="flex-row items-center gap-2 pt-0.5">
                  <Each of={AUTO_PREVIEW_ORBS} key={(v) => v}>
                    {(variant) => (
                      <ActivityOrb variant={variant()} size={18} controller={controller} ignorePreference />
                    )}
                  </Each>
                </View>
              </If>
            </View>
            <ActiveBorderBeam controller={controller} borderRadius={16} />
          </View>
        </View>

        <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
          <View class="gap-4 px-4 pb-3">
            {/* Orb style options */}
            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">
                {t("settings.appearance.activity_motion.orb_label")}
              </Text>
              <View class="flex-row flex-wrap gap-2">
                <Each of={ORB_PREFERENCE_OPTIONS} key={(option) => option}>
                  {(option) => {
                    const selected = () => controller.orbStyle() === option();
                    return (
                      <Button
                        testID={`mobile-orb-option-${option()}`}
                        class={selected()
                          ? "flex-row items-center gap-2 rounded-xl border border-primary bg-primary/10 px-3 py-2"
                          : "flex-row items-center gap-2 rounded-xl border border-border/80 bg-background px-3 py-2"}
                        onPress={() => {
                          controller.hapticSelect();
                          controller.setOrbStyle(option());
                        }}
                      >
                        <If when={option() === "classic"}>
                          <Icon name="loader-circle" size={16} color={token("muted-foreground")} />
                        </If>
                        <If when={option() === "auto"}>
                          <ActivityOrb
                            variant="solving"
                            size={22}
                            controller={controller}
                            ignorePreference
                            phase={selected() ? null : 0.6}
                          />
                        </If>
                        <If when={option() !== "auto" && option() !== "classic"}>
                          <ActivityOrb
                            variant={option() as OrbVariant}
                            size={22}
                            controller={controller}
                            ignorePreference
                            phase={selected() ? null : 0.6}
                          />
                        </If>
                        <Text class={selected() ? "text-xs font-semibold text-foreground" : "text-xs font-medium text-foreground"}>
                          {t(orbLabelKey(option()))}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>

            {/* Border beam options */}
            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">
                {t("settings.appearance.activity_motion.beam_label")}
              </Text>
              <View class="flex-row flex-wrap gap-2">
                <Each of={BORDER_BEAM_OPTIONS} key={(option) => option}>
                  {(option) => {
                    const selected = () => controller.borderBeam() === option();
                    return (
                      <Button
                        testID={`mobile-beam-option-${option()}`}
                        class={selected()
                          ? "rounded-xl border border-primary bg-primary/10 px-3 py-2"
                          : "rounded-xl border border-border/80 bg-background px-3 py-2"}
                        onPress={() => {
                          controller.hapticSelect();
                          controller.setBorderBeam(option());
                        }}
                      >
                        <Text class={selected() ? "text-xs font-semibold text-foreground" : "text-xs font-medium text-foreground"}>
                          {t(beamLabelKey(option()))}
                        </Text>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>
          </View>
        </Scroll>
      </View>
    </Sheet>
  );
}
