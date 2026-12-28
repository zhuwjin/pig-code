import { Text, View, openUrl, signal, token } from "nsh";
import { Button, Progress } from "nsh/base";
import {
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  installOnQuit,
  shellInfo,
  type AppUpdate,
} from "nsh/updater";
import { appLocale, t } from "../i18n";
import { Icon } from "./icon";

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 KB";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function AppUpdateCard() {
  const info = (() => {
    try {
      return shellInfo();
    } catch {
      return { version: null, build: null, nshVersion: "", packages: false };
    }
  })();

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

  let activeAbort: AbortController | null = null;

  const currentVersion = info.version || "1.0.0";

  const handleCheck = async () => {
    if (checking() || downloading() || installing()) return;
    checking.set(true);
    error.set("");
    notice.set("");
    queuedOnQuit.set(false);
    try {
      const update = await checkForUpdate({ locale: appLocale() });
      available.set(update);
      downloaded.set(false);
      receivedBytes.set(0);
      totalBytes.set(null);
      if (!update) {
        notice.set(t("settings.general.updater.up_to_date", { version: currentVersion }));
      }
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      checking.set(false);
    }
  };

  const handleDownload = async () => {
    const update = available();
    if (!update || downloading() || installing()) return;
    if (!update.canInstall) {
      void openUrl(update.url).catch(() => {});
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
      await downloadUpdate(
        (progress) => {
          receivedBytes.set(progress.received);
          totalBytes.set(progress.total ?? null);
        },
        { signal: controller.signal },
      );
      downloaded.set(true);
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

  const handleCancelDownload = () => {
    activeAbort?.abort();
  };

  const handleInstallAndRestart = async () => {
    if (installing() || !downloaded()) return;
    installing.set(true);
    error.set("");
    try {
      await installAndRestart();
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
      installing.set(false);
    }
  };

  const handleInstallOnQuit = async () => {
    if (installing() || !downloaded()) return;
    installing.set(true);
    error.set("");
    try {
      await installOnQuit();
      queuedOnQuit.set(true);
      notice.set(t("settings.general.updater.install_on_quit_ready"));
    } catch (err) {
      error.set(err instanceof Error ? err.message : String(err));
    } finally {
      installing.set(false);
    }
  };

  const progressRatio = () => {
    const total = totalBytes();
    if (!total || total <= 0) return 0;
    return Math.min(1, Math.max(0, receivedBytes() / total));
  };

  return (
    <View testID="app-update-card" class="gap-3 p-4">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <View class="rounded-full border border-border bg-muted/60 px-2.5 py-0.5">
            <Text class="font-mono text-xs font-medium text-foreground">{`v${currentVersion}`}</Text>
          </View>
          <If when={Boolean(info.nshVersion)}>
            <Text class="font-mono text-xs text-muted-foreground">{`NSH v${info.nshVersion}`}</Text>
          </If>
        </View>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID="app-update-check"
            disabled={checking() || downloading() || installing()}
            class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
            onPress={() => void handleCheck()}
          >
            <Text class="text-xs text-foreground">
              {checking()
                ? t("settings.general.updater.checking")
                : t("settings.general.updater.check_button")}
            </Text>
          </Button>

          <If when={Boolean(available()) && !downloading() && !downloaded()}>
            <Button
              testID="app-update-download"
              disabled={installing()}
              class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
              onPress={() => void handleDownload()}
            >
              <Icon name="download" size={12} color={token("primary-foreground")} />
              <Text class="text-xs font-medium text-primary-foreground">
                {available()!.canInstall
                  ? t("settings.general.updater.download_button", { version: available()!.version })
                  : t("settings.general.updater.open_download")}
              </Text>
            </Button>
          </If>

          <If when={downloading()}>
            <Button
              testID="app-update-cancel"
              class="rounded-(--radius) border border-destructive/40 px-2.5 py-1 hover:bg-destructive/10"
              onPress={handleCancelDownload}
            >
              <Text class="text-xs text-destructive">{t("common.cancel")}</Text>
            </Button>
          </If>

          <If when={downloaded()}>
            <Button
              testID="app-update-install-quit"
              disabled={installing() || queuedOnQuit()}
              class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void handleInstallOnQuit()}
            >
              <Text class="text-xs text-foreground">
                {t("settings.general.updater.install_on_quit")}
              </Text>
            </Button>
            <Button
              testID="app-update-install-now"
              disabled={installing()}
              class="rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
              onPress={() => void handleInstallAndRestart()}
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {installing()
                  ? t("settings.general.updater.installing")
                  : t("settings.general.updater.install_and_restart")}
              </Text>
            </Button>
          </If>
        </View>
      </View>

      <If when={Boolean(available())}>
        <View class="gap-1.5 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2.5">
          <Text class="text-xs font-medium text-foreground">
            {t("settings.general.updater.available_title", { version: available()!.version })}
          </Text>
          <If when={Boolean(available()?.notes?.trim())}>
            <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-muted-foreground">
              {available()!.notes!.trim().slice(0, 600)}
            </Text>
          </If>
        </View>
      </If>

      <If when={downloading()}>
        <View class="gap-1.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">
              {t("settings.general.updater.downloading")}
            </Text>
            <Text class="font-mono text-xs text-muted-foreground">
              {totalBytes()
                ? `${formatBytes(receivedBytes())} / ${formatBytes(totalBytes()!)} (${Math.round(progressRatio() * 100)}%)`
                : formatBytes(receivedBytes())}
            </Text>
          </View>
          <Progress
            value={progressRatio()}
            class="h-1.5 w-full overflow-hidden rounded-full bg-muted"
            indicatorClass="h-full bg-primary"
          />
        </View>
      </If>

      <If when={notice().length > 0}>
        <View testID="app-update-notice" class="rounded-lg border border-border bg-muted/40 px-3 py-2">
          <Text style={{ userSelect: "text" }} class="text-xs text-foreground">{notice()}</Text>
        </View>
      </If>

      <If when={error().length > 0}>
        <View testID="app-update-error" class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2">
          <Text style={{ userSelect: "text" }} class="text-xs text-destructive">{error()}</Text>
        </View>
      </If>
    </View>
  );
}
