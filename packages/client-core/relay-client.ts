import type {
  DeviceCodeStartResponse,
  RelayAuthProviders,
  RelayDeviceInfo,
} from "./daemon-client";

export const DEFAULT_RELAY_URL = "https://relay.pigcode.dev";

export interface RelayAuthSession {
  relayUrl: string;
  sessionToken: string;
  userId: string;
  username: string;
  displayName?: string | null;
  avatarUrl?: string | null;
  deviceId: string;
  deviceName: string;
}

export type DirectDeviceCodePollResult =
  | { status: "pending" }
  | { status: "expired" }
  | { status: "approved"; session: RelayAuthSession };

export type ParsedPairingTarget =
  | {
      mode: "lan";
      url: string;
      token: string;
      name: string;
    }
  | {
      mode: "relay";
      relayUrl: string;
      code?: string;
    };

export function normalizeRelayBaseUrl(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return `https://${trimmed}`;
}

async function relayFetchJson<T>(
  relayUrl: string,
  path: string,
  init: {
    method?: string;
    token?: string | null;
    body?: Record<string, unknown>;
  } = {},
): Promise<T> {
  const base = normalizeRelayBaseUrl(relayUrl);
  if (!base) throw new Error("Relay URL is required");
  const headers: Record<string, string> = {
    Accept: "application/json",
  };
  if (init.body !== undefined) {
    headers["Content-Type"] = "application/json";
  }
  if (init.token) {
    headers.Authorization = `Bearer ${init.token}`;
  }
  const response = await fetch(`${base}${path}`, {
    method: init.method ?? "GET",
    headers,
    ...(init.body !== undefined ? { body: JSON.stringify(init.body) } : {}),
  });
  const text = await response.text();
  let parsed: Record<string, unknown> = {};
  if (text.trim()) {
    try {
      parsed = JSON.parse(text) as Record<string, unknown>;
    } catch {
      if (!response.ok) {
        throw new Error(`Relay request failed (${response.status}): ${text.slice(0, 200)}`);
      }
    }
  }
  if (!response.ok) {
    const detail = typeof parsed.error === "string" && parsed.error
      ? parsed.error
      : `Relay request failed (${response.status})`;
    throw new Error(detail);
  }
  return parsed as unknown as T;
}

interface RawAuthResponse {
  session_token?: string;
  user?: {
    user_id?: string;
    username?: string;
    display_name?: string | null;
    avatar_url?: string | null;
  };
  device?: { device_id?: string; name?: string };
  device_id?: string;
  device_name?: string;
}

function parseAuthResponse(relayUrl: string, raw: RawAuthResponse, fallbackName: string): RelayAuthSession {
  const sessionToken = raw.session_token?.trim() ?? "";
  if (!sessionToken) {
    throw new Error("Relay server did not return a session token");
  }
  return {
    relayUrl: normalizeRelayBaseUrl(relayUrl),
    sessionToken,
    userId: raw.user?.user_id ?? "",
    username: raw.user?.username ?? "",
    displayName: raw.user?.display_name ?? null,
    avatarUrl: raw.user?.avatar_url ?? null,
    deviceId: raw.device?.device_id ?? raw.device_id ?? "",
    deviceName: raw.device?.name ?? raw.device_name ?? fallbackName,
  };
}

export async function relayFetchProvidersDirect(relayUrl: string): Promise<RelayAuthProviders> {
  const raw = await relayFetchJson<Partial<RelayAuthProviders>>(relayUrl, "/api/v1/auth/providers");
  const allowReg = raw.allow_registration !== false;
  return {
    allow_registration: allowReg,
    allow_password_registration: raw.allow_password_registration ?? allowReg,
    allow_oauth_registration: raw.allow_oauth_registration ?? allowReg,
    oauth: {
      google: Boolean(raw.oauth?.google),
      github: Boolean(raw.oauth?.github),
    },
  };
}

export async function relayLoginDirect(params: {
  relayUrl: string;
  username: string;
  password: string;
  deviceName: string;
  os: string;
  arch?: string;
  clientOnly?: boolean;
}): Promise<RelayAuthSession> {
  const raw = await relayFetchJson<RawAuthResponse>(params.relayUrl, "/api/v1/auth/login", {
    method: "POST",
    body: {
      username: params.username.trim(),
      password: params.password,
      device_name: params.deviceName,
      os: params.os,
      arch: params.arch ?? "mobile",
      client_only: params.clientOnly ?? true,
    },
  });
  return parseAuthResponse(params.relayUrl, raw, params.deviceName);
}

export async function relayRegisterDirect(params: {
  relayUrl: string;
  username: string;
  password: string;
  deviceName: string;
  os: string;
  arch?: string;
  clientOnly?: boolean;
}): Promise<RelayAuthSession> {
  const raw = await relayFetchJson<RawAuthResponse>(params.relayUrl, "/api/v1/auth/register", {
    method: "POST",
    body: {
      username: params.username.trim(),
      password: params.password,
      device_name: params.deviceName,
      os: params.os,
      arch: params.arch ?? "mobile",
      client_only: params.clientOnly ?? true,
    },
  });
  return parseAuthResponse(params.relayUrl, raw, params.deviceName);
}

export function isDaemonDevice(device: RelayDeviceInfo): boolean {
  const os = (device.os || "").toLowerCase();
  const arch = (device.arch || "").toLowerCase();
  return arch !== "mobile" && os !== "android" && os !== "ios";
}

