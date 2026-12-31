import { effect, signal, type ViewRef } from "nsh";
import { t, type MessageKey } from "../../i18n";
import type { IconName } from "../icon";
import type { SettingsTarget } from "./settings-page";

export interface SettingsSearchTarget extends SettingsTarget {
  anchor?: string;
  expandDiagnostics?: boolean;
}

export interface SettingsFocusRequest {
  anchor: string;
  nonce: number;
}

/**
 * Tracks named section `ViewRef`s inside a settings page `<Scroll>`, smoothly
 * reveals the requested anchor via NSH's native `ViewRef.reveal()`, and briefly
 * highlights the card so the user's eye lands directly on the matched setting.
 */
export function createSettingsAnchors(focus: () => SettingsFocusRequest | null | undefined) {
  const refs = new Map<string, ViewRef>();
  const highlighted = signal<string | null>(null);
  let lastHandledNonce = 0;

  effect(() => {
    const req = focus();
    if (!req || req.nonce <= lastHandledNonce) return;
    lastHandledNonce = req.nonce;
    const anchor = req.anchor;
    let clearTimer: ReturnType<typeof setTimeout> | undefined;
    const revealNow = () => {
      const target = refs.get(anchor);
      if (!target) return false;
      try {
        target.reveal({ vertical: "center", animated: true });
      } catch {
        // Ignore reveal errors in headless tests or detached views.
      }
      highlighted.set(anchor);
      if (clearTimer !== undefined) clearTimeout(clearTimer);
      clearTimer = setTimeout(() => {
        if (highlighted() === anchor) highlighted.set(null);
      }, 1800);
      return true;
    };
    const retryTimer = setTimeout(() => {
      revealNow();
    }, 40);
    queueMicrotask(() => {
      if (revealNow()) clearTimeout(retryTimer);
    });
    return () => {
      clearTimeout(retryTimer);
      if (clearTimer !== undefined) clearTimeout(clearTimer);
    };
  });

  return {
    bind(anchor: string) {
      return (el: ViewRef | undefined) => {
        if (el) refs.set(anchor, el);
        else refs.delete(anchor);
      };
    },
    isHighlighted(anchor: string): boolean {
      return highlighted() === anchor;
    },
    cardClass(anchor: string, base = "rounded-xl border"): string {
      return `${base} ${highlighted() === anchor ? "border-primary bg-accent/20" : "border-border"}`;
    },
    rowClass(anchor: string, base: string): string {
      return highlighted() === anchor ? `${base} bg-accent/35` : base;
    },
  };
}

export interface SettingsSearchEntry {
  id: string;
  titleKey: MessageKey;
  descriptionKey?: MessageKey;
  pageTitleKey: MessageKey;
  tabTitleKey?: MessageKey;
  icon: IconName;
  target: SettingsSearchTarget;
  keywords: string;
}

