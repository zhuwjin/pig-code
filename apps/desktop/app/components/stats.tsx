import { View } from "nsh";
import type { UiContext } from "../ui-context";
import { ExtensionBoundary } from "./extension-boundary";

/**
 * Host slot rendered below the composer. Built-in statistics have been
 * extracted to the standalone `token-stats` UI extension; this container stays
 * empty until one or more UI extensions register status widgets.
 */
export function SessionStatusBar(props: UiContext) {
  const statusWidgets = () => props.uiExtensions?.statusWidgets() ?? [];
  return (
    <If when={statusWidgets().length > 0}>
      <View testID="session-status" class="w-full flex-row flex-wrap items-center justify-center gap-2 px-1 pt-1">
        <Each of={statusWidgets()} key={(widget) => widget.id}>
          {(widget) => (
            <ExtensionBoundary
              extensionId={widget().extensionId}
              slot={`status:${widget().id}`}
              silent
              render={() =>
                widget().render({
                  api: props.uiExtensions!.apiFor(widget().extensionId),
                  extensionId: widget().extensionId,
                })
              }
            />
          )}
        </Each>
      </View>
    </If>
  );
}
