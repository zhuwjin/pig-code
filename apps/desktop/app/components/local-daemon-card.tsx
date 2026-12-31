import { Text, View, effect, openUrl, signal, token } from "nsh";
import { Button, Progress } from "nsh/base";
import {
  checkLocalDaemonUpdate,
  getLocalDaemonInstallProgress,
  getLocalDaemonStatus,
  installOrUpdateLocalDaemon,
  type DaemonBinaryStatus,
  type DaemonUpdateInfo,
} from "../daemon-client";
import type { DesktopConnectionController } from "../desktop-connection";
import { t, type MessageKey } from "../i18n";
import { notifyError, notifyInfo, notifySuccess } from "../toast";
import { Icon } from "./icon";

function sourceLabelKey(source: string | null | undefined): MessageKey | null {
  switch (source) {
    case "user_bin":
      return "settings.general.daemon.source_user_bin";
    case "path":
      return "settings.general.daemon.source_path";
    default:
      return null;
  }
}

function formatBytes(bytes: number | null | undefined): string {
  if (!bytes || !Number.isFinite(bytes) || bytes <= 0) return "";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1) return `${mb.toFixed(1)} MB`;
  const kb = bytes / 1024;
  return `${Math.max(1, Math.round(kb))} KB`;
}

export function LocalDaemonCard(props: {
  compact?: boolean;
  desktopConn?: DesktopConnectionController;
  onStatusChange?: (status: DaemonBinaryStatus) => void;
}) {
  const status = signal<DaemonBinaryStatus | null>(null);
  const updateInfo = signal<DaemonUpdateInfo | null>(null);
  const loading = signal(false);
  const checking = signal(false);
  const installing = signal(false);
  const installPhase = signal<"downloading" | "verifying" | "extracting" | "installing">("downloading");
  const receivedBytes = signal(0);
  const totalBytes = signal<number | null>(null);
  let progressTimer: ReturnType<typeof setInterval> | null = null;

  const stopProgressPolling = () => {
    if (progressTimer !== null) {
      clearInterval(progressTimer);
      progressTimer = null;
    }
  };

  effect(() => () => stopProgressPolling());

  const refreshStatus = async () => {
    loading.set(true);
    try {
      const next = await getLocalDaemonStatus();
      status.set(next);
      props.onStatusChange?.(next);
    } catch (err) {
      notifyError(err instanceof Error ? err.message : String(err), { testID: "local-daemon-error" });
    } finally {
      loading.set(false);
    }
  };

  effect(() => {
    let cancelled = false;
    queueMicrotask(() => {
      if (!cancelled) void refreshStatus();
    });
    return () => {
      cancelled = true;
    };
  });

  const handleCheckUpdate = async () => {
    if (checking() || installing()) return;
    checking.set(true);
    try {
      const info = await checkLocalDaemonUpdate();
      updateInfo.set(info);
      if (!info.ok) {
        notifyError(info.error || "Failed to check for updates", { testID: "local-daemon-error" });
      } else if (!info.updateAvailable && info.latestVersion) {
        notifyInfo(t("settings.general.daemon.up_to_date", { version: info.latestVersion }), {
          testID: "local-daemon-notice",
        });
      }
    } catch (err) {
      notifyError(err instanceof Error ? err.message : String(err), { testID: "local-daemon-error" });
    } finally {
      checking.set(false);
    }
  };

  const handleInstallOrUpdate = async () => {
    if (installing() || checking()) return;
    installing.set(true);
    try {
      let info = updateInfo();
      if (!info?.ok || !info.downloadUrl) {
        info = await checkLocalDaemonUpdate();
        updateInfo.set(info);
        if (!info.ok || !info.downloadUrl) {
          notifyError(info.error || "No downloadable pig-daemon release was found", {
            testID: "local-daemon-error",
          });
          return;
        }
      }
      installPhase.set("downloading");
      receivedBytes.set(0);
      totalBytes.set(info.assetSize && info.assetSize > 0 ? info.assetSize : null);
      stopProgressPolling();
      progressTimer = setInterval(() => {
        void getLocalDaemonInstallProgress()
          .then((snap) => {
            if (!installing()) return;
            if (
              snap.phase === "downloading" ||
              snap.phase === "verifying" ||
              snap.phase === "extracting" ||
              snap.phase === "installing"
            ) {
              installPhase.set(snap.phase);
            }
            if (snap.receivedBytes > 0) {
              receivedBytes.set(snap.receivedBytes);
            }
            if (snap.totalBytes && snap.totalBytes > 0) {
              totalBytes.set(snap.totalBytes);
            }
          })
          .catch(() => {});
      }, 150);

      const result = await installOrUpdateLocalDaemon({
        downloadUrl: info.downloadUrl,
        sha256: info.sha256,
        version: info.latestVersion ?? info.tagName,
      });
      if (!result.ok) {
        notifyError(result.error || "Failed to install pig-daemon", { testID: "local-daemon-error" });
        return;
      }
      const nextStatus = await getLocalDaemonStatus();
      status.set(nextStatus);
      props.onStatusChange?.(nextStatus);
      updateInfo.set({
        ...info,
        installed: true,
        currentVersion: result.version ?? info.latestVersion ?? null,
        updateAvailable: false,
      });
      const versionLabel = result.version ? `v${result.version}` : "";
      if (props.desktopConn && props.desktopConn.mode() === "local") {
        const reconnected = await props.desktopConn.startLocalDaemon();
        if (reconnected) {
          notifySuccess(
            t("settings.general.daemon.installed_restarted", {
              version: versionLabel || (nextStatus.version ? `v${nextStatus.version}` : ""),
            }),
            { testID: "local-daemon-notice" },
          );
          return;
        }
      }
      notifySuccess(
        t("settings.general.daemon.installed_success", {
          version: versionLabel || (nextStatus.version ? `v${nextStatus.version}` : ""),
          dir: result.installDir || nextStatus.installDir,
        }),
        { testID: "local-daemon-notice" },
      );
    } catch (err) {
      notifyError(err instanceof Error ? err.message : String(err), { testID: "local-daemon-error" });
    } finally {
      stopProgressPolling();
      installing.set(false);
      receivedBytes.set(0);
      totalBytes.set(null);
    }
  };

  const busy = () => loading() || checking() || installing();
  const isInstalled = () => status()?.installed ?? false;
  const isRunning = () =>
    Boolean(status()?.managedRunning || (props.desktopConn && props.desktopConn.mode() === "local"));
  const sourceKey = () => sourceLabelKey(status()?.source);
  const availableVersion = () => {
    const info = updateInfo();
    return info?.ok && info.updateAvailable ? (info.latestVersion ?? info.tagName ?? null) : null;
  };
  const availableSize = () => formatBytes(updateInfo()?.assetSize);
  const progressRatio = () => {
    const phase = installPhase();
    if (phase === "verifying" || phase === "extracting" || phase === "installing") return 1;
    const total = totalBytes();
    if (!total || total <= 0) return 0;
    return Math.max(0, Math.min(1, receivedBytes() / total));
  };
  const installPhaseLabel = () => {
    switch (installPhase()) {
      case "verifying":
        return t("settings.general.daemon.phase_verifying");
      case "extracting":
        return t("settings.general.daemon.phase_extracting");
      case "installing":
        return t("settings.general.daemon.phase_installing");
      default:
        return t("settings.general.daemon.phase_downloading");
    }
  };

  return (
    <View testID="local-daemon-card" class={props.compact ? "gap-2.5 rounded-lg border border-border/70 bg-background/60 p-3" : "gap-3 p-4"}>
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="flex-row flex-wrap items-center gap-2">
          <If when={status() === null}>
            <Text class="text-xs text-muted-foreground">{t("settings.general.daemon.status_loading")}</Text>
          </If>
          <If when={status() !== null}>
            <View
              testID="local-daemon-status-badge"
              class={
                isInstalled()
                  ? "flex-row items-center gap-1.5 rounded-full border border-primary/30 bg-primary/10 px-2.5 py-0.5"
                  : "flex-row items-center gap-1.5 rounded-full border border-destructive/30 bg-destructive/10 px-2.5 py-0.5"
              }
            >
              <Text class={isInstalled() ? "text-xs font-medium text-primary" : "text-xs font-medium text-destructive"}>
                {isInstalled()
                  ? t("settings.general.daemon.status_installed")
                  : t("settings.general.daemon.status_missing")}
              </Text>
            </View>
            <If when={isRunning()}>
              <View class="rounded-full border border-border bg-muted px-2 py-0.5">
                <Text class="text-xs text-foreground">{t("settings.general.daemon.status_running")}</Text>
              </View>
            </If>
            <If when={isInstalled()}>
              <Text class="font-mono text-xs text-muted-foreground">
                {status()?.version ? `v${status()!.version}` : t("settings.general.daemon.version_unknown")}
              </Text>
            </If>
            <If when={Boolean(sourceKey())}>
              <Text class="text-xs text-muted-foreground">{`· ${t(sourceKey()!)}`}</Text>
            </If>
          </If>
        </View>

        <View class="flex-row flex-wrap items-center gap-1.5">
          <If when={isInstalled()}>
            <Button
              testID="local-daemon-check-update"
              disabled={busy()}
              class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void handleCheckUpdate()}
            >
              <Text class="text-xs text-foreground">
                {checking() ? t("settings.general.daemon.checking") : t("settings.general.daemon.check_update")}
              </Text>
            </Button>
          </If>
          <If when={!isInstalled() && status() !== null}>
            <Button
              testID="local-daemon-refresh"
              disabled={busy()}
              class="rounded-(--radius) border border-border bg-background px-2.5 py-1 hover:bg-accent disabled:opacity-40"
              onPress={() => void refreshStatus()}
            >
              <Text class="text-xs text-foreground">{t("settings.general.daemon.refresh")}</Text>
            </Button>
          </If>
          <If when={!isInstalled() && status() !== null}>
            <Button
              testID="local-daemon-install"
              disabled={busy()}
              class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
              onPress={() => void handleInstallOrUpdate()}
            >
              <Icon name="download" size={12} color={token("primary-foreground")} />
              <Text class="text-xs font-medium text-primary-foreground">
                {installing()
                  ? t("settings.general.daemon.downloading")
                  : t("settings.general.daemon.download_install")}
              </Text>
            </Button>
          </If>
          <If when={isInstalled() && Boolean(availableVersion())}>
            <Button
              testID="local-daemon-update"
              disabled={busy()}
              class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1 hover:opacity-90 disabled:opacity-40"
              onPress={() => void handleInstallOrUpdate()}
            >
              <Icon name="download" size={12} color={token("primary-foreground")} />
              <Text class="text-xs font-medium text-primary-foreground">
                {installing()
                  ? t("settings.general.daemon.updating")
                  : t("settings.general.daemon.update_to", { version: availableVersion()! })}
              </Text>
            </Button>
          </If>
        </View>
      </View>

      <If when={status() !== null && !isInstalled()}>
        <View class="gap-1">
          <Text class="text-xs leading-5 text-muted-foreground">{t("settings.general.daemon.missing_hint")}</Text>
          <Text style={{ userSelect: "text" }} class="font-mono text-[11px] text-muted-foreground/85">
            {t("settings.general.daemon.install_dir_hint", { dir: status()!.installDir })}
          </Text>
        </View>
      </If>

      <If when={!props.compact && Boolean(status()?.path)}>
        <View class="gap-0.5 rounded-lg border border-border/60 bg-muted/30 px-3 py-2">
          <Text class="text-[11px] text-muted-foreground">{t("settings.general.daemon.path_label")}</Text>
          <Text style={{ userSelect: "text" }} class="font-mono text-xs text-foreground">
            {status()!.path!}
          </Text>
        </View>
      </If>

      <If when={Boolean(availableVersion())}>
        <View class="flex-row flex-wrap items-center justify-between gap-2 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2">
          <Text class="text-xs text-foreground">
            {availableSize()
              ? t("settings.general.daemon.update_available", {
                  version: availableVersion()!,
                  size: availableSize(),
                })
              : t("settings.general.daemon.update_available_nosize", {
                  version: availableVersion()!,
                })}
          </Text>
          <If when={Boolean(updateInfo()?.releaseUrl)}>
            <Button
              class="rounded px-2 py-0.5 hover:bg-accent"
              onPress={() => void openUrl(updateInfo()!.releaseUrl!).catch(() => {})}
            >
              <Text class="text-xs text-primary">{t("settings.general.daemon.view_release")}</Text>
            </Button>
          </If>
        </View>
      </If>

      <If when={installing()}>
        <View class="gap-1.5">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">{installPhaseLabel()}</Text>
            <If when={installPhase() === "downloading" && (receivedBytes() > 0 || Boolean(totalBytes()))}>
              <Text class="font-mono text-xs text-muted-foreground">
                {totalBytes()
                  ? `${formatBytes(receivedBytes()) || "0 KB"} / ${formatBytes(totalBytes()!)} (${Math.round(progressRatio() * 100)}%)`
                  : formatBytes(receivedBytes())}
              </Text>
            </If>
          </View>
          <Progress
            value={Math.round(progressRatio() * 100)}
            indeterminate={installPhase() === "downloading" && !totalBytes()}
            class="w-full"
            trackClass="h-1.5 w-full overflow-hidden rounded-full bg-muted"
            indicatorClass={
              installPhase() === "downloading" && !totalBytes()
                ? "h-full w-1/3 rounded-full bg-primary"
                : "h-full rounded-full bg-primary"
            }
          />
        </View>
      </If>
    </View>
  );
}
