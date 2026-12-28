import { expect, open, test } from "nsh/test";
import { modeForPermissions, permissionsForMode } from "../app/commands";
import { resolveSettingsTarget } from "../app/components/settings/settings-page";
import { PLUGIN_THEME_SLOTS } from "../app/themes";

function openApp() {
  return open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 840,
  });
}

test("maps guardian exec mode and resolves legacy settings navigation targets", () => {
  const perms = permissionsForMode("guardian");
  expect(perms).toEqual({
    sandbox: { mode: "workspace_write" },
    approval: "on_request",
    reviewer: "agent",
  });
  expect(modeForPermissions(perms)).toBe("guardian");
  expect(modeForPermissions(permissionsForMode("auto"))).toBe("auto");

  expect(resolveSettingsTarget("general")).toEqual({ page: "general" });
  expect(resolveSettingsTarget("shortcuts")).toEqual({ page: "shortcuts" });
  expect(resolveSettingsTarget("tools")).toEqual({ page: "tools" });
  expect(resolveSettingsTarget("developer")).toEqual({ page: "tools" });
  expect(resolveSettingsTarget("security_rules")).toEqual({ page: "security", securityTab: "rules" });
  expect(resolveSettingsTarget("plugins")).toEqual({ page: "extensions", extensionsTab: "plugins" });
  expect(resolveSettingsTarget("marketplace")).toEqual({ page: "extensions", extensionsTab: "marketplace" });
  expect(resolveSettingsTarget("skills")).toEqual({ page: "extensions", extensionsTab: "skills" });
  expect(resolveSettingsTarget("mcp")).toEqual({ page: "extensions", extensionsTab: "mcp" });
  expect(resolveSettingsTarget("hooks")).toEqual({ page: "extensions", extensionsTab: "hooks" });
  expect(resolveSettingsTarget("remote_devices")).toEqual({ page: "hosts", hostsTab: "devices" });
  expect(resolveSettingsTarget("remote")).toEqual({ page: "hosts", hostsTab: "sync" });

  // Approval prompts must not be plugin-overridable.
  expect(PLUGIN_THEME_SLOTS.has("approval.root")).toBe(false);
});

test("exposes guardian mode, visual MCP CRUD, hooks toggle, and Context & MCP right panel", async () => {
  const app = await openApp();
  await app.waitFor("id:composer-input", { timeout: 10000 });

  // 1. Select Guardian execution mode from PermissionPicker.
  await app.press("id:exec-mode");
  await app.waitFor("id:exec-mode-guardian", { timeout: 10000 });
  await app.press("id:exec-mode-guardian");
  await app.waitUntil(() => app.texts().includes("安全自治 (Guardian)"), { timeout: 10000 });

  // 2. Open Settings -> Security & Permissions and verify Guardian + Rules tabs.
  await app.press("id:settings-open");
  await app.waitFor("id:settings-security", { timeout: 10000 });
  await app.press("id:settings-security");
  await app.waitFor("id:security-guardian-section", { timeout: 10000 });
  expect(app.shows("id:security-guardian-model")).toBe(true);
  await app.press("id:security-tab-rules");
  await app.waitFor("id:security-trusted-projects", { timeout: 10000 });
  expect(app.shows("id:security-trusted-projects")).toBe(true);

  // 3. Open Extensions -> MCP Servers and add, toggle, and delete a stdio MCP server.
  await app.press("id:settings-extensions");
  await app.waitFor("id:mcp-settings", { timeout: 10000 });
  await app.press("id:mcp-add");
  await app.waitFor("id:mcp-editor", { timeout: 10000 });
  await app.type("id:mcp-name-input", "demo-fs");
  await app.type("id:mcp-command-input", "npx");
  await app.type("id:mcp-args-input", "-y @modelcontextprotocol/server-filesystem .");
  await app.press("id:mcp-save");
  await app.waitFor("id:mcp-server-user-demo-fs", { timeout: 10000 });

  // Toggle disabled and back on.
  await app.press("id:mcp-toggle-demo-fs");
  await app.waitUntil(
    () => app.accessibility("id:mcp-toggle-demo-fs")?.checked === "false",
    { timeout: 10000 },
  );
  await app.press("id:mcp-toggle-demo-fs");
  await app.waitUntil(
    () => app.accessibility("id:mcp-toggle-demo-fs")?.checked === "true",
    { timeout: 10000 },
  );

  // 4. Toggle Hooks master switch in Extensions -> Hooks.
  await app.press("id:extensions-tab-hooks");
  await app.waitFor("id:hooks-settings", { timeout: 10000 });
  await app.waitUntil(() => app.enabled("id:hooks-enabled-toggle"), { timeout: 10000 });
  await app.press("id:hooks-enabled-toggle");
  await app.waitUntil(
    () => app.accessibility("id:hooks-enabled-toggle")?.checked === "true",
    { timeout: 10000 },
  );
  await app.press("id:hooks-enabled-toggle");

  // 5. Return to workspace, open Right Panel -> Context & MCP tab, and inspect MCP + jump back.
  await app.press("id:settings-back");
  await app.waitFor("id:settings-page", { state: "gone", timeout: 10000 });
  await app.press("id:right-panel-toggle");
  await app.waitFor("id:right-tab-add", { timeout: 10000 });
  await app.press("id:right-tab-add");
  await app.waitFor("id:right-tab-add-context", { timeout: 10000 });
  await app.press("id:right-tab-add-context");
  await app.waitFor("id:right-context-panel", { timeout: 10000 });
  await app.waitUntil(() => app.texts().includes("demo-fs"), { timeout: 10000 });

  // Jump directly from Context panel to Settings -> Extensions -> MCP and delete demo-fs.
  await app.press("id:context-manage-mcp");
  await app.waitFor("id:mcp-server-user-demo-fs", { timeout: 10000 });
  await app.press("id:mcp-delete-demo-fs");
  await app.waitFor("id:mcp-server-user-demo-fs", { state: "gone", timeout: 10000 });
}, 90000);
