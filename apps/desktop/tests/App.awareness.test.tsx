import { expect, open, test } from "nsh/test";
import { languagePreference, setLanguagePreference, t } from "../app/i18n";
import {
  compactNotificationBody,
  notificationIdForTarget,
  parseFallbackNotificationTarget,
} from "../app/notifications";
import { AgentStore } from "../app/store";
import type { Routine, RoutineRun } from "../app/protocol";

test("notification helpers format IDs, parse fallback targets, and compact body text", () => {
  expect(notificationIdForTarget({ kind: "session", sessionId: "s-42" })).toBe("session:s-42");
  expect(
    notificationIdForTarget({
      kind: "routine",
      routineId: "rt-1",
      botId: "bot-a",
      cwd: null,
      sessionId: null,
      channel: "alongside",
    }),
  ).toBe("routine:rt-1");
  expect(parseFallbackNotificationTarget("session:abc")).toEqual({
    kind: "session",
    sessionId: "abc",
  });
  expect(parseFallbackNotificationTarget("routine:rt-9")).toEqual({
    kind: "routine",
    routineId: "rt-9",
    botId: null,
    cwd: null,
    sessionId: null,
    channel: "alongside",
  });
  expect(parseFallbackNotificationTarget("unknown")).toBeNull();
  expect(compactNotificationBody("  line 1\n\n  line 2  ")).toBe("line 1 line 2");
  expect(compactNotificationBody("x".repeat(30), 10)).toBe("xxxxxxxxx…");
});

test("notification copy resolves cleanly in both English and Simplified Chinese", () => {
  const previous = languagePreference();
  try {
    setLanguagePreference("en");
    expect(t("notifications.approval.title", { name: "Coder" })).toBe("Coder needs approval");
    expect(t("notifications.routine.succeeded_title", { name: "Digest" })).toBe('Routine "Digest" completed');

    setLanguagePreference("zh-CN");
    expect(t("notifications.approval.title", { name: "Coder" })).toBe("Coder 等待审批");
    expect(t("notifications.routine.succeeded_title", { name: "Digest" })).toBe("定时任务「Digest」已完成");
    expect(t("notifications.question.title", { name: "Architect" })).toBe("Architect 需要你回答");
  } finally {
    setLanguagePreference(previous);
  }
});

test("store tracks routine runs, suppresses quiet runs, avoids in-chat double counts, and clears read state", () => {
  const store = new AgentStore(true);
  store.sessions.set([
    {
      id: "bot-main",
      cwd: "",
      title: "Main",
      created_at: 100,
      updated_at: 100,
      pinned: false,
      archived: false,
      bot_id: "bot-1",
      global: true,
    },
  ]);

  const routine: Routine = {
    routine_id: "rt-1",
    name: "Health Check",
    prompt: "Check CI",
    bot_id: "bot-1",
    cwd: null,
    target_session_id: null,
    schedule: { kind: "interval", every_secs: 3600 },
    channel: "alongside",
    quiet_when_no_update: true,
    approval_timeout_secs: 1800,
    expires_at_ms: null,
    enabled: true,
    next_run_at_ms: null,
    last_run_at_ms: 1000,
    last_status: "quiet",
    created_at_ms: 500,
    updated_at_ms: 1000,
  };
  store.routines.set({ "bot:bot-1": [routine] });

  // Quiet run updates history live without producing unread badges.
  const quietRun: RoutineRun = {
    run_id: "run-quiet",
    routine_id: "rt-1",
    trigger: "schedule",
    delivery_id: null,
    session_id: "ephem-q",
    status: "quiet",
    quiet: true,
    summary: "",
    error: null,
    started_at_ms: 900,
    ended_at_ms: 1000,
  };
  store.handleRoutineRunFinished(routine, quietRun);
  expect(store.routineRuns()["rt-1"]?.length).toBe(1);
  expect(store.botUnreadCount("bot-1")).toBe(0);
  expect(store.totalBadgeCount()).toBe(0);

  // Non-quiet run adds unread badge for bot and total badge count.
  const loudRoutine: Routine = { ...routine, last_status: "succeeded", last_run_at_ms: 2000 };
  const loudRun: RoutineRun = {
    run_id: "run-loud",
    routine_id: "rt-1",
    trigger: "schedule",
    delivery_id: null,
    session_id: "ephem-l",
    status: "succeeded",
    quiet: false,
    summary: "Found 1 failing job.",
    error: null,
    started_at_ms: 1800,
    ended_at_ms: 2000,
  };
  store.handleRoutineRunFinished(loudRoutine, loudRun);
  expect(store.routinesForScope({ botId: "bot-1" })[0]?.last_status).toBe("succeeded");
  expect(store.routineRuns()["rt-1"]?.[0]?.run_id).toBe("run-loud");
  expect(store.botUnreadCount("bot-1")).toBe(1);
  expect(store.modeAttention("bot").unread).toBe(1);
  expect(store.totalBadgeCount()).toBe(1);

  // In-chat routine on an already-unread session must not double-count.
  store.unreadSessions.set({ "bot-main": 1 });
  const inChatRoutine: Routine = {
    ...routine,
    routine_id: "rt-in-chat",
    channel: "in_chat",
    last_status: "succeeded",
  };
  store.handleRoutineRunFinished(inChatRoutine, {
    ...loudRun,
    run_id: "run-in-chat",
    routine_id: "rt-in-chat",
    session_id: "bot-main",
  });
  // 1 from alongside rt-1 + 1 from bot-main (rt-in-chat shares bot-main so not double counted).
  expect(store.botUnreadCount("bot-1")).toBe(2);

  // Marking bot routines read + session read clears all counts back to 0.
  store.markBotRoutinesRead("bot-1");
  store.markSessionRead("bot-main");
  expect(store.botUnreadCount("bot-1")).toBe(0);
  expect(store.totalBadgeCount()).toBe(0);
});

