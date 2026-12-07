import {
  Clipboard,
  Image,
  Scroll,
  signal,
  Text,
  token,
  Video,
  View,
} from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { t } from "../i18n";
import type { TeamTaskAttachment } from "../protocol";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";
import { ImageViewer } from "./image-viewer";
import {
  filePathToUrl,
  formatAttachmentSize,
  handleTaskFileDrop,
  handleTaskPasteEvent,
  MAX_TASK_ATTACHMENT_BYTES,
  pasteImageTaskAttachment,
  pickAndUploadTaskAttachments,
  TaskAttachmentGallery,
} from "./team-task-dialog";

export type MarkdownEditorMode = "write" | "preview" | "split";

const ATTACHMENT_URI_PREFIX = "pig-att://";

export function attachmentMarkdownRef(att: TeamTaskAttachment): string {
  const safeAlt = att.name.replace(/[\[\]]/g, "");
  return `![${safeAlt}](${ATTACHMENT_URI_PREFIX}${att.attachment_id})`;
}

function taskMarkdownClasses(themeStore: UiContext["themeStore"]) {
  return {
    root: themeStore.classes("chat.markdown", "text-sm leading-6 text-foreground"),
    codeBlock: themeStore.classes("markdown.code-block", "border-border bg-tool-surface"),
    codeBlockHeader: "text-muted-foreground",
    code: themeStore.classes("markdown.inline-code", "rounded bg-muted text-foreground"),
    link: "text-info",
    table: "border-border",
    tableHead: "bg-muted",
    rule: "border-border",
    alertNote: "border-info/40 bg-info/10 text-info",
    alertTip: "border-success/40 bg-success/10 text-success",
    alertImportant: "border-primary/40 bg-primary/15 text-foreground",
    alertWarning: "border-warning/40 bg-warning/10 text-warning",
    alertCaution: "border-destructive/40 bg-destructive/10 text-destructive",
  };
}

