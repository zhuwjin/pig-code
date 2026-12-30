import { expect, open, test } from "nsh/test";
import { skinThemeId } from "../../../packages/client-core/plugins/ui-extensions";

const MOSS_THEME_ID = skinThemeId("com.pigcode.ext.moss", "moss-glass");

test("UI skin extensions render overlays, surface decorators, chrome overrides, honor security boundaries, and unload cleanly", async () => {
  const app = await open("./App.skins.fixture.tsx", {
    platform: "macos",
    locale: "en",
    width: 1024,
    height: 768,
  });

  // Standalone title-bar widget renders regardless of active skin; skin visuals are off on built-in Pig theme
  await app.waitFor("id:standalone-title-widget");
  expect(app.count("id:standalone-title-widget")).toBe(1);
  expect(app.count("id:brand-mark")).toBe(1);
  expect(app.count("id:send-button")).toBe(1);
  expect(app.count("id:moss-window-overlay-decal")).toBe(0);
  expect(app.count("id:moss-composer-above")).toBe(0);

  // Appearance picker lists the skin with its Skin badge and lets the user activate it atomically
  await app.press("id:btn-mode-appearance");
  await app.waitFor(`id:theme-option-${MOSS_THEME_ID}`);
  expect(app.count(`id:theme-skin-badge-${MOSS_THEME_ID}`)).toBe(1);
  await app.press(`id:theme-option-${MOSS_THEME_ID}`);

  // Switch back to workspace and verify all skin layers are active
  await app.press("id:btn-mode-workspace");
  await app.waitFor("id:moss-window-overlay-decal");
  expect(app.count("id:moss-window-overlay-decal")).toBe(1);
  expect(app.count("id:moss-composer-behind")).toBe(1);
  expect(app.count("id:moss-composer-above")).toBe(1);
  expect(app.count("id:moss-assistant-above")).toBe(1);
  expect(app.count("id:moss-user-above")).toBe(1);
  expect(app.count("id:moss-suggestion-above")).toBeGreaterThan(0);
  expect(app.count("id:moss-titlebar-above")).toBe(1);
  expect(app.count("id:moss-brand-pig")).toBe(1);
  expect(app.count("id:moss-title-switch")).toBe(1);
  expect(app.count("id:moss-send-drop")).toBe(1);

  // Custom skin send button invokes host send action cleanly
  await app.press("id:moss-send-drop");
  await app.waitFor("text:sent:1");

  // Security boundary: showing an ApprovalCard suppresses composer skin decorators automatically
  await app.press("id:btn-toggle-approval");
  await app.waitFor("id:moss-composer-above", { state: "gone" });
  expect(app.count("id:moss-composer-behind")).toBe(0);
  await app.press("id:btn-toggle-approval");
  await app.waitFor("id:moss-composer-above");

  // Crash isolation: broken skin falls back to native brand mark and send button without crashing
  await app.press("id:btn-select-broken");
  await app.waitFor("id:brand-mark");
  expect(app.count("id:send-button")).toBe(1);
  expect(app.count("id:moss-window-overlay-decal")).toBe(0);

  // Switching back to built-in Pig leaves zero skin residue
  await app.press("id:btn-select-moss");
  await app.waitFor("id:moss-window-overlay-decal");
  await app.press("id:btn-select-pig");
  await app.waitFor("id:moss-window-overlay-decal", { state: "gone" });
  expect(app.count("id:moss-composer-above")).toBe(0);
  expect(app.count("id:moss-assistant-above")).toBe(0);
  expect(app.count("id:moss-brand-pig")).toBe(0);
  expect(app.count("id:brand-mark")).toBe(1);
  expect(app.count("id:send-button")).toBe(1);

  // Disabling the skin extension while active immediately strips its visuals and falls back cleanly
  await app.press("id:btn-select-moss");
  await app.waitFor("id:moss-window-overlay-decal");
  await app.press("id:btn-disable-moss");
  await app.waitFor("id:moss-window-overlay-decal", { state: "gone" });
  expect(app.count("id:brand-mark")).toBe(1);
  expect(app.count("id:send-button")).toBe(1);
});