export const SETTINGS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  {
    id: "language",
    titleKey: "settings.appearance.language.label",
    descriptionKey: "settings.appearance.language.description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "language" },
    keywords: "language locale i18n chinese english 语言 中文 英文 跟随系统",
  },
  {
    id: "ui-font",
    titleKey: "settings.appearance.fonts.ui",
    descriptionKey: "settings.appearance.fonts.ui_description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "ui-font" },
    keywords: "font ui typography family 字体 界面字体",
  },
  {
    id: "mono-font",
    titleKey: "settings.appearance.fonts.mono",
    descriptionKey: "settings.appearance.fonts.mono_description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "mono-font" },
    keywords: "mono monospace code terminal font 等宽字体 代码字体 终端字体",
  },
  {
    id: "font-scale",
    titleKey: "settings.appearance.display.font_scale",
    descriptionKey: "settings.appearance.display.font_scale_description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "font-scale" },
    keywords: "scale zoom size text font 缩放 字号 文字大小",
  },
  {
    id: "turn-fold",
    titleKey: "settings.appearance.display.turn_fold",
    descriptionKey: "settings.appearance.display.turn_fold_description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "turn-fold" },
    keywords: "turn fold compact timeline conversation chat 回合 折叠 时间线 对话过程",
  },
  {
    id: "close-behavior",
    titleKey: "settings.general.window.close_action_label",
    descriptionKey: "settings.general.window.close_action_description",
    pageTitleKey: "settings.nav.general",
    icon: "settings",
    target: { page: "general", anchor: "close-behavior" },
    keywords: "close window tray minimize quit background exit 关闭 窗口 托盘 最小化 退出 后台 状态栏",
  },
  {
    id: "archived-sessions",
    titleKey: "settings.general.archived.title",
    descriptionKey: "settings.general.archived.description",
    pageTitleKey: "settings.nav.archived",
    icon: "archive",
    target: { page: "archived" },
    keywords: "archive archived sessions threads restore unarchive delete clear 归档 已归档 会话 恢复 取消归档 清理 删除",
  },
  {
    id: "app-update",
    titleKey: "settings.general.updater.title",
    descriptionKey: "settings.general.updater.description",
    pageTitleKey: "settings.nav.general",
    icon: "download",
    target: { page: "general", anchor: "app-update" },
    keywords: "update upgrade version release client app desktop 客户端 更新 升级 检查更新 版本",
  },
  {
    id: "local-daemon",
    titleKey: "settings.general.daemon.title",
    descriptionKey: "settings.general.daemon.description",
    pageTitleKey: "settings.nav.general",
    icon: "server",
    target: { page: "general", anchor: "local-daemon" },
    keywords: "daemon server backend download update install pig-daemon 本地服务端 服务端 下载 更新 安装",
  },
  {
    id: "diagnostics-fps",
    titleKey: "settings.developer.show_fps.label",
    descriptionKey: "settings.developer.show_fps.description",
    pageTitleKey: "settings.nav.general",
    tabTitleKey: "settings.appearance.diagnostics.title",
    icon: "activity",
    target: { page: "general", anchor: "diagnostics-fps", expandDiagnostics: true },
    keywords: "fps hud performance frame rate diagnostics debug 帧率 性能 诊断 监控",
  },
  {
    id: "theme-mode",
    titleKey: "settings.appearance.mode.title",
    descriptionKey: "settings.appearance.mode.description",
    pageTitleKey: "settings.nav.appearance",
    icon: "palette",
    target: { page: "appearance", anchor: "theme-mode" },
    keywords: "theme palette dark light system color appearance 主题 配色 暗色 亮色 外观",
  },
  {
    id: "hero-effect",
    titleKey: "settings.appearance.hero_effect.title",
    descriptionKey: "settings.appearance.hero_effect.description",
    pageTitleKey: "settings.nav.appearance",
    icon: "sparkles",
    target: { page: "appearance", anchor: "hero-effect" },
    keywords: "hero wordmark shader chrome aurora glass matrix nebula 开屏 动效 极光 液态金属",
  },
  {
    id: "activity-motion",
    titleKey: "settings.appearance.activity_motion.title",
    descriptionKey: "settings.appearance.activity_motion.description",
    pageTitleKey: "settings.nav.appearance",
    icon: "sparkles",
    target: { page: "appearance", anchor: "activity-motion" },
    keywords: "motion orb beam animation thinking 运行动效 思考光球 流光 边框",
  },
  {
    id: "window-glass",
    titleKey: "settings.appearance.display.window_glass",
    descriptionKey: "settings.appearance.display.window_glass_description",
    pageTitleKey: "settings.nav.appearance",
    icon: "palette",
    target: { page: "appearance", anchor: "window-glass" },
    keywords: "window glass blur acrylic mica vibrancy material 毛玻璃 透明 材质 磨砂",
  },
  {
    id: "shortcuts",
    titleKey: "shortcuts.title",
    descriptionKey: "shortcuts.description",
    pageTitleKey: "settings.nav.shortcuts",
    icon: "keyboard",
    target: { page: "shortcuts" },
    keywords: "shortcut keybinding hotkey keyboard 快捷键 按键 热键 组合键",
  },
  {
    id: "models-providers",
    titleKey: "settings.models.title",
    descriptionKey: "settings.models.description",
    pageTitleKey: "settings.nav.models",
    icon: "cpu",
    target: { page: "models" },
    keywords: "model provider api key base url openai anthropic deepseek claude gemini 模型 供应商 密钥 接口",
  },
  {
    id: "usage-overview",
    titleKey: "settings.usage.title",
    descriptionKey: "settings.usage.description",
    pageTitleKey: "settings.nav.usage",
    icon: "activity",
    target: { page: "usage", usageTab: "providers" },
    keywords: "usage billing cost token quota balance cache 用量 费用 额度 余额 缓存 统计",
  },
  {
    id: "usage-logs",
    titleKey: "settings.usage.tab.logs",
    pageTitleKey: "settings.nav.usage",
    tabTitleKey: "settings.usage.tab.logs",
    icon: "activity",
    target: { page: "usage", usageTab: "logs", usageSessionId: null },
    keywords: "api logs request details trace ttft latency 请求明细 调用明细 日志 耗时",
  },
  {
    id: "code-mode",
    titleKey: "settings.developer.code_mode.title",
    descriptionKey: "settings.developer.code_mode.description",
    pageTitleKey: "settings.nav.tools",
    icon: "terminal",
    target: { page: "tools", anchor: "code-mode" },
    keywords: "code mode programmatic tool calling hybrid runcode 程序化 工具调用 代码模式",
  },
  {
    id: "lsp-intelligence",
    titleKey: "settings.developer.lsp.title",
    descriptionKey: "settings.developer.lsp.description",
    pageTitleKey: "settings.nav.tools",
    icon: "code",
    target: { page: "tools", anchor: "lsp-intelligence" },
    keywords: "lsp language server code intelligence definition references hover diagnostics rust-analyzer vtsls csharp roslyn pyright gopls clangd 语言服务器 代码智能 跳转 引用 诊断",
  },
  {
    id: "history-search",
    titleKey: "settings.developer.history_search.title",
    descriptionKey: "settings.developer.history_search.description",
    pageTitleKey: "settings.nav.tools",
    icon: "text-search",
    target: { page: "tools", anchor: "history-search" },
    keywords: "session history search transcript fts compaction past conversation 历史 上下文 搜索 会话 检索 压缩前",
  },
  {
    id: "browser-automation",
    titleKey: "settings.developer.browser.title",
    descriptionKey: "settings.developer.browser.description",
    pageTitleKey: "settings.nav.tools",
    icon: "terminal",
    target: { page: "tools", anchor: "browser-automation" },
    keywords: "browser cdp headless headed attach chrome edge executable 浏览器 自动化 调试地址",
  },
  {
    id: "desktop-control",
    titleKey: "settings.developer.desktop.title",
    descriptionKey: "settings.developer.desktop.description",
    pageTitleKey: "settings.nav.tools",
    icon: "terminal",
    target: { page: "tools", anchor: "desktop-control" },
    keywords: "desktop computer use gui apps allowlist denylist 桌面控制 应用 黑白名单",
  },
  {
    id: "bots",
    titleKey: "settings.bots.title",
    descriptionKey: "settings.bots.description",
    pageTitleKey: "settings.nav.bots",
    icon: "bot",
    target: { page: "bots" },
    keywords: "bot expert persona agent memory 分层记忆 专家 角色 助手",
  },
  {
    id: "subagents",
    titleKey: "settings.subagents.title",
    descriptionKey: "settings.subagents.description",
    pageTitleKey: "settings.nav.subagents",
    icon: "waypoints",
    target: { page: "subagents" },
    keywords: "subagent subagents agent profile explore general-purpose model override delegation 子智能体 子代理 专家 委派 模型覆盖",
  },
  {
    id: "mcp",
    titleKey: "settings.extensions.tab.mcp",
    pageTitleKey: "settings.nav.extensions",
    tabTitleKey: "settings.extensions.tab.mcp",
    icon: "sliders-horizontal",
    target: { page: "extensions", extensionsTab: "mcp" },
    keywords: "mcp model context protocol server stdio sse http 服务器 协议",
  },
  {
    id: "skills",
    titleKey: "settings.extensions.tab.skills",
    pageTitleKey: "settings.nav.extensions",
    tabTitleKey: "settings.extensions.tab.skills",
    icon: "sliders-horizontal",
    target: { page: "extensions", extensionsTab: "skills" },
    keywords: "skills skill workflow prompt 技能 工作流",
  },
  {
    id: "hooks",
    titleKey: "settings.hooks.title",
    descriptionKey: "settings.hooks.description",
    pageTitleKey: "settings.nav.extensions",
    tabTitleKey: "settings.extensions.tab.hooks",
    icon: "sliders-horizontal",
    target: { page: "extensions", extensionsTab: "hooks" },
    keywords: "hooks lifecycle shell pre_tool_use post_tool_use 生命周期 钩子",
  },
  {
    id: "plugins",
    titleKey: "settings.plugins.title",
    descriptionKey: "settings.plugins.description",
    pageTitleKey: "settings.nav.extensions",
    tabTitleKey: "settings.extensions.tab.plugins",
    icon: "sliders-horizontal",
    target: { page: "extensions", extensionsTab: "plugins" },
    keywords: "plugins extensions pigpkg signed install 插件 安装 管理",
  },
  {
    id: "marketplace",
    titleKey: "settings.extensions.tab.marketplace",
    pageTitleKey: "settings.nav.extensions",
    tabTitleKey: "settings.extensions.tab.marketplace",
    icon: "sliders-horizontal",
    target: { page: "extensions", extensionsTab: "marketplace" },
    keywords: "marketplace store registry browse 插件市场 商店",
  },
  {
    id: "sandbox",
    titleKey: "settings.developer.sandbox.label",
    descriptionKey: "settings.developer.sandbox.description",
    pageTitleKey: "settings.nav.security",
    tabTitleKey: "settings.security.tab.sandbox",
    icon: "shield-check",
    target: { page: "security", securityTab: "sandbox", anchor: "sandbox" },
    keywords: "sandbox os isolation network allowlist domain degraded 沙盒 沙箱 隔离 网络策略 域名白名单 降级",
  },
  {
    id: "guardian",
    titleKey: "settings.security.guardian.title",
    descriptionKey: "settings.security.guardian.description",
    pageTitleKey: "settings.nav.security",
    tabTitleKey: "settings.security.tab.sandbox",
    icon: "shield-check",
    target: { page: "security", securityTab: "sandbox", anchor: "guardian" },
    keywords: "guardian reviewer auto approve security 审批 审查器 自动审批 安全自治",
  },
  {
    id: "permissions",
    titleKey: "settings.security.permissions.title",
    descriptionKey: "settings.security.permissions.description",
    pageTitleKey: "settings.nav.security",
    tabTitleKey: "settings.security.tab.rules",
    icon: "shield-check",
    target: { page: "security", securityTab: "rules", anchor: "permissions" },
    keywords: "permissions permissions.toml allow deny rules 权限规则 放行 拦截",
  },
  {
    id: "deny-read",
    titleKey: "settings.security.deny_read.title",
    descriptionKey: "settings.security.deny_read.description",
    pageTitleKey: "settings.nav.security",
    tabTitleKey: "settings.security.tab.rules",
    icon: "shield-check",
    target: { page: "security", securityTab: "rules", anchor: "deny-read" },
    keywords: "deny read secrets glob path ignore 禁止读取 禁读 敏感路径 通配符",
  },
  {
    id: "trusted-projects",
    titleKey: "settings.security.trusted_projects.title",
    descriptionKey: "settings.security.trusted_projects.description",
    pageTitleKey: "settings.nav.security",
    tabTitleKey: "settings.security.tab.rules",
    icon: "shield-check",
    target: { page: "security", securityTab: "rules", anchor: "trusted-projects" },
    keywords: "trusted workspace project trust revoke 受信任 工作区 信任 撤销",
  },
  {
    id: "remote-devices",
    titleKey: "settings.hosts.tab.devices",
    pageTitleKey: "settings.nav.hosts",
    tabTitleKey: "settings.hosts.tab.devices",
    icon: "server",
    target: { page: "hosts", hostsTab: "devices" },
    keywords: "remote devices host ssh lan pairing 远程设备 主机 配对",
  },
  {
    id: "remote-sync",
    titleKey: "settings.remote.title",
    descriptionKey: "settings.remote.description",
    pageTitleKey: "settings.nav.hosts",
    tabTitleKey: "settings.hosts.tab.sync",
    icon: "server",
    target: { page: "hosts", hostsTab: "sync" },
    keywords: "remote control relay sync account login lan qr 远程控制 账号 同步 中继 局域网",
  },
];

