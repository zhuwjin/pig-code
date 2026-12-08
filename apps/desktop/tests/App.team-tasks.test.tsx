import { expect, open, test } from "nsh/test";

test("Standalone Tasks Workspace supports Kanban, List, full Create Task dialog, and GitHub-Issue Detail with attachments & comments", async () => {
  const app = await open("./App.team-tasks.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1220,
    height: 780,
    colorScheme: "dark",
  });

  // 1. Kanban board renders across channels with status columns and cards.
  await app.waitFor("id:tasks-kanban-board", { timeout: 10000 });
  expect(app.shows("id:tasks-kanban-col-todo")).toBe(true);
  expect(app.shows("id:tasks-kanban-col-in_progress")).toBe(true);
  expect(app.shows("id:tasks-kanban-col-in_review")).toBe(true);
  expect(app.shows("id:tasks-board-card-task-epic")).toBe(true);
  expect(app.shows("id:tasks-board-card-task-sub")).toBe(true);
  expect(app.shows("id:tasks-board-card-task-ops-1")).toBe(true);

  // Channel filter isolates tasks to a single channel.
  await app.press("id:tasks-channel-filter-ch-ops");
  expect(app.shows("id:tasks-board-card-task-ops-1")).toBe(true);
  expect(app.count("id:tasks-board-card-task-epic")).toBe(0);
  await app.press("id:tasks-channel-filter-all");
  await app.waitFor("id:tasks-board-card-task-epic", { timeout: 5000 });

  // 2. Switch to List view and toggle grouping between Channel and Parent task.
  await app.press("id:tasks-workspace-view-mode-list");
  await app.waitFor("id:tasks-list-view", { timeout: 5000 });
  expect(app.shows("id:tasks-list-row-task-epic")).toBe(true);
  await app.press("id:tasks-workspace-group-toggle");
  expect(app.texts().some((t) => t.includes("分组：所属父任务"))).toBe(true);

  // 3. Create a standalone/project task in Worktree mode without choosing any channel, and also create a channel task with parent + prerequisite.
  await app.press("id:tasks-workspace-create-btn");
  await app.waitFor("id:team-task-dialog", { timeout: 5000 });
  await app.type("id:task-dialog-title", "Standalone lint cleanup");
  await app.press("id:task-dialog-execution-mode-worktree");
  await app.waitFor("id:task-dialog-base-branch", { timeout: 5000 });
  await app.type("id:task-dialog-base-branch", "main");
  await app.press("id:task-dialog-submit");
  await app.waitFor("id:team-task-dialog", { state: "gone", timeout: 5000 });
  await app.waitFor("text:Standalone lint cleanup", { timeout: 5000 });

  await app.press("id:tasks-workspace-create-btn");
  await app.waitFor("id:team-task-dialog", { timeout: 5000 });
  await app.type("id:task-dialog-title", "Verify mobile Safari");
  await app.press("id:task-dialog-description-tab-split");
  await app.waitFor("id:task-dialog-description-preview", { timeout: 5000 });
  await app.type("id:task-dialog-description", "Check iOS viewport height and button spacing.");
  await app.press("id:task-dialog-channel-ch-web");
  await app.press("id:task-dialog-parent-task-epic");
  await app.press("id:task-dialog-dep-task-sub");
  await app.press("id:task-dialog-start-mode-ready");
  await app.press("id:task-dialog-submit");
  await app.waitFor("id:team-task-dialog", { state: "gone", timeout: 5000 });

  // Because #2 (task-sub) is still todo (unsatisfied), the new task #3 stays todo and shows Waiting on #2!
  await app.waitFor("text:Verify mobile Safari", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("等待 #2"))).toBe(true);

  // 4. Open GitHub-Issue Detail view for #1 (task-epic): verify description, image/file attachments, worktree diff card, subtasks, and comments!
  await app.press("id:tasks-list-open-task-epic");
  await app.waitFor("id:task-detail-view", { timeout: 5000 });
  expect(app.shows("id:task-desc-att-att-img-1")).toBe(true);
  expect(app.shows("id:task-desc-att-att-file-1")).toBe(true);
  expect(app.shows("id:task-detail-worktree-card")).toBe(true);
  expect(app.texts().some((t) => t.includes("pig/task-1"))).toBe(true);
  expect(app.texts().some((t) => t.includes("apps/web/login.tsx"))).toBe(true);
  expect(app.shows("id:task-detail-subtask-task-sub")).toBe(true);
  expect(app.shows("id:task-comment-cmt-1")).toBe(true);

  // Inline edit description & save.
  await app.press("id:task-detail-edit-desc-btn");
  await app.waitFor("id:task-detail-desc-input", { timeout: 5000 });
  await app.type("id:task-detail-desc-input", " + dark mode polish");
  await app.press("id:task-detail-desc-save");
  await app.waitFor("id:task-detail-desc-input", { state: "gone", timeout: 5000 });
  expect(app.texts().some((t) => t.includes("+ dark mode polish"))).toBe(true);

  // Post a new comment mentioning @pig-architect (single status selector + single primary submit button).
  expect(app.shows("id:task-comment-status-menu")).toBe(true);
  expect(app.shows("id:task-comment-wake-toggle")).toBe(true);
  await app.press("id:task-comment-mention-assignee");
  await app.type("id:task-comment-input", "Looks ready, shipping today!");
  await app.press("id:task-comment-submit");
  await app.waitFor("id:task-comment-sent-banner", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("Looks ready, shipping today!"))).toBe(true);

  // Select Blocked in dropdown (stages it without mutating), then click the single primary submit button -> applies both!
  await app.press("id:task-comment-wake-toggle");
  await app.type("id:task-comment-input", "等待 Safari 回归确认");
  await app.press("id:task-comment-status-menu");
  await app.waitFor("id:task-comment-status-opt-blocked", { timeout: 5000 });
  await app.press("id:task-comment-status-opt-blocked");
  // Confirm selecting Blocked only stages the status and does NOT mutate until submit is clicked!
  expect(app.texts().some((t) => t.includes("状态变更：进行中 → 阻塞"))).toBe(false);
  expect(app.texts().some((t) => t.includes("评论并设为「阻塞」"))).toBe(true);
  await app.press("id:task-comment-submit");
  await app.waitFor("text:状态变更：进行中 → 阻塞", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("等待 Safari 回归确认"))).toBe(true);
  expect(app.texts().some((t) => t.includes("状态变更：进行中 → 阻塞 —"))).toBe(false);
  await app.press("id:task-detail-status-in_review");
  await app.waitFor("id:task-comment-status-menu", { timeout: 5000 });

  // Manual decoupled worktree merge from Worktree card (does not force status change).
  await app.press("id:task-worktree-merge");
  await app.waitFor("id:task-worktree-notice", { timeout: 5000 });

  // Select Done from dropdown + comment -> clicking primary submit applies Done directly WITHOUT waking the session!
  await app.type("id:task-comment-input", "确认收工");
  await app.press("id:task-comment-status-menu");
  await app.waitFor("id:task-comment-status-opt-done", { timeout: 5000 });
  await app.press("id:task-comment-status-opt-done");
  expect(app.texts().some((t) => t.includes("评论并设为「已完成」"))).toBe(true);
  await app.press("id:task-comment-submit");
  await app.waitFor("text:状态变更：待验收 → 已完成", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("确认收工"))).toBe(true);
  expect(app.texts().some((t) => t.includes("状态变更：待验收 → 已完成 —"))).toBe(false);
  expect(app.shows("id:task-comment-wake-toggle")).toBe(false);

  // Return back to task list cleanly and test single-active handoff guard on running project task.
  await app.press("id:task-detail-back");
  await app.waitFor("id:tasks-list-view", { timeout: 5000 });
  await app.press("id:tasks-list-open-task-proj-1");
  await app.waitFor("id:task-detail-open-session", { timeout: 5000 });
  await app.press("id:task-detail-dispatch");
  await app.waitFor("id:task-detail-handoff-conflict", { timeout: 5000 });
  expect(app.shows("id:task-detail-force-handoff")).toBe(true);
});