export function TaskMarkdownBody(props: UiContext & {
  markdown: () => string;
  attachments: () => TeamTaskAttachment[];
  emptyText?: string;
  testIDPrefix?: string;
}) {
  const { store, themeStore } = props;
  const viewerState = signal<{ images: Array<{ src: string; label: string }>; index: number } | null>(null);

  const openSingleImage = (src: string, label: string) => {
    if (!src) return;
    viewerState.set({ images: [{ src, label }], index: 0 });
  };

  const unreferencedAttachments = (): TeamTaskAttachment[] => {
    const md = props.markdown();
    return props.attachments().filter(
      (att) => !md.includes(`${ATTACHMENT_URI_PREFIX}${att.attachment_id}`),
    );
  };

  const renderInlineMedia = (src: string, alt?: string) => {
    if (src.startsWith(ATTACHMENT_URI_PREFIX)) {
      const attId = src.slice(ATTACHMENT_URI_PREFIX.length);
      const att = () => props.attachments().find((item) => item.attachment_id === attId) ?? null;

      return (
        <View testID={`${props.testIDPrefix ?? "md-att"}-${attId}`} class="my-1.5">
          <If when={att() !== null && att()!.kind === "image"}>
            {() => {
              const current = att()!;
              const dataUrl = () => store.taskAttachmentDataUrl(current.path, current.mime);
              return (
                <Button
                  class="overflow-hidden rounded-lg border border-border bg-muted/30"
                  style={{ maxWidth: 420 }}
                  onPress={() => openSingleImage(dataUrl(), current.name)}
                >
                  <If
                    when={Boolean(dataUrl())}
                    else={
                      <View class="flex-row items-center gap-2 px-3 py-2">
                        <Icon name="image" size={14} color={token("muted-foreground")} />
                        <Text class="text-xs text-muted-foreground">{current.name}</Text>
                      </View>
                    }
                  >
                    <Image
                      src={dataUrl()}
                      style={{ width: 320, height: 192, objectFit: "contain" }}
                    />
                  </If>
                </Button>
              );
            }}
          </If>

          <If when={att() !== null && att()!.kind === "video"}>
            {() => {
              const current = att()!;
              return (
                <View class="max-w-md overflow-hidden rounded-lg border border-border bg-card">
                  <View class="flex-row items-center gap-1.5 border-b border-border/70 px-2.5 py-1.5">
                    <Icon name="film" size={12} color={token("primary")} />
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                      {current.name}
                    </Text>
                    <Text class="shrink-0 text-[10px] text-muted-foreground">
                      {formatAttachmentSize(current.size_bytes)}
                    </Text>
                  </View>
                  <Video
                    src={filePathToUrl(current.path)}
                    controls
                    paused
                    style={{ width: "100%", height: 204 }}
                  />
                </View>
              );
            }}
          </If>

          <If when={att() !== null && att()!.kind === "file"}>
            {() => {
              const current = att()!;
              const copyKey = `md-file-copy-${current.attachment_id}`;
              const copied = () => store.copiedItems()[copyKey] ?? false;
              return (
                <View class="flex-row items-center gap-2 self-start rounded-lg border border-border bg-background/80 px-2.5 py-1.5">
                  <Icon name="file-text" size={13} color={token("primary")} />
                  <View class="min-w-0">
                    <Text style={{ numberOfLines: 1 }} class="max-w-56 text-xs font-medium text-foreground">
                      {current.name}
                    </Text>
                    <Text class="text-[10px] text-muted-foreground">
                      {formatAttachmentSize(current.size_bytes)}
                    </Text>
                  </View>
                  <Button
                    accessibilityLabel={t("sidebar.copy_path")}
                    class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
                    onPress={() => {
                      void Clipboard.writeText(current.path).then(() => store.markCopied(copyKey));
                    }}
                  >
                    <Icon
                      name={copied() ? "check" : "copy"}
                      size={11}
                      color={token(copied() ? "success" : "muted-foreground")}
                    />
                  </Button>
                </View>
              );
            }}
          </If>

          <If when={att() === null}>
            <View class="flex-row items-center gap-1.5 self-start rounded border border-border/70 bg-muted/40 px-2 py-1">
              <Icon name="paperclip" size={11} color={token("muted-foreground")} />
              <Text class="text-xs text-muted-foreground">{alt || attId}</Text>
            </View>
          </If>
        </View>
      );
    }

    return (
      <Button
        class="my-1.5 overflow-hidden rounded-lg border border-border bg-muted/30"
        style={{ maxWidth: 420 }}
        onPress={() => openSingleImage(src, alt || src)}
      >
        <Image
          src={src}
          style={{ width: 320, height: 192, objectFit: "contain" }}
        />
      </Button>
    );
  };

  return (
    <View class="gap-2">
      <If
        when={props.markdown().trim().length > 0}
        else={
          <If when={Boolean(props.emptyText)}>
            <Text class="text-xs text-muted-foreground">{props.emptyText}</Text>
          </If>
        }
      >
        <TextView
          markdown={props.markdown()}
          selectable
          classes={taskMarkdownClasses(themeStore)}
          codeBlockActions={[{ id: "copy", label: t("common.copy") }]}
          renderImage={(img) => renderInlineMedia(img.src, img.alt)}
          onImagePress={({ image }) => openSingleImage(image.src, image.alt || image.src)}
        />
      </If>

      <TaskAttachmentGallery
        {...props}
        attachments={unreferencedAttachments}
        testIDPrefix={props.testIDPrefix}
      />

      <If when={viewerState()}>
        {(viewer) => (
          <ImageViewer
            images={viewer().images}
            index={viewer().index}
            onIndexChange={(index) =>
              viewerState.update((cur) => (cur ? { ...cur, index } : null))
            }
            onClose={() => viewerState.set(null)}
          />
        )}
      </If>
    </View>
  );
}

