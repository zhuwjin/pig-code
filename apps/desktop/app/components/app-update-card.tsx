import { Text, View, effect, token } from "nsh";
import { Button, Progress, Switch } from "nsh/base";
import { desktopUpdater, type DesktopUpdaterController } from "../desktop-updater";
import { t } from "../i18n";
import { notifyError, notifyInfo } from "../toast";
import { switchClasses } from "../ui/switch";
import { Icon } from "./icon";

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 KB";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function AppUpdateCard(props: { updater?: DesktopUpdaterController }) {
  const updater = props.updater ?? desktopUpdater;
  const {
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
    progressRatio,
  } = updater;

  effect(() => {
    const msg = notice();
    if (!msg) return;
    queueMicrotask(() => {
      if (notice() !== msg) return;
      notifyInfo(msg, { testID: "app-update-notice" });
      notice.set("");
    });
  });

  effect(() => {
    const msg = error();
    if (!msg) return;
    queueMicrotask(() => {
      if (error() !== msg) return;
      notifyError(msg, { testID: "app-update-error" });
      error.set("");
    });
  });

  return (
    <View testID="app-update-card" class="gap-3 p-4">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <View class="rounded-full border border-border bg-muted/60 px-2.5 py-0.5">
            <Text class="font-mono text-xs font-medium text-foreground">{`v${currentVersion()}`}</Text>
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
            onPress={() => void updater.check({ silent: false })}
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
              onPress={() => void updater.download()}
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
              onPress={() => updater.cancelDownload()}
            >
              <Text class="text-xs text-destructive">{t("common.cancel")}</Text>
            </Button>
          </If>

          <If when={downloaded()}>
            <Button
              testID="app-update-install-quit"
              disabled={installing() || queuedOnQuit()}
              class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void updater.installOnQuit()}
            >
              <Text class="text-xs text-foreground">
                {t("settings.general.updater.install_on_quit")}
              </Text>
            </Button>
            <Button
              testID="app-update-install-now"
              disabled={installing()}
              class="rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
              onPress={() => void updater.installAndRestart()}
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

      <View class="flex-row items-center justify-between gap-4 border-t border-border/60 pt-3">
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-xs font-medium text-foreground">
            {t("settings.general.updater.auto_check_label")}
          </Text>
          <Text class="text-[11px] text-muted-foreground">
            {t("settings.general.updater.auto_check_description")}
          </Text>
        </View>
        <Switch
          testID="app-update-auto-check"
          checked={autoCheckEnabled()}
          accessibilityLabel={t("settings.general.updater.auto_check_label")}
          onChange={({ checked }) => updater.setAutoCheckEnabled(checked)}
          {...switchClasses("md")}
        />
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
            value={Math.round(progressRatio() * 100)}
            indeterminate={!totalBytes()}
            class="w-full"
            trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted"
            indicatorClass={
              totalBytes()
                ? "h-full rounded-full bg-primary"
                : "h-full w-1/3 rounded-full bg-primary"
            }
          />
        </View>
      </If>
    </View>
  );
}
