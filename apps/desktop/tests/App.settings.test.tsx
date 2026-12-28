import { expect, open, test } from "nsh/test";
import { normalizeWorkspacePathKey } from "../app/ui-context";

async function openApp(reducedMotion = false, untrusted = false) {
  const app = await open(untrusted ? "./App.untrusted-selftest.tsx" : "./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1440,
    height: 900,
    reducedMotion,
  });
  await app.waitFor("text:mock-model", { timeout: 10000 });
  return app;
}

test("opens model settings, lists models and tests the connection", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-page");
  await app.press("id:settings-models");
  await app.waitFor("id:provider-edit-mock", { timeout: 10000 });
  expect(app.texts()).toContain("模型设置");
  expect(app.texts()).toContain("Mock");
  expect(app.texts()).toContain("mock-model");

  await app.press("id:models-tab");
  expect(app.texts()).toContain("mock-model");
  await app.press("id:providers-tab");
  await app.press("id:provider-edit-mock");
  await app.hover("id:provider-format");
  await app.press("id:provider-format");
  await app.press("id:provider-format-OpenAiChat");
  await app.press("id:provider-test-mock");
  await app.waitFor("连接成功 · HTTP 200", { timeout: 20000 });
  expect(app.spanStyle("text:连接成功 · HTTP 200").color).toBe("#16a34aff");
  await app.press("id:settings-appearance");
  await app.waitFor("id:theme-picker");
  await app.press("id:settings-back");
  await app.waitFor("id:settings-page", { state: "gone" });
  expect(app.count("id:composer-input")).toBe(1);
});

test("uses dedicated pages for models, appearance and plugin management", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  expect(app.count("id:settings-navigation")).toBe(1);
  expect(app.count("id:sidebar-add-workspace")).toBe(0);
  expect(app.count("id:open-search")).toBe(0);
  expect(app.count("id:terminal-toggle")).toBe(0);
  expect(app.count("id:right-panel-toggle")).toBe(0);
  expect(app.count("id:theme-picker")).toBe(0);

  await app.press("id:settings-appearance");
  await app.waitFor("id:theme-picker");
  expect(app.count("id:plugin-package-path")).toBe(0);

  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-plugins");
  await app.press("id:extensions-tab-plugins");
  await app.waitFor("id:plugin-manager-page");
  expect(app.count("id:theme-picker")).toBe(0);
  expect(app.count("id:plugin-package-path")).toBe(0);
  expect(app.count("id:plugin-manual-install-open")).toBe(1);
  expect(app.texts()).toContain("手动安装插件");

  app.onPick((request) => {
    const exts = request.filters.flatMap((filter) => filter.extensions);
    if (exts.includes("pub")) {
      return [{ name: "root.pub", data: new Uint8Array([1, 2, 3, 4]) }];
    }
    return [{ name: "demo.pigpkg", data: new Uint8Array([5, 6, 7, 8]) }];
  });
  await app.press("id:plugin-manual-install-open");
  await app.waitFor("id:plugin-manual-install-dialog");
  expect(app.texts()).toContain("安装签名插件");
  expect(app.enabled("id:plugin-install")).toBe(false);

  await app.press("id:plugin-package-browse");
  await app.waitFor("id:plugin-package-picked");
  expect(app.value("id:plugin-package-path")).toBe("demo.pigpkg");
  expect(app.enabled("id:plugin-install")).toBe(false);

  await app.press("id:plugin-root-browse");
  await app.waitFor("id:plugin-root-picked");
  expect(app.value("id:plugin-root-path")).toBe("root.pub");
  expect(app.enabled("id:plugin-install")).toBe(true);

  await app.press("id:plugin-install-cancel");
  await app.waitFor("id:plugin-manual-install-dialog", { state: "gone" });

  await app.press("id:settings-models");
  expect(app.count("id:plugin-manager-page")).toBe(0);
  expect(app.texts()).toContain("模型设置");
  await app.press("id:settings-back");
  await app.waitFor("id:settings-page", { state: "gone" });
});

