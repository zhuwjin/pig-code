import { expect, open, test } from "nsh/test";

test("renders collapsible persisted Bot process steps and live streaming step timeline in Team Channel", async () => {
  const app = await open("./App.team-process.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 900,
    height: 720,
    colorScheme: "dark",
  });

  // 1. Persisted Bot message with tools renders collapsed process summary; pure-chat reasoning-only reply hides fold.
  await app.waitFor("id:team-process-toggle-tmsg-bot-1", { timeout: 10000 });
  expect(app.count("id:team-process-toggle-tmsg-bot-chat-only")).toBe(0);
  expect(app.count("id:team-process-body-tmsg-bot-1")).toBe(0);
  const initialTexts = app.texts();
  expect(initialTexts.some((t) => t.includes("工作了 3 秒"))).toBe(true);
  expect(initialTexts.some((t) => t.includes("运行了 1 条命令"))).toBe(true);
  expect(initialTexts.some((t) => t.includes("思考了 1 次"))).toBe(true);
  expect(initialTexts.some((t) => t.includes("1 失败"))).toBe(true);

  // 2. Live streaming Bot renders its live step timeline expanded by default.
  await app.waitFor("id:team-process-body-live-pig-architect", { timeout: 10000 });
  expect(app.texts().some((t) => t.includes("2 个步骤"))).toBe(true);
  expect(app.shows("id:team-step-live-pig-architect-live-t1")).toBe(true);

  // Toggling the live process header collapses and re-expands cleanly.
  await app.press("id:team-process-toggle-live-pig-architect");
  await app.waitFor("id:team-process-body-live-pig-architect", { state: "gone", timeout: 5000 });
  await app.press("id:team-process-toggle-live-pig-architect");
  await app.waitFor("id:team-process-body-live-pig-architect", { timeout: 5000 });

  // 3. Expanding persisted Bot process reveals reasoning + tool steps + error badge.
  await app.press("id:team-process-toggle-tmsg-bot-1");
  await app.waitFor("id:team-process-body-tmsg-bot-1", { timeout: 5000 });
  expect(app.shows("id:team-step-tmsg-bot-1-r1")).toBe(true);
  expect(app.shows("id:team-step-tmsg-bot-1-t1")).toBe(true);
  expect(app.shows("id:team-step-tmsg-bot-1-t2")).toBe(true);
  expect(app.texts().some((t) => t.includes("cargo check --workspace"))).toBe(true);
  expect(app.texts().some((t) => t.includes("失败"))).toBe(true);

  // 4. Expanding individual reasoning and tool steps shows reasoning text and tool output.
  await app.press("id:team-step-tmsg-bot-1-r1");
  await app.waitFor("id:team-step-detail-tmsg-bot-1-r1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("First run cargo check, then inspect missing.toml."))).toBe(true);

  await app.press("id:team-step-tmsg-bot-1-t1");
  await app.waitFor("id:team-step-detail-tmsg-bot-1-t1", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("Finished `dev` profile in 1.2s"))).toBe(true);

  await app.press("id:team-step-tmsg-bot-1-t2");
  await app.waitFor("id:team-step-detail-tmsg-bot-1-t2", { timeout: 5000 });
  expect(app.texts().some((t) => t.includes("No such file or directory: missing.toml"))).toBe(true);
});
