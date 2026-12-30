import { View, reduceMotion, type JSX, type ViewStyle } from "nsh";
import type {
  UiSkinRenderContext,
  UiSkinSurfaceTarget,
} from "../../../../sdk/pig-ui-plugin/index";
import type { RegisteredSkin } from "../../../../packages/client-core/plugins/ui-extensions";
import type { UiContext } from "../ui-context";
import { ExtensionBoundary } from "./extension-boundary";

/** Returns the active UI skin matching the currently selected ThemeStore id, if any. */
export function activeSkinOf(ui: Pick<UiContext, "themeStore" | "uiExtensions">): RegisteredSkin | null {
  return ui.uiExtensions?.activeSkinForTheme(ui.themeStore.activeId()) ?? null;
}

/** Returns `true` when any skin, extension, or theme background layer is active. */
export function hasCustomBackground(ui: Pick<UiContext, "themeStore" | "uiExtensions">): boolean {
  return Boolean(
    activeSkinOf(ui)?.background ||
    ui.uiExtensions?.activeBackground() ||
    ui.themeStore.background(),
  );
}

export function buildSkinRenderContext(
  ui: Pick<UiContext, "themeStore" | "uiExtensions">,
  skin: RegisteredSkin,
): UiSkinRenderContext {
  return {
    api: ui.uiExtensions!.apiFor(skin.extensionId),
    extensionId: skin.extensionId,
    themeMode: ui.themeStore.resolvedMode(),
    reducedMotion: reduceMotion(),
  };
}

/**
 * Renders the active skin's `behind` / `above` decorative layers for a specific surface.
 * Both layers are strictly host-enforced `pointer-events-none` and isolated inside
 * `<ExtensionBoundary silent>`, so skins can never hijack input or crash the workspace.
 */
export function SkinSurfaceDecorators(props: {
  ui: Pick<UiContext, "themeStore" | "uiExtensions">;
  target: UiSkinSurfaceTarget;
  layer: "behind" | "above";
  focused?: boolean;
  streaming?: boolean;
  active?: boolean;
  disabled?: boolean;
}) {
  const entry = () => {
    if (props.disabled) return null;
    const skin = activeSkinOf(props.ui);
    if (!skin) return null;
    const decorator = skin.decorators?.[props.target];
    const renderFn = props.layer === "behind" ? decorator?.behind : decorator?.above;
    if (!renderFn) return null;
    return { skin, renderFn };
  };
  return (
    <If when={entry()}>
      {(matched) => (
        <View
          testID={`skin-decorator-${props.target}-${props.layer}`}
          class="absolute inset-0"
          style={{ pointerEvents: "none" }}
        >
          <ExtensionBoundary
            extensionId={matched().skin.extensionId}
            slot={`skin:${matched().skin.id}:${props.target}:${props.layer}`}
            silent
            render={() =>
              matched().renderFn({
                ...buildSkinRenderContext(props.ui, matched().skin),
                target: props.target,
                focused: props.focused,
                streaming: props.streaming,
                active: props.active,
              })
            }
          />
        </View>
      )}
    </If>
  );
}

/**
 * Wraps a surface element so active skin `behind` and `above` decorators can hug or slightly
 * overflow its edges without clipping. When no decorator is active for this target, renders
 * without adding extra decorator nodes.
 */
export function SkinSurface(props: {
  ui: Pick<UiContext, "themeStore" | "uiExtensions">;
  target: UiSkinSurfaceTarget;
  focused?: boolean;
  streaming?: boolean;
  active?: boolean;
  disabled?: boolean;
  class?: string;
  style?: ViewStyle;
  children: JSX.Element;
}) {
  const hasDecorator = () => {
    if (props.disabled) return false;
    const decorator = activeSkinOf(props.ui)?.decorators?.[props.target];
    return Boolean(decorator?.behind || decorator?.above);
  };
  return (
    <View
      class={hasDecorator() ? `relative ${props.class ?? ""}`.trim() : props.class}
      style={props.style}
    >
      <SkinSurfaceDecorators
        ui={props.ui}
        target={props.target}
        layer="behind"
        focused={props.focused}
        streaming={props.streaming}
        active={props.active}
        disabled={props.disabled}
      />
      {props.children}
      <SkinSurfaceDecorators
        ui={props.ui}
        target={props.target}
        layer="above"
        focused={props.focused}
        streaming={props.streaming}
        active={props.active}
        disabled={props.disabled}
      />
    </View>
  );
}

/**
 * Z3 full-window decorative overlay (e.g. corner foliage, light shafts, ambient particles).
 * Rendered above main workspace chrome and strictly below popovers, dialogs, and security prompts.
 */
export function SkinWindowOverlay(props: UiContext) {
  const activeOverlay = () => {
    const skin = activeSkinOf(props);
    if (!skin?.windowOverlay) return null;
    return skin;
  };
  return (
    <If when={activeOverlay()}>
      {(skin) => (
        <View
          testID={`skin-window-overlay-${skin().id}`}
          class="absolute inset-0"
          style={{ pointerEvents: "none" }}
        >
          <ExtensionBoundary
            extensionId={skin().extensionId}
            slot={`skin-overlay:${skin().id}`}
            silent
            render={() => skin().windowOverlay!(buildSkinRenderContext(props, skin()))}
          />
        </View>
      )}
    </If>
  );
}

/** Renders the active skin's titleBarWidget plus any standalone extension titleBarWidgets. */
export function SkinTitleBarWidgets(props: UiContext) {
  const skinWidget = () => {
    const skin = activeSkinOf(props);
    if (!skin?.chrome?.titleBarWidget) return null;
    return skin;
  };
  const standaloneWidgets = () => props.uiExtensions?.titleBarWidgets() ?? [];
  return (
    <If when={Boolean(skinWidget()) || standaloneWidgets().length > 0}>
      <View
        testID="title-bar-extension-widgets"
        desktop={{ windowDrag: false }}
        class="mr-1 shrink-0 flex-row items-center gap-1"
      >
        <If when={skinWidget()}>
          {(skin) => (
            <View
              testID={`skin-title-bar-widget-${skin().id}`}
              desktop={{ windowDrag: false }}
              class="shrink-0 items-center justify-center"
              style={{ maxWidth: 120, maxHeight: 28 }}
            >
              <ExtensionBoundary
                extensionId={skin().extensionId}
                slot={`skin-title-bar:${skin().id}`}
                silent
                render={() => skin().chrome!.titleBarWidget!(buildSkinRenderContext(props, skin()))}
              />
            </View>
          )}
        </If>
        <Each of={standaloneWidgets()} key={(widget) => `${widget.extensionId}:${widget.id}`}>
          {(widget) => (
            <View
              testID={`extension-title-bar-widget-${widget().id}`}
              desktop={{ windowDrag: false }}
              class="shrink-0 items-center justify-center"
              style={{ maxWidth: 120, maxHeight: 28 }}
            >
              <ExtensionBoundary
                extensionId={widget().extensionId}
                slot={`title-bar:${widget().id}`}
                silent
                render={() =>
                  widget().render({
                    api: props.uiExtensions!.apiFor(widget().extensionId),
                    extensionId: widget().extensionId,
                  })
                }
              />
            </View>
          )}
        </Each>
      </View>
    </If>
  );
}
