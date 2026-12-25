# Pig Code UI Plugin SDK (`pig/ui-plugin`)

TypeScript SDK for native NSH UI extensions (`.nshpkg`) running inside Pig Code Desktop (`com.pigcode.desktop`) and Mobile (`com.pigcode.mobile`).

## Quick Start

```tsx
import { Text, View } from "nsh";
import { defineUiExtension } from "pig/ui-plugin";

export default defineUiExtension((api) => {
  const disposeTab = api.registerRightPanelTab({
    id: "hello-inspector",
    title: { en: "Hello Panel", "zh-CN": "示例面板" },
    icon: "sparkles",
    render: () => (
      <View class="flex-1 p-4 gap-2">
        <Text class="text-sm font-medium text-foreground">
          Workspace: {api.activeWorkspace() ?? "None"}
        </Text>
      </View>
    ),
  });

  return () => {
    disposeTab();
  };
});
```

## Publishing a Signed UI Extension

```bash
nsh publish Entry.tsx --extension \
  --host com.pigcode.desktop \
  --api 1.0 \
  --key keys/release.secret \
  --cert keys/release.cert
```

## Optional Runtime Parts

NSH extensions that import optional heavy runtime parts listed in `nsh_engine::host_profile::HOST_PARTS` (such as `nsh/base/plot`, `editor`, `diff`, `rich-editor`, `term`, `emoji-picker`, `zlib`, `crypto`, or `extra-*`) require the packaged host runner to link the part. Because `nsh package` tree-shakes optional `nsh/base` features that the host bundle does not reference, Pig Code Desktop explicitly retains supported extension parts (such as `nsh/base/plot`) in `apps/desktop/app/view.tsx`. (NSH `0.11.0+` natively enables `nsh-engine/updater` on all platforms and supports hot `Extensions.install()` / `Extensions.uninstall()`.)

## Security Boundary

UI extensions run natively inside the NSH shell and are isolated per slot with `<ErrorBoundary>`.
Security-critical surfaces — dangerous command approvals, pairing confirmations, and workspace trust prompts — are owned exclusively by the host and cannot be overridden by extensions.
