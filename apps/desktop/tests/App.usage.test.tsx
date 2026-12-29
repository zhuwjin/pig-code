import { expect, open, test } from "nsh/test";

test("usage settings separates API estimated spend from Coding Plan equivalent value and renders charts and logs", async () => {
  const app = await open("./App.usage.fixture.tsx", {
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 900,
    reducedMotion: true,
  });

  await app.waitFor("id:usage-settings-page");
  await app.waitFor("id:usage-kpi-api-spend");
  await app.waitFor("id:usage-kpi-plan-value");
  await app.waitFor("id:usage-quota-strip");
  await app.waitFor("id:usage-daily-chart");

  const initialTexts = app.texts();
  expect(initialTexts).toContain("用量与费用");
  expect(initialTexts).toContain("API 估算支出（参考）");
  expect(initialTexts).toContain("$9.000");
  expect(initialTexts).toContain("套餐等效 API 价值");
  expect(initialTexts).toContain("$24.50");
  expect(initialTexts).toContain("BigModel Coding Plan");
  expect(initialTexts).toContain("GLM Pro");
  expect(initialTexts).toContain("套餐");
  expect(initialTexts).toContain("免费");

  // Refresh live quotas via provider-quotas plugin button
  await app.waitFor("id:usage-refresh-quotas");
  await app.press("id:usage-refresh-quotas");
  await app.waitFor("text:¥41.80");
  expect(app.texts()).toContain("供应商额度插件");

  // Switch daily chart metric from Tokens to API Ref ($)
  await app.press("id:usage-chart-metric-cost");
  expect(app.texts()).toContain("API 估算 ($)");
  expect(app.texts()).toContain("套餐等效 ($)");

  // Switch breakdown tabs: Models -> Workspaces -> Bots -> Request log
  await app.press("id:usage-breakdown-tabs-models");
  expect(app.texts()).toContain("claude-sonnet-4-5");
  expect(app.texts()).toContain("glm-5.3");

  await app.press("id:usage-breakdown-tabs-bots");
  expect(app.texts()).toContain("Architect");

  await app.press("id:usage-breakdown-tabs-logs");
  expect(app.texts()).toContain("成功");
  expect(app.texts()).toContain("入 12.0K · 读缓 40.0K · 写缓 5.0K · 出 3.0K · TTFT 180ms");
});
