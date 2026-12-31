import { expect, open, test } from "nsh/test";

test("right panel supports stage, discard confirmation, review notes, worktree prune, draft commit, push, and PR CI diagnosis", async () => {
  const app = await open("./App.git-review.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 520,
    height: 680,
    colorScheme: "dark",
  });

  await app.waitFor("id:git-change-unstaged-src/app.rs");
  await app.waitFor("id:git-pr-open");
  expect(app.texts().some((text) => text.includes("PR #34 · 2/3"))).toBe(true);

  // Managed worktrees show disk usage, merged/unmerged badges, and prune cleans only merged worktrees.
  await app.waitFor("id:worktree-list");
  await app.waitFor("id:worktree-total-disk");
  await app.waitFor("id:worktree-card-wt-merged");
  await app.waitFor("id:worktree-card-wt-active");
  const initialTexts = app.texts().join("\n");
  expect(initialTexts).toContain("共 2.50 MB");
  expect(initialTexts).toContain("已合并");
  expect(initialTexts).toContain("未合并");

  await app.press("id:worktree-prune-btn");
  await app.waitFor("id:worktree-notice");
  await app.waitUntil(() => app.texts().some((text) => text.includes("已清理 1 个 Worktree")));
  expect(app.texts().some((text) => text.includes("pig/merged-feature"))).toBe(false);
  expect(app.texts().some((text) => text.includes("pig/active-wip"))).toBe(true);
  await app.press("id:worktree-notice-dismiss");
  await app.waitFor("id:worktree-notice", { state: "gone" });

  // Failed PR checks expose one-click CI log diagnosis into the active session.
  await app.waitFor("id:git-pr-diagnose-ci");
  await app.press("id:git-pr-diagnose-ci");
  await app.waitUntil(() => app.texts().some((text) => text.includes("GitHub PR #34 CI Failure Report")));
  const ciFeedback = app.texts().join("\n");
  expect(ciFeedback).toContain("CI / rust-ci (ubuntu-latest)");
  expect(ciFeedback).toContain("mismatched types in crates/pig-core/src/git.rs:42");
  expect(ciFeedback).toContain("已将 PR #34 的 1 项失败 CI 日志发送至当前会话");
  await app.press("id:git-action-notice-dismiss");
  await app.waitFor("id:git-action-notice", { state: "gone" });

  // Open diff, add a file review note, and send feedback to the active session.
  await app.press("id:git-change-unstaged-src/app.rs");
  await app.waitFor("id:git-diff-add-file-note");
  await app.press("id:git-diff-add-file-note");
  await app.waitFor("id:git-review-draft-input");
  await app.type("id:git-review-draft-input", "请补充边界单测");
  await app.press("id:git-review-draft-save");
  await app.waitFor("id:git-review-send");
  await app.press("id:git-review-send");
  await app.waitUntil(() => app.texts().some((text) => text.includes("### Code Review Feedback")));
  const feedback = app.texts().join("\n");
  expect(feedback).toContain("### Code Review Feedback");
  expect(feedback).toContain("src/app.rs");
  expect(feedback).toContain("请补充边界单测");

  // Return to file list and test discard confirmation dialog.
  await app.press("id:git-diff-back");
  await app.waitFor("id:git-discard-src/app.rs");
  await app.press("id:git-discard-src/app.rs");
  await app.waitFor("id:git-discard-dialog");
  await app.press("id:git-discard-dialog-confirm");
  await app.waitUntil(() => app.texts().includes("discard:src/app.rs"));

  // Stage file, draft commit message, commit, and push.
  await app.press("id:git-stage-src/app.rs");
  await app.waitUntil(() => app.texts().includes("stage:src/app.rs"));

  await app.press("id:git-commit-draft");
  await app.waitUntil(() => app.value("id:git-commit-input") === "feat(core): update app.rs");
  await app.press("id:git-commit-submit");
  await app.waitUntil(() => app.texts().includes("commit:feat(core): update app.rs"));

  await app.press("id:git-push-submit");
  await app.waitUntil(() => app.texts().includes("push:origin/main"));
});