export async function relayFetchDevicesDirect(
  relayUrl: string,
  sessionToken: string,
): Promise<RelayDeviceInfo[]> {
  const raw = await relayFetchJson<{ devices?: RelayDeviceInfo[] } | RelayDeviceInfo[]>(
    relayUrl,
    "/api/v1/devices",
    { token: sessionToken },
  );
  if (Array.isArray(raw)) return raw;
  return Array.isArray(raw.devices) ? raw.devices : [];
}

export async function relayStartDeviceCodeDirect(
  relayUrl: string,
  deviceName: string,
  os: string,
  clientOnly = true,
): Promise<DeviceCodeStartResponse> {
  return relayFetchJson<DeviceCodeStartResponse>(relayUrl, "/api/v1/auth/device/start", {
    method: "POST",
    body: { device_name: deviceName, os, arch: "mobile", client_only: clientOnly },
  });
}

export async function relayPollDeviceCodeDirect(
  relayUrl: string,
  deviceCode: string,
  fallbackDeviceName = "Mobile",
): Promise<DirectDeviceCodePollResult> {
  const raw = await relayFetchJson<RawAuthResponse & { status?: string }>(
    relayUrl,
    "/api/v1/auth/device/poll",
    {
      method: "POST",
      body: { device_code: deviceCode },
    },
  );
  if (raw.status === "approved") {
    return {
      status: "approved",
      session: parseAuthResponse(relayUrl, raw, fallbackDeviceName),
    };
  }
  if (raw.status === "expired") {
    return { status: "expired" };
  }
  return { status: "pending" };
}

export const NATIVE_OAUTH_CALLBACK_SCHEME = "pigcode";
export const NATIVE_OAUTH_CALLBACK_URI = `${NATIVE_OAUTH_CALLBACK_SCHEME}://oauth/callback`;

export function relayOAuthStartUrl(
  relayUrl: string,
  provider: "google" | "github",
  returnTo = NATIVE_OAUTH_CALLBACK_URI,
): string {
  const base = normalizeRelayBaseUrl(relayUrl);
  if (!base) throw new Error("Relay URL is required");
  return `${base}/api/v1/auth/oauth/${provider}/start?next=${encodeURIComponent(returnTo)}`;
}

export function parseOAuthCallbackUrl(callbackUrl: string): { code?: string; error?: string } {
  const raw = callbackUrl.trim();
  const hashIdx = raw.indexOf("#");
  const withoutHash = hashIdx >= 0 ? raw.slice(0, hashIdx) : raw;
  const fragment = hashIdx >= 0 ? raw.slice(hashIdx + 1) : "";
  const queryIdx = withoutHash.indexOf("?");
  const query = queryIdx >= 0 ? withoutHash.slice(queryIdx + 1) : "";
  const params = {
    ...parseQueryString(fragment),
    ...parseQueryString(query),
  };
  const code = params.oauth_code?.trim() || params.code?.trim();
  const error = params.oauth_error?.trim() || params.error_description?.trim() || params.error?.trim();
  return {
    ...(code ? { code } : {}),
    ...(error ? { error } : {}),
  };
}

export async function relayExchangeOAuthCodeDirect(
  relayUrl: string,
  code: string,
  fallbackDeviceName = "Pig Code",
): Promise<RelayAuthSession> {
  const raw = await relayFetchJson<RawAuthResponse>(relayUrl, "/api/v1/auth/oauth/exchange", {
    method: "POST",
    body: { code },
  });
  return parseAuthResponse(relayUrl, raw, fallbackDeviceName);
}

export function appendOAuthProviderHint(
  verificationUri: string,
  provider?: "google" | "github",
): string {
  if (!provider) return verificationUri;
  const separator = verificationUri.includes("?") ? "&" : "?";
  return `${verificationUri}${separator}provider=${provider}`;
}

function parseQueryString(query: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of query.split("&")) {
    if (!part) continue;
    const eq = part.indexOf("=");
    const rawKey = eq >= 0 ? part.slice(0, eq) : part;
    const rawVal = eq >= 0 ? part.slice(eq + 1) : "";
    try {
      const key = decodeURIComponent(rawKey.replace(/\+/g, " "));
      const val = decodeURIComponent(rawVal.replace(/\+/g, " "));
      out[key] = val;
    } catch {
      // Ignore malformed percent-encoding segments.
    }
  }
  return out;
}

/**
 * Parse an untrusted `pigcode://connect?...` deep link or pasted pairing string.
 * Callers MUST still ask for explicit user confirmation before connecting.
 */
export function parsePairingUri(raw: string): ParsedPairingTarget | null {
  const trimmed = raw.trim();
  if (!trimmed || /[\r\n\0]/.test(trimmed)) return null;
  const match = /^pigcode:\/\/connect\?(.+)$/i.exec(trimmed);
  if (!match) return null;
  const params = parseQueryString(match[1]);
  const mode = (params.mode ?? "").toLowerCase();
  if (mode === "lan") {
    const url = (params.url ?? "").trim();
    const token = (params.token ?? "").trim();
    if (!/^wss?:\/\/[^\s/]+(:\d+)?(\/.*)?$/i.test(url)) return null;
    if (token.length < 6) return null;
    const name = (params.name ?? "").trim() || url.replace(/^wss?:\/\//i, "").replace(/\/.*$/, "");
    return { mode: "lan", url, token, name };
  }
  if (mode === "relay") {
    const relayUrl = normalizeRelayBaseUrl(params.url ?? "");
    if (!/^https?:\/\/[^\s/]+/i.test(relayUrl)) return null;
    const code = (params.code ?? "").trim() || undefined;
    return { mode: "relay", relayUrl, ...(code ? { code } : {}) };
  }
  return null;
}
