import { expect, open, test } from "nsh/test";
import { MediaSaver } from "pig-media";
import { QrScanner } from "pig-qr-scanner";
import {
  decodeWireFrame,
  encodeQrMatrix,
  encodeWireFrame,
  isGzipPayload,
  parsePairingUri,
  qrSvgDataUrl,
} from "../../../packages/client-core";

test("parsePairingUri validates LAN and Relay pairing links safely", () => {
  const lan = parsePairingUri(
    "pigcode://connect?mode=lan&url=ws%3A%2F%2F192.168.1.25%3A45678%2F&token=secret-token-123&name=DevBox",
  );
  expect(lan).toEqual({
    mode: "lan",
    url: "ws://192.168.1.25:45678/",
    token: "secret-token-123",
    name: "DevBox",
  });

  const relay = parsePairingUri("pigcode://connect?mode=relay&url=https%3A%2F%2Frelay.pigcode.dev");
  expect(relay).toEqual({
    mode: "relay",
    relayUrl: "https://relay.pigcode.dev",
  });

  // Reject unsafe schemes, short tokens, and newline injection.
  expect(parsePairingUri("pigcode://connect?mode=lan&url=javascript:alert(1)&token=abcdef123")).toBe(null);
  expect(parsePairingUri("pigcode://connect?mode=lan&url=ws://127.0.0.1:9999/&token=123")).toBe(null);
  expect(parsePairingUri("pigcode://connect?mode=lan&url=ws://127.0.0.1:9999/\n&token=abcdef123")).toBe(null);
});

test("renders onboarding dual-mode connection tabs on Android", async () => {
  const app = await open("../App.tsx", {
    platform: "android",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "dark",
  });
  await app.waitFor("id:mobile-onboarding");
  expect(app.texts()).toContain("连接 Pig Code");
  expect(app.texts()).toContain("Pig Relay 中继");
  expect(app.texts()).toContain("局域网直连");

  await app.press("id:connect-tab-lan");
  await app.waitFor("id:mobile-lan-scan-view");
  await app.waitFor("id:mobile-lan-open-scanner");
  expect(app.texts()).toContain("扫码连接桌面端");
  expect(app.texts()).toContain("扫描二维码");
  expect(app.texts()).toContain("粘贴 pigcode:// 配对链接");
  // Manual inputs stay hidden until the user taps "Manual Connection".
  expect(app.shows("id:mobile-lan-url")).toBe(false);

  await app.press("id:mobile-lan-manual-toggle");
  await app.waitFor("id:mobile-lan-url");
  await app.press("id:mobile-lan-back-scan");
  await app.waitFor("id:mobile-lan-scan-view");
});

test("navigates chats, tool details, controls/stats sheet, inbox, bots, and settings on Android", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "android",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "dark",
  });
  await app.waitFor("id:mobile-chats-screen");
  expect(app.texts()).toContain("Office PC");
  expect(app.texts()).toContain("Fix mobile layout");

  // Open chat detail and inspect grouped timeline, markdown rendering, tool sheet, and stats/controls sheet.
  await app.press("id:mobile-session-row-s-mobile-1");
  await app.waitFor("id:mobile-chat-detail");
  // Connected host badge shows in the compact chat header.
  expect(app.shows("id:mobile-header-host-status")).toBe(true);
  expect(app.texts()).toContain("Office PC");
  // TabBar is hidden when pushed into ChatDetail.
  expect(app.shows("id:mobile-tab-bar-fallback")).toBe(false);
  // Markdown text is parsed (bold markers stripped) and inline approval is shown.
  expect(app.texts().some((line) => line.includes("Everything is") && line.includes("green"))).toBe(true);
  expect(app.shows("id:mobile-inline-approval")).toBe(true);

  // Expand the grouped activity timeline row, then open the tool detail sheet.
  await app.press("id:activity-r1");
  await app.waitFor("id:mobile-tool-card-t1");
  await app.press("id:mobile-tool-card-t1");
  await app.waitFor("id:mobile-tool-sheet-close");
  expect(app.texts()).toContain("Cargo.toml");
  await app.press("id:mobile-tool-sheet-close");
  await app.waitFor("id:mobile-tool-sheet-close", { state: "gone" });

  // Controls sheet (model/permissions/plan) and Stats sheet (TTFT/speed/context) are separate sheets.
  await app.press("id:mobile-chat-controls-btn");
  await app.waitFor("id:mobile-controls-sheet");
  expect(app.texts()).toContain("权限模式");
  await app.press("id:mobile-plan-mode-switch");
  await app.press("id:mobile-controls-sheet-close");
  await app.waitFor("id:mobile-controls-sheet", { state: "gone" });
  expect(app.texts()).toContain("Plan");

  await app.press("id:mobile-chat-stats-btn");
  await app.waitFor("id:mobile-stats-sheet");
  expect(app.texts()).toContain("最近 5 步首 Token");
  expect(app.texts()).toContain("最近 5 步解码速度");
});