test("toggles the native developer performance HUD", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-navigation");
  await app.waitFor("id:settings-general");
  await app.press("id:settings-general");
  await app.waitFor("id:appearance-diagnostics-toggle");
  await app.press("id:appearance-diagnostics-toggle");
  await app.waitFor("id:developer-show-fps");
  expect(app.texts()).toContain("显示性能 HUD");

  await app.waitUntil(() => app.enabled("id:developer-show-fps"), { timeout: 10000 });
  expect(app.accessibility("id:developer-show-fps")?.checked).toBe("false");

  await app.press("id:developer-show-fps");
  await app.waitUntil(
    () => app.accessibility("id:developer-show-fps")?.checked === "true",
    { timeout: 10000 },
  );

  await app.press("id:developer-show-fps");
  await app.waitUntil(
    () => app.accessibility("id:developer-show-fps")?.checked === "false",
    { timeout: 10000 },
  );
});

test("toggles the OS sandbox switch in developer settings", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-navigation");
  await app.waitFor("id:settings-security");
  await app.press("id:settings-security");
  await app.waitFor("id:security-settings");
  expect(app.texts()).toContain("启用系统沙盒");

  await app.waitUntil(() => app.enabled("id:developer-sandbox-enabled"), { timeout: 10000 });
  await app.press("id:developer-sandbox-enabled");
  await app.waitUntil(
    () => app.texts().includes("已显式关闭系统沙盒——命令将不经操作系统沙盒隔离运行。"),
    { timeout: 10000 },
  );

  await app.press("id:developer-sandbox-enabled");
  await app.waitUntil(
    () => !app.texts().includes("已显式关闭系统沙盒——命令将不经操作系统沙盒隔离运行。"),
    { timeout: 10000 },
  );

  // Capability tier badges render once sandbox is enabled.
  await app.waitFor("id:developer-sandbox-capabilities", { timeout: 10000 });
  expect(app.shows("id:developer-sandbox-tier")).toBe(true);
  expect(app.shows("id:developer-sandbox-cap-write")).toBe(true);
  expect(app.shows("id:developer-sandbox-cap-read-deny")).toBe(true);

  // Enabling degraded write-only fallback requires explicit confirmation.
  await app.waitFor("id:developer-sandbox-allow-degraded", { timeout: 10000 });
  await app.press("id:developer-sandbox-allow-degraded");
  await app.waitFor("id:developer-sandbox-degraded-confirm", { timeout: 10000 });
  await app.press("id:developer-sandbox-degraded-confirm-cancel");
  await app.waitFor("id:developer-sandbox-degraded-confirm", { state: "gone", timeout: 10000 });
  expect(app.accessibility("id:developer-sandbox-allow-degraded")?.checked).toBe("false");

  await app.press("id:developer-sandbox-allow-degraded");
  await app.waitFor("id:developer-sandbox-degraded-confirm", { timeout: 10000 });
  await app.press("id:developer-sandbox-degraded-confirm-confirm");
  await app.waitFor("id:developer-sandbox-degraded-confirm", { state: "gone", timeout: 10000 });
  await app.waitUntil(
    () => app.accessibility("id:developer-sandbox-allow-degraded")?.checked === "true",
    { timeout: 10000 },
  );

  // Disabling degraded mode turns it off directly without confirmation.
  await app.press("id:developer-sandbox-allow-degraded");
  await app.waitUntil(
    () => app.accessibility("id:developer-sandbox-allow-degraded")?.checked === "false",
    { timeout: 10000 },
  );
  expect(app.count("id:developer-sandbox-degraded-confirm")).toBe(0);

  // Network policy allows switching to domain allowlist and editing domains.
  expect(app.count("id:developer-sandbox-allowed-domains")).toBe(0);
  await app.press("id:developer-sandbox-network-mode-allowlist");
  await app.waitFor("id:developer-sandbox-allowed-domains", { timeout: 10000 });
  await app.type("id:developer-sandbox-allowed-domains", "github.com, crates.io");
  await app.press("id:developer-sandbox-unknown-domain-prompt");
  await app.press("id:developer-sandbox-network-mode-allow");
  await app.waitFor("id:developer-sandbox-allowed-domains", { state: "gone", timeout: 10000 });

  // Desktop control (Computer Use) lives in Built-in Tools, defaults to disabled, and reveals app policy inputs when enabled.
  await app.press("id:settings-tools");
  await app.waitFor("id:developer-desktop-section", { timeout: 10000 });
  expect(app.accessibility("id:developer-desktop-enabled")?.checked).toBe("false");
  expect(app.count("id:developer-desktop-denied-apps")).toBe(0);
  await app.press("id:developer-desktop-enabled");
  await app.waitFor("id:developer-desktop-denied-apps", { timeout: 10000 });
  expect(app.accessibility("id:developer-desktop-enabled")?.checked).toBe("true");
  await app.type("id:developer-desktop-denied-apps", "wechat, slack");
  await app.press("id:developer-desktop-enabled");
  await app.waitFor("id:developer-desktop-denied-apps", { state: "gone", timeout: 10000 });
});

