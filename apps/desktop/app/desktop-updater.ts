import { Storage, openUrl, signal } from "nsh";
import {
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  installOnQuit,
  shellInfo,
  type AppUpdate,
  type ShellInfo,
} from "nsh/updater";
import { desktopAppVersion } from "./app-version";
import { appLocale, t } from "./i18n";

const AUTO_CHECK_STORAGE_KEY = "pig.desktop.auto_check_updates";
const DEFAULT_INITIAL_DELAY_MS = 6_000;
const DEFAULT_INTERVAL_MS = 4 * 60 * 60 * 1000;

export interface DesktopUpdaterDeps {
  checkForUpdate?: typeof checkForUpdate;
  downloadUpdate?: typeof downloadUpdate;
  installAndRestart?: typeof installAndRestart;
  installOnQuit?: typeof installOnQuit;
  shellInfo?: () => ShellInfo;
  openUrl?: (url: string) => Promise<void>;
  locale?: () => string;
}

export function createDesktopUpdaterController(deps: DesktopUpdaterDeps = {}) {
  const readShellInfo = (): ShellInfo => {
    try {
      return (deps.shellInfo ?? shellInfo)();
    } catch {
      return { version: null, build: null, nshVersion: "", packages: false };
    }
  };

  const info = readShellInfo();
  const currentVersion = () => info.version?.trim() || desktopAppVersion();

  const autoCheckEnabled = signal(true);
  const available = signal<AppUpdate | null>(null);
  const checking = signal(false);
  const downloading = signal(false);
  const downloaded = signal(false);
  const installing = signal(false);
  const queuedOnQuit = signal(false);
  const receivedBytes = signal(0);
  const totalBytes = signal<number | null>(null);
  const notice = signal("");
  const error = signal("");
  const dismissedVersion = signal<string | null>(null);

  let activeAbort: AbortController | null = null;
  let hydrated = false;

  const hydratePreferences = async (): Promise<void> => {
    if (hydrated) return;
    hydrated = true;
    try {
      const saved = await Storage.getItem(AUTO_CHECK_STORAGE_KEY);
      if (saved === "false") {
        autoCheckEnabled.set(false);
      } else if (saved === "true") {
        autoCheckEnabled.set(true);
      }
    } catch {
      // Ignore storage read errors in restricted or test environments.
    }
  };

  const setAutoCheckEnabled = (enabled: boolean): void => {
    autoCheckEnabled.set(enabled);
    void Storage.setItem(AUTO_CHECK_STORAGE_KEY, enabled ? "true" : "false").catch(() => {});
  };

  const progressRatio = (): number => {
    const total = totalBytes();
    if (!total || total <= 0) return 0;
    return Math.min(1, Math.max(0, receivedBytes() / total));
  };

  const showBanner = (): boolean => {
    const update = available();
    if (!update) return false;
    if (downloading() || downloaded()) return true;
    return dismissedVersion() !== update.version;
  };

  const dismissBanner = (): void => {
    const update = available();
    if (!update || downloading()) return;
    dismissedVersion.set(update.version);
  };

  const check = async (options?: { silent?: boolean }): Promise<AppUpdate | null> => {
    const silent = Boolean(options?.silent);
    if (checking() || downloading() || installing()) return available();
    checking.set(true);
    if (!silent) {
      error.set("");
      notice.set("");
      queuedOnQuit.set(false);
    }
    try {
      const locale = (deps.locale ?? appLocale)();
      const update = await (deps.checkForUpdate ?? checkForUpdate)({ locale });
      const prev = available();
      if (update) {
        if (prev?.version !== update.version) {
          downloaded.set(false);
          queuedOnQuit.set(false);
          receivedBytes.set(0);
          totalBytes.set(null);
        }
        available.set(update);
        if (!silent) {
          dismissedVersion.set(null);
        } else if (dismissedVersion() && dismissedVersion() !== update.version) {
          dismissedVersion.set(null);
        }
      } else {
        available.set(null);
        downloaded.set(false);
        receivedBytes.set(0);
        totalBytes.set(null);
        if (!silent) {
          notice.set(t("settings.general.updater.up_to_date", { version: currentVersion() }));
        }
      }
      return update;
    } catch (err) {
      if (!silent) {
        error.set(err instanceof Error ? err.message : String(err));
      }
      return null;
    } finally {
      checking.set(false);
    }
  };

  const download = async (): Promise<void> => {
    const update = available();
    if (!update || downloading() || installing()) return;
    if (!update.canInstall) {
      void (deps.openUrl ?? openUrl)(update.url).catch(() => {});
      return;
    }
    downloading.set(true);
    downloaded.set(false);
    queuedOnQuit.set(false);
    error.set("");
    notice.set("");
    receivedBytes.set(0);
    totalBytes.set(null);
    const controller = new AbortController();
    activeAbort = controller;
    try {
      await (deps.downloadUpdate ?? downloadUpdate)(
        (progress) => {
          receivedBytes.set(progress.received);
          totalBytes.set(progress.total ?? null);
        },
        { signal: controller.signal },
      );
      downloaded.set(true);
      dismissedVersion.set(null);
      notice.set(t("settings.general.updater.downloaded_ready", { version: update.version }));
    } catch (err) {
      const name = (err as { name?: string } | null)?.name;
      const code = (err as { code?: string } | null)?.code;
      if (name === "AbortError" || code === "ABORT_ERR") {
        notice.set(t("settings.general.updater.download_cancelled"));
      } else {
        error.set(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (activeAbort === controller) activeAbort = null;
      downloading.set(false);
    }
  };

  const cancelDownload = (): void => {
    activeAbort?.abort();
  };

  const runInstallAndRestart = async (): Promise<void> => {
    if (installing() || !downloaded()) return;
    installing.set(true);
    error.set("");
    try {
      await (deps.installAndRestart ?? installAndRestart)();
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
      installing.set(false);
    }
  };

  const runInstallOnQuit = async (): Promise<void> => {
    if (installing() || !downloaded()) return;
    installing.set(true);
    error.set("");
    try {
      await (deps.installOnQuit ?? installOnQuit)();
      queuedOnQuit.set(true);
      notice.set(t("settings.general.updater.install_on_quit_ready"));
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      installing.set(false);
    }
  };

  const startAutoChecks = (options?: {
    disabled?: boolean;
    initialDelayMs?: number;
    intervalMs?: number;
  }): (() => void) => {
    if (options?.disabled) return () => {};
    let stopped = false;
    const initialDelayMs = options?.initialDelayMs ?? DEFAULT_INITIAL_DELAY_MS;
    const intervalMs = options?.intervalMs ?? DEFAULT_INTERVAL_MS;

    const runIfEnabled = () => {
      if (stopped || !autoCheckEnabled()) return;
      void check({ silent: true });
    };

    const initialTimer = setTimeout(() => {
      void hydratePreferences().finally(() => {
        runIfEnabled();
      });
    }, initialDelayMs);

    const periodicTimer = setInterval(() => {
      runIfEnabled();
    }, intervalMs);

    return () => {
      stopped = true;
      clearTimeout(initialTimer);
      clearInterval(periodicTimer);
    };
  };

  return {
    info,
    currentVersion,
    autoCheckEnabled,
    available,
    checking,
    downloading,
    downloaded,
    installing,
    queuedOnQuit,
    receivedBytes,
    totalBytes,
    notice,
    error,
    dismissedVersion,
    progressRatio,
    showBanner,
    dismissBanner,
    hydratePreferences,
    setAutoCheckEnabled,
    check,
    download,
    cancelDownload,
    installAndRestart: runInstallAndRestart,
    installOnQuit: runInstallOnQuit,
    startAutoChecks,
  };
}

export type DesktopUpdaterController = ReturnType<typeof createDesktopUpdaterController>;

export const desktopUpdater = createDesktopUpdaterController();
