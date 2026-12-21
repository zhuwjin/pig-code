import { expect, open, test } from "nsh/test";
import {
  isPureUiExtensionPackage,
  localizedMarketplaceDescription,
  marketplaceAction,
  matchesMarketplaceQuery,
} from "../app/components/settings/marketplace";
import type { PluginMarketplacePackage, PluginPackageInfo } from "../app/protocol";

const catalogPackage: PluginMarketplacePackage = {
  id: "com.example.moon",
  name: "Moon",
  version: "1.2.0",
  directory: "packages/com.example.moon",
  description: { en: "English description", "zh-CN": "中文描述" },
  digest: "sha256:aaaa",
  files: [],
};

function installed(digest: string, enabled = true): PluginPackageInfo {
  return {
    id: catalogPackage.id,
    name: catalogPackage.name,
    version: catalogPackage.version,
    digest,
    root: "/plugins/moon",
    source: "user",
    enabled,
    capabilities: [],
    contributions: {},
  };
}

test("distinguishes installed, updating and installing marketplace packages", () => {
  expect(marketplaceAction(installed("sha256:aaaa"), catalogPackage.digest, false)).toBe("installed");
  expect(marketplaceAction(installed("aaaa"), catalogPackage.digest, false)).toBe("installed");
  expect(marketplaceAction(installed("sha256:bbbb"), catalogPackage.digest, false)).toBe("update");
  expect(marketplaceAction(installed("bbbb"), catalogPackage.digest, false)).toBe("update");
  expect(marketplaceAction(installed("sha256:bbbb"), catalogPackage.digest, true)).toBe("installing");
  expect(marketplaceAction(undefined, catalogPackage.digest, false)).toBe("install");
});

test("uses the localized marketplace description with English and fallbacks", () => {
  expect(localizedMarketplaceDescription(catalogPackage, "zh-CN")).toBe("中文描述");
  expect(localizedMarketplaceDescription(catalogPackage, "en")).toBe("English description");
  expect(localizedMarketplaceDescription({ ...catalogPackage, description: {} }, "zh-CN")).toBe(catalogPackage.id);
});

test("detects pure UI extension packages separately from server .pigpkg packages", () => {
  expect(isPureUiExtensionPackage(catalogPackage)).toBe(false);
  expect(
    isPureUiExtensionPackage({
      ...catalogPackage,
      id: "com.pigcode.ext.token-stats",
      files: [{ path: "token-stats-1.0.0-build1.nshpkg", size: 77602, sha256: "abc" }],
      ui_extensions: {
        desktop: {
          id: "com.pigcode.ext.token-stats",
          api: "1.0",
          feedUrl: "https://example.com/latest.json",
        },
      },
    }),
  ).toBe(true);
  expect(
    isPureUiExtensionPackage({
      ...catalogPackage,
      files: [{ path: "hybrid-1.0.0.pigpkg", size: 1024, sha256: "def" }],
      ui_extensions: {
        desktop: {
          id: "com.pigcode.ext.hybrid",
          api: "1.0",
        },
      },
    }),
  ).toBe(false);
});

test("filters marketplace packages by name, id, localized description, and kind", () => {
  expect(matchesMarketplaceQuery(catalogPackage, "", "zh-CN")).toBe(true);
  expect(matchesMarketplaceQuery(catalogPackage, "moon", "zh-CN")).toBe(true);
  expect(matchesMarketplaceQuery(catalogPackage, "com.example", "zh-CN")).toBe(true);
  expect(matchesMarketplaceQuery(catalogPackage, "中文描述", "zh-CN")).toBe(true);
  expect(matchesMarketplaceQuery(catalogPackage, "english", "zh-CN")).toBe(true);
  expect(matchesMarketplaceQuery(catalogPackage, "nonexistent", "zh-CN")).toBe(false);
});

test("loads the built-in official marketplace without network in selftest", async () => {
  const app = await open("./App.selftest.tsx", {
    network: "live",
    platform: "macos",
    locale: "zh-CN",
    width: 1280,
    height: 800,
  });
  await app.press("id:settings-open");
  await app.press("id:settings-extensions");
  await app.waitFor("id:extensions-tab-marketplace");
  await app.press("id:extensions-tab-marketplace");
  await app.waitFor("id:plugin-marketplace-page");
  await app.waitFor("id:marketplace-no-packages", { timeout: 10000 });
  expect(app.count("id:marketplace-search-input")).toBe(1);
  expect(app.count("id:marketplace-manage-open")).toBe(1);
  expect(app.count("id:marketplace-url-input")).toBe(0);
  expect(app.texts()).toContain("pig-code-plugins");

  await app.press("id:marketplace-manage-open");
  await app.waitFor("id:marketplace-manage-dialog");
  expect(app.count("id:marketplace-source-official")).toBe(1);
  expect(app.count("id:marketplace-remove-official")).toBe(0);
  expect(app.texts()).toContain("sha256:d51366b52f5ece07b47e58b66c37190802bd34965ac6cf43306d0fd21c6fd1c6");
  expect(app.count("id:marketplace-url-input")).toBe(1);
  await app.press("id:marketplace-manage-close");
  await app.waitFor("id:marketplace-manage-dialog", { state: "gone" });
  expect(app.count("id:plugin-package-path")).toBe(0);

  await app.press("id:extensions-tab-plugins");
  await app.waitFor("id:plugin-manager-page");
  expect(app.count("id:plugin-manual-install-open")).toBe(1);
  expect(app.count("id:plugin-package-path")).toBe(0);
  expect(app.count("id:market-refresh")).toBe(0);

  await app.press("id:plugin-manual-install-open");
  await app.waitFor("id:plugin-manual-install-dialog");
  expect(app.count("id:plugin-package-path")).toBe(1);
  expect(app.count("id:plugin-root-path")).toBe(1);
  expect(app.count("id:plugin-package-browse")).toBe(1);
  expect(app.count("id:plugin-root-browse")).toBe(1);
  await app.press("id:plugin-install-cancel");
  await app.waitFor("id:plugin-manual-install-dialog", { state: "gone" });
});
