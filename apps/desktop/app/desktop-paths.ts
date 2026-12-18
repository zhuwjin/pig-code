import { openPath, revealPath } from "nsh/desktop";

function isAbsolutePath(path: string): boolean {
  return path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\");
}

/** Resolves a relative file path against a workspace cwd while preserving native separators. */
export function resolveAbsolutePath(rawPath: string, cwd?: string | null): string | null {
  const trimmed = rawPath.trim();
  if (!trimmed) return null;
  if (isAbsolutePath(trimmed)) return trimmed;
  const base = cwd?.trim();
  if (!base || !isAbsolutePath(base)) return null;
  const sep = base.includes("\\") ? "\\" : "/";
  const normalizedBase = base.replace(/[\\/]+$/, "");
  const normalizedTail = trimmed.replace(/^[\\/]+/, "").replace(/[\\/]+/g, sep);
  return `${normalizedBase}${sep}${normalizedTail}`;
}

export async function revealLocalPath(rawPath: string, cwd?: string | null): Promise<boolean> {
  const abs = resolveAbsolutePath(rawPath, cwd);
  if (!abs) return false;
  try {
    await revealPath(abs);
    return true;
  } catch {
    return false;
  }
}

export async function openLocalPath(rawPath: string, cwd?: string | null): Promise<boolean> {
  const abs = resolveAbsolutePath(rawPath, cwd);
  if (!abs) return false;
  try {
    await openPath(abs);
    return true;
  } catch {
    return false;
  }
}
