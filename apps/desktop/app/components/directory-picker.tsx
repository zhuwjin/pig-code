import { effect, linkedSignal, List, Scroll, signal, Text, token, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import type { DirectoryEntry, DirectoryListing, RemoteDeviceRecord } from "../daemon-client";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t } from "../i18n";
import { errorMessage } from "../protocol";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";

function deviceKindTag(kind: RemoteDeviceRecord["kind"]): string {
  switch (kind) {
    case "ssh": return "SSH";
    case "wsl": return "WSL";
    case "docker": return "Docker";
  }
}

export function DirectoryPicker(props: UiContext & {
  initialPath?: string | null;
  initialRemoteDeviceId?: string | null;
  onSelect: (path: string, remoteDeviceId?: string | null) => void;
  onClose: () => void;
}) {
  const listing = signal<DirectoryListing | null>(null);
  const targetRemoteDeviceId = linkedSignal<string | null>(() => props.initialRemoteDeviceId ?? null);
  const pathInput = signal(props.initialPath || (props.initialRemoteDeviceId ? "" : props.store.activeWorkspacePath()));
  const loading = signal(false);
  const error = signal("");
  let loadSeq = 0;

  const navigate = (target?: string | null, remoteId: string | null = targetRemoteDeviceId()) => {
    const seq = ++loadSeq;
    loading.set(true);
    error.set("");
    void props.store.listDirectory(target, remoteId).then((result) => {
      if (seq !== loadSeq) return;
      listing.set(result);
      pathInput.set(result.path);
      loading.set(false);
    }, (cause) => {
      if (seq !== loadSeq) return;
      loading.set(false);
      error.set(errorMessage(cause));
    });
  };

  effect(() => {
    const initialRemote = props.initialRemoteDeviceId ?? null;
    const initialPath = props.initialPath;
    queueMicrotask(() => {
      void props.store.refreshRemoteDevices();
      navigate(initialPath || (initialRemote ? null : (props.store.activeWorkspacePath() || null)), initialRemote);
    });
  });

  const switchTarget = (nextRemoteId: string | null) => {
    if (targetRemoteDeviceId() === nextRemoteId && listing()) return;
    targetRemoteDeviceId.set(nextRemoteId);
    listing.set(null);
    const localDefault = props.store.activeWorkspacePath();
    pathInput.set(nextRemoteId ? "" : localDefault);
    navigate(nextRemoteId ? null : (localDefault || null), nextRemoteId);
  };

  const currentPath = () => listing()?.path ?? pathInput().trim();
  const entries = (): DirectoryEntry[] => listing()?.entries ?? [];
  const roots = (): string[] => listing()?.roots ?? [];
  const parent = () => listing()?.parent ?? null;
  const remoteDevices = () => props.store.remoteDevices();

  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-popover/80"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => { if (!open) props.onClose(); }}
      testID="directory-picker-dialog"
      class="mx-auto mt-[100px] w-[580px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
        <View class="flex-row items-center gap-2">
          <Icon name={targetRemoteDeviceId() ? "server" : "folder-open"} size={16} color={token("muted-foreground")} />
          <Text class="text-sm font-medium text-foreground">{t("directory_picker.title")}</Text>
        </View>
        <Button
          testID="directory-picker-close"
          accessibilityLabel={t("common.close")}
          class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
          onPress={props.onClose}
        >
          <Icon name="x" size={14} color={token("muted-foreground")} />
        </Button>
      </View>

      <If when={remoteDevices().length > 0}>
        <View testID="directory-picker-env-bar" class="flex-row items-center gap-2 border-b border-border bg-muted/20 px-4 py-2">
          <Text class="shrink-0 text-[11px] text-muted-foreground">{t("directory_picker.target_env")}</Text>
          <Scroll horizontal class="min-w-0 flex-1" contentClass="flex-row items-center gap-1.5">
            <Button
              testID="directory-picker-env-local"
              selected={targetRemoteDeviceId() === null}
              class={`shrink-0 flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${targetRemoteDeviceId() === null ? "border-primary bg-primary/10" : "border-border bg-background hover:bg-accent"}`}
              onPress={() => switchTarget(null)}
            >
              <Icon name="folder-closed" size={12} color={targetRemoteDeviceId() === null ? token("primary") : token("muted-foreground")} />
              <Text class={`text-xs ${targetRemoteDeviceId() === null ? "text-primary" : "text-foreground"}`}>
                {t("directory_picker.local")}
              </Text>
            </Button>
            <Each of={remoteDevices()} key={(device) => device.id}>
              {(device) => {
                const active = () => targetRemoteDeviceId() === device().id;
                const connected = () => device().status === "connected";
                return (
                  <Button
                    testID={`directory-picker-env-${device().id}`}
                    selected={active()}
                    class={`shrink-0 flex-row items-center gap-1.5 rounded-full border px-2.5 py-1 ${active() ? "border-primary bg-primary/10" : "border-border bg-background hover:bg-accent"}`}
                    onPress={() => switchTarget(device().id)}
                  >
                    <View
                      class="h-1.5 w-1.5 rounded-full"
                      style={{ backgroundColor: connected() ? token("success") : token("muted-foreground") }}
                    />
                    <Text class={`text-xs ${active() ? "text-primary" : "text-foreground"}`}>
                      {device().name}
                    </Text>
                    <Text class="text-[10px] text-muted-foreground">{deviceKindTag(device().kind)}</Text>
                  </Button>
                );
              }}
            </Each>
          </Scroll>
        </View>
      </If>

      <View class="gap-2 border-b border-border px-4 py-2.5">
        <View class="flex-row items-center gap-2">
          <Button
            testID="directory-picker-up"
            disabled={!parent() || loading()}
            accessibilityLabel={t("directory_picker.up")}
            class="h-8 w-8 items-center justify-center rounded-(--radius) border border-border hover:bg-accent disabled:opacity-40"
            onPress={() => { if (parent()) navigate(parent()); }}
          >
            <Icon name="arrow-up" size={14} color={token("foreground")} />
          </Button>
          <Input
            testID="directory-picker-input"
            autoCorrect={false}
            value={pathInput()}
            onChange={({ value }) => pathInput.set(value)}
            onSubmit={() => {
              const target = pathInput().trim();
              if (target) navigate(target);
            }}
            placeholder={t("directory_picker.path_placeholder")}
            class="h-8 min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2.5 font-mono text-xs text-foreground placeholder:text-muted-foreground"
          />
          <Button
            testID="directory-picker-go"
            disabled={loading() || !pathInput().trim()}
            class="h-8 shrink-0 items-center justify-center rounded-(--radius) border border-border px-3 hover:bg-accent disabled:opacity-40"
            onPress={() => {
              const target = pathInput().trim();
              if (target) navigate(target);
            }}
          >
            <Text class="text-xs text-foreground">{t("directory_picker.go")}</Text>
          </Button>
        </View>
        <If when={roots().length > 1}>
          <View class="flex-row flex-wrap gap-1.5">
            <Each of={roots()} key={(root) => root}>
              {(root) => (
                <Button
                  class="rounded-md border border-border px-2 py-0.5 hover:bg-accent"
                  onPress={() => navigate(root())}
                >
                  <Text class="font-mono text-[11px] text-muted-foreground">{root()}</Text>
                </Button>
              )}
            </Each>
          </View>
        </If>
      </View>

      <If when={error()}>
        <Text class="border-b border-destructive/20 bg-destructive/10 px-4 py-2 text-xs text-destructive">
          {error()}
        </Text>
      </If>

      <List
        testID="directory-picker-list"
        each={entries()}
        keyExtractor={(entry) => entry.path}
        estimatedItemSize={34}
        style={{ height: 280 }}
        contentClass="p-1.5"
        empty={
          <Text class="px-3 py-8 text-center text-xs text-muted-foreground">
            {loading() ? t("directory_picker.loading") : t("directory_picker.empty")}
          </Text>
        }
      >
        {(entry) => (
          <Button
            class="h-[34px] w-full flex-row items-center gap-2 rounded-(--radius) px-2.5 hover:bg-accent"
            onPress={() => navigate(entry().path)}
          >
            <Icon name="folder-closed" size={14} color={token("muted-foreground")} />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
              {entry().name}
            </Text>
          </Button>
        )}
      </List>

      <View class="flex-row items-center justify-between gap-2 border-t border-border px-4 py-3">
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[11px] text-muted-foreground">
          {currentPath()}
        </Text>
        <View class="flex-row items-center gap-2">
          <Button
            testID="directory-picker-cancel"
            class="rounded-(--radius) px-3 py-1.5 hover:bg-accent"
            onPress={props.onClose}
          >
            <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
          </Button>
          <Button
            testID="directory-picker-confirm"
            disabled={!currentPath()}
            class="rounded-(--radius) bg-primary px-3 py-1.5 disabled:opacity-40"
            onPress={() => {
              const target = currentPath();
              if (target) props.onSelect(target, targetRemoteDeviceId());
            }}
          >
            <Text class="text-xs text-primary-foreground">{t("directory_picker.select")}</Text>
          </Button>
        </View>
      </View>
    </Dialog>
  );
}
