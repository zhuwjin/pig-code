import type { TreeItem } from "nsh/base";
import type { DirectoryEntry } from "../daemon-client";
import type { GitFileChange } from "../protocol";
import type { IconName } from "./icon";

export type GitBadgeKind = "modified" | "untracked" | "added" | "deleted" | "renamed";

export interface GitStatusMaps {
  /** Normalized relative file path (`src/main.rs`) -> git status kind. */
  files: Map<string, GitBadgeKind>;
  /** Normalized relative directory path (`src`) -> highest-priority descendant git status kind. */
  dirs: Map<string, GitBadgeKind>;
}

const MUTED_DIR_NAMES = new Set([
  ".git",
  ".hg",
  ".svn",
  "node_modules",
  "target",
  "dist",
  "build",
  ".next",
  ".nuxt",
  ".nsh",
  "__pycache__",
  ".venv",
  "venv",
  ".idea",
  ".vscode",
]);

const CODE_EXTENSIONS = new Set([
  "ts",
  "tsx",
  "js",
  "jsx",
  "mjs",
  "cjs",
  "rs",
  "py",
  "go",
  "java",
  "kt",
  "cs",
  "cpp",
  "cc",
  "cxx",
  "c",
  "h",
  "hpp",
  "swift",
  "rb",
  "php",
  "sh",
  "bash",
  "zsh",
  "ps1",
  "sql",
  "html",
  "htm",
  "css",
  "scss",
  "less",
  "vue",
  "svelte",
  "json",
  "jsonc",
  "toml",
  "yaml",
  "yml",
  "xml",
  "wgsl",
  "glsl",
  "dockerfile",
  "makefile",
]);

const IMAGE_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "ico",
  "svg",
  "avif",
  "heic",
]);

const BINARY_EXTENSIONS = new Set([
  "exe",
  "dll",
  "so",
  "dylib",
  "bin",
  "obj",
  "o",
  "a",
  "lib",
  "pdb",
  "wasm",
  "zip",
  "tar",
  "gz",
  "tgz",
  "7z",
  "rar",
  "pdf",
  "doc",
  "docx",
  "xls",
  "xlsx",
  "ppt",
  "pptx",
  "mp3",
  "wav",
  "flac",
  "mp4",
  "mov",
  "avi",
  "mkv",
  "ttf",
  "otf",
  "woff",
  "woff2",
  "db",
  "sqlite",
  "sqlite3",
  "nshpkg",
  "pigpkg",
  "apk",
  "ipa",
  "dmg",
  "deb",
  "appimage",
]);

export function normalizeSlashPath(path: string): string {
  return path.replace(/\\/g, "/").replace(/\/+$/, "");
}

/**
 * Converts an absolute entry path into a POSIX-style relative path under `workspaceRoot`.
 * Handles Windows drive letter case differences and mixed separators cleanly.
 */
export function toRelativeWorkspacePath(workspaceRoot: string, fullPath: string): string {
  const rootNorm = normalizeSlashPath(workspaceRoot.trim());
  const fullNorm = normalizeSlashPath(fullPath.trim());
  if (!rootNorm) return fullNorm;

  const isWinRoot = /^[A-Za-z]:/.test(rootNorm);
  const cmpRoot = isWinRoot ? rootNorm.toLowerCase() : rootNorm;
  const cmpFull = isWinRoot ? fullNorm.toLowerCase() : fullNorm;

  if (cmpFull === cmpRoot) return "";
  if (cmpFull.startsWith(`${cmpRoot}/`)) {
    return fullNorm.slice(rootNorm.length + 1);
  }
  return fullNorm;
}

/**
 * Joins a relative path (e.g. from `SearchFiles`) onto `workspaceRoot` using the root's separator.
 */
export function joinWorkspacePath(workspaceRoot: string, relativePath: string): string {
  const trimmedRel = relativePath.trim();
  if (!trimmedRel) return workspaceRoot;
  if (
    trimmedRel.startsWith("/") ||
    /^[A-Za-z]:[\\/]/.test(trimmedRel) ||
    trimmedRel.startsWith("\\\\")
  ) {
    return trimmedRel;
  }
  const trimmedRoot = workspaceRoot.trim();
  const isWin = /^[A-Za-z]:[\\/]/.test(trimmedRoot) || trimmedRoot.includes("\\");
  const sep = isWin ? "\\" : "/";
  const base = trimmedRoot.replace(/[\\/]+$/, "");
  const tail = trimmedRel.replace(/^[\\/]+/, "").replace(/[\\/]+/g, sep);
  return base ? `${base}${sep}${tail}` : tail;
}

function classifyGitStatus(raw: string): GitBadgeKind {
  const code = raw.trim().toUpperCase();
  if (code === "??" || code === "U" || code === "UNTRACKED") return "untracked";
  if (code.includes("A") || code === "ADDED") return "added";
  if (code.includes("D") || code === "DELETED") return "deleted";
  if (code.includes("R") || code === "RENAMED") return "renamed";
  return "modified";
}

