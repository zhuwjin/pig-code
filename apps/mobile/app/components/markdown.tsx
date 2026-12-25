import { colorScheme, computed, openUrl, reduceMotion } from "nsh";
import { TextView } from "nsh/base";
import {
  applyTrailingFadeToDocument,
  createSmoothStreamingCursor,
  t,
} from "../../../../packages/client-core";

export function MarkdownView(props: {
  markdown: string;
  streaming?: boolean;
  onImagePress?: (src: string, alt?: string) => void;
}) {
  const stream = createSmoothStreamingCursor(
    () => props.markdown,
    () => Boolean(props.streaming),
  );
  const fadingDoc = computed(() => {
    const fade = stream.fadeChars();
    if (fade <= 0 || !props.streaming || reduceMotion()) return null;
    const source = stream.text();
    if (!source) return null;
    try {
      const parsed = TextView.parse(source, { streaming: true });
      const fg = colorScheme() === "dark" ? "#d4d4d4" : "#262626";
      return applyTrailingFadeToDocument(parsed, fade, fg);
    } catch {
      return null;
    }
  });
  return (
    <TextView
      markdown={fadingDoc() ? undefined : stream.text()}
      document={fadingDoc()}
      options={{ streaming: Boolean(props.streaming) }}
      selectable
      onLinkPress={({ url }) => {
        if (url) openUrl(url.trim());
      }}
      onImagePress={props.onImagePress
        ? ({ image }) => {
          if (image.src) props.onImagePress?.(image.src, image.alt ?? undefined);
        }
        : undefined}
      classes={{
        root: "text-sm leading-6 text-foreground",
        codeBlock: "rounded-xl border border-border bg-tool-surface",
        codeBlockHeader: "text-muted-foreground",
        code: "rounded bg-muted px-1 py-0.5 font-mono text-xs text-foreground",
        link: "text-info",
        table: "border-border",
        tableHead: "bg-muted",
        rule: "border-border",
        alertNote: "border-info/40 bg-info/10 text-info",
        alertTip: "border-success/40 bg-success/10 text-success",
        alertImportant: "border-primary/40 bg-primary/10 text-foreground",
        alertWarning: "border-warning/40 bg-warning/10 text-warning",
        alertCaution: "border-destructive/40 bg-destructive/10 text-destructive",
      }}
      codeBlockActions={[{ id: "copy", label: t("common.copy") }]}
    />
  );
}
