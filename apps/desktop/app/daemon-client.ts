import fs from "fs/promises";
import os from "os";
import process, { type ChildProcess } from "process";
import websocket, { type WebSocketConnection } from "websocket";
import {
  DAEMON_PROTOCOL_VERSION,
  parseEndpointLine,
  setDefaultLocalDaemonHost,
  type DaemonEndpoint,
  type LocalDaemonHost,
} from "../../../packages/client-core/daemon-client";

function processCwdOption(): { cwd?: string } {
  if (process.dataDir) return {};
  try {
    const home = os.homedir();
    if (home) return { cwd: home };
  } catch {
    // Ignore if homedir is unavailable.
  }
  return {};
}

function daemonEnvOption(): { env?: Record<string, string> } {
  const forwarded: Record<string, string> = {};
  for (const key of ["PIG_LOG_API", "RUST_LOG", "PIG_DATA_DIR", "PIG_BROWSER_CDP_URL", "PIG_BROWSER_HEADED", "PIG_BROWSER_EXECUTABLE"]) {
    const value = process.env[key];
    if (typeof value === "string" && value.length > 0) {
      forwarded[key] = value;
    }
  }
  return Object.keys(forwarded).length > 0 ? { env: forwarded } : {};
}

function localDaemonCandidates(): string[] {
  if (process.platform === "windows") {
    return [
      "asset:/pig-daemon/pig-daemon.exe",
      "asset:/@pig-daemon/pig-daemon.exe",
      "pig-daemon",
    ];
  }
  return [
    "asset:/pig-daemon/pig-daemon",
    "asset:/@pig-daemon/pig-daemon",
    "pig-daemon",
  ];
}

function isMissingExecutableError(error: unknown): boolean {
  const code = (error as { code?: string } | null)?.code;
  const message = error instanceof Error ? error.message : String(error);
  return (
    code === "ENOENT" ||
    message.includes("was not found in the host PATH") ||
    message.includes("the app ships no") ||
    message.includes("resolves no asset paths") ||
    message.includes("served over HTTP")
  );
}

export function createDesktopLocalDaemonHost(): LocalDaemonHost {
  let child: ChildProcess | null = null;

  const readEndpoint = async (): Promise<DaemonEndpoint | null> => readLocalEndpointFile();

  const spawnCommandAndReadEndpoint = (command: string, args: string[]): Promise<DaemonEndpoint> =>
    new Promise<DaemonEndpoint>((resolve, reject) => {
      let settled = false;
      let stderr = "";
      let spawned: ChildProcess;
      try {
        spawned = process.spawn(command, args, { ...processCwdOption(), ...daemonEnvOption(), lines: true });
      } catch (error) {
        reject(error instanceof Error ? error : new Error(String(error)));
        return;
      }
      child = spawned;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        reject(new Error(`timed out waiting for pig-daemon ${args.join(" ")} endpoint`));
      }, 15000);
      spawned.on("stdout", (line) => {
        if (settled) return;
        const endpoint = parseEndpointLine(line);
        if (endpoint) {
          settled = true;
          clearTimeout(timer);
          resolve(endpoint);
        }
      });
      spawned.on("stderr", (line) => {
        stderr += (stderr ? "\n" : "") + line;
      });
      spawned.on("exit", (result) => {
        if (child === spawned) child = null;
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(
          new Error(
            stderr.trim() ||
              result.error ||
              `pig-daemon exited before publishing endpoint (code ${result.code ?? "null"})`,
          ),
        );
      });
    });

  const spawnAndReadEndpoint = async (args: string[]): Promise<DaemonEndpoint> => {
    let lastError: unknown = null;
    for (const command of localDaemonCandidates()) {
      try {
        return await spawnCommandAndReadEndpoint(command, args);
      } catch (error) {
        lastError = error;
        if (isMissingExecutableError(error)) continue;
        throw error;
      }
    }
    throw lastError ?? new Error("pig-daemon executable not found");
  };

  const runDaemonCommand = async (args: string[], timeoutMs: number) => {
    let lastError: unknown = null;
    for (const command of localDaemonCandidates()) {
      try {
        return await process.run(command, args, {
          ...processCwdOption(),
          timeoutMs,
        });
      } catch (error) {
        lastError = error;
        if (isMissingExecutableError(error)) continue;
        throw error;
      }
    }
    throw lastError ?? new Error("pig-daemon executable not found");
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
        const flag = selftestUntrusted ? "--selftest-untrusted" : "--selftest";
        const endpoint = await spawnAndReadEndpoint([flag]);
        return openEndpoint(endpoint);
      }
      // 1. Read ~/.pigcode/daemon/endpoint.json directly so Desktop can attach to
      // an externally started `cargo run -p pig-daemon` without requiring
      // `pig-daemon` to be on PATH.
      const fileEndpoint = await readEndpoint();
      if (fileEndpoint) {
        try {
          return await openEndpoint(fileEndpoint);
        } catch {
          // Stale endpoint.json from a previous daemon: fall through to launch.
        }
      }
      // 2. Ask `pig-daemon --discover` (bundled asset first, then host PATH).
      try {
        const discovered = await runDaemonCommand(["--discover"], 5000);
        if (discovered.code === 0) {
          const endpoint = parseEndpointLine(discovered.stdout);
          if (endpoint) return await openEndpoint(endpoint);
        }
      } catch {
        // Fall through to launch pig-daemon.
      }
      // 3. Launch pig-daemon automatically.
      // Unified across Windows, macOS, and Linux: when the desktop client
      // launches pig-daemon itself, it owns that child process and shuts it
      // down cleanly in `dispose()` on app quit (externally started daemons
      // attached in steps 1-2 are never terminated by the client).
      try {
        const endpoint = await spawnAndReadEndpoint(["--print-endpoint"]);
        return await openEndpoint(endpoint);
      } catch (error) {
        if (isMissingExecutableError(error)) {
          throw new Error(
            'pig-daemon is not running and was not found in the app bundle or PATH. Start it with "cargo run -p pig-daemon" or install it with "cargo install --path crates/pig-daemon".',
          );
        }
        throw error;
      }
    },
    dispose(): void {
      const running = child;
      child = null;
      if (running) {
        try {
          running.kill();
        } catch {
          // Ignore teardown races.
        }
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
  for (const command of localDaemonCandidates()) {
    try {
      const discovered = await process.run(command, ["--discover"], {
        ...processCwdOption(),
        timeoutMs: 1200,
      });
      if (discovered.code === 0) {
        const endpoint = parseEndpointLine(discovered.stdout);
        if (endpoint && endpoint.protocol === DAEMON_PROTOCOL_VERSION) {
          return endpoint;
        }
      }
      break;
    } catch (error) {
      if (isMissingExecutableError(error)) continue;
      break;
    }
  }
  return null;
}

export * from "../../../packages/client-core/daemon-client";
