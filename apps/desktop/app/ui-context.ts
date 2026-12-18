import { LayoutAnimation, reduceMotion } from "nsh";
import {
  normalizeWorkspacePathKey,
  sessionWorkspacePath,
  workspaceIdentityKey,
  workspaceName,
} from "../../../packages/client-core/paths";
import type { UiExtensionRegistry } from "../../../packages/client-core/plugins/ui-extensions";
import type { DesktopConnectionController } from "./desktop-connection";
import type { AgentStore } from "./store";
import type { ThemeStore } from "./theme";

export {
  normalizeWorkspacePathKey,
  sessionWorkspacePath,
  workspaceIdentityKey,
  workspaceName,
};

export interface UiContext {
  store: AgentStore;
  themeStore: ThemeStore;
  desktopConn?: DesktopConnectionController;
  uiExtensions?: UiExtensionRegistry;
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
