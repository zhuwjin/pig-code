import { expect, open, test } from "nsh/test";

test("shows multi-call count badge, hides raw JSON before path arrives, and tracks running tool", async () => {
  const app = await open("./App.multi-tool-stream.fixture.tsx", {
    platform: "macos",
    locale: "zh-CN",
    width: 1200,
    height: 800,
  });

  await app.waitFor("Batch edit index.html");

  // 1. First tool streams in: single call shows no extra count badge.
  await app.press("id:stream-tool-1");
  await app.waitFor("+2");
  expect(app.shows("index.html")).toBe(true);
  expect(app.shows("-2")).toBe(true);
  expect(app.shows("id:activity-r1-call-count")).toBe(false);

  // 2. Second and third tools stream in: compact count badge updates in place.
  await app.press("id:stream-tool-2");
  await app.waitFor("+1");
  expect(app.shows("2 个调用")).toBe(true);

  await app.press("id:stream-tool-3");
  await app.waitFor("+20");
  expect(app.shows("-11")).toBe(true);
  expect(app.shows("3 个调用")).toBe(true);

  // 3. Fourth tool omits `path` at the start of JSON: never leak raw JSON into header.
  await app.press("id:stream-tool-4-late-path");
  await app.waitFor("+3");
  expect(app.shows("4 个调用")).toBe(true);
  expect(app.texts().some((text) => text.includes('{"new_string"'))).toBe(false);

  // 4. Serial execution begins on tool-1 (running, summary=src/first.html):
  //    preview tracks the actively running tool instead of staying pinned on queued tool-4.
  await app.press("id:run-tool-1");
  await app.waitFor("src/first.html");
  expect(app.shows("src/first.html")).toBe(true);
  expect(app.shows("4 个调用")).toBe(true);

  // 5. All tools finish: settles to collapsed activity summary.
  await app.press("id:finish-all");
  await app.waitFor("思考了 1 次 · 执行了 4 次工具调用");
  expect(app.shows("id:activity-r1-call-count")).toBe(false);
});
