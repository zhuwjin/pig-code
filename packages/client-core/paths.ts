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
