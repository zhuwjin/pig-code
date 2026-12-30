import { Text, View } from "nsh";
import type { UiContext } from "../ui-context";
import { ExtensionBoundary } from "./extension-boundary";
import { Icon } from "./icon";
import { activeSkinOf, buildSkinRenderContext } from "./skin-surface";

export function BrandMark(props: { size?: number; ui?: Pick<UiContext, "themeStore" | "uiExtensions"> }) {
  const size = props.size ?? 20;
  const customBrandSkin = () => {
    if (!props.ui) return null;
    const skin = activeSkinOf(props.ui);
    return skin?.chrome?.brandIcon ? skin : null;
  };
  const renderDefault = () => (
    <View
      testID="brand-mark"
      class="shrink-0 items-center justify-center rounded-md border border-border bg-background"
      style={{ width: size, height: size }}
    >
      <Icon name="pig" size={size * 0.8} />
    </View>
  );
  return (
    <>
      <If when={customBrandSkin()}>
        {(skin) => (
          <View
            testID={`skin-brand-icon-${skin().id}`}
            class="shrink-0 items-center justify-center"
            style={{ width: size, height: size }}
          >
            <ExtensionBoundary
              extensionId={skin().extensionId}
              slot={`skin-brand:${skin().id}`}
              silent
              fallback={renderDefault}
              render={() => skin().chrome!.brandIcon!(buildSkinRenderContext(props.ui!, skin()))}
            />
          </View>
        )}
      </If>
      <If when={!customBrandSkin()}>{renderDefault()}</If>
    </>
  );
}

export function SidebarBrand(props: { ui?: Pick<UiContext, "themeStore" | "uiExtensions"> }) {
  return (
    <View
      testID="sidebar-brand"
      style={props.ui?.themeStore.styles("sidebar.brand")}
      class={props.ui ? props.ui.themeStore.classes("sidebar.brand", "min-w-0 flex-row items-center gap-2") : "min-w-0 flex-row items-center gap-2"}
    >
      <BrandMark ui={props.ui} />
      <Text
        testID="sidebar-brand-name"
        style={{ numberOfLines: 1 }}
        class="text-sm font-semibold text-sidebar-foreground"
      >
        Pig Code
      </Text>
    </View>
  );
}
