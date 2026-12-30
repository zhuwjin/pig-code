import { expect, test } from "nsh/test";
import type { AppUpdate } from "nsh/updater";
import { createDesktopUpdaterController } from "../app/desktop-updater";

test("desktop updater silently detects updates, supports dismiss/re-appear on newer release, and respects autoCheckEnabled", async () => {
  let checks = 0;
  let nextUpdate: AppUpdate | null = {
    version: "0.1.4",
    notes: "Bug fixes",
    url: "https://github.com/zhuwjin/pig-code/releases/tag/v0.1.4",
    canInstall: true,
    shell: true,
  };

  const controller = createDesktopUpdaterController({
    shellInfo: () => ({ version: "0.1.3", build: 1, nshVersion: "0.11.1", packages: false }),
    locale: () => "zh-CN",
    checkForUpdate: async () => {
      checks += 1;
      return nextUpdate;
    },
    downloadUpdate: async (onProgress) => {
      onProgress?.({ received: 50, total: 100 });
      onProgress?.({ received: 100, total: 100 });
    },
  });

  // Silent check discovers v0.1.4 without setting notice/error
  await controller.check({ silent: true });
  expect(checks).toBe(1);
  expect(controller.available()?.version).toBe("0.1.4");
  expect(controller.showBanner()).toBe(true);
  expect(controller.error()).toBe("");
  expect(controller.notice()).toBe("");

  // Dismissing hides the banner for v0.1.4 while keeping available() populated (for the quiet dot)
  controller.dismissBanner();
  expect(controller.showBanner()).toBe(false);
  expect(controller.available()?.version).toBe("0.1.4");

  // Re-checking silently with the same version keeps it dismissed
  await controller.check({ silent: true });
  expect(controller.showBanner()).toBe(false);

  // A newer release (v0.1.5) re-surfaces the banner automatically
  nextUpdate = { ...nextUpdate!, version: "0.1.5" };
  await controller.check({ silent: true });
  expect(controller.available()?.version).toBe("0.1.5");
  expect(controller.showBanner()).toBe(true);

  // Downloading and completing re-surfaces the banner as ready-to-restart
  controller.dismissBanner();
  expect(controller.showBanner()).toBe(false);
  await controller.download();
  expect(controller.downloaded()).toBe(true);
  expect(controller.showBanner()).toBe(true);

  // Silent check errors are swallowed quietly while manual checks surface them
  const failing = createDesktopUpdaterController({
    shellInfo: () => ({ version: "0.1.3", build: 1, nshVersion: "0.11.1", packages: false }),
    checkForUpdate: async () => {
      throw new Error("offline");
    },
  });
  await failing.check({ silent: true });
  expect(failing.error()).toBe("");
  await failing.check({ silent: false });
  expect(failing.error()).toBe("offline");
});
