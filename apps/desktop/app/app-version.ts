import { shellInfo } from "nsh/updater";
import nshManifest from "../nsh.json";

/**
 * Returns the live desktop client version from NSH's packaged shell metadata,
 * falling back to `apps/desktop/nsh.json` in `nsh dev` and headless tests.
 */
export function desktopAppVersion(): string {
  try {
    const runtime = shellInfo().version?.trim();
    if (runtime) return runtime;
  } catch {
    // Non-packaged runs fall back to nsh.json.
  }
  return nshManifest.version;
}
