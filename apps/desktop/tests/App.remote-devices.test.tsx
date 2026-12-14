import { expect, open, test } from "nsh/test";

function openApp() {
  return open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 840,
  });
}

test("manages SSH, WSL, and Docker remote devices with auto-upload provisioning", async () => {
  const app = await openApp();
  await app.waitFor("id:settings-open", { timeout: 10000 });
  await app.press("id:settings-open");
  await app.waitFor("id:settings-hosts", { timeout: 10000 });
  await app.press("id:settings-hosts");
  await app.waitFor("id:hosts-tab-devices", { timeout: 10000 });
  await app.press("id:hosts-tab-devices");
  await app.waitFor("id:remote-devices-settings", { timeout: 10000 });
  await app.waitFor("id:remote-devices-empty", { timeout: 10000 });

  // 1. Open New Connection modal and verify SSH defaults + live preview.
  await app.press("id:remote-devices-add");
  await app.waitFor("id:remote-connection-dialog", { timeout: 10000 });
  expect(app.texts()).toContain("新建连接");
  expect(app.texts()).toContain("user@host:22");
  expect(app.texts()).toContain("本地下载后上传");
  expect(app.texts()).toContain("远端服务器下载");

  // 2. Pick a discovered SSH config host to auto-fill Host, Port, User, and IdentityFile.
  await app.waitFor("SSH config Host (1)", { timeout: 10000 });
  await app.press("id:remote-conn-ssh-config-picker");
  await app.waitFor("id:remote-conn-ssh-host-dev-box", { timeout: 10000 });
  await app.press("id:remote-conn-ssh-host-dev-box");
  expect(app.texts()).toContain("root@192.168.1.100:22");

  // 3. Switch to Password auth, enter password, toggle visibility, and verify download mode switch.
  await app.press("id:remote-conn-auth-password");
  await app.waitFor("id:remote-conn-password", { timeout: 10000 });
  await app.type("id:remote-conn-password", "test-ssh-secret");
  await app.press("id:remote-conn-password-toggle");
  await app.press("id:remote-conn-provision-remote");
  await app.press("id:remote-conn-provision-local");

  // 4. Submit "添加并连接" -> auto-upload runs and transitions device to Connected.
  await app.press("id:remote-conn-submit");
  await app.waitFor("id:remote-connection-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("id:remote-devices-list", { timeout: 10000 });
  await app.waitFor("已连接", { timeout: 10000 });
  expect(app.texts()).toContain("dev-box");
  expect(app.texts()).toContain("linux/x86_64");
  expect(app.texts().some((text) => text.includes("~/.pigcode/bin/pig-exec-server"))).toBe(true);
  // Password must never appear in UI text.
  expect(app.texts().some((text) => text.includes("test-ssh-secret"))).toBe(false);

  // 5. Add a Docker container via the Docker tab + discovered container picker.
  await app.press("id:remote-devices-add");
  await app.waitFor("id:remote-connection-dialog", { timeout: 10000 });
  await app.press("id:remote-conn-type-docker");
  await app.waitFor("运行中容器 (1)", { timeout: 10000 });
  await app.press("id:remote-conn-docker-picker");
  await app.waitFor("id:remote-conn-docker-item-pig-dev", { timeout: 10000 });
  await app.press("id:remote-conn-docker-item-pig-dev");
  expect(app.texts()).toContain("docker://pig-dev");
  await app.press("id:remote-conn-submit");
  await app.waitFor("id:remote-connection-dialog", { state: "gone", timeout: 10000 });
  await app.waitFor("Docker · pig-dev", { timeout: 10000 });
  await app.waitFor("docker-container", { timeout: 10000 });

  // 6. Seed a local workspace session, then pick the connected remote device in the
  //    workspace selector & DirectoryPicker, verify badges, and run a remote session.
  await app.press("id:settings-back");
  await app.waitFor("id:composer-input", { timeout: 10000 });
  await app.type("id:composer-input", "seed local workspace");
  await app.press("id:send-button");
  await app.waitFor("Conclusion: MOCK_REPLY_OK", { timeout: 20000 });
  await app.waitFor("id:workspace-row", { timeout: 15000 });
  await app.keyboard.press("mod+n");
  await app.waitFor("id:hero-cwd", { timeout: 10000 });
  await app.press("id:hero-cwd");
  await app.waitFor("id:hero-cwd-command", { timeout: 10000 });
  await app.waitFor("在 dev-box 上打开文件夹 …", { timeout: 10000 });
  await app.press("在 dev-box 上打开文件夹 …");
  await app.waitFor("id:directory-picker-dialog", { timeout: 10000 });
  await app.waitFor("id:directory-picker-env-bar", { timeout: 10000 });
  await app.waitFor("id:directory-picker-env-local", { timeout: 10000 });
  await app.waitFor("正在读取目录…", { state: "gone", timeout: 10000 });
  await app.press("id:directory-picker-confirm");
  await app.waitFor("id:directory-picker-dialog", { state: "gone", timeout: 10000 });

  // Title bar should now display the remote device badge.
  await app.waitFor("id:title-remote-device-badge", { timeout: 10000 });
  expect(app.texts()).toContain("dev-box");

  // Start a session on the remote workspace and verify BOTH the remote workspace
  // badge and the local workspace remain visible side-by-side in the sidebar.
  await app.waitFor("id:composer-input", { timeout: 10000 });
  await app.type("id:composer-input", "hello remote");
  await app.press("id:send-button");
  await app.waitFor("id:sidebar-workspace-remote-badge", { timeout: 10000 });
  await app.waitFor("id:title-remote-device-badge", { timeout: 10000 });
  expect(app.count("id:session-list >> text:workspace")).toBe(1);

  // 7. Switching into a global/Bot session and back to a project session must NOT strip
  //    remote_device_id from the remote workspace and duplicate it as a local workspace.
  await app.waitFor("id:sidebar-bot-pig-architect", { timeout: 10000 });
  await app.press("id:sidebar-bot-pig-architect");
  await app.waitFor("id:bot-thread-main", { timeout: 10000 });
  await app.keyboard.press("mod+n");
  await app.waitFor("id:sidebar-workspace-remote-badge", { timeout: 10000 });
  expect(app.count("id:session-list >> text:workspace")).toBe(1);
});
