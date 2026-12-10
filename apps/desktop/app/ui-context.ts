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
  const stripped = collapsed.length > 1 ? collapsed.replace(/\/+$/, "") : collapsed;
  if (!remoteDeviceId) {
    return stripped.replace(/^\/private\/(var|tmp|etc)(?=\/|$)/, "/$1");
  }
  return stripped;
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

export interface WorkspaceOption {
  key: string;
  path: string;
  remoteDeviceId: string | null;
  alias: string | null;
  name: string;
  current: boolean;
}

export function workspaceOptions(store: AgentStore): WorkspaceOption[] {
  const metaByKey = new Map(
    store.workspaces()
      .map((workspace) => [workspaceIdentityKey(workspace.path, workspace.remote_device_id), workspace] as const)
      .filter(([key]) => Boolean(key)),
  );
  const seen = new Set<string>();
  const options: WorkspaceOption[] = [];
  const currentPath = store.displayWorkspacePath(store.cwd(), store.remoteDeviceId());
  const currentKey = workspaceIdentityKey(currentPath, store.remoteDeviceId());
  const push = (path: string, remoteDeviceId: string | null) => {
    const remote = remoteDeviceId || null;
    const effectivePath = store.displayWorkspacePath(path, remote);
    const key = workspaceIdentityKey(effectivePath, remote);
    if (!key || seen.has(key)) return;
    seen.add(key);
    const meta = metaByKey.get(key);
    if (meta?.hidden) return;
    const workspacePath = meta?.path ?? effectivePath;
    options.push({
      key,
      path: workspacePath,
      remoteDeviceId: remote,
      alias: meta?.alias ?? null,
      name: meta?.alias ?? workspaceName(workspacePath),
      current: key === currentKey,
    });
  };
  for (const workspace of store.workspaces()) {
    push(workspace.path, workspace.remote_device_id ?? null);
  }
  for (const session of store.sessions()) {
    if (!session.global && !session.bot_id && session.cwd) {
      push(sessionWorkspacePath(session), session.remote_device_id ?? null);
    }
  }
  return options;
}