test("creates, edits and deletes providers and models through real config", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.press("id:settings-models");
  await app.press("id:provider-add");
  await app.press("id:preset-custom");
  await app.waitFor("id:model-add-custom-1");
  if (app.count("id:provider-name") === 0) await app.press("id:provider-edit-custom-1");
  await app.clear("id:provider-name");
  await app.type("id:provider-name", "Mock Copy");
  await app.press("id:provider-requires-key");

  await app.press("id:model-add-custom-1");
  await app.type("id:model-id", "mock-copy-model");
  await app.type("id:model-name", "Mock Copy Model");
  await app.press("id:advanced-toggle");
  for (const id of ["model-vision", "model-pdf", "cap-structured", "cap-strict-tools"]) {
    expect(app.shows(`id:${id}-check`)).toBe(false);
    await app.press(`id:${id}`);
    expect(app.shows(`id:${id}-check`)).toBe(true);
  }
  await app.press("id:model-vision");
  expect(app.shows("id:model-vision-check")).toBe(false);
  await app.press("id:model-vision");
  expect(app.shows("id:model-vision-check")).toBe(true);
  await app.type("id:model-reasoning", "low");
  await app.press("id:add-level");
  await app.type("id:model-reasoning", "high");
  await app.press("id:add-level");
  await app.press("id:default-level-low");
  expect(app.value("id:model-id")).toBe("mock-copy-model");
  await app.press("id:model-save");
  await app.waitFor("id:model-edit-custom-1-mock-copy-model");
  expect(app.texts()).toContain("视觉");

  await app.press("id:model-toggle-custom-1-mock-copy-model");
  await app.press("id:model-edit-custom-1-mock-copy-model");
  await app.type("id:model-name", " Edited");
  await app.press("id:model-save");
  await app.waitFor("Mock Copy Model Edited");

  await app.type("id:provider-name", " Renamed");
  await app.waitFor("Mock Copy Renamed");

  await app.press("id:model-delete-custom-1-mock-copy-model");
  await app.waitFor("id:model-delete-custom-1-mock-copy-model", { state: "gone" });
  await app.press("id:provider-delete-custom-1");
  await app.waitFor("确认删除");
  await app.type("id:provider-name", " Stable");
  await app.waitFor("Mock Copy Renamed Stable");
  await app.waitFor("确认删除");
  await app.press("id:provider-delete-custom-1");
  await app.waitFor("id:provider-select-custom-1", { state: "gone" });
});

