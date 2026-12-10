import { expect, open, test } from "nsh/test";

test("Team Workspace handoff bar, Ctrl+F search, shared memory tab, and inline memory cards", async () => {
  const app = await open("./App.team-ux.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1180,
    height: 760,
    colorScheme: "dark",
  });

  // 1. Live Handoff Queue Bar displays active Bot, hop badge, queued Bot chip, and Stop button.
  await app.waitFor("id:team-handoff-bar", { timeout: 10000 });
  expect(app.shows("id:team-handoff-hop")).toBe(true);
  expect(app.shows("id:team-handoff-queued-pig-reviewer")).toBe(true);
  const handoffTexts = app.texts();
  expect(handoffTexts.some((t) => t.includes("Architect 正在处理"))).toBe(true);
  expect(handoffTexts.some((t) => t.includes("接力 #1"))).toBe(true);
  expect(handoffTexts.some((t) => t.includes("排队接力"))).toBe(true);
  expect(handoffTexts.some((t) => t.includes("Reviewer"))).toBe(true);

  // Clicking Stop in the handoff bar clears the live collaboration banner.
  await app.press("id:team-handoff-stop");
  await app.waitFor("id:team-handoff-bar", { state: "gone", timeout: 5000 });

  // 2. Single-chat MemoryUpdate ToolRow shows formatted summary and structured card with Open Memory action.
  await app.waitFor("id:tool-tool-mem-1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("更新记忆"))).toBe(true);
  expect(app.texts().some((t) => t.includes("prefs.md · 新增"))).toBe(true);
  await app.press("id:tool-tool-mem-1");
  await app.waitFor("id:memory-card-tool-mem-1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("个人记忆"))).toBe(true);
  expect(app.texts().some((t) => t.includes("User prefers concise Chinese responses"))).toBe(true);
  expect(app.shows("id:memory-open-panel-tool-mem-1")).toBe(true);

  // 3. In-channel Ctrl+F search finds matching Team messages and navigates between matches.
  await app.keyboard.press("mod+f");
  await app.waitFor("id:team-search-bar", { timeout: 5000 });
  await app.type("id:team-search-input", "deployment");
  await app.waitFor("text:1/2", { timeout: 5000 });
  await app.press("id:team-search-next");
  await app.waitFor("text:2/2", { timeout: 5000 });
  await app.press("id:team-search-close");
  await app.waitFor("id:team-search-bar", { state: "gone", timeout: 5000 });

  // 4. Expanding Team Channel Bot process step with MemoryUpdate (scope: shared) & TeamTaskUpdate renders structured cards!
  await app.press("id:team-process-toggle-tmsg-2");
  await app.waitFor("id:team-step-tmsg-2-mem-step-1", { timeout: 5000 });
  await app.press("id:team-step-tmsg-2-mem-step-1");
  await app.waitFor("id:memory-card-team-tmsg-2-mem-step-1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("共享记忆"))).toBe(true);
  expect(app.texts().some((t) => t.includes("已脱敏 1 处敏感信息"))).toBe(true);

  await app.press("id:team-step-tmsg-2-task-step-1");
  await app.waitFor("id:team-task-card-team-tmsg-2-task-step-1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("已解锁：#1 Verify canary metrics"))).toBe(true);
  expect(app.shows("id:team-task-open-board-team-tmsg-2-task-step-1")).toBe(true);

  // Clicking "查看记忆" inside the shared MemoryUpdate step opens TeamChannelPanel's Shared Memory tab on decisions.md!
  await app.press("id:memory-open-panel-team-tmsg-2-mem-step-1");
  await app.waitFor("id:team-memory-panel", { timeout: 5000 });
  expect(app.shows("id:team-memory-budget")).toBe(true);
  expect(app.shows("id:team-memory-file-MEMORY.md")).toBe(true);
  expect(app.shows("id:team-memory-file-decisions.md")).toBe(true);

  // 5. Editing & saving shared memory triggers automatic secret redaction notice.
  await app.type("id:team-memory-editor", "\n- Token sk-secret-token\n");
  await app.press("id:team-memory-save");
  await app.waitFor("id:team-memory-notice", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("脱敏"))).toBe(true);

  // 6. Creating a new topic note and deleting it updates the file list cleanly.
  await app.press("id:team-memory-new");
  await app.waitFor("id:team-memory-new-name", { timeout: 5000 });
  await app.type("id:team-memory-new-name", "runbook");
  await app.press("id:team-memory-new-confirm");
  await app.waitFor("id:team-memory-file-runbook.md", { timeout: 5000 });
  await app.press("id:team-memory-delete");
  await app.waitFor("id:team-memory-file-runbook.md", { state: "gone", timeout: 5000 });

  // 7. Clickable task milestone card in channel timeline opens Task Detail directly, and message-to-task prefills TaskDialog.
  await app.waitFor("id:team-task-card-task-3", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("已提交验收"))).toBe(true);
  await app.press("id:team-task-card-task-3");
  await app.waitFor("id:opened-task-detail-id", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("opened:task-3"))).toBe(true);

  await app.press("id:team-msg-to-task-tmsg-1");
  await app.waitFor("id:task-dialog", { timeout: 5000 });
  await app.press("id:task-dialog-submit");
  await app.waitFor("id:task-dialog", { state: "gone", timeout: 5000 });

  // 8. Switching back to Task Board: #N badges, dependency status, InReview Approve/Reject, filter pills, inline edit, and isolated Dispatch.
  await app.press("id:team-panel-tabs-board");
  await app.waitFor("id:team-task-filter-in_review", { timeout: 5000 });
  expect(app.shows("id:team-task-number-task-1")).toBe(true);
  // Task #1 depends on #3 (which is in_review => satisfied => Ready badge!).
  expect(app.shows("id:team-task-ready-task-1")).toBe(true);
  // Task #4 depends on #1 (which is todo => Waiting on #1 badge!).
  expect(app.shows("id:team-task-waiting-task-4")).toBe(true);
  expect(app.texts().some((t) => t.includes("等待 #1"))).toBe(true);

  // Filter to InReview -> inspect Approve & Request Changes flow on #3.
  await app.press("id:team-task-filter-in_review");
  expect(app.shows("id:team-task-task-3")).toBe(true);
  expect(app.count("id:team-task-task-1")).toBe(0);
  expect(app.shows("id:team-task-approve-task-3")).toBe(true);
  expect(app.shows("id:team-task-reject-task-3")).toBe(true);

  // Request changes dispatches feedback to the isolated task session (returning #3 to in_progress) without spamming group chat.
  await app.press("id:team-task-reject-task-3");
  await app.waitFor("id:team-task-review-input-task-3", { timeout: 5000 });
  await app.type("id:team-task-review-input-task-3", "Add rollback check");
  await app.press("id:team-task-review-send-task-3");
  await app.waitFor("text:进行中 1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("请按验收意见修改任务 #3"))).toBe(false);

  // Filter to To do -> edit #1 and dispatch #1 into an isolated task session without spamming group chat.
  await app.press("id:team-task-filter-todo");
  expect(app.shows("id:team-task-task-1")).toBe(true);
  expect(app.count("id:team-task-task-2")).toBe(0);
  await app.press("id:team-task-filter-all");
  await app.waitFor("id:team-task-task-2", { timeout: 5000 });

  await app.press("id:team-task-edit-task-1");
  await app.waitFor("id:team-task-edit-title-task-1", { timeout: 5000 });
  await app.type("id:team-task-edit-title-task-1", " + latency");
  await app.press("id:team-task-edit-save-task-1");
  await app.waitFor("text:Verify canary metrics + latency", { timeout: 5000 });

  await app.press("id:team-task-dispatch-task-1");
  await app.waitFor("text:进行中 2", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("请处理任务 #1"))).toBe(false);

  // 8. Switching to Activity Audit tab shows assignments, hop & side-effect badges, and expandable events.
  await app.press("id:team-panel-tabs-activity");
  await app.waitFor("id:team-activity-panel", { timeout: 5000 });
  expect(app.shows("id:team-assignment-asgn-1")).toBe(true);
  expect(app.shows("id:team-assignment-asgn-2")).toBe(true);
  expect(app.shows("id:team-assignment-side-effect-asgn-2")).toBe(true);
  await app.press("id:team-assignment-toggle-asgn-2");
  await app.waitFor("id:team-assignment-events-asgn-2", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("External side effect recorded: git push"))).toBe(true);
});
