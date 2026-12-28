import { Scroll, View } from "nsh";
import { ShortcutsSettingsSection } from "../shortcuts-ui";

export function ShortcutsSettings() {
  return (
    <View testID="shortcuts-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }}>
        <View class="w-full max-w-[960px] gap-6 p-6">
          <ShortcutsSettingsSection />
        </View>
      </Scroll>
    </View>
  );
}