test("adds a preset provider and maintains models in the fleet table", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.press("id:settings-models");
  await app.press("id:provider-add");
  await app.waitFor("id:preset-picker");
  await app.type("id:preset-search", "DeepSeek");
  await app.press("id:preset-card-0");
  await app.waitFor("id:model-edit-custom-1-deepseek-flash");
  expect(app.texts()).toContain("DeepSeek");

  await app.press("id:models-tab");
  expect(app.texts()).toContain("上下文");
  expect(app.texts()).toContain("输出");
  expect(app.texts()).toContain("能力");
  expect(app.texts()).toContain("推理等级");
  expect(app.texts()).toContain("deepseek-v4-flash");
  await app.press("id:fleet-provider-settings-custom-1");
  await app.waitFor("id:model-edit-custom-1-deepseek-flash");

  // Default web search tool definition + improved reasoning level editor
  await app.press("id:model-edit-custom-1-deepseek-flash");
  await app.waitFor("id:model-editor");
  await app.press("id:advanced-toggle");
  await app.waitFor("id:web-search-fill-default");
  await app.press("id:web-search-fill-default");
  expect(app.value("id:web-search-json")).toContain("web_search_20250305");
  await app.waitFor("id:web-search-reset-default");
  await app.press("id:web-search-reset-default");
  expect(app.value("id:web-search-json")).toBe("");
  await app.waitFor("id:quick-add-level-medium");
  await app.press("id:quick-add-level-medium");
  await app.waitFor("id:level-row-medium");
  await app.drag("id:drag-level-medium", { x: 0, y: -40 });
  await app.press("id:del-level-medium");
  await app.waitFor("id:level-row-medium", { state: "gone" });
  expect(app.value("id:model-reasoning")).toBe("");
  await app.press("id:model-cancel");
});

test("stores and clears provider keys without exposing them in the page", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.press("id:settings-models");
  await app.waitFor("id:provider-edit-mock", { timeout: 10000 });
  await app.press("id:provider-edit-mock");
  await app.press("id:provider-toggle-mask");
  await app.press("id:provider-toggle-mask");
  await app.type("id:provider-api-key", "selftest-secret");
  await app.wait(600);
  await app.waitUntil(() => app.value("id:provider-api-key") === "", { timeout: 20000 });
  expect(app.texts()).not.toContain("selftest-secret");
  await app.waitFor("id:provider-missing-key-mock", { state: "gone" });

  await app.press("id:provider-clear-key-mock");
  await app.waitUntil(() => !app.enabled("id:provider-clear-key-mock"), { timeout: 20000 });
  await app.waitFor("id:provider-missing-key-mock");

  await app.type("id:provider-api-key", "selftest-secret-2");
  await app.wait(600);
  await app.waitUntil(() => app.value("id:provider-api-key") === "", { timeout: 20000 });
  await app.waitFor("id:provider-missing-key-mock", { state: "gone" });
});


test("opens remote control settings with account login and device-code pairing", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-hosts");
  await app.press("id:settings-hosts");
  await app.waitFor("id:hosts-tab-sync");
  await app.press("id:hosts-tab-sync");
  await app.waitFor("id:remote-settings");
  expect(app.texts()).toContain("远程控制与账号");
  expect(app.texts()).toContain("设备码配对登录");
  expect(app.count("id:remote-auth-card")).toBe(1);
  expect(app.count("id:remote-device-code-card")).toBe(1);
  await app.press("id:remote-server-url-toggle");
  await app.waitFor("id:remote-server-url");
  expect(app.value("id:remote-server-url")).toBe("https://relay.pigcode.dev");
  expect(app.enabled("id:remote-sign-in")).toBe(false);
  expect(app.enabled("id:remote-start-device-code")).toBe(true);

  await app.type("id:remote-username", "alice");
  await app.type("id:remote-password", "super-secret-pass");
  expect(app.enabled("id:remote-sign-in")).toBe(true);
});

test("opens bots settings and creates a custom bot with capability boundaries", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-bots");
  await app.press("id:settings-bots");
  await app.waitFor("id:bot-settings");
  expect(app.texts()).toContain("Bot 与分层记忆");
  await app.waitFor("id:bot-card-pig-architect", { timeout: 10000 });
  expect(app.shows("id:bot-card-pig-architect")).toBe(true);
  expect(app.shows("id:bot-card-pig-orchestrator")).toBe(true);

  await app.press("id:bots-create");
  await app.waitFor("id:bot-editor");
  await app.type("id:bot-name-input", "Security Auditor");
  await app.type("id:bot-description-input", "Reviews security boundaries");
  await app.type("id:bot-prompt-input", "Audit every permission gate carefully.");
  await app.press("id:bot-save");
  await app.waitFor("id:bot-card-security-auditor", { timeout: 10000 });
  expect(app.texts()).toContain("Security Auditor");

  await app.press("id:bot-delete-security-auditor");
  await app.waitFor("id:bot-card-security-auditor", { state: "gone", timeout: 10000 });
});


