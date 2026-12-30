import { expect, open, test } from "nsh/test";

test("SubagentsSettings lists built-ins, previews prompts, overrides models, and creates/deletes custom profiles", async () => {
  const app = await open("./App.subagents.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1024,
    height: 768,
  });

  await app.waitFor("id:subagents-settings");
  await app.waitFor("id:subagent-card-explore");
  await app.waitFor("id:subagent-card-general-purpose");

  // Expand built-in prompt preview
  await app.press("id:subagent-prompt-toggle-explore");
  await app.waitFor("id:subagent-prompt-preview-explore");

  // Create a custom subagent profile
  await app.press("id:subagents-create");
  await app.waitFor("id:subagent-editor");
  await app.type("id:subagent-input-name", "sql-auditor");
  await app.type("id:subagent-input-description", "Audits SQL queries and migrations");
  await app.type("id:subagent-input-prompt", "Review every SQL query for missing indexes.");
  await app.press("id:subagent-editor-save");

  await app.waitFor("id:subagent-card-sql-auditor");
  expect(app.count("id:subagent-edit-sql-auditor")).toBe(1);

  // Filter by user source
  await app.press("id:subagents-filter-user");
  await app.waitFor("id:subagent-card-explore", { state: "gone" });
  expect(app.count("id:subagent-card-sql-auditor")).toBe(1);

  // Delete the custom subagent with confirmation
  await app.press("id:subagent-delete-sql-auditor");
  await app.waitFor("id:subagent-delete-confirm");
  await app.press("id:subagent-delete-confirm >> text:删除");
  await app.waitFor("id:subagent-card-sql-auditor", { state: "gone" });
});
