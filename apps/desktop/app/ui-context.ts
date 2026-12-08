import { LayoutAnimation, reduceMotion } from "nsh";
import type { AgentStore } from "./store";
import type { ThemeStore } from "./theme";

export interface UiContext {
  store: AgentStore;
  themeStore: ThemeStore;
}

export function toggleExpanded(context: UiContext, id: string): void {
  context.store.toggleExpanded(id);
}

export function toggleUserExpanded(context: UiContext, id: string): void {
  if (!reduceMotion()) {
    LayoutAnimation.configureNext({ duration: 265, update: { type: "spring", springDamping: 1.0 } });
  }
  context.store.toggleExpanded(`user-${id}`);
}

export function toggleTurnExpanded(context: UiContext, id: string): void {
  context.store.toggleTurnExpanded(id);
}

export function workspaceName(path: string): string {
  const normalized = path.replace(/[\\/]+$/, "");
  return normalized.split(/[\\/]/).filter(Boolean).pop() || path;
}

export function normalizeWorkspacePathKey(path: string, remoteDeviceId?: string | null): string {
  const trimmed = path.trim();
  if (!trimmed) return "";
  if (!remoteDeviceId) {
    const unprefixed = trimmed.startsWith("\\\\?\\") ? trimmed.slice(4) : trimmed;
    if (/^[a-zA-Z]:[\\/]/.test(unprefixed) || unprefixed.includes("\\")) {
      const normalized = unprefixed.replace(/\//g, "\\").replace(/\\+$/, "");
      const withRoot = /^[a-zA-Z]:$/.test(normalized) ? `${normalized}\\` : normalized;
      return withRoot.toLowerCase();
    }
  }
  const collapsed = trimmed.replace(/\/+/g, "/");
  return collapsed.length > 1 ? collapsed.replace(/\/+$/, "") : collapsed;
}

export function workspaceIdentityKey(path: string, remoteDeviceId?: string | null): string {
  const normalizedPath = normalizeWorkspacePathKey(path, remoteDeviceId);
  if (!normalizedPath) return "";
  return `${remoteDeviceId || ""}\0${normalizedPath}`;
}

export function sessionWorkspacePath(session: {
  cwd: string;
  worktree_repo_root?: string | null;
}): string {
  return session.worktree_repo_root?.trim() || session.cwd;
}
