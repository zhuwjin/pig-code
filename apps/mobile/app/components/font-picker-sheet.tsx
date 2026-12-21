import { Scroll, Text, View, safeArea, signal, token } from "nsh";
import { Button, Input, Sheet } from "nsh/base";
import { t } from "../../../../packages/client-core";
import { Icon } from "./icon";
import { SheetHeader } from "./ui";
import type { MobileAppController } from "../connection";

export type MobileFontTarget = "ui" | "mono";

export function FontPickerSheet(props: {
  controller: MobileAppController;
  target: () => MobileFontTarget | null;
  onClose: () => void;
}) {
  const { controller } = props;
  const query = signal("");

  const close = () => {
    query.set("");
    props.onClose();
  };

  const currentSelection = (): string | null =>
    props.target() === "mono" ? controller.monoFont() : controller.uiFont();

  const filteredFonts = (): string[] => {
    const q = query().trim().toLowerCase();
    const families = controller.fontFamilies();
    if (!q) return families;
    return families.filter((name) => name.toLowerCase().includes(q));
  };

  const selectFont = (family: string | null) => {
    controller.hapticSelect();
    if (props.target() === "mono") {
      controller.setFonts(controller.uiFont(), family);
    } else {
      controller.setFonts(family, controller.monoFont());
    }
    close();
  };

  const title = () =>
    t(props.target() === "mono" ? "settings.appearance.fonts.mono" : "settings.appearance.fonts.ui");

  return (
    <Sheet
      open={props.target() !== null}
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
      accessibilityLabel={title()}
    >
      <View testID="mobile-font-picker-sheet" class="flex-1 gap-3">
        <View class="gap-3 px-4">
          <SheetHeader
            title={title()}
            onClose={close}
            closeTestID="mobile-font-picker-close"
          />

          <View class="flex-row items-center gap-2 rounded-xl border border-border bg-background px-3 py-2">
            <Icon name="search" size={15} color={token("muted-foreground")} />
            <Input
              testID="mobile-font-search"
              value={query()}
              placeholder={t("settings.appearance.fonts.search")}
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
        </View>

        <Scroll class="flex-1" fadingEdgeLength={{ start: 8, end: 16 }}>
          <View class="gap-1.5 px-4 pb-2">
            <Button
              testID="mobile-font-option-default"
              class={currentSelection() === null
                ? "flex-row items-center justify-between rounded-xl border border-primary bg-primary/10 px-3.5 py-2.5"
                : "flex-row items-center justify-between rounded-xl border border-border/80 bg-background px-3.5 py-2.5"}
              onPress={() => selectFont(null)}
            >
              <Text class={currentSelection() === null ? "text-sm font-semibold text-foreground" : "text-sm text-foreground"}>
                {t("settings.appearance.fonts.system_default")}
              </Text>
              <If when={currentSelection() === null}>
                <Icon name="check" size={15} color={token("primary")} />
              </If>
            </Button>

            <If when={filteredFonts().length === 0 && query().trim().length > 0}>
              <View class="items-center py-8">
                <Text class="text-xs text-muted-foreground">{t("settings.appearance.fonts.no_matches")}</Text>
              </View>
            </If>

            <Each of={filteredFonts()} key={(name) => name}>
              {(name) => {
                const selected = () => currentSelection() === name();
                return (
                  <Button
                    testID={`mobile-font-option-${name()}`}
                    class={selected()
                      ? "flex-row items-center justify-between rounded-xl border border-primary bg-primary/10 px-3.5 py-2.5"
                      : "flex-row items-center justify-between rounded-xl border border-border/80 bg-background px-3.5 py-2.5"}
                    onPress={() => selectFont(name())}
                  >
                    <Text
                      style={{ numberOfLines: 1, fontFamily: name() }}
                      class={selected() ? "min-w-0 flex-1 text-sm font-semibold text-foreground" : "min-w-0 flex-1 text-sm text-foreground"}
                    >
                      {name()}
                    </Text>
                    <If when={selected()}>
                      <Icon name="check" size={15} color={token("primary")} />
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
