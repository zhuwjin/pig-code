import { Notifications } from "nsh";
import type { RoutineChannel } from "./protocol";

let defaultCriticalAttention: (() => void) | null = null;

export function setDefaultCriticalAttention(handler: (() => void) | null): void {
  defaultCriticalAttention = handler;
}

export type NotificationTarget =
  | {
      kind: "session";
      sessionId: string;
    }
  | {
      kind: "routine";
      routineId: string;
      botId: string | null;
      cwd: string | null;
      sessionId: string | null;
      channel: RoutineChannel;
    };

export interface DesktopNotificationPayload {
  title: string;
  body?: string;
  critical?: boolean;
  silent?: boolean;
}

export function notificationIdForTarget(target: NotificationTarget): string {
  return target.kind === "session"
    ? `session:${target.sessionId}`
    : `routine:${target.routineId}`;
}

export function parseFallbackNotificationTarget(id: string): NotificationTarget | null {
  if (id.startsWith("session:") && id.length > "session:".length) {
    return { kind: "session", sessionId: id.slice("session:".length) };
  }
  if (id.startsWith("routine:") && id.length > "routine:".length) {
    return {
      kind: "routine",
      routineId: id.slice("routine:".length),
      botId: null,
      cwd: null,
      sessionId: null,
      channel: "alongside",
    };
  }
  return null;
}

export function compactNotificationBody(text: string | null | undefined, maxLength = 220): string {
  const normalized = (text ?? "").replace(/\s+/g, " ").trim();
  if (!normalized) return "";
  if (normalized.length <= maxLength) return normalized;
  return `${normalized.slice(0, maxLength - 1).trimEnd()}…`;
}

export class DesktopNotificationBridge {
  private permissionState: "unknown" | "granted" | "denied" | "unavailable" = "unknown";
  private permissionInFlight: Promise<boolean> | null = null;
  private lastBadge: number | null = null;
  private readonly targets = new Map<string, NotificationTarget>();

  constructor(
    private readonly enabled: boolean,
    private readonly onCriticalAttention?: () => void,
  ) {}

  private async ensurePermission(): Promise<boolean> {
    if (!this.enabled) return false;
    if (this.permissionState === "granted") return true;
    if (this.permissionState === "denied" || this.permissionState === "unavailable") return false;
    if (this.permissionInFlight) return this.permissionInFlight;

    const pending = (async () => {
      try {
        const current = await Notifications.permission();
        if (current === "granted") {
          this.permissionState = "granted";
          return true;
        }
        if (current === "default") {
          const next = await Notifications.requestPermission();
          this.permissionState = next === "granted"
            ? "granted"
            : next === "denied"
              ? "denied"
              : "unavailable";
          return this.permissionState === "granted";
        }
        this.permissionState = current === "denied" ? "denied" : "unavailable";
        return false;
      } catch {
        this.permissionState = "unavailable";
        return false;
      } finally {
        this.permissionInFlight = null;
      }
    })();

    this.permissionInFlight = pending;
    return pending;
  }

  notify(target: NotificationTarget, payload: DesktopNotificationPayload): void {
    const id = notificationIdForTarget(target);
    this.targets.set(id, target);
    if (!this.enabled) return;

    const title = payload.title.trim();
    if (!title) return;
    const body = compactNotificationBody(payload.body);

    if (payload.critical) {
      try {
        (this.onCriticalAttention ?? defaultCriticalAttention)?.();
      } catch {
        // Ignore window attention / haptic errors on unsupported platforms or tests.
      }
    }

    void (async () => {
      try {
        const allowed = await this.ensurePermission();
        if (!allowed) return;
        await Notifications.show({
          id,
          title,
          ...(body ? { body } : {}),
          ...(payload.silent ? { silent: true } : {}),
        });
      } catch {
        // Ignore notification errors cleanly.
      }
    })();
  }

  close(id: string): void {
    this.targets.delete(id);
    if (!this.enabled) return;
    void Notifications.close(id).catch(() => {});
  }

  syncBadge(count: number): void {
    if (!this.enabled) return;
    const normalized = Math.max(0, Math.floor(count));
    if (this.lastBadge === normalized) return;
    this.lastBadge = normalized;
    void Notifications.setBadge(normalized).catch(() => {});
  }

  listenPress(handler: (id: string, target: NotificationTarget | null) => void): () => void {
    if (!this.enabled) return () => {};
    try {
      return Notifications.on("press", ({ id }) => {
        const target = this.targets.get(id) ?? parseFallbackNotificationTarget(id);
        handler(id, target);
      });
    } catch {
      return () => {};
    }
  }
}
