import { openUrl } from "nsh";
import { TextView } from "nsh/base";
import { t } from "../../../../packages/client-core";

export function MarkdownView(props: {
  markdown: string;
  streaming?: boolean;
  onImagePress?: (src: string, alt?: string) => void;
}) {
  return (
    <TextView
      markdown={props.markdown}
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
