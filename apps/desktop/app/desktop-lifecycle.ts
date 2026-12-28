import { Storage, signal } from "nsh";
import { getLocalDaemonStatus } from "./daemon-client";
import type { AgentStore } from "./store";

export type WindowCloseBehavior = "quit" | "minimize_to_tray";

const CLOSE_BEHAVIOR_STORAGE_KEY = "pigcode.desktop.window_close_behavior.v1";

export const windowCloseBehavior = signal<WindowCloseBehavior>("quit");

let hydrated = false;

export async function hydrateWindowCloseBehavior(): Promise<WindowCloseBehavior> {
  if (hydrated) return windowCloseBehavior();
  hydrated = true;
  try {
    const saved = await Storage.getItem(CLOSE_BEHAVIOR_STORAGE_KEY);
    if (saved === "minimize_to_tray" || saved === "quit") {
      windowCloseBehavior.set(saved);
    }
  } catch {
    // Ignore storage read failures in restricted environments.
  }
  return windowCloseBehavior();
}

export function setWindowCloseBehavior(next: WindowCloseBehavior): void {
  hydrated = true;
  windowCloseBehavior.set(next);
  void Storage.setItem(CLOSE_BEHAVIOR_STORAGE_KEY, next).catch(() => {});
}

/**
 * Counts active tasks currently running in the connected daemon (sessions + expert streams).
 */
export function countRunningTasks(store: AgentStore): number {
  const activeIds = new Set<string>();
  const runningMap = store.running();
  for (const [sessionId, isRunning] of Object.entries(runningMap)) {
    if (isRunning) activeIds.add(sessionId);
  }
  const expertMap = store.expertStreams();
  for (const [sessionId, stream] of Object.entries(expertMap)) {
    if (stream?.running) activeIds.add(sessionId);
  }
  return activeIds.size;
}

/**
 * Returns `true` only when a local `pig-daemon` directly launched by this desktop client is running.
 */
export async function hasManagedLocalDaemon(): Promise<boolean> {
  try {
    const status = await getLocalDaemonStatus();
    return Boolean(status.managedRunning);
  } catch {
    return false;
  }
}

/**
 * Determines whether quitting the desktop client should ask the user first.
 * Only prompts when this client directly owns a running local `pig-daemon`
 * AND at least one task is currently running.
 */
export async function shouldPromptBeforeQuit(
  store: AgentStore,
): Promise<{ prompt: boolean; runningCount: number }> {
  const runningCount = countRunningTasks(store);
  if (runningCount <= 0) {
    return { prompt: false, runningCount: 0 };
  }
  const managed = await hasManagedLocalDaemon();
  return { prompt: managed, runningCount };
}
