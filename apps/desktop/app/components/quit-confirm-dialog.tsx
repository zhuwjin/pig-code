import { Text, View, reduceMotion, token } from "nsh";
import { Button, Dialog } from "nsh/base";
import { t } from "../i18n";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { Icon } from "./icon";

export function QuitConfirmDialog(props: {
  runningCount: number;
  onMinimize: () => void;
  onQuit: () => void;
  onCancel: () => void;
}) {
  return (
    <Dialog
      open
      animation={reduceMotion() ? "none" : "fade"}
      accessibilityLabel={t("window.quit_confirm.title")}
      accessibilityDescription={t("window.quit_confirm.description", { count: props.runningCount })}
      backdropClass="bg-black/55"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => {
        if (!open) props.onCancel();
      }}
      testID="quit-confirm-dialog"
      class="m-auto w-[460px] max-w-[92%] gap-4 rounded-xl border border-border bg-popover/95 p-5 shadow-2xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="flex-row items-start gap-3">
        <View class="mt-0.5 h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-destructive/30 bg-destructive/10">
          <Icon name="triangle-alert" size={18} color={token("destructive")} />
        </View>
        <View class="min-w-0 flex-1 gap-1.5">
          <Text class="text-base font-semibold text-foreground">
            {t("window.quit_confirm.title")}
          </Text>
          <Text class="text-xs leading-5 text-muted-foreground">
            {t("window.quit_confirm.description", { count: props.runningCount })}
          </Text>
        </View>
      </View>

      <View class="flex-row flex-wrap items-center justify-end gap-2 pt-1">
        <Button
          testID="quit-confirm-cancel"
          class="rounded-(--radius) border border-border bg-background px-3.5 py-2 hover:bg-accent"
          onPress={props.onCancel}
        >
          <Text class="text-xs font-medium text-foreground">{t("window.quit_confirm.cancel")}</Text>
        </Button>
        <Button
          testID="quit-confirm-minimize"
          class="rounded-(--radius) border border-primary/40 bg-primary/10 px-3.5 py-2 hover:bg-primary/20"
          onPress={props.onMinimize}
        >
          <Text class="text-xs font-medium text-primary">{t("window.quit_confirm.minimize")}</Text>
        </Button>
        <Button
          testID="quit-confirm-quit"
          class="rounded-(--radius) bg-destructive px-3.5 py-2 hover:opacity-90"
          onPress={props.onQuit}
        >
          <Text class="text-xs font-medium text-white">{t("window.quit_confirm.quit")}</Text>
        </Button>
      </View>
    </Dialog>
  );
}
