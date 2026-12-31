import { signal } from "nsh";
import { ToastManager, type ToastEntry, type ToastMotion } from "nsh/base";

export type ToastKind = "info" | "success" | "error";

export interface ToastAction {
  label: string;
  testID?: string;
  onPress: () => void;
}

export interface ToastPayload {
  message: string;
  kind: ToastKind;
  actionLabel?: string;
  actionTestID?: string;
  testID?: string;
}

export interface NotifyOptions {
  id?: string;
  kind?: ToastKind;
  /** Auto-dismiss timeout in milliseconds. Defaults to 6000 for errors and 3500 for info/success. Pass `null` for persistent toasts. */
  timeout?: number | null;
  action?: ToastAction;
  testID?: string;
}

const DEFAULT_ERROR_TIMEOUT_MS = 6000;
const DEFAULT_INFO_TIMEOUT_MS = 3500;
const MAX_VISIBLE_TOASTS = 4;
const TICK_INTERVAL_MS = 100;

export const TOAST_MOTION: ToastMotion = {
  duration: 240,
  exitDuration: 200,
  collapsedPeek: 10,
  expandedGap: 8,
  collapsedScaleStep: 0.04,
  collapsedVisible: 3,
};

let managerInstance: ToastManager | null = null;
let nextToastSeq = 1;
let expanded = false;
let tickTimer: ReturnType<typeof setInterval> | null = null;

const actionHandlers = new Map<string, () => void>();

export const visibleToasts = signal<ToastEntry[]>([]);

function getManager(): ToastManager | null {
  if (managerInstance) return managerInstance;
  try {
    managerInstance = new ToastManager(TOAST_MOTION);
    return managerInstance;
  } catch {
    return null;
  }
}

function syncVisible(): void {
  const mgr = getManager();
  if (!mgr) {
    visibleToasts.set([]);
    return;
  }
  visibleToasts.set(mgr.visible(MAX_VISIBLE_TOASTS));
  if (mgr.isEmpty()) {
    stopTicker();
  } else {
    ensureTicker();
  }
}

function stopTicker(): void {
  if (tickTimer !== null) {
    clearInterval(tickTimer);
    tickTimer = null;
  }
}

function ensureTicker(): void {
  if (tickTimer !== null) return;
  tickTimer = setInterval(() => {
    const mgr = getManager();
    if (!mgr || mgr.isEmpty()) {
      stopTicker();
      return;
    }
    const adv = mgr.advance(expanded);
    if (adv.removed.length > 0) {
      for (const entry of adv.removed) {
        actionHandlers.delete(entry.id);
      }
    }
    if (adv.changed) {
      syncVisible();
    }
  }, TICK_INTERVAL_MS);
}

export function setToastExpanded(next: boolean): void {
  expanded = next;
}

export function notify(message: string, options?: NotifyOptions): string | null {
  const trimmed = message.trim();
  if (!trimmed) return null;
  const mgr = getManager();
  if (!mgr) return null;

  const kind: ToastKind = options?.kind ?? "info";
  const timeout =
    options?.timeout !== undefined
      ? options.timeout
      : kind === "error"
        ? DEFAULT_ERROR_TIMEOUT_MS
        : DEFAULT_INFO_TIMEOUT_MS;

  // Deduplicate identical active (non-ending) toast messages by reusing their id
  // so repeated errors reset the timer instead of stacking clutter.
  let id = options?.id;
  if (!id) {
    for (const existing of mgr.entries()) {
      if (existing.status === "ending") continue;
      const val = existing.value as ToastPayload | null;
      if (val && val.kind === kind && val.message === trimmed) {
        id = existing.id;
        break;
      }
    }
  }
  if (!id) {
    id = `toast-${nextToastSeq++}`;
  }

  const payload: ToastPayload = {
    message: trimmed,
    kind,
    ...(options?.action
      ? {
          actionLabel: options.action.label,
          actionTestID: options.action.testID,
        }
      : {}),
    ...(options?.testID ? { testID: options.testID } : {}),
  };

  if (options?.action) {
    actionHandlers.set(id, options.action.onPress);
  } else {
    actionHandlers.delete(id);
  }

  mgr.push(id, payload, timeout === null ? null : { timeout });
  syncVisible();
  return id;
}

export function notifyError(message: string, options?: Omit<NotifyOptions, "kind">): string | null {
  return notify(message, { ...options, kind: "error" });
}

export function notifySuccess(message: string, options?: Omit<NotifyOptions, "kind">): string | null {
  return notify(message, { ...options, kind: "success" });
}

export function notifyInfo(message: string, options?: Omit<NotifyOptions, "kind">): string | null {
  return notify(message, { ...options, kind: "info" });
}

export function dismissToast(id: string): void {
  const mgr = getManager();
  if (!mgr) return;
  if (mgr.dismiss(id)) {
    syncVisible();
  }
}

export function dismissNewestToast(): void {
  const list = visibleToasts();
  for (let i = list.length - 1; i >= 0; i -= 1) {
    if (list[i].status !== "ending") {
      dismissToast(list[i].id);
      return;
    }
  }
}

export function dismissAllToasts(): void {
  const mgr = getManager();
  if (!mgr) return;
  if (mgr.dismissAll().length > 0) {
    syncVisible();
  }
}

export function triggerToastAction(id: string): void {
  const handler = actionHandlers.get(id);
  dismissToast(id);
  handler?.();
}