test("sidebar displays mode, bot, session, and collapsed workspace awareness badges and clears them on open", async () => {
  const app = await open("./App.awareness.fixture.tsx", {
    platform: "macos",
    locale: "zh-CN",
    width: 1100,
    height: 760,
  });

  await app.waitFor("text:badge:0", { timeout: 10000 });

  // 1. Trigger a Bot routine finish -> Needs You badge and Bot unread pill both appear immediately in unified sidebar.
  await app.press("id:trigger-bot-routine");
  await app.waitFor("id:sidebar-needs-you-badge", { timeout: 10000 });
  await app.waitFor("id:sidebar-bot-unread-bot-a >> text:1", { timeout: 10000 });
  await app.waitFor("text:badge:1", { timeout: 10000 });

  // Trigger a pending question on the Bot -> amber attention dot appears on avatar and Needs You count increments.
  await app.press("id:trigger-bot-question");
  await app.waitFor("id:sidebar-bot-approval-bot-a", { timeout: 10000 });
  await app.waitFor("id:sidebar-needs-you-badge >> text:2", { timeout: 10000 });
  await app.waitFor("text:badge:2", { timeout: 10000 });

  // Open Needs You inbox and verify both routine alert and pending question are surfaced; dismiss the routine alert inline.
  await app.press("id:sidebar-nav-needs-you");
  await app.waitFor("id:needs-you-workspace", { timeout: 10000 });
  await app.waitFor("id:inbox-dismiss-rt-digest", { timeout: 10000 });
  await app.press("id:inbox-dismiss-rt-digest");
  await app.waitFor("id:inbox-dismiss-rt-digest", { state: "gone", timeout: 10000 });
  await app.waitFor("id:sidebar-needs-you-badge >> text:1", { timeout: 10000 });

  // Trigger an in_review task -> visible both in Needs You inbox and directly under the matching project workspace tree.
  await app.press("id:trigger-review-task");
  await app.waitFor("id:sidebar-workspace-task-t-review", { timeout: 10000 });
  await app.waitFor("id:inbox-card-task:t-review", { timeout: 10000 });

  // Opening the Bot directly works without any mode switch.
  await app.press("id:sidebar-bot-bot-a");
  await app.waitFor("id:sidebar-bot-unread-bot-a", { state: "gone", timeout: 10000 });

  // 2. Project session unread badge & approval attention dot appear right alongside Bots in the unified sidebar.
  await app.press("id:trigger-project-unread");
  await app.waitFor("id:session-unread-s2 >> text:1", { timeout: 10000 });
  await app.press("id:trigger-project-approval");
  await app.waitFor("id:session-attention-s3", { timeout: 10000 });

  // Open Needs You inbox and approve the pending command inline -> clears the approval attention dot.
  await app.press("id:sidebar-nav-needs-you");
  await app.waitFor("id:inbox-approve-a-1", { timeout: 10000 });
  await app.press("id:inbox-approve-a-1");
  await app.waitFor("id:inbox-approve-a-1", { state: "gone", timeout: 10000 });
  await app.waitFor("id:session-attention-s3", { state: "gone", timeout: 10000 });

  // Collapsing workspace surfaces unread/attention state cleanly.
  await app.press("id:workspace-row");
  await app.press("id:workspace-row");
  await app.waitFor("id:session-unread-s2", { timeout: 10000 });

  // Opening background session s2 clears its unread pill.
  await app.press("id:session-s2");
  await app.waitFor("id:session-unread-s2", { state: "gone", timeout: 10000 });
});
