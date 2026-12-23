import { effect, keymap, linkedSignal, List, signal, Text, token, View, type InputRef, type ListRef } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";
import { Kbd } from "./kbd";

function splitFilePath(path: string): { name: string; dir: string } {
  const normalized = path.replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  if (idx < 0) return { name: normalized, dir: "" };
  return {
    name: normalized.slice(idx + 1),
    dir: normalized.slice(0, idx),
  };
}

export function QuickOpenPopup(props: UiContext & {
  onClose: () => void;
  onOpenPreview: (path: string) => void;
}) {
  const query = signal("");
  let input: InputRef | null = null;
  let list: ListRef | null = null;

  const files = () => props.store.fileSearchResults().results;
  const selected = linkedSignal(() => {
    query();
    files();
    return 0;
  });

  effect(() => {
    const q = query().trim();
    const timer = setTimeout(() => {
      props.store.searchFiles(q);
    }, q ? 90 : 0);
    return () => clearTimeout(timer);
  });

  const openSelected = (path: string) => {
    props.onClose();
    props.onOpenPreview(path);
  };

  const attachSelected = (path: string) => {
    props.store.addDraftFile(path);
    props.onClose();
  };

  effect(() => {
    const idx = selected();
    if (files().length === 0) return;
    const frame = requestAnimationFrame(() =>
      list?.scrollToIndex({ index: idx, viewPosition: 0.5, animated: false }),
    );
    return () => cancelAnimationFrame(frame);
  });

  effect(() => keymap.bind({
    up: () => selected.update((i) => (files().length === 0 ? 0 : (i - 1 + files().length) % files().length)),
    down: () => selected.update((i) => (files().length === 0 ? 0 : (i + 1) % files().length)),
    "shift+enter": () => {
      const target = files()[selected()];
      if (target) attachSelected(target);
    },
    escape: props.onClose,
  }, { when: "always", overFocused: true }));

  const listHeight = () => Math.min(360, files().length === 0 ? 64 : files().length * 38 + 8);

  return (
    <Dialog
      open
      animation="fade"
      backdropClass="bg-popover/80"
      backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      testID="quick-open-dialog"
      class="mx-auto mt-[120px] w-[600px] max-w-[90%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
      style={FLOATING_GLASS_STYLE}
    >
      <View class="h-12 flex-row items-center gap-2 border-b border-border px-4">
        <Icon name="file-code" size={16} color={token("muted-foreground")} />
        <Input
          ref={(el) => { input = el; }}
          testID="quick-open-input"
          autoFocus
          value={query()}
          onChange={({ value }) => query.set(value)}
          onSubmit={() => {
            const target = files()[selected()];
            if (target) openSelected(target);
            else props.onClose();
          }}
          placeholder={t("quick_open.placeholder")}
          returnKeyType="go"
          submitBehavior="submit"
          class="min-w-0 flex-1 px-0 py-0 text-sm text-foreground selection:bg-foreground placeholder:text-muted-foreground"
        />
        <If when={query().length > 0}>
          <Button
            testID="quick-open-clear"
            accessibilityLabel={t("search.clear_label")}
            class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-accent"
            onPress={() => {
              query.set("");
              input?.focus();
            }}
          >
            <Icon name="x" size={14} color={token("muted-foreground")} />
          </Button>
        </If>
      </View>
      <List
        ref={(el) => { list = el; }}
        testID="quick-open-results"
        each={files()}
        keyExtractor={(path) => path}
        estimatedItemSize={38}
        style={{ height: listHeight() }}
        contentClass="py-1"
        empty={
          <Text class="px-3 py-6 text-center text-sm text-muted-foreground">
            {t("quick_open.empty")}
          </Text>
        }
      >
        {(item, index) => {
          const parts = () => splitFilePath(item());
          const isSelected = () => selected() === index();
          return (
            <View
              class={`mx-1 flex-row items-center gap-2 rounded-lg px-2.5 py-1.5 ${isSelected() ? "bg-accent" : "hover:bg-accent/50"}`}
            >
              <Button
                testID={`quick-open-row-${index()}`}
                class="min-w-0 flex-1 flex-row items-center gap-2"
                onPress={() => openSelected(item())}
              >
                <Icon name="file-text" size={14} color={token("muted-foreground")} />
                <Text style={{ numberOfLines: 1 }} class="shrink-0 font-mono text-xs font-medium text-foreground">
                  {parts().name}
                </Text>
                <If when={Boolean(parts().dir)}>
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-[11px] text-muted-foreground">
                    {parts().dir}
                  </Text>
                </If>
              </Button>
              <Button
                testID={`quick-open-attach-${index()}`}
                accessibilityLabel={t("quick_open.attach")}
                class="shrink-0 rounded border border-border/70 bg-card px-2 py-0.5 hover:bg-background"
                onPress={() => attachSelected(item())}
              >
                <Text class="text-[11px] text-muted-foreground">{t("quick_open.attach")}</Text>
              </Button>
            </View>
          );
        }}
      </List>
      <View class="h-10 flex-row items-center gap-4 border-t border-border px-4">
        <View class="flex-row items-center gap-1.5">
          <Kbd>Enter</Kbd>
          <Text class="text-xs text-muted-foreground">{t("quick_open.hint_open")}</Text>
        </View>
        <View class="flex-row items-center gap-1.5">
          <Kbd>Shift</Kbd>
          <Kbd>Enter</Kbd>
          <Text class="text-xs text-muted-foreground">{t("quick_open.hint_attach")}</Text>
        </View>
        <View class="flex-row items-center gap-1.5">
          <Kbd>Esc</Kbd>
          <Text class="text-xs text-muted-foreground">{t("search.hints.close")}</Text>
        </View>
      </View>
    </Dialog>
  );
}
