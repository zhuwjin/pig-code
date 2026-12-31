import fs from "fs/promises";
import os from "os";
import process from "process";
import websocket, { type WebSocketConnection } from "websocket";
import {
  DaemonLauncher,
  type DaemonBinaryStatus,
  type DaemonDownloadProgress,
  type DaemonEnvEntry,
  type DaemonInstallResult,
  type DaemonUpdateInfo,
} from "pig-daemon-launcher";
import {
  DAEMON_PROTOCOL_VERSION,
  parseEndpointLine,
  setDefaultLocalDaemonHost,
  type DaemonEndpoint,
  type LocalDaemonHost,
} from "../../../packages/client-core/daemon-client";

export type {
  DaemonBinaryStatus,
  DaemonDownloadProgress,
  DaemonInstallResult,
  DaemonUpdateInfo,
};

const FORWARDED_DAEMON_ENV_KEYS = [
  "PIG_LOG_API",
  "RUST_LOG",
  "PIG_DATA_DIR",
  "PIG_BROWSER_CDP_URL",
  "PIG_BROWSER_HEADED",
  "PIG_BROWSER_EXECUTABLE",
  "PIG_SELFTEST_REPO_ROOT",
] as const;

function processCwdOption(): string | undefined {
  if (process.dataDir) return undefined;
  try {
    const home = os.homedir();
    if (home) return home;
  } catch {
    // Ignore if homedir is unavailable.
  }
  return undefined;
}

function forwardedDaemonEnv(): DaemonEnvEntry[] {
  const entries: DaemonEnvEntry[] = [];
  for (const key of FORWARDED_DAEMON_ENV_KEYS) {
    const value = process.env[key];
    if (typeof value === "string" && value.length > 0) {
      entries.push({ key, value });
    }
  }
  return entries;
}

export function createDesktopLocalDaemonHost(): LocalDaemonHost {
  let managedPid: number | null = null;

  const readEndpoint = async (): Promise<DaemonEndpoint | null> => readLocalEndpointFile();

  const launchManagedDaemon = async (
    mode: "default" | "selftest" | "selftest-untrusted",
  ): Promise<DaemonEndpoint> => {
    const result = await DaemonLauncher.start({
      mode,
      cwd: processCwdOption(),
      env: forwardedDaemonEnv(),
      timeoutMs: 15000,
    });
    if (!result.ok || !result.endpointJson) {
      if (result.notFound) {
        throw new Error(
          "pig-daemon is not installed on this machine. Download it from Pig Code (Local Daemon tab or Settings -> General), install it into ~/.pigcode/bin, or connect to a remote host.",
        );
      }
      throw new Error(result.error || "Failed to launch local pig-daemon");
    }
    const endpoint = parseEndpointLine(result.endpointJson);
    if (!endpoint) {
      await DaemonLauncher.stop(result.pid ?? null).catch(() => {});
      throw new Error("pig-daemon returned an invalid endpoint payload");
    }
    managedPid = result.pid ?? null;
    return endpoint;
  };

  return {
    readEndpoint,
    async connectLocal({ selftest, selftestUntrusted, openEndpoint }): Promise<WebSocketConnection> {
      const env = process.env;
      if (!selftest && env.PIG_DAEMON_URL && env.PIG_DAEMON_TOKEN) {
        return openEndpoint({
          protocol: DAEMON_PROTOCOL_VERSION,
          address: env.PIG_DAEMON_URL.replace(/^ws:\/\//, "").replace(/\/.*$/, ""),
          token: env.PIG_DAEMON_TOKEN,
          pid: 0,
        });
      }
      if (selftest) {
        const endpoint = await launchManagedDaemon(selftestUntrusted ? "selftest-untrusted" : "selftest");
        return openEndpoint(endpoint);
      }
      // 1. Read ~/.pigcode/daemon/endpoint.json directly so Desktop can attach to
      // an externally started `cargo run -p pig-daemon` without requiring
      // `pig-daemon` to be installed locally.
      const fileEndpoint = await readEndpoint();
      if (fileEndpoint) {
        try {
          return await openEndpoint(fileEndpoint);
        } catch {
          // Stale endpoint.json from a previous daemon: fall through to launch.
        }
      }
      // 2. Ask `pig-daemon --discover` (sibling dir -> user bin -> host PATH).
      try {
        const discovered = await DaemonLauncher.discover(5000);
        if (discovered.found && discovered.endpointJson) {
          const endpoint = parseEndpointLine(discovered.endpointJson);
          if (endpoint) return await openEndpoint(endpoint);
        }
      } catch {
        // Fall through to launch pig-daemon.
      }
      // 3. Launch pig-daemon via native Rust lifecycle management (Win32 Job Object /
      // Unix signals). Externally started daemons attached in steps 1-2 are never
      // owned or terminated by this client.
      const endpoint = await launchManagedDaemon("default");
      return openEndpoint(endpoint);
    },
    dispose(): void {
      const pid = managedPid;
      managedPid = null;
      if (pid !== null) {
        void DaemonLauncher.stop(pid).catch(() => {});
      }
    },
  };
}

setDefaultLocalDaemonHost(createDesktopLocalDaemonHost);

async function readLocalEndpointFile(): Promise<DaemonEndpoint | null> {
  const candidates: string[] = [];
  const dataDir = process.env.PIG_DATA_DIR;
  if (dataDir) {
    candidates.push(`${dataDir.replace(/[\\/]+$/, "")}/daemon/endpoint.json`);
  }
  try {
    const home = os.homedir();
    if (home) {
      candidates.push(`${home.replace(/[\\/]+$/, "")}/.pigcode/daemon/endpoint.json`);
    }
  } catch {
    // Ignore if homedir is unavailable.
  }
  for (const filePath of candidates) {
    try {
      const raw = await fs.readFile(filePath, "utf8");
      const endpoint = parseEndpointLine(raw);
      if (endpoint && endpoint.protocol === DAEMON_PROTOCOL_VERSION) {
        return endpoint;
      }
    } catch {
      // Missing, unreadable, or outside fs.read grant: try next candidate.
    }
  }
  return null;
}

async function canReachEndpoint(endpoint: DaemonEndpoint, timeoutMs = 600): Promise<boolean> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    const conn = await Promise.race<WebSocketConnection | null>([
      websocket.connect(`ws://${endpoint.address}/`, {
        headers: { Authorization: `Bearer ${endpoint.token}` },
      }),
      new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), timeoutMs);
      }),
    ]);
    if (!conn) return false;
    try {
      await conn.close();
    } catch {
      // Ignore close errors.
    }
    return true;
  } catch {
    return false;
  } finally {
    if (timer) clearTimeout(timer);
  }
}

