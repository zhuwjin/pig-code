import { openPath, revealPath } from "nsh/desktop";
import { DaemonLauncher } from "pig-daemon-launcher";

function stripWindowsVerbatimPrefix(path: string): string {
  if (/^\\\\\?\\UNC\\/i.test(path)) {
    return `\\\\${path.slice(8)}`;
  }
  if (path.startsWith("\\\\?\\")) {
    return path.slice(4);
  }
  return path;
}

function isWindowsDrivePath(path: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(path);
}

function isAbsolutePath(path: string): boolean {
  return path.startsWith("/") || isWindowsDrivePath(path) || path.startsWith("\\\\");
}

function normalizeResolvedPath(path: string): string {
  const cleaned = stripWindowsVerbatimPrefix(path.trim());
  if (isWindowsDrivePath(cleaned) || cleaned.startsWith("\\\\")) {
    return cleaned.replace(/\//g, "\\");
  }
  return cleaned;
}

/** Resolves a relative file path against a workspace cwd while preserving native separators. */
export function resolveAbsolutePath(rawPath: string, cwd?: string | null): string | null {
  const trimmed = rawPath.trim();
  if (!trimmed) return null;
  const cleaned = stripWindowsVerbatimPrefix(trimmed);
  if (isAbsolutePath(cleaned)) return normalizeResolvedPath(cleaned);
  const base = cwd?.trim();
  const cleanedBase = base ? stripWindowsVerbatimPrefix(base) : "";
  if (!cleanedBase || !isAbsolutePath(cleanedBase)) return null;
  const isWin = isWindowsDrivePath(cleanedBase) || cleanedBase.startsWith("\\\\") || cleanedBase.includes("\\");
  const sep = isWin ? "\\" : "/";
  const normalizedBase = (isWin ? cleanedBase.replace(/\//g, "\\") : cleanedBase).replace(/[\\/]+$/, "");
  const normalizedTail = cleaned.replace(/^[\\/]+/, "").replace(/[\\/]+/g, sep);
  return `${normalizedBase}${sep}${normalizedTail}`;
}

export async function revealLocalPath(rawPath: string, cwd?: string | null): Promise<boolean> {
  const abs = resolveAbsolutePath(rawPath, cwd);
  if (!abs) return false;
  try {
    await revealPath(abs);
    return true;
  } catch {
    // Workspaces outside NSH's static fs.read roots (e.g. D:\ on Windows or
    // mounted volumes) reject with ERR_ACCESS_DENIED; fall back to the
    // first-party desktop shell helper.
  }
  try {
    const result = await DaemonLauncher.revealPath(abs);
    return result.ok;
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
    // Fall back to the native desktop helper when the path is outside NSH's
    // static fs.read roots.
  }
  try {
    const result = await DaemonLauncher.openPath(abs);
    return result.ok;
  } catch {
    return false;
  }
}
