import { cleanup, effect, type JSX, linkedSignal, reduceMotion, signal, View } from "nsh";
import { Collapsible } from "nsh/base";

const DISCLOSURE_UNMOUNT_MS = 240;

export interface DisclosureTriggerProps {
  class?: string;
  testID?: string;
  role?: "button";
  accessibilityLabel?: string;
  accessibilityState?: { expanded?: boolean };
  onPress?: () => void;
  children: (hovered: () => boolean) => JSX.Element;
}

/**
 * Interactive disclosure trigger row that tracks pointer hover so icons,
 * chevrons (`>` / `v`), and muted text labels highlight in lockstep.
 */
export function DisclosureTrigger(props: DisclosureTriggerProps) {
  const hovered = signal(false);
  return (
    <View
      role={props.role}
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      accessibilityState={props.accessibilityState}
      class={props.class}
      onMouseEnter={() => hovered.set(true)}
      onMouseLeave={() => hovered.set(false)}
      onPress={props.onPress}
    >
      {props.children(() => hovered())}
    </View>
  );
}

export interface DisclosureProps {
  open: () => boolean;
  onToggle?: () => void;
  testID?: string;
  contentTestID?: string;
  accessibilityLabel?: string;
  /** Render the expanded region with the standard left guide rail. */
  rail?: boolean;
  /** Custom wrapper classes for the expanded content container (ignored when `rail` is true). */
  contentClass?: string;
  /** When true, `children` renders its own interactive trigger without wrapping it in a button View. */
  customTrigger?: boolean;
  children: JSX.Element;
  content: JSX.Element;
}

/**
 * Unified conversation disclosure built on official `nsh/base` `Collapsible.reveal`.
 *
 * Spacing lives exclusively on the inner `content` wrapper (never `gap-*` on
 * `Collapsible` itself) so closed regions occupy zero height and expand via
 * native clipped spring reveal without overlapping sibling rows.
 */
export function Disclosure(props: DisclosureProps) {
  let prevOpen = props.open();
  const mounted = linkedSignal(() => {
    const open = props.open();
    if (open) {
      prevOpen = true;
      return true;
    }
    const stayMounted = prevOpen && !reduceMotion();
    prevOpen = false;
    return stayMounted;
  });
  let unmountTimer: ReturnType<typeof setTimeout> | undefined;
  effect(() => {
    if (props.open()) {
      if (unmountTimer !== undefined) {
        clearTimeout(unmountTimer);
        unmountTimer = undefined;
      }
      return;
    }
    if (!mounted()) return;
    if (unmountTimer !== undefined) clearTimeout(unmountTimer);
    unmountTimer = setTimeout(() => {
      unmountTimer = undefined;
      if (!props.open()) mounted.set(false);
    }, DISCLOSURE_UNMOUNT_MS);
  });
  cleanup(() => {
    if (unmountTimer !== undefined) clearTimeout(unmountTimer);
  });
  return (
    <Collapsible
      open={props.open()}
      reveal
      class="w-full min-w-0"
      content={
        <View
          testID={props.contentTestID}
          class={props.rail
            ? "ml-2 mt-1 overflow-hidden border-l border-border/80 pl-3.5 pt-1 pb-0.5"
            : (props.contentClass ?? "pt-1.5")}
        >
          <If when={mounted()}>{props.content}</If>
        </View>
      }
    >
      <If
        when={!props.customTrigger && Boolean(props.onToggle)}
        else={props.children}
      >
        <View
          role="button"
          testID={props.testID}
          accessibilityLabel={props.accessibilityLabel}
          accessibilityState={{ expanded: props.open() }}
          class="w-full min-w-0"
          onPress={props.onToggle}
        >
          {props.children}
        </View>
      </If>
    </Collapsible>
  );
}