test("renders English mobile UI cleanly on iOS viewport", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "ios",
    locale: "en",
    width: 390,
    height: 844,
    colorScheme: "light",
  });
  await app.waitFor("id:mobile-chats-screen");
  expect(app.texts()).toContain("Connected");
  expect(app.texts()).toContain("Fix mobile layout");
});

test("handles multi-question skip-preserves-answer, aux todos/changes, attach skills, queue, and reasoning", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "android",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "dark",
  });
  await app.waitFor("id:mobile-chats-screen");
  await app.press("id:mobile-session-row-s-mobile-2");
  await app.waitFor("id:mobile-chat-detail");

  // Multi-question card: answer Q1 (SQLite), advance to Q2, then skip Q2 -> card completes.
  await app.waitFor("id:mobile-question-card-q-multi-1");
  expect(app.texts()).toContain("Which storage backend should we use?");
  await app.press("id:mobile-question-opt-0-0");
  await app.press("id:mobile-question-next");
  expect(app.texts()).toContain("Add Redis caching layer?");
  await app.press("id:mobile-question-skip");
  await app.waitFor("id:mobile-question-card-q-multi-1", { state: "gone" });

  // Once question closes, aux strip (Todos + Changes) and Queue panel appear cleanly.
  await app.waitFor("id:mobile-aux-todos");
  await app.waitFor("id:mobile-aux-changes");
  await app.waitFor("id:mobile-queue-panel");
  expect(app.texts()).toContain("Run cargo test after finishing");

  // Open Todos sheet and verify items, then close and open Changes Diff sheet.
  await app.press("id:mobile-aux-todos");
  await app.waitFor("id:mobile-todos-sheet");
  expect(app.texts()).toContain("Build multi-question card");
  await app.press("id:mobile-todos-sheet-close");
  await app.waitFor("id:mobile-todos-sheet", { state: "gone" });

  await app.press("id:mobile-aux-changes");
  await app.waitFor("id:mobile-changes-sheet");
  expect(app.texts()).toContain("src/main.rs");
  await app.press("id:mobile-changes-sheet-close");
  await app.waitFor("id:mobile-changes-sheet", { state: "gone" });

  // Open `+` attach sheet, browse skills, and attach `/review-pr` chip into composer.
  await app.press("id:mobile-attach-photo");
  await app.waitFor("id:mobile-attach-sheet");
  await app.press("id:mobile-attach-pick-skill");
  await app.waitFor("id:mobile-skill-item-review-pr");
  await app.press("id:mobile-skill-item-review-pr");
  await app.waitFor("id:mobile-skill-picker", { state: "gone" });
  await app.waitFor("id:mobile-attach-sheet", { state: "gone" });
  await app.waitFor("id:mobile-draft-skill-review-pr");

  // Open controls sheet, drill into provider-grouped model picker, filter by provider, select model, and switch reasoning.
  await app.press("id:mobile-chat-controls-btn");
  await app.waitFor("id:mobile-reasoning-high");
  await app.press("id:mobile-reasoning-high");
  await app.press("id:mobile-open-model-picker");
  await app.waitFor("id:mobile-model-picker-view");
  await app.press("id:mobile-provider-filter-deepseek");
  await app.waitFor("id:mobile-model-opt-deepseek-deepseek-flash");
  await app.press("id:mobile-model-opt-deepseek-deepseek-flash");
  await app.waitFor("id:mobile-controls-sheet");
  expect(app.texts()).toContain("DeepSeek Flash");
});

