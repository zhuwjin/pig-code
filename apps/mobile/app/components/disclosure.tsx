import { effect, type JSX, reduceMotion, signal, View } from "nsh";
import { Collapsible } from "nsh/base";

const DISCLOSURE_UNMOUNT_MS = 220;

export interface MobileDisclosureProps {
  open: () => boolean;
  onToggle?: () => void;
  testID?: string;
  contentTestID?: string;
  accessibilityLabel?: string;
  rail?: boolean;
  contentClass?: string;
  children: JSX.Element;
  content: JSX.Element;
}

/**
 * Conversation timeline disclosure using official `nsh/base` `Collapsible.reveal`
 * with the same subtle left vertical guide rail used in Pig Code Desktop.
 */
export function MobileDisclosure(props: MobileDisclosureProps) {
  const mounted = signal(props.open());
  let unmountTimer: ReturnType<typeof setTimeout> | undefined;

  effect(() => {
    if (props.open()) {
      if (unmountTimer !== undefined) {
        clearTimeout(unmountTimer);
        unmountTimer = undefined;
      }
      if (!mounted()) mounted.set(true);
      return;
    }
    if (!mounted()) return;
    if (unmountTimer !== undefined) clearTimeout(unmountTimer);
    if (reduceMotion()) {
      mounted.set(false);
      return;
    }
    unmountTimer = setTimeout(() => {
      unmountTimer = undefined;
      if (!props.open()) mounted.set(false);
    }, DISCLOSURE_UNMOUNT_MS);
  });

  effect(() => () => {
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
    </Collapsible>
  );
}
