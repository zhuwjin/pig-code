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
  await app.waitFor("id:sidebar-bot-pig-orchestrator", { timeout: 10000 });

  // 1. Clicking a Bot contact enters its main thread directly without needing "New task".
  await app.press("id:sidebar-bot-pig-orchestrator");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.type("id:composer-input", "main thread check");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });

  // Switching to another Bot and back restores pig-orchestrator's persistent main thread.
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:hero-active-bot >> text:Architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-orchestrator");
  await app.waitFor("main thread check", { timeout: 10000 });

  // 2. Branch a side thread from the TitleBar and switch back to Main.
  await app.press("id:bot-new-side-thread");
  await app.waitFor("id:title-bot-tabs >> text:副线程", { timeout: 10000 });
  await app.press("id:bot-thread-main");
  await app.waitFor("main thread check", { timeout: 10000 });

  // 3. Open the Right Bot Inspector via the global right-panel toggle (Profile + Capabilities + Memory).
  await app.press("id:right-panel-toggle");
  await app.waitFor("id:bot-inspector-pig-orchestrator", { timeout: 10000 });

  // Edit persona prompt -> Save -> Rollback button appears and works.
  await app.type("id:inspector-bot-prompt", " Always summarize diffs first.");
  await app.press("id:inspector-bot-save");
  await app.waitFor("id:inspector-bot-rollback", { timeout: 10000 });
  await app.press("id:inspector-bot-rollback");
  await app.waitFor("已回退上一版人设指令", { timeout: 10000 });

  // Capabilities tab shows explicit switches.
  await app.press("id:bot-inspector-tabs-capabilities");
  await app.waitFor("id:inspector-cap-mcp", { timeout: 10000 });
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
  await app.waitFor("id:sidebar-quick-create-bot", { timeout: 10000 });

  // Quick create only requires a name (and optional starter template) -> drops directly into chat.
  await app.press("id:sidebar-quick-create-bot");
  await app.waitFor("id:bot-quick-create-dialog", { timeout: 10000 });
  await app.type("id:bot-quick-name", "Release Buddy");
  await app.press("id:bot-quick-template-advisor");
  await app.press("id:bot-quick-create-submit");
  await app.waitFor("id:sidebar-bot-release-buddy", { timeout: 10000 });
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });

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

