import {
  Clipboard,
  Scroll,
  Text,
  View,
  computed,
  effect,
  reduceMotion,
  signal,
  token,
  type InputRef,
} from "nsh";
import {
  Button,
  Editor,
  Input,
  Menu,
  MenuItem,
  MenuSeparator,
  ResizablePanel,
  ResizablePanelGroup,
  Tooltip,
  Tree,
  type TreeEntry,
} from "nsh/base";
import { pathParts } from "../conversation";
import type { DirectoryEntry } from "../daemon-client";
import { openLocalPath, revealLocalPath } from "../desktop-paths";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { Icon } from "./icon";
import {
  buildGitStatusMaps,
  buildWorkspaceTreeItems,
  fileIconName,
  filterLoadedEntries,
  gitBadgeLetter,
  isBinaryPreviewContent,
  isMutedDirectory,
  joinWorkspacePath,
  normalizeSlashPath,
  toRelativeWorkspacePath,
  type GitBadgeKind,
} from "./workspace-files-helpers";

const HANDLE_THUMB =
  "h-6 w-[3px] rounded-full bg-muted-foreground opacity-0 group-hover:opacity-40 group-active:opacity-70 transition";

function ActionTooltip(props: { label: string }) {
  return (
    <Tooltip delay={250} class="max-w-72 rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
      <Text class="text-xs text-foreground">{props.label}</Text>
    </Tooltip>
  );
}

function gitStatusColor(kind: GitBadgeKind): string {
  switch (kind) {
    case "modified":
    case "renamed":
      return token("warning");
    case "added":
    case "untracked":
      return token("success");
    case "deleted":
      return token("destructive");
  }
}