export function TaskMarkdownEditor(props: UiContext & {
  testID: string;
  value: () => string;
  onChange: (next: string) => void;
  attachments: () => TeamTaskAttachment[];
  onAttachmentsChange: (updater: (prev: TeamTaskAttachment[]) => TeamTaskAttachment[]) => void;
  onError?: (msg: string) => void;
  placeholder: string;
  minHeight?: number;
  autoFocus?: boolean;
  defaultMode?: MarkdownEditorMode;
  extraFooterLeft?: unknown;
}) {
  const { store } = props;
  const mode = signal<MarkdownEditorMode>(props.defaultMode ?? "write");
  const selection = signal<{ start: number; end: number } | null>(null);

  const insertAtCursor = (snippet: string, wrapSuffix = "") => {
    const current = props.value();
    const sel = selection();
    const start = sel ? Math.min(sel.start, current.length) : current.length;
    const end = sel ? Math.min(sel.end, current.length) : current.length;
    const selectedText = current.slice(start, end);
    const inserted = wrapSuffix
      ? `${snippet}${selectedText || ""}${wrapSuffix}`
      : `${snippet}${selectedText}`;
    const next = `${current.slice(0, start)}${inserted}${current.slice(end)}`;
    props.onChange(next);
    const caret = start + inserted.length;
    selection.set({ start: caret, end: caret });
  };

  const appendUploadedAttachments = (added: TeamTaskAttachment[]) => {
    if (added.length === 0) return;
    props.onAttachmentsChange((prev) => [...prev, ...added]);
    const refs = added.map((att) => attachmentMarkdownRef(att)).join("\n");
    const current = props.value();
    const sel = selection();
    const start = sel ? Math.min(sel.start, current.length) : current.length;
    const end = sel ? Math.min(sel.end, current.length) : current.length;
    const prefix = start > 0 && current[start - 1] !== "\n" ? "\n" : "";
    const suffix = end < current.length && current[end] !== "\n" ? "\n" : "\n";
    const block = `${prefix}${refs}${suffix}`;
    const next = `${current.slice(0, start)}${block}${current.slice(end)}`;
    props.onChange(next);
    const caret = start + block.length;
    selection.set({ start: caret, end: caret });
  };

  const editorHeight = () => props.minHeight ?? 120;

  return (
    <View
      testID={`${props.testID}-editor`}
      class="overflow-hidden rounded-xl border border-border bg-background"
      onFileDrop={(e) => {
        void handleTaskFileDrop(store, e, appendUploadedAttachments, props.onError);
      }}
    >
      {/* GitHub-style Write / Preview / Split + Markdown Formatting Toolbar */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border/70 bg-muted/25 px-2 py-1.5">
        <View class="flex-row items-center gap-1">
          <Button
            testID={`${props.testID}-tab-write`}
            selected={mode() === "write"}
            class={`rounded-(--radius) px-2.5 py-1 ${
              mode() === "write"
                ? "bg-background font-medium text-foreground shadow-xs"
                : "hover:bg-muted/70"
            }`}
            onPress={() => mode.set("write")}
          >
            <Text class={`text-xs ${mode() === "write" ? "font-medium text-foreground" : "text-muted-foreground"}`}>
              {t("team.task.editor.write")}
            </Text>
          </Button>
          <Button
            testID={`${props.testID}-tab-preview`}
            selected={mode() === "preview"}
            class={`rounded-(--radius) px-2.5 py-1 ${
              mode() === "preview"
                ? "bg-background font-medium text-foreground shadow-xs"
                : "hover:bg-muted/70"
            }`}
            onPress={() => mode.set("preview")}
          >
            <Text class={`text-xs ${mode() === "preview" ? "font-medium text-foreground" : "text-muted-foreground"}`}>
              {t("team.task.editor.preview")}
            </Text>
          </Button>
          <Button
            testID={`${props.testID}-tab-split`}
            selected={mode() === "split"}
            class={`rounded-(--radius) px-2.5 py-1 ${
              mode() === "split"
                ? "bg-background font-medium text-foreground shadow-xs"
                : "hover:bg-muted/70"
            }`}
            onPress={() => mode.set("split")}
          >
            <Text class={`text-xs ${mode() === "split" ? "font-medium text-foreground" : "text-muted-foreground"}`}>
              {t("team.task.editor.split")}
            </Text>
          </Button>
        </View>

        <If when={mode() !== "preview"}>
          <View class="flex-row items-center gap-0.5">
            <Button
              accessibilityLabel={t("team.task.editor.heading")}
              class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
              onPress={() => insertAtCursor("### ")}
            >
              <Text class="font-mono text-[11px] font-semibold text-muted-foreground">H</Text>
            </Button>
            <Button
              accessibilityLabel={t("team.task.editor.bold")}
              class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
              onPress={() => insertAtCursor("**", "**")}
            >
              <Text class="font-mono text-[11px] font-bold text-muted-foreground">B</Text>
            </Button>
            <Button
              accessibilityLabel={t("team.task.editor.code")}
              class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
              onPress={() => insertAtCursor("`", "`")}
            >
              <Icon name="code" size={12} color={token("muted-foreground")} />
            </Button>
            <Button
              accessibilityLabel={t("team.task.editor.list")}
              class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
              onPress={() => insertAtCursor("- ")}
            >
              <Icon name="list" size={12} color={token("muted-foreground")} />
            </Button>
            <Button
              accessibilityLabel={t("team.task.editor.checklist")}
              class="h-6 w-6 items-center justify-center rounded hover:bg-muted"
              onPress={() => insertAtCursor("- [ ] ")}
            >
              <Icon name="list-todo" size={12} color={token("muted-foreground")} />
            </Button>
          </View>
        </If>
      </View>

      {/* Body: Write | Preview | Split (live side-by-side preview) */}
      <View class="flex-row">
        <If when={mode() === "write" || mode() === "split"}>
          <View class={mode() === "split" ? "min-w-0 flex-1 border-r border-border/70" : "min-w-0 flex-1"}>
            <Input
              testID={props.testID}
              multiline
              autoFocus={props.autoFocus}
              pasteMaxSize={MAX_TASK_ATTACHMENT_BYTES}
              value={props.value()}
              placeholder={props.placeholder}
              onChange={({ value }) => props.onChange(value)}
              onSelectionChange={(sel) => selection.set(sel)}
              onPaste={(e) => {
                void handleTaskPasteEvent(store, e, appendUploadedAttachments, props.onError);
              }}
              style={{ minHeight: editorHeight() }}
              class="w-full bg-transparent px-3 py-2 text-xs leading-5 text-foreground"
            />
          </View>
        </If>

        <If when={mode() === "preview" || mode() === "split"}>
          <Scroll
            testID={`${props.testID}-preview`}
            style={{ minHeight: editorHeight(), maxHeight: 320 }}
            class="min-w-0 flex-1 bg-muted/10"
            contentClass="px-3 py-2.5"
          >
            <TaskMarkdownBody
              {...props}
              markdown={props.value}
              attachments={props.attachments}
              emptyText={t("team.task.editor.preview_empty")}
              testIDPrefix={`${props.testID}-preview-att`}
            />
          </Scroll>
        </If>
      </View>

      {/* Footer Strip: Paste, drop, or click to add files */}
      <View class="flex-row flex-wrap items-center justify-between gap-2 border-t border-border/60 bg-muted/15 px-2.5 py-1.5">
        <View class="flex-row flex-wrap items-center gap-1.5">
          <Button
            testID={`${props.testID}-attach-file`}
            class="flex-row items-center gap-1 rounded-(--radius) px-1.5 py-0.5 hover:bg-muted"
            onPress={() => {
              void pickAndUploadTaskAttachments(store, appendUploadedAttachments, props.onError);
            }}
          >
            <Icon name="paperclip" size={11} color={token("muted-foreground")} />
            <Text class="text-[11px] text-muted-foreground">{t("team.task.editor.attach_hint")}</Text>
          </Button>
          <Button
            testID={`${props.testID}-paste-image`}
            class="flex-row items-center gap-1 rounded-(--radius) border border-border/70 bg-background px-1.5 py-0.5 hover:bg-muted"
            onPress={() => {
              void pasteImageTaskAttachment(
                store,
                (added) => appendUploadedAttachments([added]),
                props.onError,
              );
            }}
          >
            <Icon name="image" size={11} color={token("muted-foreground")} />
            <Text class="text-[11px] text-foreground">{t("team.task.attachment.paste_image")}</Text>
          </Button>
          {props.extraFooterLeft as any}
        </View>
        <If when={props.attachments().length > 0}>
          <Text class="text-[10px] text-muted-foreground">
            {t("team.task.editor.attachments_count", { count: props.attachments().length })}
          </Text>
        </If>
      </View>
    </View>
  );
}
