import { expect, open, test } from "nsh/test";

test("wraps long single-line and mixed-chip user messages inside the 80% bubble without clipping", async () => {
  const app = await open("./App.user-bubble.fixture.tsx", {
    platform: "macos",
    width: 800,
    height: 700,
  });

  await app.waitFor("id:user-bubble-user-long");
  await app.waitFor("id:user-skill-review");

  const shortBubble = app.layout("id:user-bubble-user-short");
  const longBubble = app.layout("id:user-bubble-user-long");
  const longText = app.layout("id:user-text-user-long");
  const mixedBubble = app.layout("id:user-bubble-user-mixed");
  const mixedText = app.layout("id:user-text-user-mixed");

  expect(shortBubble).not.toBeNull();
  expect(longBubble).not.toBeNull();
  expect(longText).not.toBeNull();
  expect(mixedBubble).not.toBeNull();
  expect(mixedText).not.toBeNull();

  // Short message shrinks to fit instead of stretching to 80%.
  expect(shortBubble!.width).toBeLessThan(160);

  // Long single-line message stays within the 80% max-width bubble, wraps, and is never clipped.
  expect(longBubble!.width).toBeLessThanOrEqual(800 * 0.8 + 2);
  expect(longText!.width).toBeLessThanOrEqual(longBubble!.width);
  expect(longText!.clipped).toBe(false);
  expect(longText!.height).toBeGreaterThan(30);

  // Mixed message with /skill and @file inline chips also wraps within the bubble without clipping.
  expect(mixedBubble!.width).toBeLessThanOrEqual(800 * 0.8 + 2);
  expect(mixedText!.width).toBeLessThanOrEqual(mixedBubble!.width);
  expect(mixedText!.clipped).toBe(false);
  expect(mixedText!.height).toBeGreaterThan(30);

  // Inline @file chip remains interactive.
  await app.press("text:usage.rs");
  await app.waitFor("text:crates/pig-core/src/usage.rs");
});

test("transitions immediately from centered hero to bottom-docked chat on send without waiting for daemon", async () => {
  const app = await open("./App.hero-transition.fixture.tsx", {
    platform: "macos",
    width: 960,
    height: 720,
  });

  await app.waitFor("id:hero-pig-code-wordmark");
  await app.waitFor("id:empty-suggestion-0");
  await app.waitFor("id:workspace-composer-dock");

  const heroDock = app.layout("id:workspace-composer-dock");
  expect(heroDock).not.toBeNull();
  // Centered vertically in the 720px viewport.
  expect(heroDock!.y).toBeGreaterThan(180);
  expect(heroDock!.y).toBeLessThan(420);

  // Suggestions are clickable in hero mode.
  await app.press("id:empty-suggestion-0");
  expect((app.value("id:composer-input") ?? "").length).toBeGreaterThan(0);

  // Replace draft and send WITHOUT any daemon reply yet.
  await app.keyboard.press("mod+a");
  await app.keyboard.press("backspace");
  await app.type("id:composer-input", "你好，测试即时过渡");
  await app.press("id:send-button");

  // Optimistic user bubble appears immediately, hero wordmark testID clears,
  // composer stays mounted and docks at the bottom.
  await app.waitFor("id:user-bubble-user-1");
  expect(app.count("id:hero-pig-code-wordmark")).toBe(0);
  expect(app.count("id:composer-input")).toBe(1);
  expect(app.value("id:composer-input")).toBe("");
  expect(app.texts()).toContain("你好，测试即时过渡");

  await app.wait(450);
  const bottomDock = app.layout("id:workspace-composer-dock");
  expect(bottomDock).not.toBeNull();
  expect(bottomDock!.y).toBeGreaterThan(heroDock!.y + 120);

  // When the daemon later confirms SessionConfigured + ConversationUpdate,
  // the user bubble stays deduplicated (still exactly 1 bubble).
  await app.press("id:trigger-server-confirm");
  await app.wait(100);
  expect(app.count("id:user-bubble-user-1")).toBe(1);

  // Returning to New Task glides back to centered hero cleanly.
  await app.press("id:trigger-new-task");
  await app.waitFor("id:hero-pig-code-wordmark");
  await app.wait(450);
  const returnedDock = app.layout("id:workspace-composer-dock");
  expect(returnedDock).not.toBeNull();
  expect(returnedDock!.y).toBeLessThan(bottomDock!.y - 120);

  // Opening a cold long conversation immediately shows the animated loading
  // skeleton (never flashing hero) until ConversationSnapshot arrives.
  await app.press("id:trigger-open-long-session");
  await app.waitFor("id:session-loading-view");
  expect(app.count("id:hero-pig-code-wordmark")).toBe(0);

  await app.press("id:trigger-long-session-loaded");
  await app.waitFor("id:session-loading-view", { state: "gone" });
  await app.waitFor("text:Long thread reply 39");
});