function statusPriority(kind: GitBadgeKind): number {
  switch (kind) {
    case "modified":
      return 5;
    case "added":
      return 4;
    case "untracked":
      return 3;
    case "renamed":
      return 2;
    case "deleted":
      return 1;
  }
}

export function buildGitStatusMaps(changes: readonly GitFileChange[]): GitStatusMaps {
  const files = new Map<string, GitBadgeKind>();
  const dirs = new Map<string, GitBadgeKind>();

  for (const change of changes) {
    const rel = normalizeSlashPath(change.path.trim()).replace(/^\/+/, "");
    if (!rel) continue;
    const kind = classifyGitStatus(change.status);
    const prevFile = files.get(rel);
    if (!prevFile || statusPriority(kind) > statusPriority(prevFile)) {
      files.set(rel, kind);
    }

    const segments = rel.split("/");
    for (let i = 1; i < segments.length; i += 1) {
      const dirKey = segments.slice(0, i).join("/");
      const prevDir = dirs.get(dirKey);
      if (!prevDir || statusPriority(kind) > statusPriority(prevDir)) {
        dirs.set(dirKey, kind);
      }
    }
  }

  return { files, dirs };
}

export function gitBadgeLetter(kind: GitBadgeKind): string {
  switch (kind) {
    case "modified":
      return "M";
    case "untracked":
      return "U";
    case "added":
      return "A";
    case "deleted":
      return "D";
    case "renamed":
      return "R";
  }
}

export function isMutedDirectory(name: string): boolean {
  return MUTED_DIR_NAMES.has(name.toLowerCase());
}

export function fileIconName(name: string): IconName {
  const lower = name.toLowerCase();
  const dot = lower.lastIndexOf(".");
  const ext = dot > 0 ? lower.slice(dot + 1) : lower;
  if (IMAGE_EXTENSIONS.has(ext)) return "image";
  if (CODE_EXTENSIONS.has(ext)) return "file-code";
  if (ext === "md" || ext === "mdx" || ext === "txt" || ext === "log" || ext === "csv") {
    return "file-text";
  }
  return "file";
}

export function isBinaryPreviewContent(path: string, content: string): boolean {
  const lower = path.toLowerCase();
  const dot = lower.lastIndexOf(".");
  const ext = dot > 0 ? lower.slice(dot + 1) : "";
  if (BINARY_EXTENSIONS.has(ext) || (IMAGE_EXTENSIONS.has(ext) && ext !== "svg")) {
    return true;
  }
  const sample = content.slice(0, 4096);
  return sample.includes("\0");
}

/**
 * Recursively constructs `nsh/base` `TreeItem[]` from cached directory listings.
 * Unloaded directories are marked `expandable: true` for on-demand loading.
 */
export function buildWorkspaceTreeItems(
  rootPath: string,
  entriesByDir: Record<string, DirectoryEntry[]>,
  showHidden: boolean,
): TreeItem[] {
  const visited = new Set<string>();

  const build = (dirPath: string): TreeItem[] => {
    const entries = entriesByDir[dirPath];
    if (!entries) return [];
    if (visited.has(dirPath)) return [];
    visited.add(dirPath);

    const out: TreeItem[] = [];
    for (const entry of entries) {
      if (!showHidden && entry.name.startsWith(".")) continue;
      if (entry.is_dir) {
        const loadedChildren = entriesByDir[entry.path];
        out.push({
          id: entry.path,
          label: entry.name,
          expandable: true,
          ...(loadedChildren ? { children: build(entry.path) } : {}),
        });
      } else {
        out.push({
          id: entry.path,
          label: entry.name,
        });
      }
    }
    return out;
  };

  return build(rootPath);
}

/**
 * Filters currently loaded tree entries by substring match as an instant fallback
 * while daemon-side workspace `SearchFiles` results arrive.
 */
export function filterLoadedEntries(
  workspaceRoot: string,
  entriesByDir: Record<string, DirectoryEntry[]>,
  query: string,
  showHidden: boolean,
): string[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const seen = new Set<string>();
  const matches: string[] = [];
  for (const entries of Object.values(entriesByDir)) {
    for (const entry of entries) {
      if (entry.is_dir) continue;
      if (!showHidden && entry.name.startsWith(".")) continue;
      const rel = toRelativeWorkspacePath(workspaceRoot, entry.path);
      if (seen.has(rel)) continue;
      if (rel.toLowerCase().includes(needle)) {
        seen.add(rel);
        matches.push(rel);
      }
    }
  }
  matches.sort((a, b) => a.length - b.length || a.localeCompare(b));
  return matches.slice(0, 60);
}
