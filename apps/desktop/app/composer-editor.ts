import {
  baseKeymap,
  command,
  createRichEditor,
  defineExtension,
  Document,
  history,
  insertContentAt,
  insertMention,
  keymap,
  Paragraph,
  RichEditorPlugin,
  RichEditorSession,
  RichNodeJSON,
  RichRange,
  richExtension,
  suggestion,
} from "nsh/base";
import { composerChipExtensions } from "./composer-chips";
import { t } from "./i18n";

export type ComposerMentionKind = "file" | "image" | "command" | "skill" | "bot" | "session";

function spaceNode(): RichNodeJSON {
  return { type: "space", attrs: { id: "", label: "" } };
}

export type ComposerPopupKey = "ArrowUp" | "ArrowDown" | "Tab" | "Escape";

export interface ComposerEditorHandle {
  editor: RichEditorSession;
  setPopupOpen: (open: boolean) => void;
}

export function createComposerEditor(
  onSubmit: (opposite: boolean) => void,
  onSearch: () => void,
  onPopupKey?: (key: ComposerPopupKey) => void,
): ComposerEditorHandle {
  const submit = new RichEditorPlugin("composer-submit").captureKeys(
    ["Enter", "Mod-Enter", "Ctrl-Enter", "Cmd-Enter"],
    (key) => onSubmit(key !== "Enter"),
  );
  const search = new RichEditorPlugin("composer-search").captureKeys(
    ["Mod-f", "Ctrl-f", "Cmd-f"],
    onSearch,
  );
  const popupNav = new RichEditorPlugin("composer-popup-nav").captureKeys(
    ["ArrowUp", "ArrowDown", "Tab", "Escape"],
    (key) => onPopupKey?.(key as ComposerPopupKey),
  );
  submit.capturing = true;
  search.capturing = true;
  popupNav.capturing = false;
  const keys = defineExtension({
    name: "composerKeys",
    priority: 1000,
    addProseMirrorPlugins: () => [popupNav, submit, search],
  });
  const editor = createRichEditor({
    extensions: [Document, Paragraph, richExtension("text"), ...composerChipExtensions, keys],
    plugins: [
      keymap({ "Shift-Enter": command("splitBlock") }),
      suggestion({ key: "mention", char: "@" }),
      suggestion({ key: "slash", char: "/", startOfLine: true }),
      baseKeymap(),
      history(),
    ],
  });
  return {
    editor,
    setPopupOpen: (open: boolean) => {
      popupNav.capturing = open;
    },
  };
}

function composerInlineSize(node: RichNodeJSON): number {
  if (node.type === "text") return node.text?.length ?? 0;
  if (!node.content) return 1;
  return 2 + node.content.reduce((size, child) => size + composerInlineSize(child), 0);
}

export function measureComposerEditorHeight(editor: RichEditorSession): number | null {
  let position = 0;
  let height = 8;
  for (const block of editor.doc.content ?? []) {
    const rect = editor.pageNodeRect(position) as { height: number } | null;
    if (!rect) return null;
    height += rect.height;
    position += 2 + (block.content ?? []).reduce((size, node) => size + composerInlineSize(node), 0);
  }
  return height;
}

export function measureComposerEditorLineHeight(editor: RichEditorSession): number | null {
  const selection = editor.selection;
  const rect = editor.pageCoordsAtPos(selection.head ?? selection.anchor ?? 0) as { height: number } | null;
  return rect?.height ?? null;
}

export function insertComposerMention(
  editor: RichEditorSession,
  kind: ComposerMentionKind,
  id: string,
  label: string,
  range?: RichRange,
): void {
  const content: RichNodeJSON[] = [
    { type: kind, attrs: { id, label } },
    spaceNode(),
  ];
  if (range) editor.run(insertMention(range, id, label, kind));
  else editor.insertContent(content);
}

export interface ComposerDocumentValue {
  text: string;
  files: string[];
  skills: string[];
  sessions: string[];
  bots: string[];
  current: boolean;
}

