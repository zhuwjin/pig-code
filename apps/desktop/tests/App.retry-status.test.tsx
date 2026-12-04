import { expect, open, test } from "nsh/test";

test("counts down retry delay dynamically, switches to in-progress without retry-now, and clears on recovery", async () => {
  const app = await open("./App.retry-status.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 760,
    height: 420,
    colorScheme: "dark",
  });
  await app.waitFor("id:retry-now");

  const texts = app.texts();
  expect(texts.some((text) => text.includes("正在工作"))).toBe(false);
  expect(texts.some((text) => text.includes("等待重试（2/10）"))).toBe(true);
  expect(texts.indexOf("立即重试")).toBeLessThan(texts.findIndex((text) => text.includes("等待重试")));
  expect(app.count("id:retry-now")).toBe(1);

  // Countdown ticks down dynamically and transitions into active retrying without the "Retry now" button.
  await app.waitUntil(() => app.texts().some((text) => text.includes("1 秒后")), { timeout: 4000 });
  await app.waitUntil(() => app.texts().some((text) => text.includes("重试中（2/10）")), { timeout: 4000 });
  expect(app.shows("id:retry-now")).toBe(false);

  // Clearing retry restores the normal working row.
  await app.press("id:toggle-retry");
  await app.waitUntil(() => app.texts().some((text) => text.includes("正在工作")));
  expect(app.shows("id:retry-now")).toBe(false);
});
