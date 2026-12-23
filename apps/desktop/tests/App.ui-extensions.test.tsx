import { Text, View } from "nsh";
import { expect, open, test } from "nsh/test";
import { UiExtensionRegistry } from "../../../packages/client-core/plugins/ui-extensions";
import { createTestHost, PluginError } from "../../../sdk/pig-plugin/mod";
import { defineUiExtension } from "../../../sdk/pig-ui-plugin/mod";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import { createDesktopExtensionBindings } from "../app/view";

test("backend SDK ctx.ui.handle serves UI bridge methods and reports missing handlers", async () => {
  const host = await createTestHost({
    applier: (ctx) => {
      ctx.ui.handle<{ query: string }, { hits: string[] }>("search", ({ query }) => ({
        hits: [`match:${query}`],
      }));
    },
  }).start();

  const res = await host.invokeUi<{ hits: string[] }>("search", { query: "pig" });
  expect(res).toEqual({ hits: ["match:pig"] });

  let caught: unknown = null;
  try {
    await host.invokeUi("missingMethod", {});
  } catch (error) {
    caught = error;
  }
  expect(caught instanceof PluginError).toBe(true);
  expect((caught as PluginError).code).toBe("not_found");

  host.stop();
});

test("UiExtensionRegistry activates dev extensions, isolates activation failures, and cleans up disposers", async () => {
  const store = new AgentStore(true, false);
  const themeStore = new ThemeStore();
  const registry = new UiExtensionRegistry("desktop");
  await registry.activate(createDesktopExtensionBindings(store, themeStore));

  const good = await registry.registerLocalExtension(
    "com.pigcode.ext.good",
    defineUiExtension((api) => {
      api.registerRightPanelTab({
        id: "diagram-tab",
        title: { en: "Diagram", "zh-CN": "架构图" },
        icon: "layers",
        render: () => <Text>Diagram Content</Text>,
      });
      api.registerBackground({
        id: "aurora-bg",
        name: { en: "Aurora", "zh-CN": "极光" },
        render: () => <View testID="aurora-canvas" />,
      });
    }),
  );
  expect(good.ok).toBe(true);
  expect(registry.rightPanelTabs()).toHaveLength(1);
  expect(registry.backgrounds()).toHaveLength(1);

  const bad = await registry.registerLocalExtension("com.pigcode.ext.broken", () => {
    throw new Error("activation exploded");
  });
  expect(bad.ok).toBe(false);
  expect(bad.error).toContain("activation exploded");
  const brokenInfo = registry.installed().find((e) => e.id === "com.pigcode.ext.broken");
  expect(brokenInfo?.state).toBe("failed");

  registry.setActiveBackground("aurora-bg");
  expect(registry.activeBackground()?.id).toBe("aurora-bg");

  registry.unregisterLocalExtension("com.pigcode.ext.good");
  expect(registry.rightPanelTabs()).toHaveLength(0);
  expect(registry.backgrounds()).toHaveLength(0);
  expect(registry.activeBackground()).toBeNull();
});

test("UI extension slots render right panel tabs, custom tool cards, heroes, status widgets, and isolate crashing extensions", async () => {
  const app = await open("./App.ui-extensions.fixture.tsx", {
    platform: "macos",
    locale: "en",
    width: 1024,
    height: 768,
  });

  // 1. Right panel renders extension tab and catches crashing extension tab cleanly
  await app.press("id:open-ext-tab");
  await app.waitFor("id:demo-right-panel-body");
  expect(app.count("id:demo-right-panel-body")).toBe(1);
  expect(app.texts()).toContain("Hello from Native UI Extension");

  await app.press("id:open-crash-tab");
  await app.waitFor("id:extension-error-right-panel:crashing-tab");
  expect(app.count("id:extension-error-right-panel:crashing-tab")).toBe(1);

  // 2. Custom tool renderer renders matching tool, and crashing tool renderer falls back to built-in card
  await app.press("id:show-tools");
  await app.waitFor("id:custom-diagram-card");
  expect(app.count("id:custom-diagram-card")).toBe(1);
  expect(app.texts()).toContain("Custom Diagram: architecture.mmd");
  expect(app.count("id:tool-tool-crash")).toBe(1);

  // 2b. Streaming CallTool starts with default card (null from custom renderer), then transitions live to loading and done UI
  expect(app.count("id:tool-tool-stream-proxy")).toBe(1);
  await app.press("id:stream-to-running");
  await app.waitFor("id:streaming-ui-loading");
  expect(app.count("id:streaming-ui-loading")).toBe(1);
  expect(app.count("id:tool-tool-stream-proxy")).toBe(0);
  await app.press("id:stream-to-done");
  await app.waitFor("id:streaming-ui-done");
  expect(app.count("id:streaming-ui-done")).toBe(1);
  expect(app.texts()).toContain("Streaming Done: Canvas Ready");

  // 3. Custom Hero override renders cleanly
  await app.press("id:show-hero");
  await app.waitFor("id:demo-custom-hero");
  expect(app.count("id:demo-custom-hero")).toBe(1);
  expect(app.texts()).toContain("Welcome to Custom Hero");

  // 4. Status widget renders in SessionStatusBar
  await app.press("id:show-status");
  await app.waitFor("id:demo-status-pill");
  expect(app.count("id:demo-status-pill")).toBe(1);
  expect(app.texts()).toContain("EXT:OK");

  // 5. Plugins settings merges paired backend + UI extension into one unified card
  //    and embeds the extension's settings section inside that card instead of a separate bottom block
  await app.press("id:show-plugins");
  await app.waitFor("id:plugin-card-com.pigcode.demo-server");
  expect(app.count("id:plugin-card-com.pigcode.demo-server")).toBe(1);
  // Paired UI extension is merged into the server plugin card instead of duplicated
  expect(app.count("id:plugin-card-com.pigcode.ext.demo")).toBe(0);
  expect(app.count("id:ui-extensions-settings-sections")).toBe(0);
  // Settings section lives inside the card's chevron drawer: collapsed by default, opens on press, collapses on second press
  expect(app.texts()).not.toContain("EMBEDDED-SETTINGS-OK");
  await app.press("id:plugin-details-com.pigcode.demo-server");
  await app.waitFor("text:EMBEDDED-SETTINGS-OK");
  await app.press("id:plugin-details-com.pigcode.demo-server");
  await app.waitFor("text:EMBEDDED-SETTINGS-OK", { state: "gone" });

  // 6. Disabling the unified plugin immediately hides its UI slots, and re-enabling restores them
  await app.press("id:theme-package-com.pigcode.demo-server");
  await app.press("id:show-status");
  expect(app.count("id:demo-status-pill")).toBe(0);

  await app.press("id:show-plugins");
  await app.press("id:theme-package-com.pigcode.demo-server");
  await app.press("id:show-status");
  await app.waitFor("id:demo-status-pill");
  expect(app.count("id:demo-status-pill")).toBe(1);

  // 7. Uninstalling removes both backend package and paired UI extension cleanly
  await app.press("id:show-plugins");
  await app.press("id:plugin-uninstall-com.pigcode.demo-server");
  await app.waitFor("id:plugin-uninstall-confirm");
  await app.press("id:plugin-uninstall-confirm");
  await app.waitFor("id:plugin-card-com.pigcode.demo-server", { state: "gone" });
  await app.press("id:show-status");
  expect(app.count("id:demo-status-pill")).toBe(0);
});
