import { effect, Scroll, Text, View, signal, token } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import type {
  DockerContainerEntry,
  ProvisionMode,
  RemoteDeviceKind,
  RemoteDeviceRecord,
  RemoteDeviceStatus,
  SshAuthMethod,
  SshConfigHostEntry,
} from "../../daemon-client";
import { t, type MessageKey } from "../../i18n";
import type { UiContext } from "../../ui-context";
import { Icon, type IconName } from "../icon";

const DEFAULT_RELEASE_TAG = "exec-server-v0.1.0";

function kindIcon(kind: RemoteDeviceKind): IconName {
  if (kind === "wsl") return "terminal";
  if (kind === "docker") return "box";
  return "server";
}

function kindLabel(kind: RemoteDeviceKind): string {
  if (kind === "wsl") return "WSL";
  if (kind === "docker") return "Docker";
  return "SSH";
}

function deviceEndpoint(device: RemoteDeviceRecord): string {
  if (device.kind === "ssh") {
    const user = device.username || "user";
    const host = device.host || "host";
    const port = device.port ?? 22;
    return `${user}@${host}:${port}`;
  }
  if (device.kind === "wsl") {
    return device.username
      ? `wsl://${device.username}@${device.distro || "default"}`
      : `wsl://${device.distro || "default"}`;
  }
  return device.username
    ? `docker://${device.username}@${device.container || "container"}`
    : `docker://${device.container || "container"}`;
}

function statusLabelKey(status: RemoteDeviceStatus): MessageKey {
  switch (status) {
    case "connected":
      return "settings.remote_devices.status.connected";
    case "connecting":
      return "settings.remote_devices.status.connecting";
    case "downloading":
      return "settings.remote_devices.status.downloading";
    case "uploading":
      return "settings.remote_devices.status.uploading";
    case "verifying":
      return "settings.remote_devices.status.verifying";
    case "error":
      return "settings.remote_devices.status.error";
    default:
      return "settings.remote_devices.status.idle";
  }
}

function statusDotColor(status: RemoteDeviceStatus): string {
  if (status === "connected") return token("success");
  if (status === "error") return token("destructive");
  if (status === "idle") return token("muted-foreground");
  return token("warning");
}

function isProvisioning(status: RemoteDeviceStatus): boolean {
  return (
    status === "connecting" ||
    status === "downloading" ||
    status === "uploading" ||
    status === "verifying"
  );
}

