import { SecureStorage } from "nsh-secure-storage";
import { rustBackend } from "nsh-secure-storage/rust";

export interface ConnectionSecrets {
  relaySessionToken?: string;
  lanTokens?: Record<string, string>;
}

/**
 * Thin wrapper over `nsh-secure-storage` (Keychain, AndroidKeyStore,
 * Windows Credential Manager, Linux Secret Service) with an automatic
 * in-memory fallback for headless tests or restricted hosts.
 */
export class SecretVault {
  private readonly store: SecureStorage;
  private readonly fallback = new Map<string, string>();
  private useFallback = false;

  constructor(options?: { memoryOnly?: boolean }) {
    if (options?.memoryOnly) {
      this.store = SecureStorage.memory();
      return;
    }
    try {
      this.store = new SecureStorage({
        backend: rustBackend,
        aOptions: { resetOnError: true },
        iOptions: { accountName: "pig-code" },
        mOptions: { accountName: "pig-code" },
      });
    } catch {
      this.store = SecureStorage.memory();
      this.useFallback = true;
    }
  }

  async readJson<T>(key: string): Promise<T | null> {
    try {
      const raw = this.useFallback
        ? (this.fallback.get(key) ?? null)
        : await this.store.read({ key });
      if (!raw) return null;
      return JSON.parse(raw) as T;
    } catch {
      const cached = this.fallback.get(key);
      if (!cached) return null;
      try {
        return JSON.parse(cached) as T;
      } catch {
        return null;
      }
    }
  }

  async writeJson<T>(key: string, value: T | null): Promise<void> {
    if (value === null) {
      this.fallback.delete(key);
      if (this.useFallback) return;
      try {
        await this.store.delete({ key });
      } catch {
        // Ignore unavailable platform secret store in headless environments.
      }
      return;
    }
    const serialized = JSON.stringify(value);
    this.fallback.set(key, serialized);
    if (this.useFallback) return;
    try {
      await this.store.write({ key, value: serialized });
    } catch {
      this.useFallback = true;
    }
  }
}

export function isEmptySecrets(secrets: ConnectionSecrets): boolean {
  const hasLan = Boolean(secrets.lanTokens && Object.keys(secrets.lanTokens).length > 0);
  return !secrets.relaySessionToken && !hasLan;
}
