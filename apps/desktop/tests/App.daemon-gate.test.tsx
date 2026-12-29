import { expect, open, test } from "nsh/test";
import { isDaemonMissingError } from "../app/components/daemon-required-overlay";
import { settingsPageRequiresDaemon } from "../app/components/settings/settings-page";

test("classifies daemon-dependent settings pages and missing-binary errors", () => {
  expect(settingsPageRequiresDaemon("general")).toBe(false);
  expect(settingsPageRequiresDaemon("appearance")).toBe(false);
  expect(settingsPageRequiresDaemon("shortcuts")).toBe(false);
  expect(settingsPageRequiresDaemon("hosts", "sync")).toBe(false);
  expect(settingsPageRequiresDaemon("hosts", "devices")).toBe(true);
  expect(settingsPageRequiresDaemon("models")).toBe(true);
  expect(settingsPageRequiresDaemon("usage")).toBe(true);
  expect(settingsPageRequiresDaemon("tools")).toBe(true);
  expect(settingsPageRequiresDaemon("bots")).toBe(true);
  expect(settingsPageRequiresDaemon("extensions")).toBe(true);
  expect(settingsPageRequiresDaemon("security")).toBe(true);

  expect(isDaemonMissingError("pig-daemon is not installed on this machine")).toBe(true);
  expect(isDaemonMissingError("ECONNREFUSED 127.0.0.1:60375")).toBe(false);
});

test("blurs and blocks daemon-dependent pages while keeping local settings and navigation usable", async () => {
  const app = await open("./App.daemon-gate.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1120,
    height: 800,
  });

  // Usage page is locked with the centered floating card for missing local daemon.
  await app.waitFor("id:daemon-required-overlay");
  expect(app.texts()).toContain("尚未安装本地服务");
  expect(app.texts().some((line) => line.includes("pig-daemon is not installed"))).toBe(false);

  // Underlying Usage controls cannot be clicked through the overlay.
  await expect(app.press("id:usage-refresh")).rejects.toMatchObject({ code: "ERR_NSH_TEST_COVERED" });

  // Secondary action opens connection picker directly on the relay tab.
  await app.press("id:daemon-gate-connect-remote");
  await app.waitFor("PICKER:relay");

  // Primary action navigates straight to Settings -> General, which is unlocked.
  await app.press("id:daemon-gate-install");
  await app.waitFor("id:general-settings");
  expect(app.shows("id:daemon-required-overlay")).toBe(false);

  // Hosts -> Devices tab is gated, while the top tab bar lets the user switch to Sync (unlocked).
  await app.press("id:nav-hosts");
  await app.waitFor("id:hosts-settings");
  await app.waitFor("id:daemon-required-overlay");
  await app.press("id:hosts-tab-sync");
  await app.waitFor("id:daemon-required-overlay", { state: "gone" });

  // Disconnected state shows error details and retry button.
  await app.press("id:nav-usage");
  await app.press("id:sim-disconnected");
  await app.waitFor("id:daemon-required-error");
  expect(app.texts()).toContain("未连接到 Pig Code 服务");
  expect(app.texts()).toContain("ECONNREFUSED 127.0.0.1:60375");
  await app.press("id:daemon-gate-retry");
  await app.waitFor("ACTION:reconnect");

  // Once connected, the overlay disappears and Usage is fully interactive.
  await app.press("id:sim-connected");
  await app.waitFor("id:daemon-required-overlay", { state: "gone" });
});
