import { expect, open, test } from "nsh/test";

test("dispatched worktree cards, inline @Expert timeline, deterministic send, and BotInspector participations", async () => {
  const app = await open("./App.worktree-expert.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1120,
    height: 680,
    colorScheme: "dark",
  });

  await app.waitFor("id:notification-open-session-s-wt-1");
  await app.waitFor("id:expert-reply-exp-1");
  await app.waitFor("id:expert-stream-card");
  await app.waitFor("id:inspector-bot-participations");

  const texts = app.texts();
  expect(texts).toContain("Worktree 会话已完成");
  expect(texts).toContain("pig/oauth-refresh");
  expect(texts).toContain("3 个文件 · +42 -7");
  expect(texts).toContain("打开会话与 Diff");
  expect(texts).toContain("Architect");
  expect(texts).toContain("claude-opus-4-6");
  expect(texts).toContain("最近参与");
  expect(texts).toContain("Billing idempotency");

  // Deterministic @Expert routing clears draftExpertBotId after sending
  await app.press("id:trigger-expert-send");
  await app.waitUntil(() =>
    app.texts().includes("s-proj-1:pig-architect:check token expiry"),
  );
  expect(app.texts()).toContain("none");

  // Clicking "Open session & Diff" switches to the worktree session and opens the changes panel
  await app.press("id:notification-open-session-s-wt-1");
  await app.waitUntil(() => app.texts().includes("s-wt-1") && app.texts().includes("changes"));

  // Clicking a BotInspector recent participation jumps to the originating project session
  await app.press("id:inspector-participation-s-proj-2");
  await app.waitUntil(() => app.texts().includes("s-proj-2"));

  // Bot-triaged AskUserQuestion stays hidden from Needs You while awaiting dispatcher,
  // while approval cards immediately carry dispatch provenance ("由 Architect 派发").
  expect(app.texts()).toContain("ny:1");
  await app.press("id:toggle-needs-you");
  await app.waitFor("id:inbox-provenance-approval:s-wt-1:ap-wt-1");
  expect(app.texts()).toContain("由 Architect 派发");
  expect(app.count("id:inbox-card-question:s-wt-1:q-wt-1")).toBe(0);

  // Escalating the question immediately surfaces it in Needs You with reason + provenance.
  await app.press("id:trigger-escalate");
  await app.waitFor("id:inbox-card-question:s-wt-1:q-wt-1");
  expect(app.texts()).toContain("ny:2");
  expect(app.texts().some((line) => line.includes("Need product confirmation"))).toBe(true);
});
