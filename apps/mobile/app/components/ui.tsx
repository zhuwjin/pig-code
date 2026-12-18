import { Text, View, token } from "nsh";
import { Button } from "nsh/base";
import { t, type DaemonConnectionState } from "../../../../packages/client-core";
import { Icon, type IconName } from "./icon";

type UiChildren = any;

export function connectionStatusLabel(state: DaemonConnectionState | string): string {
  switch (state) {
    case "connected":
      return t("mobile.status.connected");
    case "connecting":
      return t("mobile.status.connecting");
    case "reconnecting":
      return t("mobile.status.reconnecting");
    case "disconnected":
      return t("mobile.status.disconnected");
    default:
      return t("mobile.status.idle");
  }
}

export function connectionStatusColor(state: DaemonConnectionState | string): string {
  switch (state) {
    case "connected":
      return token("success");
    case "connecting":
    case "reconnecting":
      return token("warning");
    case "disconnected":
      return token("destructive");
    default:
      return token("muted-foreground");
  }
}

/** Elevated grouped surface card aligned with theme semantic tokens. */
export function SectionCard(props: {
  testID?: string;
  class?: string;
  children?: UiChildren;
}) {
  return (
    <View
      testID={props.testID}
      class={`gap-3 rounded-2xl border border-border/80 bg-card p-4 ${props.class ?? ""}`}
    >
      {props.children}
    </View>
  );
}

/** Compact section heading with optional leading icon, count pill, and trailing action. */
export function SectionHeader(props: {
  title: string;
  icon?: IconName;
  count?: number;
  right?: UiChildren;
}) {
  return (
    <View class="flex-row items-center justify-between gap-2">
      <View class="min-w-0 flex-1 flex-row items-center gap-2">
        <If when={Boolean(props.icon)}>
          <Icon name={props.icon!} size={15} color={token("muted-foreground")} />
        </If>
        <Text class="text-[13px] font-semibold text-foreground">{props.title}</Text>
        <If when={props.count !== undefined && props.count > 0}>
          <View class="rounded-full bg-muted px-2 py-0.5">
            <Text class="text-[11px] font-medium text-muted-foreground">{String(props.count)}</Text>
          </View>
        </If>
      </View>
      <If when={Boolean(props.right)}>{props.right}</If>
    </View>
  );
}

export interface SegmentedOption<T extends string> {
  id: T;
  label: string;
  icon?: IconName;
  testID?: string;
}

/** Unified tactile segmented switcher adapting to light, dark, and custom color themes. */
export function SegmentedControl<T extends string>(props: {
  options: readonly SegmentedOption<T>[];
  value: () => T;
  onChange: (id: T) => void;
}) {
  return (
    <View class="flex-row gap-1 rounded-xl bg-muted/80 p-1">
      <Each of={props.options} key={(opt) => opt.id}>
        {(opt) => {
          const active = () => props.value() === opt().id;
          return (
            <Button
              testID={opt().testID}
              class={active()
                ? "flex-1 flex-row items-center justify-center gap-1.5 rounded-lg border border-border/60 bg-background py-2"
                : "flex-1 flex-row items-center justify-center gap-1.5 rounded-lg py-2"}
              onPress={() => props.onChange(opt().id)}
            >
              <If when={Boolean(opt().icon)}>
                <Icon
                  name={opt().icon!}
                  size={13}
                  color={active() ? token("primary") : token("muted-foreground")}
                />
              </If>
              <Text class={active() ? "text-xs font-semibold text-foreground" : "text-xs font-medium text-muted-foreground"}>
                {opt().label}
              </Text>
            </Button>
          );
        }}
      </Each>
    </View>
  );
}

/** Centered empty state with a subtle circular icon halo. */
export function EmptyState(props: {
  icon: IconName;
  title: string;
  subtitle?: string;
  action?: UiChildren;
}) {
  return (
    <View class="items-center justify-center gap-3 px-6 py-16">
      <View class="h-14 w-14 items-center justify-center rounded-full border border-border/60 bg-muted/60">
        <Icon name={props.icon} size={24} color={token("muted-foreground")} />
      </View>
      <View class="items-center gap-1">
        <Text class="text-center text-sm font-semibold text-foreground">{props.title}</Text>
        <If when={Boolean(props.subtitle)}>
          <Text class="text-center text-xs leading-5 text-muted-foreground">{props.subtitle ?? ""}</Text>
        </If>
      </View>
      <If when={Boolean(props.action)}>{props.action}</If>
    </View>
  );
}

/** Standard bottom-sheet drag handle + header bar. */
export function SheetHeader(props: {
  title: string;
  subtitle?: string;
  onClose: () => void;
  closeTestID?: string;
}) {
  return (
    <View class="gap-2.5 pb-1">
      <View class="h-1 w-9 self-center rounded-full bg-border" />
      <View class="flex-row items-center justify-between gap-3">
        <View class="min-w-0 flex-1">
          <Text class="text-base font-semibold text-foreground">{props.title}</Text>
          <If when={Boolean(props.subtitle)}>
            <Text class="text-xs text-muted-foreground">{props.subtitle ?? ""}</Text>
          </If>
        </View>
        <Button
          testID={props.closeTestID}
          accessibilityLabel={t("mobile.chat.close")}
          class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted"
          onPress={props.onClose}
        >
          <Icon name="x" size={16} color={token("foreground")} />
        </Button>
      </View>
    </View>
  );
}

export interface ToastNotice {
  id: number;
  kind: "error" | "success" | "info";
  message: string;
}

/** Floating mobile top toast notification (auto-dismisses, tap to close). */
export function ToastBanner(props: {
  toast: () => ToastNotice | null;
  topOffset: number;
  onDismiss: () => void;
}) {
  return (
    <If when={props.toast() !== null}>
      {() => {
        const current = props.toast()!;
        const iconName: IconName =
          current.kind === "error"
            ? "circle-alert"
            : current.kind === "success"
              ? "check"
              : "info";
        const accentColor =
          current.kind === "error"
            ? token("destructive")
            : current.kind === "success"
              ? token("success")
              : token("primary");
        const borderClass =
          current.kind === "error"
            ? "border-destructive/40"
            : current.kind === "success"
              ? "border-primary/40"
              : "border-border";
        return (
          <View
            testID="mobile-toast"
            class="absolute left-4 right-4 z-50"
            style={{ top: props.topOffset }}
          >
            <Button
              testID="mobile-toast-dismiss"
              class={`flex-row items-center gap-2.5 rounded-2xl border ${borderClass} bg-popover/90 px-3.5 py-3 shadow-lg`}
              style={{ glassEffect: "regular", backdropFilter: "blur(16px)" }}
              onPress={props.onDismiss}
            >
              <Icon name={iconName} size={16} color={accentColor} />
              <Text style={{ numberOfLines: 3 }} class="min-w-0 flex-1 text-xs leading-4 text-foreground">
                {current.message}
              </Text>
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>
        );
      }}
    </If>
  );
}
