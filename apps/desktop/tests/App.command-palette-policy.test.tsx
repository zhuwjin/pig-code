import { expect, open, test } from "nsh/test";
import { ShortcutStore, canonicalizeRecordedCombo, effectiveCombo } from "../app/shortcuts";

test("ShortcutStore detects conflicts, applies overrides, validates modifiers, and resets cleanly", () => {
  const shortcuts = new ShortcutStore();
  expect(shortcuts.bindingFor("quick_open")).toBe("mod+p");

  const conflict = shortcuts.setBinding("quick_open", "mod+k");
  expect(conflict.ok).toBe(false);
  if (!conflict.ok) expect(conflict.reason).toBe("conflict");

  // Platform-equivalent conflict: ctrl+k on Windows/Linux and cmd+k on macOS match mod+k.
  expect(effectiveCombo("ctrl+k", "windows")).toBe(effectiveCombo("mod+k", "windows"));
  expect(effectiveCombo("cmd+k", "macos")).toBe(effectiveCombo("mod+k", "macos"));
  expect(canonicalizeRecordedCombo("ctrl+shift+p", "windows")).toBe("mod+shift+p");
  expect(canonicalizeRecordedCombo("cmd+shift+p", "macos")).toBe("mod+shift+p");

  // Bare letters without a modifier are rejected; function keys are allowed.
  const bare = shortcuts.setBinding("quick_open", "a");
  expect(bare.ok).toBe(false);
  if (!bare.ok) expect(bare.reason).toBe("invalid");

  const fnKey = shortcuts.setBinding("quick_open", "f6");
  expect(fnKey.ok).toBe(true);
  expect(shortcuts.bindingFor("quick_open")).toBe("f6");

  const ok = shortcuts.setBinding("quick_open", "mod+shift+p");
  expect(ok.ok).toBe(true);
  expect(shortcuts.bindingFor("quick_open")).toBe("mod+shift+p");
  expect(shortcuts.isCustomized("quick_open")).toBe(true);

  shortcuts.resetBinding("quick_open");
  expect(shortcuts.bindingFor("quick_open")).toBe("mod+p");
  expect(shortcuts.isCustomized("quick_open")).toBe(false);
});

test("Command Palette actions, Quick File Open, Hooks CRUD, and Permissions/Deny-Read editors work end-to-end", async () => {
  const app = await open("./App.command-palette-policy.fixture.tsx", {
    platform: "macos",
    locale: "zh-CN",
    width: 1120,
    height: 840,
    reducedMotion: true,
  });

  // 1. Command Palette: '>' prefix filters directly to built-in actions and runs selected action
  await app.waitFor("id:global-search-input");
  await app.type("id:global-search-input", ">终端");
  await app.waitFor("text:显示 / 隐藏底部终端");
  await app.press("id:search-action-0");
  await app.waitFor("text:action:terminal-toggled");

  // 2. Quick Open: fuzzy filter workspace files, attach @file and preview
  await app.press("id:nav-quick-open");
  await app.waitFor("id:quick-open-input");
  await app.type("id:quick-open-input", "view.tsx");
  await app.waitFor("text:view.tsx");
  await app.press("id:quick-open-attach-0");
  await app.waitFor("text:attached:apps/desktop/app/view.tsx");

  await app.press("id:nav-quick-open");
  await app.waitFor("id:quick-open-input");
  await app.type("id:quick-open-input", "view.tsx");
  await app.waitFor("text:view.tsx");
  await app.press("id:quick-open-row-0");
  await app.waitFor("text:preview:apps/desktop/app/view.tsx");

  // 3. Hooks visual editor: add, toggle, and delete a pre_tool_use hook
  await app.press("id:nav-hooks");
  await app.waitFor("id:hooks-add-pre_tool_use");
  await app.press("id:hooks-add-pre_tool_use");
  await app.type("id:hooks-command-input-pre_tool_use", "npm run lint");
  await app.type("id:hooks-matcher-input-pre_tool_use", "Edit|Write");
  await app.press("id:hooks-save-pre_tool_use");
  await app.waitFor("id:hook-row-pre_tool_use-0");
  expect(app.texts()).toContain("npm run lint");
  expect(app.texts()).toContain("Edit|Write");
  await app.press("id:hook-delete-pre_tool_use-0");
  await app.waitFor("id:hook-row-pre_tool_use-0", { state: "gone" });

  // 4. Security settings: permissions.toml allow/deny rules + sandbox.deny_read
  await app.press("id:nav-security");
  await app.waitFor("id:security-tab-rules");
  await app.press("id:security-tab-rules");
  await app.waitFor("id:permissions-pattern-input");
  await app.type("id:permissions-pattern-input", "cargo *");
  await app.press("id:permissions-add-allow");
  await app.waitFor("text:Bash(cargo *)");

  await app.type("id:permissions-pattern-input", "git push *");
  await app.press("id:permissions-add-deny");
  await app.waitFor("text:Bash(git push *)");

  await app.type("id:sandbox-deny-read-input", "secrets/**");
  await app.press("id:sandbox-deny-read-add");
  await app.waitFor("text:secrets/**");
});