export function formatSettingsBreadcrumb(entry: SettingsSearchEntry): string {
  const page = t(entry.pageTitleKey);
  if (!entry.tabTitleKey) return page;
  const tab = t(entry.tabTitleKey);
  return tab === page ? page : `${page} › ${tab}`;
}

export function searchSettingsEntries(rawQuery: string): SettingsSearchEntry[] {
  const tokens = rawQuery
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  if (tokens.length === 0) return [];

  const scored: { entry: SettingsSearchEntry; score: number }[] = [];
  for (const entry of SETTINGS_SEARCH_ENTRIES) {
    const title = t(entry.titleKey).toLowerCase();
    const page = t(entry.pageTitleKey).toLowerCase();
    const tab = entry.tabTitleKey ? t(entry.tabTitleKey).toLowerCase() : "";
    const description = entry.descriptionKey ? t(entry.descriptionKey).toLowerCase() : "";
    const keywords = entry.keywords.toLowerCase();
    const haystack = `${title} ${page} ${tab} ${description} ${keywords}`;

    if (!tokens.every((token) => haystack.includes(token))) continue;

    let score = 0;
    for (const token of tokens) {
      if (title === token) score += 100;
      else if (title.startsWith(token)) score += 60;
      else if (title.includes(token)) score += 40;
      else if (tab.includes(token) || page.includes(token)) score += 20;
      else if (keywords.includes(token)) score += 15;
      else score += 5;
    }
    scored.push({ entry, score });
  }

  scored.sort((a, b) => b.score - a.score);
  return scored.map((item) => item.entry);
}
