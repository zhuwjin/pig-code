import { expect, open, test } from "nsh/test";

function openApp() {
  return open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 800,
  });
}

test("bot contact main thread, side thread switching, and right bot inspector with memory editing", async () => {
  const app = await openApp();
  await app.waitFor("id:sidebar-mode", { timeout: 10000 });
  await app.press("id:sidebar-mode-bot");
  await app.waitFor("id:sidebar-bot-pig-coder", { timeout: 10000 });

  // 1. Clicking a Bot contact enters its main thread directly without needing "New task".
  await app.press("id:sidebar-bot-pig-coder");
  await app.waitFor("id:title-bot-inspector", { timeout: 10000 });
  await app.type("id:composer-input", "main thread check");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });

  // Switching to another Bot and back restores pig-coder's persistent main thread.
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:title-bot-inspector >> text:Architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-coder");
  await app.waitFor("main thread check", { timeout: 10000 });

  // 2. Branch a side thread from the TitleBar and switch back to Main.
  await app.press("id:bot-new-side-thread");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.press("id:bot-thread-main");
  await app.waitFor("main thread check", { timeout: 10000 });

  // 3. Click Bot name in TitleBar to open the Right Bot Inspector (Profile + Capabilities + Memory).
  await app.press("id:title-bot-inspector");
  await app.waitFor("id:bot-inspector-pig-coder", { timeout: 10000 });

  // Edit persona prompt -> Save -> Rollback button appears and works.
  await app.type("id:inspector-bot-prompt", " Always summarize diffs first.");
  await app.press("id:inspector-bot-save");
  await app.waitFor("id:inspector-bot-rollback", { timeout: 10000 });
  await app.press("id:inspector-bot-rollback");
  await app.waitFor("已回退上一版人设指令", { timeout: 10000 });

  // Capabilities tab shows explicit switches.
  await app.press("id:bot-inspector-tabs-capabilities");
  await app.waitFor("id:inspector-cap-workspace_tools", { timeout: 10000 });
  expect(app.shows("id:inspector-cap-control_plane")).toBe(true);

  // Memory tab inspects MEMORY.md via bot.memory.inspect and saves with automatic secret redaction.
  await app.press("id:bot-inspector-tabs-memory");
  await app.waitFor("id:inspector-memory-budget", { timeout: 10000 });
  await app.waitFor("id:inspector-memory-file-MEMORY.md", { timeout: 10000 });
  await app.type("id:inspector-memory-editor", "\n- token sk-proj-UITESTREDACTION1234567890\n");
  await app.press("id:inspector-memory-save");
  await app.waitFor("id:inspector-memory-notice", { timeout: 10000 });
  expect(app.texts().some((text) => text.includes("脱敏"))).toBe(true);
});

test("quick creates a bot from sidebar and bootstraps persona via /setup with inline undo", async () => {
  const app = await openApp();
  await app.waitFor("id:sidebar-mode", { timeout: 10000 });
  await app.press("id:sidebar-mode-bot");
  await app.waitFor("id:sidebar-quick-create-bot", { timeout: 10000 });

  // Quick create only requires a name (and optional starter template) -> drops directly into chat.
  await app.press("id:sidebar-quick-create-bot");
  await app.waitFor("id:bot-quick-create-dialog", { timeout: 10000 });
  await app.type("id:bot-quick-name", "Release Buddy");
  await app.press("id:bot-quick-template-advisor");
  await app.press("id:bot-quick-create-submit");
  await app.waitFor("id:sidebar-bot-release-buddy", { timeout: 10000 });
  await app.waitFor("id:title-bot-inspector", { timeout: 10000 });

  // Conversational /setup updates the Bot's instructions and displays an inline Undo banner.
  await app.type("id:composer-input", "/setup Always reply with crisp release checklists.");
  await app.press("id:send-button");
  await app.waitFor("id:bot-setup-banner", { timeout: 10000 });
  expect(app.shows("id:bot-setup-undo")).toBe(true);
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });

  // Clicking Undo reverts the persona update and clears the banner.
  await app.press("id:bot-setup-undo");
  await app.waitFor("id:bot-setup-banner", { state: "gone", timeout: 10000 });
});