test("configures browser automation defaults in developer settings", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-navigation");
  await app.waitFor("id:settings-tools");
  await app.press("id:settings-tools");
  await app.waitFor("id:developer-browser-section");
  expect(app.texts()).toContain("浏览器自动化");
  expect(app.count("id:developer-browser-cdp-url")).toBe(0);

  await app.press("id:developer-browser-mode-attach");
  await app.waitFor("id:developer-browser-cdp-url");
  await app.type("id:developer-browser-cdp-url", "http://127.0.0.1:9222");
  await app.press("id:developer-browser-mode-headed");
  await app.waitFor("id:developer-browser-cdp-url", { state: "gone" });

  await app.press("id:developer-browser-mode-headless");
});


test("views and maintains user skills with project trust boundaries", async () => {
  const app = await openApp(false, true);
  await app.press("id:settings-open");
  await app.waitFor("id:settings-extensions");
  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-skills");
  await app.press("id:extensions-tab-skills");
  await app.waitFor("id:skills-settings");
  expect(app.texts()).toContain("技能");

  await app.press("id:skills-create");
  await app.waitFor("id:skill-editor");
  expect(app.accessibility("id:skill-editor")?.role).toBe("dialog");
  await app.keyboard.press("escape");
  await app.waitFor("id:skill-editor", { state: "gone" });
  await app.press("id:skills-create");
  await app.waitFor("id:skill-editor");
  await app.type("id:skill-directory", "Invalid Directory");
  await app.press("id:skill-editor-save");
  await app.waitFor("id:skill-form-error");
  expect(app.texts()).toContain("技能目录需使用 1–64 个小写字母、数字或连字符。");
  await app.clear("id:skill-directory");
  await app.type("id:skill-directory", "settings-test-skill");
  await app.clear("id:skill-markdown");
  await app.type(
    "id:skill-markdown",
    "---\nname: settings-test-skill\ndescription: Settings page test skill\nwhen_to_use: During settings tests\n---\n\nFirst body.\n",
  );
  await app.press("id:skill-editor-save");
  await app.waitFor("id:skill-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("id:skill-card-settings-test-skill");
  expect(app.texts()).toContain("Settings page test skill");
  expect(app.texts()).toContain("适用场景：During settings tests");
  expect(app.accessibility("id:skill-toggle-settings-test-skill")?.label).toBe("启用或停用settings-test-skill");

  await app.type("id:skills-search", "no-such-skill");
  await app.waitFor("id:skills-no-matches");
  await app.clear("id:skills-search");
  await app.waitFor("id:skill-card-settings-test-skill");

  await app.press("id:skill-open-settings-test-skill");
  await app.waitFor("id:skill-editor");
  expect(app.enabled("id:skill-directory")).toBe(false);
  await app.clear("id:skill-markdown");
  await app.type(
    "id:skill-markdown",
    "---\nname: settings-test-skill\ndescription: Updated settings skill\n---\n\nUpdated body.\n",
  );
  await app.press("id:skill-editor-save");
  await app.waitFor("id:skill-editor", { state: "gone", timeout: 10000 });
  await app.waitFor("Updated settings skill");

  await app.press("id:skill-toggle-settings-test-skill");
  await app.waitUntil(
    () => app.accessibility("id:skill-toggle-settings-test-skill")?.checked === "false",
    { timeout: 10000 },
  );
  await app.press("id:skill-toggle-settings-test-skill");
  await app.waitUntil(
    () => app.accessibility("id:skill-toggle-settings-test-skill")?.checked === "true",
    { timeout: 10000 },
  );

  await app.press("id:settings-back");
  await app.waitFor("id:composer-input");
  await app.type("id:composer-input", "seed project workspace");
  await app.press("id:send-button");
  await app.waitFor("id:project-trust-dialog", { timeout: 10000 });
  await app.waitUntil(() => app.value("id:composer-input") === "seed project workspace", { timeout: 10000 });
  expect(app.accessibility("id:project-trust-dialog")?.role).toBe("dialog");
  expect(app.texts()).toContain("信任此项目？");
  expect(app.dialogs().length).toBe(0);
  await app.press("role:button[暂不信任]");
  await app.waitFor("id:project-trust-dialog", { state: "gone" });
  expect(app.value("id:composer-input")).toBe("seed project workspace");
  expect(app.texts()).not.toContain("Conclusion: MOCK_REPLY_OK");
  await app.press("id:settings-open");
  await app.waitFor("id:settings-extensions");
  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-skills");
  await app.press("id:extensions-tab-skills");
  await app.press("id:skills-scope-project");
  await app.waitFor("id:skills-untrusted", { timeout: 10000 });
  await app.waitFor("id:skills-trust-workspace");
  await app.press("id:skills-workspace-trigger");
  expect(app.count("text:workspace")).toBe(2);
  expect(app.count("text:选择其他项目…")).toBe(0);
  await app.press("id:skills-workspace-trigger");
  expect(app.enabled("id:skills-create")).toBe(false);
  expect(app.count("id:skill-card-settings-test-skill")).toBe(0);
  expect(app.texts()).toContain("信任此工作区后才会显示其中的项目技能。");
  await app.press("id:skills-trust-workspace");
  await app.waitFor("id:skills-untrusted", { state: "gone", timeout: 10000 });
  await app.waitUntil(() => app.enabled("id:skills-create"), { timeout: 10000 });
  expect(app.count("id:skill-card-settings-test-skill")).toBe(0);
  await app.press("id:skills-scope-user");
  await app.waitFor("id:skill-card-settings-test-skill");

  app.onDialog((dialog) => {
    expect(dialog.title).toBe("删除settings-test-skill？");
    expect(dialog.buttons).toContain("删除");
    return "删除";
  });
  await app.press("id:skill-delete-settings-test-skill");
  await app.waitFor("id:skill-card-settings-test-skill", { state: "gone", timeout: 10000 });
}, 90000);


test("skills settings works with reduced motion and a narrower viewport", async () => {
  const app = await openApp(true);
  await app.press("id:settings-open");
  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-skills");
  await app.press("id:extensions-tab-skills");
  await app.waitFor("id:skills-settings");
  await app.press("id:skills-create");
  await app.waitFor("id:skill-editor");
  await app.keyboard.press("escape");
  await app.waitFor("id:skill-editor", { state: "gone" });

  await app.press("id:skills-create");
  await app.waitFor("id:skill-editor");
  await app.type("id:skill-directory", "reduced-motion-skill");
  await app.press("id:skill-editor-save");
  await app.waitFor("id:skill-card-reduced-motion-skill", { timeout: 10000 });
  await app.setViewport(1100, 760);
  await app.waitFor("id:skill-toggle-reduced-motion-skill");
  await app.press("id:skill-toggle-reduced-motion-skill");
  await app.waitUntil(
    () => app.accessibility("id:skill-toggle-reduced-motion-skill")?.checked === "false",
    { timeout: 10000 },
  );
  await app.press("id:skill-open-reduced-motion-skill");
  await app.waitFor("id:skill-editor");
  await app.press("id:skill-editor-close");
  await app.waitFor("id:skill-editor", { state: "gone" });

  app.onDialog(() => "删除");
  await app.press("id:skill-delete-reduced-motion-skill");
  await app.waitFor("id:skill-card-reduced-motion-skill", { state: "gone", timeout: 10000 });
});


test("prompts for workspace trust and applies the approved decision", async () => {
  const app = await openApp(false, true);
  await app.type("id:composer-input", "trust this workspace");
  await app.press("id:send-button");
  await app.waitFor("id:project-trust-dialog", { timeout: 10000 });
  await app.waitUntil(() => app.value("id:composer-input") === "trust this workspace", { timeout: 10000 });
  expect(app.texts().some((text) => text.includes("项目级 Hooks、技能、MCP 服务和其他配置"))).toBe(true);
  expect(app.dialogs().length).toBe(0);
  expect(app.texts()).not.toContain("Conclusion: MOCK_REPLY_OK");
  await app.press("role:button[信任项目]");
  await app.waitFor("id:project-trust-dialog", { state: "gone" });
  expect(app.value("id:composer-input")).toBe("trust this workspace");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("id:workspace-row");

  await app.press("id:settings-open");
  await app.waitFor("id:settings-extensions");
  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-skills");
  await app.press("id:extensions-tab-skills");
  await app.waitFor("id:skills-settings", { timeout: 10000 });
  await app.press("id:skills-scope-project");
  await app.waitUntil(() => app.enabled("id:skills-create"), { timeout: 10000 });
  expect(app.count("id:skills-untrusted")).toBe(0);
  expect(app.dialogs().length).toBe(0);
}, 90000);

test("normalizes macOS /private symlink aliases for local workspace trust matching", () => {
  expect(normalizeWorkspacePathKey("/private/var/folders/ab/workspace/", null)).toBe(
    normalizeWorkspacePathKey("/var/folders/ab/workspace", null),
  );
  expect(normalizeWorkspacePathKey("/private/tmp/demo", null)).toBe("/tmp/demo");
  expect(normalizeWorkspacePathKey("/private/var/folders/ab/workspace", "remote-1")).toBe(
    "/private/var/folders/ab/workspace",
  );
});

test("bot private workspace chats do not prompt to trust an untrusted startup project", async () => {
  const app = await openApp(false, true);
  await app.waitFor("id:sidebar-bot-pig-architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.type("id:composer-input", "bot trust exemption check");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  expect(app.count("id:project-trust-dialog")).toBe(0);
}, 60000);

test("searches settings by Chinese and English keywords and jumps to deep tabs", async () => {
  const app = await openApp();
  await app.press("id:settings-open");
  await app.waitFor("id:settings-search-input");

  // Search "fps" -> jump to General and auto-expand Diagnostics.
  await app.press("id:settings-appearance");
  await app.waitFor("id:theme-picker");
  await app.type("id:settings-search-input", "fps");
  await app.waitFor("id:settings-search-result-diagnostics-fps");
  await app.press("id:settings-search-result-diagnostics-fps");
  await app.waitFor("id:developer-show-fps", { timeout: 10000 });
  expect(app.value("id:settings-search-input")).toBe("");

  // Search "权限" -> jump directly to Security -> Rules & Trust tab.
  await app.type("id:settings-search-input", "权限");
  await app.waitFor("id:settings-search-result-permissions");
  await app.press("id:settings-search-result-permissions");
  await app.waitFor("id:security-permissions-section", { timeout: 10000 });

  // Search "cdp" -> jump directly to Built-in Tools -> Browser Automation.
  await app.type("id:settings-search-input", "cdp");
  await app.waitFor("id:settings-search-result-browser-automation");
  await app.press("id:settings-search-result-browser-automation");
  await app.waitFor("id:developer-browser-section", { timeout: 10000 });

  // Search "毛玻璃" -> jump to Appearance and scroll/reveal Window Material at the bottom.
  await app.type("id:settings-search-input", "毛玻璃");
  await app.waitFor("id:settings-search-result-window-glass");
  await app.press("id:settings-search-result-window-glass");
  await app.waitFor("id:appearance-window-glass", { timeout: 10000 });

  // Unmatched query displays empty state and clear button restores grouped nav.
  await app.type("id:settings-search-input", "no-such-setting-xyz");
  await app.waitFor("text:没有匹配的设置项");
  await app.press("id:settings-search-clear");
  await app.waitFor("id:settings-group-general");
});
