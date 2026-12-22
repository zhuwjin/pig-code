import type { ThemeStore } from "../theme";

export interface DiffReviewNote {
  id: string;
  path: string;
  staged?: boolean;
  side: "old" | "new" | "file";
  startLine?: number;
  endLine?: number;
  snippet?: string;
  body: string;
}

export interface DiffDraftTarget {
  path: string;
  staged?: boolean;
  side: "old" | "new" | "file";
  startLine?: number;
  endLine?: number;
  snippet?: string;
}

export interface DiffTextSides {
  old_content?: string | null;
  new_content?: string | null;
}

const MAX_SNIPPET_LINES = 12;

export function codeFenceLang(path: string): string {
  const dot = path.lastIndexOf(".");
  if (dot < 0 || dot === path.length - 1) return "";
  const ext = path.slice(dot + 1).toLowerCase();
  if (/^[a-z0-9_+-]{1,12}$/.test(ext)) return ext;
  return "";
}

export function formatLineLocation(
  note: Pick<DiffReviewNote, "path" | "side" | "startLine" | "endLine">,
): string {
  if (note.side === "file" || note.startLine === undefined) {
    return note.path;
  }
  const start = note.startLine + 1;
  const end = (note.endLine ?? note.startLine) + 1;
  const lines = start === end ? `L${start}` : `L${start}-L${end}`;
  return `${note.path}:${lines}`;
}

export function extractSnippet(
  sides: DiffTextSides | null,
  side: "old" | "new",
  startLine: number,
  endLine: number,
): string {
  if (!sides) return "";
  const source = side === "old" ? sides.old_content : sides.new_content;
  if (!source) return "";
  const lines = source.split(/\r?\n/);
  const from = Math.max(0, Math.min(startLine, lines.length - 1));
  const clampedEnd = Math.max(from, Math.min(endLine, lines.length - 1));
  const cappedEnd = Math.min(clampedEnd, from + MAX_SNIPPET_LINES - 1);
  const excerpt = lines.slice(from, cappedEnd + 1);
  if (cappedEnd < clampedEnd) {
    excerpt.push("…");
  }
  return excerpt.join("\n").trimEnd();
}

export function formatReviewFeedbackMarkdown(notes: DiffReviewNote[]): string {
  const sections: string[] = ["### Code Review Feedback"];
  notes.forEach((note, index) => {
    const loc = formatLineLocation(note);
    const sideHint =
      note.side === "old" ? " (removed/old)" : note.side === "file" ? " (file)" : "";
    const parts: string[] = [`${index + 1}. **\`${loc}\`**${sideHint}`];
    if (note.snippet && note.snippet.trim().length > 0) {
      const lang = codeFenceLang(note.path);
      parts.push(`\`\`\`${lang}\n${note.snippet}\n\`\`\``);
    }
    parts.push(note.body.trim());
    sections.push(parts.join("\n"));
  });
  return sections.join("\n\n");
}

export function diffViewClasses(themeStore: ThemeStore) {
  return {
    gutter: themeStore.classes("diff.gutter", "bg-tool-surface"),
    lineAdded: themeStore.classes("diff.line-added", "bg-diff-added"),
    lineDeleted: themeStore.classes("diff.line-deleted", "bg-diff-deleted"),
    wordAdded: themeStore.classes("diff.word-added", "bg-diff-added-word"),
    wordDeleted: themeStore.classes("diff.word-deleted", "bg-diff-deleted-word"),
    indicatorAdded: "bg-success",
    indicatorDeleted: "bg-destructive",
    separator: "bg-muted text-muted-foreground",
    fileHeader: "bg-secondary text-secondary-foreground",
  };
}

export function diffStatusBadgeClass(status: string): string {
  switch (status) {
    case "A":
    case "?":
      return "border-success/35 bg-success/10 text-success";
    case "D":
      return "border-destructive/35 bg-destructive/10 text-destructive";
    case "R":
      return "border-warning/35 bg-warning/10 text-warning";
    default:
      return "border-primary/35 bg-primary/10 text-primary";
  }
}
