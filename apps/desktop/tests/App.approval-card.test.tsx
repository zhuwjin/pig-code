import { expect, open, test } from "nsh/test";

test("renders localized NetworkEgress approval card and sends ApprovedForSession", async () => {
  const app = await open("./App.approval-card.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 760,
    height: 420,
    colorScheme: "dark",
  });
  await app.waitFor("id:approval-card");

  const texts = app.texts();
  expect(texts.some((text) => text.includes("允许对外网络访问？"))).toBe(true);
  expect(texts.some((text) => text.includes("该域名不在沙盒允许列表中。"))).toBe(true);
  expect(texts.some((text) => text.includes("CONNECT crates.io:443"))).toBe(true);
  expect(texts.some((text) => text.includes("本次会话允许该域名"))).toBe(true);
  expect(texts.some((text) => text.includes("工作目录："))).toBe(false);

  await app.press("id:approval-session");
  await app.waitUntil(() => app.texts().includes("ApprovedForSession"));
});