/**
 * Probe whether a local `pig-daemon` is already running without ever spawning one.
 */
export async function probeRunningLocalDaemon(): Promise<DaemonEndpoint | null> {
  const env = process.env;
  if (env.PIG_DAEMON_URL && env.PIG_DAEMON_TOKEN) {
    return {
      protocol: DAEMON_PROTOCOL_VERSION,
      address: env.PIG_DAEMON_URL.replace(/^ws:\/\//, "").replace(/\/.*$/, ""),
      token: env.PIG_DAEMON_TOKEN,
      pid: 0,
    };
  }
  const fileEndpoint = await readLocalEndpointFile();
  if (fileEndpoint && (await canReachEndpoint(fileEndpoint))) {
    return fileEndpoint;
  }
  try {
    const discovered = await DaemonLauncher.discover(1200);
    if (discovered.found && discovered.endpointJson) {
      const endpoint = parseEndpointLine(discovered.endpointJson);
      if (endpoint && endpoint.protocol === DAEMON_PROTOCOL_VERSION) {
        return endpoint;
      }
    }
  } catch {
    // No local daemon found or discover failed.
  }
  return null;
}

/** Inspect local `pig-daemon` installation status, resolved path, and version. */
export async function getLocalDaemonStatus(): Promise<DaemonBinaryStatus> {
  return DaemonLauncher.status();
}

/** Check GitHub Releases for the latest `pig-daemon` archive matching this platform. */
export async function checkLocalDaemonUpdate(repo?: string): Promise<DaemonUpdateInfo> {
  return DaemonLauncher.checkUpdate(repo ?? null);
}

/** Download, verify, and install/update the local `pig-daemon` binaries. */
export async function installOrUpdateLocalDaemon(params: {
  downloadUrl: string;
  sha256?: string | null;
  version?: string | null;
}): Promise<DaemonInstallResult> {
  return DaemonLauncher.installOrUpdate(
    params.downloadUrl,
    params.sha256 ?? null,
    params.version ?? null,
  );
}

/** Query live byte-level download and installation progress for `installOrUpdateLocalDaemon`. */
export async function getLocalDaemonInstallProgress(): Promise<DaemonDownloadProgress> {
  return DaemonLauncher.installProgress();
}

/** Stop the client-managed `pig-daemon` child process, if running. */
export async function stopManagedLocalDaemon(): Promise<boolean> {
  return DaemonLauncher.stop(null);
}

export * from "../../../packages/client-core/daemon-client";
