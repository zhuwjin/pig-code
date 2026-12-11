import { expect, open, test } from "nsh/test";

test("right panel supports stage, discard confirmation, review notes to session, draft commit, push, and PR badge", async () => {
  const app = await open("./App.git-review.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 520,
    height: 680,
    colorScheme: "dark",
  });

  await app.waitFor("id:git-change-unstaged-src/app.rs");
  await app.waitFor("id:git-pr-open");
  expect(app.texts().some((text) => text.includes("PR #34 · 3/3"))).toBe(true);

  // Open diff, add a file review note, and send feedback to the active session.
  await app.press("id:git-change-unstaged-src/app.rs");
  await app.waitFor("id:git-diff-add-file-note");
  await app.press("id:git-diff-add-file-note");
  await app.waitFor("id:git-review-draft-input");
  await app.type("id:git-review-draft-input", "请补充边界单测");
  await app.press("id:git-review-draft-save");
  await app.waitFor("id:git-review-send");
  await app.press("id:git-review-send");
  await app.waitUntil(() => app.texts().includes("review-sent"));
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