test("encodeQrMatrix and qrSvgDataUrl produce valid ISO 18004 QR codes for LAN pairing URIs", () => {
  const uri = "pigcode://connect?mode=lan&url=ws%3A%2F%2F192.168.88.225%3A60375%2F&token=0123456789abcdef0123456789abcdef&name=DESKTOP-8VJKFRS";
  const matrix = encodeQrMatrix(uri);
  expect(matrix.version).toBeGreaterThanOrEqual(5);
  expect(matrix.size).toBe(matrix.version * 4 + 17);
  // Top-left finder corners and dark module must be dark (1).
  expect(matrix.modules[0]).toBe(1);
  expect(matrix.modules[3 * matrix.size + 3]).toBe(1);
  expect(matrix.modules[(matrix.size - 8) * matrix.size + 8]).toBe(1);
  const url = qrSvgDataUrl(uri);
  expect(url.startsWith("data:image/svg+xml;base64,")).toBe(true);
});

test("groups sessions by workspace and supports collapse, pin, rename, and delete confirmation", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "android",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "dark",
  });
  await app.waitFor("id:mobile-chats-screen");
  await app.waitFor("id:mobile-group-ws:/work/pig-code");
  // Bot-owned sessions and their private workspaces stay in the Bots tab, never under Chats.
  expect(app.texts()).not.toContain("pig-architect");
  expect(app.shows("id:mobile-session-row-s-bot-hidden")).toBe(false);

  // Collapse workspace group and verify session rows hide, then re-expand.
  await app.press("id:mobile-group-ws:/work/pig-code");
  await app.waitFor("id:mobile-session-row-s-mobile-1", { state: "gone" });
  await app.press("id:mobile-group-ws:/work/pig-code");
  await app.waitFor("id:mobile-session-row-s-mobile-1");

  // Open session management sheet -> verify Pin / Rename / Archive / Delete actions.
  await app.press("id:mobile-session-menu-s-mobile-1");
  await app.waitFor("id:mobile-session-actions-sheet");
  await app.waitFor("id:mobile-session-pin");
  await app.waitFor("id:mobile-session-rename");
  await app.waitFor("id:mobile-session-archive");

  // Test inline rename view opens and closes cleanly.
  await app.press("id:mobile-session-rename");
  await app.waitFor("id:mobile-session-rename-input");
  await app.press("id:mobile-session-actions-close");
  await app.waitFor("id:mobile-session-actions-sheet", { state: "gone" });

  // Test delete confirmation guard.
  await app.press("id:mobile-session-menu-s-mobile-1");
  await app.waitFor("id:mobile-session-delete");
  await app.press("id:mobile-session-delete");
  await app.waitFor("id:mobile-session-delete-confirm");
});

test("wire codec compresses large JSON frames with gzip and decodes text, raw binary, and gzip", () => {
  const small = JSON.stringify({ kind: "op", op: { ListSessions: null } });
  const encodedSmall = encodeWireFrame(small, true);
  expect(typeof encodedSmall).toBe("string");
  expect(decodeWireFrame(encodedSmall)).toBe(small);

  const large = JSON.stringify({
    kind: "snapshot",
    items: Array.from({ length: 120 }, (_, i) => ({
      id: `item-${i}`,
      role: "assistant",
      text: "fn handle_request(ctx: &Context) -> Result<(), Error> { Ok(()) }\n".repeat(4),
    })),
  });
  // Disabled compression stays plain text.
  expect(typeof encodeWireFrame(large, false)).toBe("string");

  // Enabled compression produces gzip binary significantly smaller than raw JSON.
  const encodedLarge = encodeWireFrame(large, true);
  expect(encodedLarge instanceof Uint8Array).toBe(true);
  const gzBytes = encodedLarge as Uint8Array;
  expect(isGzipPayload(gzBytes)).toBe(true);
  expect(gzBytes.byteLength * 5).toBeLessThan(large.length);
  expect(decodeWireFrame(gzBytes)).toBe(large);

  // Raw UTF-8 binary frames without gzip header still decode cleanly.
  const rawBinary = new TextEncoder().encode(small);
  expect(isGzipPayload(rawBinary)).toBe(false);
  expect(decodeWireFrame(rawBinary)).toBe(small);
});

