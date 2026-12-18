import { Text, View, reduceMotion } from "nsh";
import { Button, Dialog } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "./glass";

const SECONDARY_BUTTON = "rounded-(--radius) border border-border px-4 py-2 transition-colors hover:bg-accent active:bg-accent/70 focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none";
const PRIMARY_BUTTON = "rounded-(--radius) bg-primary px-4 py-2 transition-opacity hover:opacity-90 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none";

export function ConfirmDialog(props: {
  testID: string;
  title: string;
  description: string;
  cancelLabel: string;
  confirmLabel: string;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  return (
    <Dialog
      open
      animation={reduceMotion() ? "none" : "fade"}
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      backdropClass="bg-black/50"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => { if (!open) props.onCancel(); }}
      testID={props.testID}
      class="m-auto w-[440px] max-w-[92%] gap-4 rounded-xl border border-border bg-popover/95 p-5 shadow-xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="gap-2">
        <Text class="text-base font-semibold text-foreground">{props.title}</Text>
        <Text class="text-sm leading-6 text-muted-foreground" style={{ userSelect: "text" }}>
          {props.description}
        </Text>
      </View>
      <View class="flex-row items-center justify-end gap-2 border-t border-border pt-4">
        <Button testID={`${props.testID}-cancel`} class={SECONDARY_BUTTON} onPress={props.onCancel}>
          <Text class="text-sm text-foreground">{props.cancelLabel}</Text>
        </Button>
        <Button testID={`${props.testID}-confirm`} class={PRIMARY_BUTTON} onPress={props.onConfirm}>
          <Text class="text-sm font-medium text-primary-foreground">{props.confirmLabel}</Text>
        </Button>
      </View>
    </Dialog>
  );
}
