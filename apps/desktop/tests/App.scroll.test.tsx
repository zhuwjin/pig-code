import { expect, open, test } from "nsh/test";

test("opens long history at the latest, preserves an upward position and resumes following", async () => {
  const app = await open("./App.scroll.fixture.tsx", {
    platform: "macos",
    width: 900,
    height: 700,
    clock: {},
  });
  await app.waitFor("Message 249");
  // Let MessageList's initial 40ms scrollToEnd settle timer fire on the manual clock
  // before scrolling upward; otherwise it fires during waitFor("id:latest-messages") and snaps back.
  await app.wait(60);
  expect(app.shows("Message 1")).toBe(false);
  expect(app.texts().filter((text) => text.startsWith("Message ")).length).toBeLessThan(40);

  await app.scroll("id:message-list", -100);
  await app.waitFor("id:latest-messages");

  await app.scroll("id:message-list", -1000);
  await app.keyboard.press("mod+f");
  await app.type("id:thread-search-input", "User message 0");
  await app.keyboard.press("enter");
  await app.keyboard.press("escape");
  await app.waitFor("Message 1");
  // Advance past the 3000ms streaming append while scrolled at the top so we verify
  // upward position is preserved when Message 250 arrives (and any left-behind offscreen
  // tail cells are retired by the list update), while Message 251 (5000ms) is still pending.
  await app.wait(1200);
  const tail = app.layout("Message 249");
  expect(tail === null || tail.clipped).toBe(true);
  await app.waitUntil(() => !app.shows("Message 249"));

  await app.waitFor("id:latest-messages", { timeout: 10000 });
  expect(app.shows("Message 250")).toBe(false);

  await app.press("id:latest-messages");
  await app.waitFor("Message 250");
  await app.waitUntil(() => !app.shows("id:latest-messages"));
  expect(app.shows("Message 251")).toBe(false);

  await app.waitFor("Message 251");
  expect(app.shows("id:latest-messages")).toBe(false);
});

test("expands and collapses at the bottom with native layout animation", async () => {
  const app = await open("./App.scroll-expand.fixture.tsx", {
    platform: "macos",
    width: 900,
    height: 700,
  });
  await app.waitFor("Final answer");
  await app.waitUntil(() => !app.shows("id:latest-messages"));
  expect(app.shows("id:latest-messages")).toBe(false);

  await app.press("id:work-expand-turn");
  await app.waitFor("id:activity-expand-reasoning");
  expect(app.shows("id:latest-messages")).toBe(false);

  await app.press("id:work-expand-turn");
  await app.waitUntil(() => !app.shows("id:activity-expand-reasoning"));
  expect(app.shows("Final answer")).toBe(true);
});

test("collapses immediately after expanding", async () => {
  const app = await open("./App.scroll-expand.fixture.tsx", {
    platform: "macos",
    width: 900,
    height: 700,
  });
  await app.waitFor("Final answer");
  await app.press("id:work-expand-turn");
  await app.waitFor("id:activity-expand-reasoning");
  expect(app.shows("id:latest-messages")).toBe(false);

  await app.press("id:work-expand-turn");
  await app.wait(500);
  expect(app.shows("id:activity-expand-reasoning")).toBe(false);
  expect(app.shows("id:latest-messages")).toBe(false);
  expect(app.shows("Final answer")).toBe(true);
});

test("stays visible until reaching the latest messages", async () => {
  const app = await open("./App.scroll-expand.fixture.tsx", {
    platform: "macos",
    width: 900,
    height: 700,
  });
  await app.waitFor("Final answer");
  await app.scroll("id:message-list", -600);
  await app.waitFor("id:latest-messages");
  await app.press("id:latest-messages");
  await app.wait(500);

  const log = app.texts().find((text) => text.startsWith("LATEST_LOG"));
  expect(log).toBeDefined();
  const samples = JSON.parse(log!.slice("LATEST_LOG".length)) as { visible: boolean; distance: number }[];
  expect(samples.some((sample) => sample.visible)).toBe(true);
  expect(samples.every((sample) => sample.visible || sample.distance <= 72)).toBe(true);
  expect(samples[samples.length - 1]?.visible).toBe(false);
  expect(samples[samples.length - 1]?.distance).toBeLessThanOrEqual(72);
});

test("keeps short conversations at the bottom", async () => {
  const app = await open("./App.scroll-short.fixture.tsx", {
    platform: "macos",
    width: 900,
    height: 700,
  });
  await app.waitFor("Message 1");
  expect(app.shows("Message 3")).toBe(true);
  expect(app.shows("id:latest-messages")).toBe(false);
});

test("collapses long work and inner cards without hiding the final answer", async () => {
  const app = await open("./App.collapse.fixture.tsx", {
    platform: "macos",
    width: 1200,
    height: 800,
  });
  await app.waitFor("当前状态");
  await app.keyboard.press("mod+f");
  await app.type("id:thread-search-input", "Explain this project");
  await app.keyboard.press("enter");
  await app.keyboard.press("escape");
  await app.waitFor("id:work-turn-1");

  await app.press("id:work-turn-1");
  await app.waitFor("一句话概括");
  expect(app.shows("id:thinking-thinking")).toBe(false);

  await app.press("id:work-turn-1");
  await app.waitFor("id:thinking-thinking");
  await app.press("id:activity-tool-0");
  await app.waitFor("id:tool-tool-0");
  await app.press("id:tool-tool-0");
  await app.waitFor("id:wrap-tool-0-command");
  await app.press("id:tool-tool-0");
  await app.waitUntil(() => !app.shows("id:wrap-tool-0-command"));

  await app.press("id:thinking-thinking");
  await app.waitFor("text:/Analyze the project structure/");
  await app.press("id:thinking-thinking");
  await app.waitUntil(() => !app.shows("text:/Analyze the project structure/"));

  await app.press("id:work-turn-1");
  await app.waitFor("一句话概括");
});

test("keeps long nested content and siblings consistent through reveals", async () => {
  const app = await open("./App.collapse.fixture.tsx", {
    platform: "macos",
    width: 1200,
    height: 800,
  });
  await app.waitFor("当前状态");
  await app.keyboard.press("mod+f");
  await app.type("id:thread-search-input", "Explain this project");
  await app.keyboard.press("enter");
  await app.keyboard.press("escape");
  await app.waitFor("id:work-turn-1");

  await app.press("id:thinking-thinking");
  await app.wait(120);
  expect(app.shows("text:/Reasoning section 1/")).toBe(true);
  await app.press("id:activity-tool-0");
  await app.waitFor("id:tool-tool-0");
  expect(app.shows("id:tool-tool-0")).toBe(true);
  await app.wait(400);

  await app.press("id:thinking-thinking");
  await app.wait(400);
  expect(app.shows("text:/Reasoning section 1/")).toBe(false);

  await app.press("id:work-turn-1");
  await app.wait(120);
  await app.press("id:work-turn-1");
  await app.wait(400);
  expect(app.shows("id:thinking-thinking")).toBe(true);
});