test("settings displays localized connection status and switches builtin color theme presets", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "light",
  });
  await app.waitFor("id:mobile-chats-screen");
  await app.press("id:mobile-tab-3");
  await app.waitFor("id:mobile-settings-screen");

  // Connection status should be localized, never raw "connected".
  expect(app.texts()).toContain("已连接");
  expect(app.texts()).not.toContain("connected");
  await app.waitFor("id:mobile-settings-usage-summary");
  expect(app.texts()).toContain("BigModel Coding Plan");
  expect(app.texts()).toContain("套餐");

  // Default theme is Pig.
  await app.waitFor("id:mobile-settings-theme-trigger");
  expect(app.texts()).toContain("Pig");

  // Open Theme Picker Sheet, filter & search, and select Ocean + Catppuccin Latte.
  await app.press("id:mobile-settings-theme-trigger");
  await app.waitFor("id:mobile-theme-picker-sheet");
  await app.type("id:mobile-theme-search", "Ocean");
  await app.waitFor("id:mobile-theme-option-ocean");
  await app.press("id:mobile-theme-option-ocean");
  await app.press("id:mobile-theme-picker-close");
  await app.waitFor("id:mobile-theme-picker-sheet", { state: "gone" });
  expect(app.texts()).toContain("Ocean");

  // Filter to Light presets and pick Catppuccin Latte.
  await app.press("id:mobile-settings-theme-trigger");
  await app.waitFor("id:mobile-theme-picker-sheet");
  await app.press("id:mobile-theme-filter-light");
  await app.type("id:mobile-theme-search", "Catppuccin");
  await app.waitFor("id:mobile-theme-option-catppuccin-latte");
  await app.press("id:mobile-theme-option-catppuccin-latte");
  await app.press("id:mobile-theme-picker-close");
  await app.waitFor("id:mobile-theme-picker-sheet", { state: "gone" });
  expect(app.texts()).toContain("Catppuccin Latte");
});

test("native pig-qr-scanner decodes real ISO 18004 LAN pairing QR codes in Rust", async () => {
  const uri = "pigcode://connect?mode=lan&url=ws%3A%2F%2F192.168.88.225%3A60375%2F&token=0123456789abcdef0123456789abcdef&name=DESKTOP-8VJKFRS";
  const matrix = encodeQrMatrix(uri);
  const quiet = 4;
  const scale = 6;
  const side = (matrix.size + quiet * 2) * scale;
  const pixels = new Uint8Array(side * side);
  pixels.fill(255);
  for (let my = 0; my < matrix.size; my++) {
    for (let mx = 0; mx < matrix.size; mx++) {
      if (matrix.modules[my * matrix.size + mx]) {
        const x0 = (mx + quiet) * scale;
        const y0 = (my + quiet) * scale;
        for (let dy = 0; dy < scale; dy++) {
          const row = (y0 + dy) * side + x0;
          pixels.fill(0, row, row + scale);
        }
      }
    }
  }
  const decoded = QrScanner.decodeGrayscale(pixels, side, side);
  expect(decoded).toBe(uri);
  expect(await QrScanner.available()).toBe(false);
});

test("full-screen image lightbox zooms, resets, closes, and validates native MediaSaver", async () => {
  const app = await open("./Mobile.fixture.tsx", {
    platform: "android",
    locale: "zh-CN",
    width: 390,
    height: 844,
    colorScheme: "dark",
  });

  await app.waitFor("id:mobile-session-row-s-mobile-1");
  await app.press("id:mobile-session-row-s-mobile-1");
  await app.waitFor("id:mobile-chat-detail");
  await app.waitFor("id:mobile-user-image-1");

  // Open full-screen lightbox.
  await app.press("id:mobile-user-image-1");
  await app.waitFor("id:mobile-image-viewer");
  await app.waitFor("id:mobile-image-viewer-save");
  expect(app.texts()).toContain("100%");

  // Zoom in and reset.
  await app.press("id:mobile-image-viewer-zoom-in");
  expect(app.texts()).toContain("140%");
  await app.press("id:mobile-image-viewer-fit");
  expect(app.texts()).toContain("100%");

  // Close lightbox.
  await app.press("id:mobile-image-viewer-close");
  await app.waitFor("id:mobile-image-viewer", { state: "gone" });

  // Native pig-media module checks (without writing stray files to user Pictures).
  expect(await MediaSaver.available()).toBe(true);
  const invalid = await MediaSaver.saveDataUrl("not-a-data-url", null);
  expect(invalid.saved).toBe(false);
  expect(Boolean(invalid.error)).toBe(true);
});