export function WorkspaceFilesPanel(
  props: UiContext & {
    cwd: string;
    remoteDeviceId?: string | null;
  },
) {
  const targetCwd = () => props.cwd.trim() || props.store.cwd();
  const targetRemoteDeviceId = () => props.remoteDeviceId ?? null;
  const workspaceLabel = () => pathParts(targetCwd()).name || targetCwd();

  const resolvedRoot = signal(targetCwd());
  const entriesByDir = signal<Record<string, DirectoryEntry[]>>({});
  const expandedDirs = signal<string[]>([]);
  const loadingDirs = signal<Record<string, boolean>>({});
  const rootError = signal("");
  const showHidden = signal(true);
  const panelWidth = signal(0);
  const treeWidth = signal(190);
  const maxTreeWidth = () => {
    const total = panelWidth();
    if (total <= 0) return 380;
    return Math.min(380, Math.max(120, Math.floor(total - 142)));
  };
  const effectiveTreeWidth = () => Math.min(treeWidth(), maxTreeWidth());
  const rootMenuOpen = signal(false);

  const searchQuery = signal("");
  let searchInputRef: InputRef | null = null;

  const selectedTreeId = signal<string | null>(null);
  const previewPath = signal<string | null>(null);
  const previewContent = signal("");
  const previewTruncated = signal(false);
  const previewLoading = signal(false);
  const previewError = signal("");
  const copiedFeedback = signal(false);
  const quotedFeedback = signal(false);

  let loadEpoch = 0;
  let previewEpoch = 0;
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let quoteTimer: ReturnType<typeof setTimeout> | undefined;

  const isActiveWorkspace = () =>
    normalizeSlashPath(targetCwd()).toLowerCase() ===
      normalizeSlashPath(props.store.cwd()).toLowerCase() &&
    (targetRemoteDeviceId() ?? null) === (props.store.remoteDeviceId() ?? null);

  const gitMaps = computed(() => {
    if (!isActiveWorkspace()) {
      return { files: new Map<string, GitBadgeKind>(), dirs: new Map<string, GitBadgeKind>() };
    }
    const status = props.store.gitStatus();
    const changes = status ? [...status.unstaged, ...status.staged] : [];
    return buildGitStatusMaps(changes);
  });

  const entryById = computed(() => {
    const map = new Map<string, DirectoryEntry>();
    for (const list of Object.values(entriesByDir())) {
      for (const entry of list) {
        map.set(entry.path, entry);
      }
    }
    return map;
  });

  const treeItems = computed(() =>
    buildWorkspaceTreeItems(resolvedRoot(), entriesByDir(), showHidden()),
  );

  const loadDirectory = async (dirPath: string, isRoot = false) => {
    const epoch = loadEpoch;
    loadingDirs.update((prev) => ({ ...prev, [dirPath]: true }));
    if (isRoot) rootError.set("");
    try {
      const listing = await props.store.listDirectory(
        dirPath,
        targetRemoteDeviceId(),
        true,
      );
      if (epoch !== loadEpoch) return;
      const canonicalDir = isRoot ? listing.path || dirPath : dirPath;
      if (isRoot && canonicalDir !== resolvedRoot()) {
        resolvedRoot.set(canonicalDir);
      }
      entriesByDir.update((prev) => ({
        ...prev,
        [canonicalDir]: listing.entries,
        ...(canonicalDir !== dirPath ? { [dirPath]: listing.entries } : {}),
      }));
    } catch (cause) {
      if (epoch !== loadEpoch) return;
      if (isRoot) {
        rootError.set(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (epoch === loadEpoch) {
        loadingDirs.update((prev) => {
          if (!prev[dirPath]) return prev;
          const next = { ...prev };
          delete next[dirPath];
          return next;
        });
      }
    }
  };

  const ensureDirLoaded = (dirPath: string) => {
    if (entriesByDir()[dirPath] !== undefined || loadingDirs()[dirPath]) return;
    void loadDirectory(dirPath, false);
  };

  const openPreviewFile = (fullPath: string) => {
    const normalized = fullPath.trim();
    if (!normalized) return;
    selectedTreeId.set(normalized);
    previewPath.set(normalized);
    previewLoading.set(true);
    previewError.set("");
    previewTruncated.set(false);
    const epoch = ++previewEpoch;
    void props.store
      .readFile(normalized, resolvedRoot(), targetRemoteDeviceId())
      .then(
        (result) => {
          if (epoch !== previewEpoch) return;
          previewContent.set(result.content);
          previewTruncated.set(result.truncated);
          previewError.set("");
          previewLoading.set(false);
        },
        (cause) => {
          if (epoch !== previewEpoch) return;
          previewContent.set("");
          previewTruncated.set(false);
          previewError.set(cause instanceof Error ? cause.message : String(cause));
          previewLoading.set(false);
        },
      );
  };

  const refreshAll = () => {
    loadEpoch += 1;
    const root = resolvedRoot() || targetCwd();
    const expandedSnapshot = [...expandedDirs()];
    entriesByDir.set({});
    loadingDirs.set({});
    if (isActiveWorkspace()) {
      props.store.refreshGitStatus();
    }
    void loadDirectory(root, true);
    for (const dir of expandedSnapshot) {
      if (dir !== root) {
        void loadDirectory(dir, false);
      }
    }
    const currentFile = previewPath();
    if (currentFile) {
      openPreviewFile(currentFile);
    }
  };

  // Reset and load root directory whenever target workspace changes.
  effect(() => {
    const cwd = targetCwd();
    const remote = targetRemoteDeviceId();
    void remote;
    const epoch = ++loadEpoch;
    previewEpoch += 1;
    queueMicrotask(() => {
      if (epoch !== loadEpoch) return;
      resolvedRoot.set(cwd);
      entriesByDir.set({});
      expandedDirs.set([]);
      loadingDirs.set({});
      rootError.set("");
      searchQuery.set("");
      selectedTreeId.set(null);
      previewPath.set(null);
      previewContent.set("");
      previewTruncated.set(false);
      previewError.set("");
      previewLoading.set(false);
      if (cwd) {
        void loadDirectory(cwd, true);
      }
    });
  });

  // Trigger daemon-side deep workspace search when the filter input has text.
  effect(() => {
    const q = searchQuery().trim();
    const cwd = targetCwd();
    const remote = targetRemoteDeviceId();
    if (!q || !cwd) return;
    const timer = setTimeout(() => {
      props.store.searchFiles(q, cwd, remote);
    }, 100);
    return () => clearTimeout(timer);
  });

  const searchResults = computed(() => {
    const q = searchQuery().trim();
    if (!q) return [];
    const daemonState = props.store.fileSearchResults();
    const daemonMatches =
      daemonState.query.trim().toLowerCase() === q.toLowerCase()
        ? daemonState.results
        : [];
    if (daemonMatches.length > 0) {
      return showHidden()
        ? daemonMatches
        : daemonMatches.filter((rel) =>
            !rel.split(/[\\/]/).some((seg) => seg.startsWith(".")),
          );
    }
    return filterLoadedEntries(resolvedRoot(), entriesByDir(), q, showHidden());
  });

  const previewRelativePath = () => {
    const current = previewPath();
    if (!current) return "";
    return toRelativeWorkspacePath(resolvedRoot(), current) || current;
  };

  const previewIsBinary = () => {
    const current = previewPath();
    if (!current || previewLoading() || previewError()) return false;
    return isBinaryPreviewContent(current, previewContent());
  };

  const copyTextWithFeedback = (text: string) => {
    void Clipboard.writeText(text);
    copiedFeedback.set(true);
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => copiedFeedback.set(false), 1200);
  };

  const quotePreviewFile = () => {
    const rel = previewRelativePath();
    if (!rel) return;
    props.store.addDraftFile(rel);
    quotedFeedback.set(true);
    if (quoteTimer) clearTimeout(quoteTimer);
    quoteTimer = setTimeout(() => quotedFeedback.set(false), 1200);
  };

  const renderTreeRow = (item: TreeEntry) => {
    const rel = toRelativeWorkspacePath(resolvedRoot(), item.id);
    const isDir = item.folder;
    const statusKind = () => (isDir ? gitMaps().dirs.get(rel) : gitMaps().files.get(rel));
    const isExpanded = () => expandedDirs().includes(item.id);
    const isLoading = () => Boolean(loadingDirs()[item.id]);
    const isDimmed = isDir && isMutedDirectory(item.label);

    return (
      <View
        testID={`workspace-file-row-${rel || item.label}`}
        class="min-w-0 flex-1 flex-row items-center gap-1.5"
        style={{ paddingLeft: item.depth * 14 }}
      >
        <If when={isDir}>
          <View class="h-4 w-3.5 shrink-0 items-center justify-center">
            <Icon
              name="chevron-right"
              size={12}
              color={token("muted-foreground")}
              class={isExpanded() ? "rotate-90" : ""}
            />
          </View>
        </If>
        <If when={!isDir}>
          <View class="h-4 w-3.5 shrink-0 items-center justify-center">
            <Icon
              name={fileIconName(item.label)}
              size={13}
              color={statusKind() ? gitStatusColor(statusKind()!) : token("muted-foreground")}
            />
          </View>
        </If>
        <Text
          style={{
            numberOfLines: 1,
            ...(statusKind() && !isDimmed ? { color: gitStatusColor(statusKind()!) } : {}),
          }}
          class={`min-w-0 flex-1 text-xs ${
            isDimmed ? "text-muted-foreground/60" : "text-foreground"
          }`}
        >
          {item.label}
        </Text>
        <If when={isLoading()}>
          <Text class="shrink-0 text-[10px] text-muted-foreground">…</Text>
        </If>
        <If when={!isLoading() && Boolean(statusKind())}>
          <If when={isDir}>
            <View
              class="mr-1 h-1.5 w-1.5 shrink-0 rounded-full"
              style={{ backgroundColor: gitStatusColor(statusKind()!) }}
            />
          </If>
          <If when={!isDir}>
            <Text
              class="mr-0.5 shrink-0 font-mono text-[10px] font-semibold"
              style={{ color: gitStatusColor(statusKind()!) }}
            >
              {gitBadgeLetter(statusKind()!)}
            </Text>
          </If>
        </If>
      </View>
    );
  };

  return (
    <View
      testID="workspace-files-panel"
      class="min-h-0 min-w-0 flex-1 overflow-hidden bg-background"
      onLayout={({ bounds }) => {
        if (bounds.size.width > 0) panelWidth.set(bounds.size.width);
      }}
    >
      <View class="h-9 shrink-0 flex-row items-center gap-2 border-b border-border px-3">
        <Icon name="folder" size={14} color={token("muted-foreground")} />
        <Text class="text-xs font-medium text-foreground">
          {t("right_panel.files.title")}
        </Text>
        <Text
          style={{ numberOfLines: 1 }}
          class="min-w-0 flex-1 font-mono text-[11px] text-muted-foreground"
        >
          {resolvedRoot()}
        </Text>
      </View>

      <ResizablePanelGroup
        class="min-h-0 flex-1"
        handleClass="w-px bg-border"
        handleThumbClass={HANDLE_THUMB}
        handleAccessibilityLabel={t("right_panel.files.resize_tree")}
      >
        <ResizablePanel
          fixed
          size={effectiveTreeWidth()}
          minSize={120}
          maxSize={maxTreeWidth()}
          onResize={({ size }) => treeWidth.set(size)}
        >
          <View class="min-h-0 min-w-0 flex-1 overflow-hidden bg-background">
            <View class="shrink-0 gap-2 border-b border-border/60 p-2">
              <View class="h-8 flex-row items-center gap-1.5 rounded-lg border border-border bg-muted/30 px-2.5">
                <Icon name="search" size={13} color={token("muted-foreground")} />
                <Input
                  ref={(el) => {
                    searchInputRef = el;
                  }}
                  testID="workspace-files-search"
                  value={searchQuery()}
                  placeholder={t("right_panel.files.search_placeholder")}
                  autoCorrect={false}
                  onChange={({ value }) => searchQuery.set(value)}
                  class="min-w-0 flex-1 px-0 py-0 text-xs text-foreground placeholder:text-muted-foreground"
                />
                <If when={searchQuery().length > 0}>
                  <Button
                    testID="workspace-files-search-clear"
                    accessibilityLabel={t("search.clear_label")}
                    class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-accent"
                    onPress={() => {
                      searchQuery.set("");
                      searchInputRef?.focus();
                    }}
                  >
                    <Icon name="x" size={11} color={token("muted-foreground")} />
                  </Button>
                </If>
              </View>

              <View class="flex-row items-center gap-1 px-1">
                <Text
                  testID="workspace-files-root-name"
                  style={{ numberOfLines: 1 }}
                  class="min-w-0 flex-1 text-xs font-medium text-muted-foreground"
                >
                  {workspaceLabel()}
                </Text>
                <Menu
                  open={rootMenuOpen()}
                  onOpenChange={({ open }) => rootMenuOpen.set(open)}
                  placement="bottom"
                  align="end"
                  {...popupGlassProps("menu")}
                  popupClass={`w-48 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                  trigger={
                    <View
                      role="button"
                      testID="workspace-files-more"
                      accessibilityLabel={t("right_panel.files.more_actions")}
                      tooltip={<ActionTooltip label={t("right_panel.files.more_actions")} />}
                      class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent"
                    >
                      <Icon name="ellipsis" size={13} color={token("muted-foreground")} />
                    </View>
                  }
                >
                  <MenuItem
                    testID="workspace-files-toggle-hidden"
                    class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                    onSelect={() => {
                      rootMenuOpen.set(false);
                      showHidden.update((v) => !v);
                    }}
                  >
                    <Icon
                      name={showHidden() ? "eye-off" : "eye"}
                      size={13}
                      color={token("muted-foreground")}
                    />
                    <Text class="flex-1 text-xs text-foreground">
                      {t(
                        showHidden()
                          ? "right_panel.files.hide_hidden"
                          : "right_panel.files.show_hidden",
                      )}
                    </Text>
                  </MenuItem>
                  <MenuSeparator class="my-0.5 h-px bg-border" />
                  <MenuItem
                    testID="workspace-files-copy-root"
                    class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                    onSelect={() => {
                      rootMenuOpen.set(false);
                      copyTextWithFeedback(resolvedRoot());
                    }}
                  >
                    <Icon name="copy" size={13} color={token("muted-foreground")} />
                    <Text class="flex-1 text-xs text-foreground">{t("sidebar.copy_path")}</Text>
                  </MenuItem>
                  <If when={!targetRemoteDeviceId()}>
                    <MenuItem
                      testID="workspace-files-reveal-root"
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        rootMenuOpen.set(false);
                        void revealLocalPath(resolvedRoot());
                      }}
                    >
                      <Icon name="folder-open" size={13} color={token("muted-foreground")} />
                      <Text class="flex-1 text-xs text-foreground">
                        {t("sidebar.reveal_in_file_manager")}
                      </Text>
                    </MenuItem>
                  </If>
                </Menu>
                <Button
                  testID="workspace-files-collapse-all"
                  accessibilityLabel={t("right_panel.files.collapse_all")}
                  tooltip={<ActionTooltip label={t("right_panel.files.collapse_all")} />}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent"
                  onPress={() => expandedDirs.set([])}
                >
                  <Icon name="chevrons-down-up" size={13} color={token("muted-foreground")} />
                </Button>
                <Button
                  testID="workspace-files-refresh"
                  accessibilityLabel={t("right_panel.files.refresh")}
                  tooltip={<ActionTooltip label={t("right_panel.files.refresh")} />}
                  class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent"
                  onPress={refreshAll}
                >
                  <Icon name="refresh-cw" size={12} color={token("muted-foreground")} />
                </Button>
              </View>
            </View>

            <If when={Boolean(rootError())}>
              <View class="gap-2 p-4">
                <Text class="text-xs text-destructive">{rootError()}</Text>
                <Button
                  testID="workspace-files-retry"
                  class="h-7 self-start items-center justify-center rounded-(--radius) border border-border px-2.5 hover:bg-accent"
                  onPress={refreshAll}
                >
                  <Text class="text-xs text-foreground">{t("right_panel.files.refresh")}</Text>
                </Button>
              </View>
            </If>

            <If when={!rootError() && searchQuery().trim().length > 0}>
              <Scroll
                testID="workspace-files-search-results"
                class="min-h-0 flex-1"
                fadingEdgeLength={{ start: 6, end: 12 }}
              >
                <View class="gap-0.5 p-1.5">
                  <If when={searchResults().length === 0}>
                    <Text class="px-2 py-4 text-center text-xs text-muted-foreground">
                      {t("right_panel.files.no_matches")}
                    </Text>
                  </If>
                  <Each of={searchResults()} key={(rel) => rel}>
                    {(rel) => {
                      const parts = () => pathParts(rel());
                      const fullPath = () => joinWorkspacePath(resolvedRoot(), rel());
                      const isSelected = () => previewPath() === fullPath();
                      const statusKind = () =>
                        gitMaps().files.get(normalizeSlashPath(rel()).replace(/^\/+/, ""));
                      return (
                        <Button
                          testID={`workspace-files-search-hit-${rel()}`}
                          class={`flex-row items-center gap-1.5 rounded-(--radius) px-2 py-1.5 ${
                            isSelected() ? "bg-accent" : "hover:bg-accent/60"
                          }`}
                          onPress={() => openPreviewFile(fullPath())}
                        >
                          <Icon
                            name={fileIconName(parts().name)}
                            size={13}
                            color={
                              statusKind() ? gitStatusColor(statusKind()!) : token("muted-foreground")
                            }
                          />
                          <View class="min-w-0 flex-1">
                            <Text
                              style={{
                                numberOfLines: 1,
                                ...(statusKind() ? { color: gitStatusColor(statusKind()!) } : {}),
                              }}
                              class="text-xs text-foreground"
                            >
                              {parts().name}
                            </Text>
                            <If when={Boolean(parts().directory)}>
                              <Text
                                style={{ numberOfLines: 1 }}
                                class="font-mono text-[10px] text-muted-foreground"
                              >
                                {parts().directory}
                              </Text>
                            </If>
                          </View>
                          <If when={Boolean(statusKind())}>
                            <Text
                              class="shrink-0 font-mono text-[10px] font-semibold"
                              style={{ color: gitStatusColor(statusKind()!) }}
                            >
                              {gitBadgeLetter(statusKind()!)}
                            </Text>
                          </If>
                        </Button>
                      );
                    }}
                  </Each>
                </View>
              </Scroll>
            </If>

            <If when={!rootError() && searchQuery().trim().length === 0}>
              <Tree
                testID="workspace-files-tree"
                items={treeItems()}
                expanded={expandedDirs()}
                selected={selectedTreeId()}
                reveal={!reduceMotion()}
                accessibilityLabel={t("right_panel.files.tree_label")}
                class="min-h-0 flex-1"
                listClass="px-1.5 py-1"
                itemClass="group flex-row items-center rounded-(--radius) px-1.5 py-1 hover:bg-accent/60 selected:bg-accent"
                onExpandedChange={({ expanded }) => {
                  expandedDirs.set(expanded);
                  for (const dir of expanded) {
                    ensureDirLoaded(dir);
                  }
                }}
                onExpand={({ id }) => {
                  ensureDirLoaded(id);
                }}
                onSelectedChange={({ selected }) => {
                  selectedTreeId.set(selected);
                }}
                onItemPress={({ id }) => {
                  const entry = entryById().get(id);
                  if (entry && !entry.is_dir) {
                    openPreviewFile(entry.path);
                  }
                }}
                onAction={({ id }) => {
                  const entry = entryById().get(id);
                  if (entry && !entry.is_dir) {
                    openPreviewFile(entry.path);
                  }
                }}
                renderItem={renderTreeRow}
                empty={
                  <View class="items-center justify-center px-3 py-8">
                    <Text class="text-xs text-muted-foreground">
                      {loadingDirs()[resolvedRoot()]
                        ? t("right_panel.files.loading")
                        : t("right_panel.files.empty_dir")}
                    </Text>
                  </View>
                }
              />
            </If>
          </View>
        </ResizablePanel>

        <ResizablePanel minSize={140}>
          <View testID="workspace-files-preview" class="min-h-0 min-w-0 flex-1 overflow-hidden bg-background">
            <If when={!previewPath()}>
              <View
                testID="workspace-files-empty-selection"
                class="flex-1 items-center justify-center gap-2.5 p-6"
              >
                <Icon name="folder" size={28} color={token("muted-foreground")} class="opacity-60" />
                <Text class="text-xs text-muted-foreground">
                  {t("right_panel.files.empty_selection")}
                </Text>
              </View>
            </If>

            <If when={Boolean(previewPath())}>
              <View class="h-9 shrink-0 flex-row items-center gap-1.5 border-b border-border px-3">
                <Icon
                  name={fileIconName(pathParts(previewRelativePath()).name)}
                  size={13}
                  color={token("muted-foreground")}
                />
                <Text
                  testID="workspace-files-preview-path"
                  style={{ numberOfLines: 1, userSelect: "text" }}
                  class="min-w-0 flex-1 font-mono text-xs text-foreground"
                >
                  {previewRelativePath()}
                </Text>
                <If when={previewTruncated()}>
                  <Text class="shrink-0 text-[11px] text-warning">
                    {t("right_panel.first_2mb")}
                  </Text>
                </If>
                <Button
                  testID="workspace-files-quote"
                  accessibilityLabel={t("right_panel.files.quote_file")}
                  tooltip={<ActionTooltip label={t("right_panel.files.quote_file")} />}
                  class="h-6 shrink-0 flex-row items-center justify-center gap-1 rounded px-1.5 hover:bg-accent"
                  onPress={quotePreviewFile}
                >
                  <Icon name="at-sign" size={12} color={token("muted-foreground")} />
                  <If when={quotedFeedback()}>
                    <Text class="text-[10px] text-primary">{t("right_panel.files.quoted")}</Text>
                  </If>
                </Button>
                <Button
                  testID="workspace-files-copy-path"
                  accessibilityLabel={t("sidebar.copy_path")}
                  tooltip={<ActionTooltip label={t("sidebar.copy_path")} />}
                  class="h-6 shrink-0 flex-row items-center justify-center gap-1 rounded px-1.5 hover:bg-accent"
                  onPress={() => copyTextWithFeedback(previewRelativePath())}
                >
                  <Icon name="copy" size={12} color={token("muted-foreground")} />
                  <If when={copiedFeedback()}>
                    <Text class="text-[10px] text-primary">{t("right_panel.files.copied")}</Text>
                  </If>
                </Button>
                <If when={!targetRemoteDeviceId()}>
                  <Button
                    testID="workspace-files-reveal-file"
                    accessibilityLabel={t("sidebar.reveal_in_file_manager")}
                    tooltip={<ActionTooltip label={t("sidebar.reveal_in_file_manager")} />}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent"
                    onPress={() => void revealLocalPath(previewPath()!)}
                  >
                    <Icon name="folder-open" size={12} color={token("muted-foreground")} />
                  </Button>
                  <Button
                    testID="workspace-files-open-external"
                    accessibilityLabel={t("right_panel.files.open_in_default_app")}
                    tooltip={<ActionTooltip label={t("right_panel.files.open_in_default_app")} />}
                    class="h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-accent"
                    onPress={() => void openLocalPath(previewPath()!)}
                  >
                    <Icon name="external-link" size={12} color={token("muted-foreground")} />
                  </Button>
                </If>
              </View>

              <If when={previewLoading()}>
                <View class="flex-1 items-center justify-center p-6">
                  <Text class="text-xs text-muted-foreground">
                    {t("right_panel.files.loading")}
                  </Text>
                </View>
              </If>

              <If when={!previewLoading() && Boolean(previewError())}>
                <View class="flex-1 items-center justify-center p-6">
                  <Text style={{ userSelect: "text" }} class="text-center text-xs text-destructive">
                    {previewError()}
                  </Text>
                </View>
              </If>

              <If when={!previewLoading() && !previewError() && previewIsBinary()}>
                <View class="flex-1 items-center justify-center gap-3 p-6">
                  <Icon name="file" size={24} color={token("muted-foreground")} class="opacity-60" />
                  <Text class="text-xs text-muted-foreground">
                    {t("right_panel.files.binary_preview")}
                  </Text>
                  <If when={!targetRemoteDeviceId()}>
                    <Button
                      testID="workspace-files-binary-open"
                      class="h-8 shrink-0 items-center justify-center rounded-(--radius) border border-border px-3 hover:bg-accent"
                      onPress={() => void openLocalPath(previewPath()!)}
                    >
                      <Text class="text-xs text-foreground">{t("right_panel.files.open_in_default_app")}</Text>
                    </Button>
                  </If>
                </View>
              </If>

              <If when={!previewLoading() && !previewError() && !previewIsBinary()}>
                <Editor
                  testID="workspace-files-editor"
                  value={previewContent()}
                  language={previewPath()!}
                  readOnly
                  softWrap={false}
                  lineNumbers
                  class="min-h-0 flex-1"
                />
              </If>
            </If>
          </View>
        </ResizablePanel>
      </ResizablePanelGroup>
    </View>
  );
}