export function RemoteDevicesSettings(props: UiContext) {
  const { store } = props;
  const dialogOpen = signal(false);
  const editingDevice = signal<RemoteDeviceRecord | null>(null);

  // Dialog form state
  const kind = signal<RemoteDeviceKind>("ssh");
  const host = signal("");
  const port = signal("22");
  const username = signal("");
  const authMethod = signal<SshAuthMethod>("password");
  const password = signal("");
  const showPassword = signal(false);
  const identityFile = signal("");
  const distro = signal("");
  const container = signal("");
  const displayName = signal("");
  const advancedOpen = signal(true);
  const provisionMode = signal<ProvisionMode>("local_upload");
  const releaseTag = signal(DEFAULT_RELEASE_TAG);
  const pickerOpen = signal(false);
  const formError = signal("");

  effect(() => {
    if (props.desktopConn && store.connectionState() !== "connected") return;
    queueMicrotask(() => {
      void store.refreshRemoteDevices();
      void store.discoverRemoteDevices();
    });
  });

  const openCreate = () => {
    editingDevice.set(null);
    kind.set("ssh");
    host.set("");
    port.set("22");
    username.set("");
    authMethod.set("password");
    password.set("");
    showPassword.set(false);
    identityFile.set("");
    distro.set("");
    container.set("");
    displayName.set("");
    advancedOpen.set(true);
    provisionMode.set("local_upload");
    releaseTag.set(DEFAULT_RELEASE_TAG);
    pickerOpen.set(false);
    formError.set("");
    dialogOpen.set(true);
    void store.discoverRemoteDevices();
  };

  const openEdit = (device: RemoteDeviceRecord) => {
    editingDevice.set(device);
    kind.set(device.kind);
    host.set(device.host ?? "");
    port.set(String(device.port ?? 22));
    username.set(device.username ?? "");
    authMethod.set(device.auth_method);
    password.set("");
    showPassword.set(false);
    identityFile.set(device.identity_file ?? "");
    distro.set(device.distro ?? "");
    container.set(device.container ?? "");
    displayName.set(device.name);
    advancedOpen.set(true);
    provisionMode.set(device.provision_mode);
    releaseTag.set(device.release_tag || DEFAULT_RELEASE_TAG);
    pickerOpen.set(false);
    formError.set("");
    dialogOpen.set(true);
    void store.discoverRemoteDevices();
  };

  const closeDialog = () => {
    dialogOpen.set(false);
    pickerOpen.set(false);
    formError.set("");
  };

  const applySshHost = (entry: SshConfigHostEntry) => {
    host.set(entry.hostname || entry.alias);
    port.set(String(entry.port ?? 22));
    if (entry.user) username.set(entry.user);
    if (entry.identity_file) {
      authMethod.set("private_key");
      identityFile.set(entry.identity_file);
    }
    if (!displayName().trim()) {
      displayName.set(entry.alias);
    }
    pickerOpen.set(false);
    formError.set("");
  };

  const applyWslDistro = (name: string) => {
    distro.set(name);
    pickerOpen.set(false);
    formError.set("");
  };

  const applyDockerContainer = (entry: DockerContainerEntry) => {
    container.set(entry.name);
    pickerOpen.set(false);
    formError.set("");
  };

  const liveSubtitle = (): string => {
    if (kind() === "ssh") {
      const u = username().trim() || "user";
      const h = host().trim() || "host";
      const p = port().trim() || "22";
      return `${u}@${h}:${p}`;
    }
    if (kind() === "wsl") {
      return `wsl://${distro().trim() || "distro"}`;
    }
    return `docker://${container().trim() || "container"}`;
  };

  const canSubmit = (): boolean => {
    if (store.remoteDevicesBusy()) return false;
    if (kind() === "ssh") {
      if (!host().trim() || !username().trim()) return false;
      const parsedPort = Number.parseInt(port().trim() || "22", 10);
      if (!Number.isFinite(parsedPort) || parsedPort < 1 || parsedPort > 65535) return false;
      if (authMethod() === "password" && !password() && !editingDevice()?.has_password) {
        return false;
      }
      return true;
    }
    if (kind() === "wsl") return distro().trim().length > 0;
    return container().trim().length > 0;
  };

  const submitForm = async () => {
    formError.set("");
    if (kind() === "ssh") {
      if (!host().trim()) {
        formError.set(t("settings.remote_devices.error.host_required"));
        return;
      }
      if (!username().trim()) {
        formError.set(t("settings.remote_devices.error.username_required"));
        return;
      }
      const parsedPort = Number.parseInt(port().trim() || "22", 10);
      if (!Number.isFinite(parsedPort) || parsedPort < 1 || parsedPort > 65535) {
        formError.set(t("settings.remote_devices.error.port_invalid"));
        return;
      }
      if (authMethod() === "password" && !password() && !editingDevice()?.has_password) {
        formError.set(t("settings.remote_devices.error.password_required"));
        return;
      }
    } else if (kind() === "wsl" && !distro().trim()) {
      formError.set(t("settings.remote_devices.error.distro_required"));
      return;
    } else if (kind() === "docker" && !container().trim()) {
      formError.set(t("settings.remote_devices.error.container_required"));
      return;
    }

    const parsedPort = Number.parseInt(port().trim() || "22", 10);
    const payload = {
      ...(editingDevice() ? { id: editingDevice()!.id } : {}),
      name: displayName().trim() || undefined,
      kind: kind(),
      host: kind() === "ssh" ? host().trim() : undefined,
      port: kind() === "ssh" ? (Number.isFinite(parsedPort) ? parsedPort : 22) : undefined,
      username: username().trim() || undefined,
      auth_method: authMethod(),
      password: kind() === "ssh" && authMethod() === "password" && password() ? password() : undefined,
      identity_file: kind() === "ssh" && authMethod() === "private_key" && identityFile().trim()
        ? identityFile().trim()
        : undefined,
      distro: kind() === "wsl" ? distro().trim() : undefined,
      container: kind() === "docker" ? container().trim() : undefined,
      provision_mode: provisionMode(),
      release_tag: releaseTag().trim() || DEFAULT_RELEASE_TAG,
      auto_connect: true,
    };

    const result = editingDevice()
      ? await store.updateRemoteDevice(payload)
      : await store.addRemoteDevice(payload);
    if (result) {
      closeDialog();
    } else {
      formError.set(store.remoteDevicesError() || t("settings.remote_devices.error.save_failed"));
    }
  };

  const discoveredSshHosts = () => store.remoteDiscovery().ssh_hosts;
  const discoveredWslDistros = () => store.remoteDiscovery().wsl_distros;
  const discoveredDockerContainers = () => store.remoteDiscovery().docker_containers;

  return (
    <View testID="remote-devices-settings" class="relative min-w-0 flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="w-full max-w-[960px] gap-6 p-6">
          <View class="flex-row items-start justify-between gap-4 border-b border-border pb-4">
            <View class="min-w-0 flex-1 gap-1.5">
              <Text class="text-xl font-semibold text-foreground">{t("settings.remote_devices.title")}</Text>
              <Text class="text-sm text-muted-foreground">{t("settings.remote_devices.description")}</Text>
            </View>
            <View class="flex-row items-center gap-2">
              <Button
                testID="remote-devices-refresh"
                class="flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent"
                onPress={() => {
                  void store.refreshRemoteDevices();
                  void store.discoverRemoteDevices();
                }}
              >
                <Icon name="refresh-cw" size={13} color={token("foreground")} />
                <Text class="text-xs text-foreground">{t("settings.remote_devices.refresh")}</Text>
              </Button>
              <Button
                testID="remote-devices-add"
                class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90"
                onPress={openCreate}
              >
                <Icon name="plus" size={14} color={token("primary-foreground")} />
                <Text class="text-xs font-medium text-primary-foreground">
                  {t("settings.remote_devices.new_connection")}
                </Text>
              </Button>
            </View>
          </View>

          <If when={store.remoteDevicesError().length > 0}>
            <View testID="remote-devices-error" class="flex-row items-start gap-2 rounded-xl border border-destructive/40 bg-destructive/10 px-4 py-3">
              <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-xs text-destructive">{store.remoteDevicesError()}</Text>
              <Button
                testID="remote-devices-error-dismiss"
                accessibilityLabel={t("common.close")}
                class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
                onPress={() => store.remoteDevicesError.set("")}
              >
                <Icon name="x" size={12} color={token("destructive")} />
              </Button>
            </View>
          </If>

          <If when={store.remoteDevices().length === 0}>
            <View testID="remote-devices-empty" class="items-center gap-3 rounded-xl border border-dashed border-border px-6 py-10">
              <View class="h-11 w-11 items-center justify-center rounded-xl bg-muted/60">
                <Icon name="server" size={20} color={token("muted-foreground")} />
              </View>
              <View class="items-center gap-1">
                <Text class="text-sm font-medium text-foreground">{t("settings.remote_devices.empty_title")}</Text>
                <Text class="text-center text-xs text-muted-foreground">{t("settings.remote_devices.empty_description")}</Text>
              </View>
              <Button
                testID="remote-devices-empty-add"
                class="mt-1 flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-4 py-2 hover:opacity-90"
                onPress={openCreate}
              >
                <Icon name="plus" size={14} color={token("primary-foreground")} />
                <Text class="text-xs font-medium text-primary-foreground">
                  {t("settings.remote_devices.new_connection")}
                </Text>
              </Button>
            </View>
          </If>

          <If when={store.remoteDevices().length > 0}>
            <View testID="remote-devices-list" class="gap-3">
              <Each of={store.remoteDevices()} key={(device) => device.id}>
                {(device) => {
                  const busy = () => isProvisioning(device().status);
                  return (
                    <View
                      testID={`remote-device-card-${device().id}`}
                      class="gap-3 rounded-xl border border-border bg-card/40 p-4"
                    >
                      <View class="flex-row items-start justify-between gap-3">
                        <View class="min-w-0 flex-1 flex-row items-start gap-3">
                          <View class="h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border bg-muted/50">
                            <Icon name={kindIcon(device().kind)} size={16} color={token("foreground")} />
                          </View>
                          <View class="min-w-0 flex-1 gap-1">
                            <View class="flex-row flex-wrap items-center gap-2">
                              <Text class="text-sm font-semibold text-foreground">{device().name}</Text>
                              <View class="rounded bg-muted px-1.5 py-0.5">
                                <Text class="font-mono text-[10px] text-muted-foreground">{kindLabel(device().kind)}</Text>
                              </View>
                              <View class="flex-row items-center gap-1.5">
                                <View
                                  class="h-2 w-2 rounded-full"
                                  style={{ backgroundColor: statusDotColor(device().status) }}
                                />
                                <Text
                                  testID={`remote-device-status-${device().id}`}
                                  class="text-xs text-muted-foreground"
                                >
                                  {t(statusLabelKey(device().status))}
                                </Text>
                              </View>
                            </View>
                            <Text class="font-mono text-xs text-muted-foreground">
                              {deviceEndpoint(device())}
                            </Text>
                            <View class="flex-row flex-wrap items-center gap-2 pt-0.5">
                              <Text class="text-[11px] text-muted-foreground">
                                {device().provision_mode === "local_upload"
                                  ? t("settings.remote_devices.provision.local_upload")
                                  : t("settings.remote_devices.provision.remote_download")}
                              </Text>
                              <Text class="text-[11px] text-muted-foreground">·</Text>
                              <Text class="font-mono text-[11px] text-muted-foreground">
                                {device().release_tag}
                              </Text>
                              <If when={Boolean(device().remote_os && device().remote_arch)}>
                                <Text class="text-[11px] text-muted-foreground">·</Text>
                                <Text class="font-mono text-[11px] text-foreground">
                                  {`${device().remote_os}/${device().remote_arch}`}
                                </Text>
                              </If>
                              <If when={Boolean(device().sandbox_backend)}>
                                <Text class="text-[11px] text-muted-foreground">·</Text>
                                <Text class="font-mono text-[11px] text-muted-foreground">
                                  {device().sandbox_backend!}
                                </Text>
                              </If>
                            </View>
                            <If when={Boolean(device().binary_path)}>
                              <Text class="font-mono text-[11px] text-muted-foreground">
                                {`${t("settings.remote_devices.binary_path")}: ${device().binary_path}`}
                              </Text>
                            </If>
                          </View>
                        </View>
                        <View class="flex-row items-center gap-1.5">
                          <Button
                            testID={`remote-device-connect-${device().id}`}
                            disabled={busy()}
                            class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-40"
                            onPress={() => void store.connectRemoteDevice(device().id)}
                          >
                            <Icon name={busy() ? "loader-circle" : "plug"} size={12} color={token("foreground")} />
                            <Text class="text-xs text-foreground">
                              {device().status === "connected"
                                ? t("settings.remote_devices.reconnect")
                                : t("settings.remote_devices.connect_and_upload")}
                            </Text>
                          </Button>
                          <Button
                            testID={`remote-device-edit-${device().id}`}
                            disabled={busy()}
                            class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-40"
                            onPress={() => openEdit(device())}
                          >
                            <Text class="text-xs text-foreground">{t("common.edit")}</Text>
                          </Button>
                          <Button
                            testID={`remote-device-delete-${device().id}`}
                            disabled={busy()}
                            class="rounded-(--radius) border border-destructive/40 px-2.5 py-1.5 hover:bg-destructive/10 disabled:opacity-40"
                            onPress={() => void store.deleteRemoteDevice(device().id)}
                          >
                            <Text class="text-xs text-destructive">{t("common.delete")}</Text>
                          </Button>
                        </View>
                      </View>

                      <If when={busy() && Boolean(device().status_detail)}>
                        <View class="flex-row items-center gap-2 rounded-lg bg-muted/50 px-3 py-2">
                          <Icon name="loader-circle" size={12} color={token("warning")} />
                          <Text class="text-xs text-muted-foreground">{device().status_detail!}</Text>
                        </View>
                      </If>

                      <If when={Boolean(device().last_error)}>
                        <View class="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2">
                          <Text class="text-xs text-destructive">{device().last_error!}</Text>
                        </View>
                      </If>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
        </View>
      </Scroll>

      <If when={dialogOpen()}>
        <Dialog
          open
          animation="fade"
          backdropClass="bg-black/50"
          onOpenChange={({ open }) => { if (!open) closeDialog(); }}
          testID="remote-connection-dialog"
          class="m-auto max-h-[680px] w-[560px] max-w-[92%] gap-4 rounded-xl border border-border bg-popover p-5 shadow-xl"
        >
          {/* Header */}
          <View class="flex-row items-start justify-between gap-3">
            <View class="gap-0.5">
              <Text class="text-base font-semibold text-foreground">
                {editingDevice()
                  ? t("settings.remote_devices.dialog.edit_title")
                  : t("settings.remote_devices.dialog.new_title")}
              </Text>
              <Text testID="remote-conn-preview" class="font-mono text-xs text-muted-foreground">
                {liveSubtitle()}
              </Text>
            </View>
            <Button
              testID="remote-conn-close"
              accessibilityLabel={t("common.close")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
              onPress={closeDialog}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>

          <Scroll class="-mr-5 max-h-[500px] pr-5">
            <View class="gap-4 pr-1">
              {/* Type selector + Host discovery dropdown */}
              <View class="flex-row items-center justify-between gap-2">
                <View class="flex-row items-center rounded-lg border border-border bg-muted/30 p-0.5">
                  {(["ssh", "wsl", "docker"] as RemoteDeviceKind[]).map((tab) => {
                    const active = () => kind() === tab;
                    return (
                      <Button
                        testID={`remote-conn-type-${tab}`}
                        selected={active()}
                        class={`flex-row items-center gap-1.5 rounded-md px-3 py-1.5 ${
                          active()
                            ? "border border-primary/60 bg-primary/15"
                            : "border border-transparent hover:bg-accent/60"
                        }`}
                        onPress={() => {
                          kind.set(tab);
                          pickerOpen.set(false);
                          formError.set("");
                        }}
                      >
                        <Icon
                          name={kindIcon(tab)}
                          size={13}
                          color={active() ? token("primary") : token("muted-foreground")}
                        />
                        <Text class={`text-xs font-medium ${active() ? "text-foreground" : "text-muted-foreground"}`}>
                          {kindLabel(tab)}
                        </Text>
                      </Button>
                    );
                  })}
                </View>

                <If when={kind() === "ssh"}>
                  <Button
                    testID="remote-conn-ssh-config-picker"
                    disabled={discoveredSshHosts().length === 0}
                    class="flex-row items-center gap-1.5 rounded-(--radius) px-2 py-1 hover:bg-accent disabled:opacity-60"
                    onPress={() => pickerOpen.update((v) => !v)}
                  >
                    <Icon name="file-code" size={13} color={token("muted-foreground")} />
                    <Text class="text-xs text-muted-foreground">
                      {discoveredSshHosts().length > 0
                        ? t("settings.remote_devices.dialog.ssh_config_found", { count: discoveredSshHosts().length })
                        : t("settings.remote_devices.dialog.ssh_config_empty")}
                    </Text>
                    <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                  </Button>
                </If>

                <If when={kind() === "wsl"}>
                  <Button
                    testID="remote-conn-wsl-picker"
                    disabled={discoveredWslDistros().length === 0}
                    class="flex-row items-center gap-1.5 rounded-(--radius) px-2 py-1 hover:bg-accent disabled:opacity-60"
                    onPress={() => pickerOpen.update((v) => !v)}
                  >
                    <Icon name="terminal" size={13} color={token("muted-foreground")} />
                    <Text class="text-xs text-muted-foreground">
                      {discoveredWslDistros().length > 0
                        ? t("settings.remote_devices.dialog.wsl_found", { count: discoveredWslDistros().length })
                        : t("settings.remote_devices.dialog.wsl_empty")}
                    </Text>
                    <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                  </Button>
                </If>

                <If when={kind() === "docker"}>
                  <Button
                    testID="remote-conn-docker-picker"
                    disabled={discoveredDockerContainers().length === 0}
                    class="flex-row items-center gap-1.5 rounded-(--radius) px-2 py-1 hover:bg-accent disabled:opacity-60"
                    onPress={() => pickerOpen.update((v) => !v)}
                  >
                    <Icon name="box" size={13} color={token("muted-foreground")} />
                    <Text class="text-xs text-muted-foreground">
                      {discoveredDockerContainers().length > 0
                        ? t("settings.remote_devices.dialog.docker_found", { count: discoveredDockerContainers().length })
                        : t("settings.remote_devices.dialog.docker_empty")}
                    </Text>
                    <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                  </Button>
                </If>
              </View>

              {/* Inline discovery dropdown list */}
              <If when={pickerOpen() && kind() === "ssh" && discoveredSshHosts().length > 0}>
                <View testID="remote-conn-ssh-config-list" class="gap-1 rounded-lg border border-border bg-background p-1.5">
                  <Each of={discoveredSshHosts()} key={(entry) => entry.alias}>
                    {(entry) => (
                      <Button
                        testID={`remote-conn-ssh-host-${entry().alias}`}
                        class="flex-row items-center justify-between rounded-md px-2.5 py-1.5 hover:bg-accent"
                        onPress={() => applySshHost(entry())}
                      >
                        <Text class="text-xs font-medium text-foreground">{entry().alias}</Text>
                        <Text class="font-mono text-[11px] text-muted-foreground">
                          {`${entry().user || "root"}@${entry().hostname || entry().alias}:${entry().port ?? 22}`}
                        </Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </If>

              <If when={pickerOpen() && kind() === "wsl" && discoveredWslDistros().length > 0}>
                <View testID="remote-conn-wsl-list" class="gap-1 rounded-lg border border-border bg-background p-1.5">
                  <Each of={discoveredWslDistros()} key={(name) => name}>
                    {(name) => (
                      <Button
                        testID={`remote-conn-wsl-item-${name()}`}
                        class="flex-row items-center justify-between rounded-md px-2.5 py-1.5 hover:bg-accent"
                        onPress={() => applyWslDistro(name())}
                      >
                        <Text class="text-xs font-medium text-foreground">{name()}</Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </If>

              <If when={pickerOpen() && kind() === "docker" && discoveredDockerContainers().length > 0}>
                <View testID="remote-conn-docker-list" class="gap-1 rounded-lg border border-border bg-background p-1.5">
                  <Each of={discoveredDockerContainers()} key={(entry) => entry.name}>
                    {(entry) => (
                      <Button
                        testID={`remote-conn-docker-item-${entry().name}`}
                        class="flex-row items-center justify-between rounded-md px-2.5 py-1.5 hover:bg-accent"
                        onPress={() => applyDockerContainer(entry())}
                      >
                        <Text class="text-xs font-medium text-foreground">{entry().name}</Text>
                        <Text class="font-mono text-[11px] text-muted-foreground">{entry().image}</Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </If>

              {/* SSH fields */}
              <If when={kind() === "ssh"}>
                <View class="flex-row gap-3">
                  <View class="min-w-0 flex-1 gap-1.5">
                    <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.host")}</Text>
                    <Input
                      testID="remote-conn-host"
                      value={host()}
                      placeholder={t("settings.remote_devices.field.host_placeholder")}
                      onChange={({ value }) => {
                        host.set(value);
                        if (formError()) formError.set("");
                      }}
                      class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                    />
                  </View>
                  <View class="w-28 gap-1.5">
                    <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.port")}</Text>
                    <Input
                      testID="remote-conn-port"
                      value={port()}
                      placeholder="22"
                      onChange={({ value }) => port.set(value)}
                      class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                    />
                  </View>
                </View>

                <View class="gap-1.5">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.username")}</Text>
                  <Input
                    testID="remote-conn-username"
                    value={username()}
                    placeholder={t("settings.remote_devices.field.username_placeholder")}
                    onChange={({ value }) => {
                      username.set(value);
                      if (formError()) formError.set("");
                    }}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>

                {/* Auth method */}
                <View class="gap-2">
                  <View class="flex-row items-center gap-3">
                    <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.auth_method")}</Text>
                    <View class="flex-row items-center rounded-lg border border-border bg-muted/30 p-0.5">
                      <Button
                        testID="remote-conn-auth-password"
                        selected={authMethod() === "password"}
                        class={`rounded-md px-3 py-1 ${authMethod() === "password" ? "bg-accent" : "hover:bg-accent/50"}`}
                        onPress={() => authMethod.set("password")}
                      >
                        <Text class={`text-xs ${authMethod() === "password" ? "text-foreground" : "text-muted-foreground"}`}>
                          {t("settings.remote_devices.auth.password")}
                        </Text>
                      </Button>
                      <Button
                        testID="remote-conn-auth-key"
                        selected={authMethod() === "private_key"}
                        class={`rounded-md px-3 py-1 ${authMethod() === "private_key" ? "bg-accent" : "hover:bg-accent/50"}`}
                        onPress={() => authMethod.set("private_key")}
                      >
                        <Text class={`text-xs ${authMethod() === "private_key" ? "text-foreground" : "text-muted-foreground"}`}>
                          {t("settings.remote_devices.auth.private_key")}
                        </Text>
                      </Button>
                    </View>
                  </View>

                  <If when={authMethod() === "password"}>
                    <View class="flex-row items-center rounded-(--radius) border border-border bg-background pr-1.5">
                      <Input
                        testID="remote-conn-password"
                        masked={!showPassword()}
                        value={password()}
                        placeholder={
                          editingDevice()?.has_password
                            ? t("settings.remote_devices.field.password_saved_placeholder")
                            : t("settings.remote_devices.field.password_placeholder")
                        }
                        onChange={({ value }) => {
                          password.set(value);
                          if (formError()) formError.set("");
                        }}
                        onSubmit={() => void submitForm()}
                        class="min-w-0 flex-1 bg-transparent px-3 py-2 font-mono text-sm text-foreground"
                      />
                      <Button
                        testID="remote-conn-password-toggle"
                        accessibilityLabel={t("settings.remote_devices.field.toggle_password")}
                        class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
                        onPress={() => showPassword.update((v) => !v)}
                      >
                        <Icon
                          name={showPassword() ? "eye-off" : "eye"}
                          size={14}
                          color={token("muted-foreground")}
                        />
                      </Button>
                    </View>
                  </If>

                  <If when={authMethod() === "private_key"}>
                    <Input
                      testID="remote-conn-identity-file"
                      value={identityFile()}
                      placeholder={t("settings.remote_devices.field.identity_file_placeholder")}
                      onChange={({ value }) => identityFile.set(value)}
                      class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                    />
                  </If>
                </View>
              </If>

              {/* WSL fields */}
              <If when={kind() === "wsl"}>
                <View class="gap-1.5">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.distro")}</Text>
                  <Input
                    testID="remote-conn-distro"
                    value={distro()}
                    placeholder={t("settings.remote_devices.field.distro_placeholder")}
                    onChange={({ value }) => {
                      distro.set(value);
                      if (formError()) formError.set("");
                    }}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
                <View class="gap-1.5">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.username_optional")}</Text>
                  <Input
                    testID="remote-conn-wsl-user"
                    value={username()}
                    placeholder={t("settings.remote_devices.field.username_optional_placeholder")}
                    onChange={({ value }) => username.set(value)}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </If>

              {/* Docker fields */}
              <If when={kind() === "docker"}>
                <View class="gap-1.5">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.container")}</Text>
                  <Input
                    testID="remote-conn-container"
                    value={container()}
                    placeholder={t("settings.remote_devices.field.container_placeholder")}
                    onChange={({ value }) => {
                      container.set(value);
                      if (formError()) formError.set("");
                    }}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
                <View class="gap-1.5">
                  <Text class="text-xs text-muted-foreground">{t("settings.remote_devices.field.username_optional")}</Text>
                  <Input
                    testID="remote-conn-docker-user"
                    value={username()}
                    placeholder={t("settings.remote_devices.field.username_optional_placeholder")}
                    onChange={({ value }) => username.set(value)}
                    class="rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-sm text-foreground"
                  />
                </View>
              </If>

              {/* Advanced Options */}
              <View class="gap-2.5 pt-1">
                <Button
                  testID="remote-conn-advanced-toggle"
                  class="self-start flex-row items-center gap-1 rounded-md bg-muted/50 px-2.5 py-1 hover:bg-muted"
                  onPress={() => advancedOpen.update((v) => !v)}
                >
                  <Icon
                    name={advancedOpen() ? "chevron-down" : "chevron-right"}
                    size={12}
                    color={token("muted-foreground")}
                  />
                  <Text class="text-xs font-medium text-foreground">
                    {t("settings.remote_devices.advanced.title")}
                  </Text>
                </Button>

                <If when={advancedOpen()}>
                  <View testID="remote-conn-advanced-body" class="gap-3">
                    <View class="gap-2">
                      <Text class="text-xs text-muted-foreground">
                        {t("settings.remote_devices.advanced.download_method")}
                      </Text>
                      <View class="self-start flex-row items-center rounded-lg border border-border bg-muted/30 p-0.5">
                        <Button
                          testID="remote-conn-provision-local"
                          selected={provisionMode() === "local_upload"}
                          class={`rounded-md px-3 py-1.5 ${
                            provisionMode() === "local_upload" ? "bg-accent" : "hover:bg-accent/50"
                          }`}
                          onPress={() => provisionMode.set("local_upload")}
                        >
                          <Text
                            class={`text-xs ${
                              provisionMode() === "local_upload"
                                ? "text-foreground"
                                : "text-muted-foreground"
                            }`}
                          >
                            {t("settings.remote_devices.provision.local_upload")}
                          </Text>
                        </Button>
                        <Button
                          testID="remote-conn-provision-remote"
                          selected={provisionMode() === "remote_download"}
                          class={`rounded-md px-3 py-1.5 ${
                            provisionMode() === "remote_download" ? "bg-accent" : "hover:bg-accent/50"
                          }`}
                          onPress={() => provisionMode.set("remote_download")}
                        >
                          <Text
                            class={`text-xs ${
                              provisionMode() === "remote_download"
                                ? "text-foreground"
                                : "text-muted-foreground"
                            }`}
                          >
                            {t("settings.remote_devices.provision.remote_download")}
                          </Text>
                        </Button>
                      </View>
                      <Text class="text-xs leading-5 text-muted-foreground">
                        {t("settings.remote_devices.advanced.download_hint")}
                      </Text>
                    </View>

                    <View class="flex-row gap-3">
                      <View class="min-w-0 flex-1 gap-1.5">
                        <Text class="text-xs text-muted-foreground">
                          {t("settings.remote_devices.advanced.display_name")}
                        </Text>
                        <Input
                          testID="remote-conn-display-name"
                          value={displayName()}
                          placeholder={t("settings.remote_devices.advanced.display_name_placeholder")}
                          onChange={({ value }) => displayName.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-3 py-1.5 text-xs text-foreground"
                        />
                      </View>
                      <View class="w-44 gap-1.5">
                        <Text class="text-xs text-muted-foreground">
                          {t("settings.remote_devices.advanced.release_tag")}
                        </Text>
                        <Input
                          testID="remote-conn-release-tag"
                          value={releaseTag()}
                          placeholder={DEFAULT_RELEASE_TAG}
                          onChange={({ value }) => releaseTag.set(value)}
                          class="rounded-(--radius) border border-border bg-background px-3 py-1.5 font-mono text-xs text-foreground"
                        />
                      </View>
                    </View>
                  </View>
                </If>
              </View>

              <If when={formError().length > 0}>
                <Text testID="remote-conn-error" class="text-xs text-destructive">{formError()}</Text>
              </If>
            </View>
          </Scroll>

          {/* Footer */}
          <View class="flex-row items-center justify-end gap-2 border-t border-border pt-3">
            <Button
              testID="remote-conn-cancel"
              class="rounded-(--radius) px-4 py-2 hover:bg-accent"
              onPress={closeDialog}
            >
              <Text class="text-sm text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="remote-conn-submit"
              disabled={!canSubmit()}
              class="rounded-(--radius) bg-foreground px-4 py-2 hover:opacity-90 disabled:opacity-40"
              onPress={() => void submitForm()}
            >
              <Text class="text-sm font-medium text-background">
                {editingDevice()
                  ? t("settings.remote_devices.dialog.save_and_connect")
                  : t("settings.remote_devices.dialog.add_and_connect")}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