test("manages and runs routines in both Bot Inspector and Project mode right panel", async () => {
  const app = await openApp();
  await app.waitFor("id:right-panel-toggle", { timeout: 10000 });

  // 1. Project mode: open workspace Routines from Right Panel "+" tab menu.
  await app.press("id:right-panel-toggle");
  await app.waitFor("id:right-tab-add", { timeout: 10000 });
  await app.press("id:right-tab-add");
  await app.waitFor("id:right-tab-add-routines", { timeout: 10000 });
  await app.press("id:right-tab-add-routines");
  await app.waitFor("id:routines-panel", { timeout: 10000 });
  expect(app.texts()).toContain("项目例行任务");

  await app.press("id:routines-create");
  await app.waitFor("id:routine-editor", { timeout: 10000 });
  await app.type("id:routine-name-input", "Nightly Workspace Check");
  await app.type("id:routine-prompt-input", "Inspect README and report status.");
  await app.press("id:routine-save");
  await app.waitFor("id:routine-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("Nightly Workspace Check", { timeout: 10000 });

  // 2. Bot mode: open Bot Inspector -> Routines tab -> create and Run Now.
  await app.waitFor("id:sidebar-bot-pig-architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:bot-inspector-tabs-routines", { timeout: 10000 });
  await app.press("id:bot-inspector-tabs-routines");
  await app.waitFor("Bot 例行任务", { timeout: 10000 });

  // Bot routines list is cleanly isolated from Project routines.
  expect(app.texts()).not.toContain("Nightly Workspace Check");

  await app.press("id:routines-create");
  await app.waitFor("id:routine-editor", { timeout: 10000 });
  await app.type("id:routine-name-input", "Morning Digest");
  await app.type("id:routine-prompt-input", "Summarize project updates.");
  await app.press("id:routine-save");
  await app.waitFor("id:routine-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("text:立即试运行", { timeout: 10000 });

  // Trigger manual Run Now against real pig-daemon + mock provider.
  await app.press("text:立即试运行");
  await app.waitFor("成功 · manual", { timeout: 20000 });
  expect(app.texts().some((text) => text.includes("MOCK_REPLY_OK"))).toBe(true);

  // 3. Global Routines Center from sidebar: unified view across Project & Bot scopes + Webhook copy + Run Timeline.
  await app.press("id:sidebar-nav-routines");
  await app.waitFor("id:routines-workspace", { timeout: 10000 });
  await app.waitFor("id:title-routines-workspace", { timeout: 10000 });
  await app.waitFor("Nightly Workspace Check", { timeout: 10000 });
  await app.waitFor("Morning Digest", { timeout: 10000 });

  // Create a Webhook routine directly from Global Routines Center and check copy-trigger button.
  await app.press("id:routines-center-create");
  await app.waitFor("id:routine-editor", { timeout: 10000 });
  await app.type("id:routine-name-input", "CI Webhook Trigger");
  await app.type("id:routine-prompt-input", "Inspect incoming CI webhook event.");
  await app.press("id:routine-schedule-kind-webhook");
  await app.press("id:routine-save");
  await app.waitFor("id:routine-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("CI Webhook Trigger", { timeout: 10000 });
  await app.waitFor("复制触发命令", { timeout: 10000 });

  // Switch to Global Run Timeline tab and verify the earlier Morning Digest execution appears.
  await app.press("id:routines-center-tabs-runs");
  await app.waitFor("Morning Digest", { timeout: 10000 });
  expect(app.texts().some((text) => text.includes("MOCK_REPLY_OK"))).toBe(true);
});

test("creates a multi-bot team channel, tracks shared tasks, and runs @mention collaboration", async () => {
  const app = await openApp();
  await app.waitFor("id:sidebar-bot-pig-orchestrator", { timeout: 10000 });
  await app.waitFor("id:sidebar-create-channel", { timeout: 10000 });

  // 1. Create a Team Channel from the Bot-mode sidebar.
  await app.press("id:sidebar-create-channel");
  await app.waitFor("id:team-create-dialog", { timeout: 10000 });
  await app.waitFor("id:team-create-member-pig-orchestrator", { timeout: 10000 });
  await app.press("id:team-create-member-pig-orchestrator");
  await app.type("id:team-create-name", "Release Room");
  await app.type("id:team-create-description", "Coordinate coder and architect");
  await app.press("id:team-create-submit");
  await app.waitFor("id:team-create-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("id:team-workspace", { timeout: 10000 });
  await app.waitFor("id:title-team-channel", { timeout: 10000 });
  await app.waitFor("id:team-task-board", { timeout: 10000 });
  // New channels must NOT implicitly inherit the Project-mode cwd as a bound workspace.
  expect(app.count("id:team-workspace-chip-0")).toBe(0);

  // 2. Add a shared task (which also posts a live milestone card in chat) and cycle its status on the Shared Task Board.
  await app.type("id:team-task-title-input", "Verify release notes");
  await app.press("id:team-task-add-btn");
  await app.waitFor("已创建任务", { timeout: 10000 });
  await app.press("id:team-task-board >> text:待办");
  await app.waitFor("id:team-task-board >> text:进行中", { timeout: 10000 });

  // 3. Click @mention chip, send a message, and receive a real Bot reply from pig-daemon.
  await app.press("id:team-mention-chip-pig-orchestrator");
  await app.type("id:team-composer-input", "please check status");
  await app.press("id:team-composer-send");
  await app.waitFor("id:team-msg-from-pig-orchestrator", { timeout: 25000 });
  expect(app.texts().some((text) => text.includes("MOCK_REPLY_OK"))).toBe(true);

  // Channel turns must stay isolated and never pollute the Bot DM sidebar with unread badges.
  expect(app.count("id:sidebar-bot-unread-pig-orchestrator")).toBe(0);

  // 4. Open Channel Settings from the right panel, assign an explicit Lead Bot, and save.
  await app.press("id:team-settings-btn");
  await app.waitFor("id:team-settings-dialog", { timeout: 10000 });
  await app.press("id:team-settings-lead-pig-architect");
  await app.press("id:team-settings-save");
  await app.waitFor("id:team-settings-dialog", { state: "gone", timeout: 10000 });

  // 5. Create an isolated topic thread inside the channel and switch back to Main chat.
  await app.press("id:team-new-thread");
  await app.waitFor("id:team-thread-main", { timeout: 10000 });
  await app.press("id:team-thread-main");
  await app.waitFor("id:team-msg-from-pig-orchestrator", { timeout: 10000 });

  // 6. Global RightPanel close + reopen toggles the Team Channel panel (never Project file changes).
  await app.press("id:right-panel-close");
  await app.waitFor("id:right-panel-toggle", { timeout: 10000 });
  await app.press("id:right-panel-toggle");
  await app.waitFor("id:team-task-board", { timeout: 10000 });

  // 6b. Team Channel Routines tab: create routine with precheck command and run now -> posts into channel.
  await app.press("id:team-panel-tabs-routines");
  await app.waitFor("id:team-routines-panel", { timeout: 10000 });
  await app.waitFor("频道例行任务", { timeout: 10000 });
  await app.press("id:routines-create");
  await app.waitFor("id:routine-editor", { timeout: 10000 });
  await app.type("id:routine-name-input", "Release Readiness Check");
  await app.type("id:routine-prompt-input", "Check release status.");
  await app.type("id:routine-precheck-input", "exit 1");
  await app.press("id:routine-save");
  await app.waitFor("id:routine-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("Release Readiness Check", { timeout: 10000 });
  await app.waitFor("前置检查", { timeout: 10000 });
  await app.press("text:立即试运行");
  await app.waitFor("成功 · manual", { timeout: 20000 });
  await app.waitFor("已投递到频道", { timeout: 10000 });
  await app.waitFor("[Routine: Release Readiness Check]", { timeout: 10000 });

  // 7. Switching back to a single Bot switches the global RightPanel to that Bot's Inspector cleanly.
  await app.press("id:sidebar-bot-pig-orchestrator");
  await app.waitFor("id:team-workspace", { state: "gone", timeout: 10000 });
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.waitFor("id:bot-inspector-pig-orchestrator", { timeout: 10000 });
});

test("configures bot default workspace and mounted folders in Bot Inspector", async () => {
  const app = await openApp();
  // Project mode: selecting a local workspace exposes the isolated Worktree toggle.
  await app.waitFor("id:hero-cwd", { timeout: 10000 });
  expect(app.count("id:hero-worktree-toggle")).toBe(0);
  await app.press("id:hero-cwd");
  await app.press("id:hero-cwd-open-folder");
  await app.waitFor("id:directory-picker-dialog", { timeout: 10000 });
  await app.press("id:directory-picker-confirm");
  await app.waitFor("id:directory-picker-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("id:hero-worktree-toggle", { timeout: 10000 });
  await app.press("id:hero-worktree-toggle");

  // Bot mode: both workspace selector and project worktree toggle stay hidden.
  await app.waitFor("id:sidebar-bot-pig-architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  expect(app.shows("id:hero-active-bot")).toBe(true);
  expect(app.count("id:hero-cwd")).toBe(0);
  expect(app.count("id:hero-worktree-toggle")).toBe(0);
  await app.press("id:right-panel-toggle");
  await app.waitFor("id:inspector-bot-workspace-section", { timeout: 10000 });
  expect(app.texts()).toContain("工作区与派发白名单");

  await app.type("id:inspector-bot-folder-input", "~/Projects/shared-docs");
  await app.press("id:inspector-bot-folder-add");
  await app.waitFor("id:inspector-bot-folder-remove-0", { timeout: 10000 });
  expect(app.texts()).toContain("~/Projects/shared-docs");

  await app.press("id:inspector-bot-save");
  await app.waitFor("id:inspector-bot-notice", { timeout: 10000 });

  await app.press("id:inspector-bot-folder-remove-0");
  await app.waitFor("id:inspector-bot-folder-remove-0", { state: "gone", timeout: 10000 });
  await app.press("id:inspector-bot-save");
  await app.waitFor("id:inspector-bot-notice", { timeout: 10000 });

  // Capabilities tab: manage Bot private skills and Skill/MCP access policies.
  await app.press("id:bot-inspector-tabs-capabilities");
  await app.waitFor("id:inspector-bot-skills", { timeout: 10000 });
  await app.waitFor("id:inspector-bot-mcp", { timeout: 10000 });
  await app.press("id:inspector-bot-skill-create");
  await app.waitFor("id:inspector-bot-skill-editor", { timeout: 10000 });
  await app.type("id:inspector-bot-skill-dir", "arch-review");
  await app.press("id:inspector-bot-skill-save");
  await app.waitFor("id:inspector-bot-skill-arch-review", { timeout: 10000 });
  await app.type("id:composer-input", "/new");
  await app.waitFor("id:slash-skill-new-skill", { timeout: 10000 });
  await app.keyboard.press("tab");
  expect(app.count("id:composer-chip-skill")).toBe(1);
  await app.type("id:composer-input", "run /not-a-skill check");
  await app.press("id:send-button");
  await app.waitFor("id:user-skill-new-skill", { timeout: 15000 });
  expect(app.count("id:user-skill-not-a-skill")).toBe(0);
  await app.waitFor("id:stop-button", { state: "gone", timeout: 15000 });
  await app.press("id:inspector-bot-skill-toggle-arch-review");
  await app.waitUntil(
    () => app.accessibility("id:inspector-bot-skill-toggle-arch-review")?.checked === "false",
    { timeout: 10000 },
  );
  await app.press("id:inspector-bot-skill-delete-arch-review");
  await app.waitFor("id:inspector-bot-skill-arch-review", { state: "gone", timeout: 10000 });
  await app.press("id:inspector-bot-skill-mode-own_only");
  await app.press("id:inspector-bot-mcp-mode-selected");
});

test("selects hero wordmark shader effects in appearance settings", async () => {
  const app = await openApp();
  await app.waitFor("id:hero-pig-code-wordmark", { timeout: 10000 });
  await app.press("id:settings-open");
  await app.press("id:settings-appearance");
  await app.waitFor("id:settings-hero-effect-preview", { timeout: 10000 });
  for (const id of ["aurora", "glass", "matrix", "nebula", "chrome"]) {
    await app.press(`id:hero-effect-${id}`);
  }
  await app.press("id:settings-back");
  await app.waitFor("id:hero-pig-code-wordmark", { timeout: 10000 });
  expect(app.count("id:hero-pig-code-wordmark")).toBe(1);
});