export function readComposerDocument(
  doc: RichNodeJSON,
  images: readonly { id: string }[],
): ComposerDocumentValue {
  const files: string[] = [];
  const skills: string[] = [];
  const sessions: string[] = [];
  const bots: string[] = [];
  let current = true;
  const readInline = (node: RichNodeJSON): string => {
    if (node.type === "space") return " ";
    if (node.type === "text") return node.text ?? "";
    const id = typeof node.attrs?.id === "string" ? node.attrs.id : "";
    if (node.type === "file") {
      if (!id) current = false;
      else {
        files.push(id);
        return `@${id}`;
      }
      return "";
    }
    if (node.type === "image") {
      const index = images.findIndex((image) => image.id === id);
      if (index < 0) {
        current = false;
        return "";
      }
      const label = t("messages.image_label", { index: index + 1 });
      if (node.attrs?.label !== label) current = false;
      return `Image ${index + 1}`;
    }
    if (node.type === "command") {
      if (!id) current = false;
      return id;
    }
    if (node.type === "skill") {
      const skillName = id.replace(/^\//, "").trim();
      if (!skillName) current = false;
      else {
        if (!skills.includes(skillName)) skills.push(skillName);
        return `/${skillName}`;
      }
      return "";
    }
    if (node.type === "bot") {
      if (!id) current = false;
      else {
        bots.push(id);
        return `@${id}`;
      }
      return "";
    }
    if (node.type === "session") {
      if (!id) current = false;
      else {
        if (!sessions.includes(id)) sessions.push(id);
        const label = typeof node.attrs?.label === "string" && node.attrs.label.trim()
          ? node.attrs.label.trim()
          : id;
        return `@${label}`;
      }
      return "";
    }
    return (node.content ?? []).map(readInline).join("");
  };
  const text = (doc.content ?? []).map((block) => (block.content ?? []).map(readInline).join("")).join("\n");
  return { text, files, skills, sessions, bots, current };
}

interface ComposerToken {
  text: string;
  node: RichNodeJSON;
}

function inlineComposerNodes(text: string, tokens: ComposerToken[]): RichNodeJSON[] {
  const nodes: RichNodeJSON[] = [];
  let offset = 0;
  while (offset < text.length) {
    let found: { index: number; token: ComposerToken } | null = null;
    for (const token of tokens) {
      const index = text.indexOf(token.text, offset);
      if (index < 0) continue;
      if (!found || index < found.index || (index === found.index && token.text.length > found.token.text.length)) {
        found = { index, token };
      }
    }
    if (!found) {
      nodes.push({ type: "text", text: text.slice(offset) });
      break;
    }
    if (found.index > offset) nodes.push({ type: "text", text: text.slice(offset, found.index) });
    nodes.push({
      ...found.token.node,
      attrs: found.token.node.attrs ? { ...found.token.node.attrs } : undefined,
    });
    offset = found.index + found.token.text.length;
  }
  return nodes;
}

export function buildComposerDocument(
  text: string,
  files: readonly string[],
  images: readonly { id: string }[],
  bots: readonly { id: string; label: string }[] = [],
  skills: readonly string[] = [],
  sessions: readonly { id: string; label: string }[] = [],
): RichNodeJSON {
  const tokens: ComposerToken[] = [
    ...bots.map((bot) => ({
      text: `@${bot.id}`,
      node: {
        type: "bot",
        attrs: { id: bot.id, label: bot.label },
      },
    })),
    ...sessions.map((session) => ({
      text: `@${session.label || session.id}`,
      node: {
        type: "session",
        attrs: { id: session.id, label: session.label || session.id },
      },
    })),
    ...skills.map((skill) => ({
      text: `/${skill}`,
      node: {
        type: "skill",
        attrs: { id: `/${skill}`, label: skill },
      },
    })),
    ...files.map((path) => ({
      text: `@${path}`,
      node: {
        type: "file",
        attrs: { id: path, label: path.split(/[\\/]/).pop() ?? path },
      },
    })),
    ...images.map((image, index) => ({
      text: `Image ${index + 1}`,
      node: {
        type: "image",
        attrs: { id: image.id, label: t("messages.image_label", { index: index + 1 }) },
      },
    })),
    ...["/btw", "/clear", "/compact", "/plan"].map((id) => ({
      text: id,
      node: { type: "command", attrs: { id, label: t(`commands.${id.slice(1)}_label` as "commands.btw_label" | "commands.clear_label" | "commands.compact_label" | "commands.plan_label") } },
    })),
  ];
  return {
    type: "doc",
    content: text.split("\n").map((line) => {
      const content = inlineComposerNodes(line, tokens);
      return { type: "paragraph", ...(content.length > 0 ? { content } : {}) };
    }),
  };
}
