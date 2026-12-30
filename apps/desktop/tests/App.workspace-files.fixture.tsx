import { mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { DirectoryEntry, DirectoryListing } from "../app/daemon-client";
import { RightPanel } from "../app/components/right-panel";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const WORKSPACE_A = "D:\\Projects\\huadakejie";
const WORKSPACE_B = "D:\\Projects\\Test4";

const DIRS: Record<string, DirectoryEntry[]> = {
  [WORKSPACE_A]: [
    { name: ".git", path: `${WORKSPACE_A}\\.git`, is_dir: true },
    { name: "docs", path: `${WORKSPACE_A}\\docs`, is_dir: true },
    { name: "src", path: `${WORKSPACE_A}\\src`, is_dir: true },
    { name: "AGENTS.md", path: `${WORKSPACE_A}\\AGENTS.md`, is_dir: false },
    { name: "README.md", path: `${WORKSPACE_A}\\README.md`, is_dir: false },
    { name: "logo.png", path: `${WORKSPACE_A}\\logo.png`, is_dir: false },
  ],
  [`${WORKSPACE_A}\\src`]: [
    { name: "main.ts", path: `${WORKSPACE_A}\\src\\main.ts`, is_dir: false },
    { name: "utils.ts", path: `${WORKSPACE_A}\\src\\utils.ts`, is_dir: false },
  ],
  [`${WORKSPACE_A}\\docs`]: [
    { name: "guide.md", path: `${WORKSPACE_A}\\docs\\guide.md`, is_dir: false },
  ],
  [WORKSPACE_B]: [
    { name: "index.rs", path: `${WORKSPACE_B}\\index.rs`, is_dir: false },
  ],
};

const FILE_CONTENTS: Record<string, string> = {
  [`${WORKSPACE_A}\\AGENTS.md`]: "# Agents Guide\nKeep code clean.\n",
  [`${WORKSPACE_A}\\README.md`]: "# Huadakejie\n",
  [`${WORKSPACE_A}\\src\\main.ts`]: "export function boot() { return 42; }\n",
  [`${WORKSPACE_A}\\src\\utils.ts`]: "export const ok = true;\n",
  [`${WORKSPACE_A}\\docs\\guide.md`]: "# Guide\n",
  [`${WORKSPACE_A}\\logo.png`]: "\u0089PNG\r\n\u001a\n\0\0\0IHDR",
  [`${WORKSPACE_B}\\index.rs`]: "fn main() {}\n",
};

const store = new AgentStore(true, false);
const themeStore = new ThemeStore();
const listCalls = signal(0);

store.cwd.set(WORKSPACE_A);
store.gitStatus.set({
  cwd: WORKSPACE_A,
  is_git: true,
  branch: "main",
  ahead: 0,
  behind: 0,
  unstaged: [
    { path: "src/main.ts", status: "M", additions: 3, deletions: 1 },
    { path: "docs/guide.md", status: "??", additions: 5, deletions: 0 },
  ],
  staged: [],
});

store.listDirectory = async (
  path?: string | null,
  _remoteDeviceId?: string | null,
  includeFiles = false,
): Promise<DirectoryListing> => {
  listCalls.update((n) => n + 1);
  const key = path?.trim() || WORKSPACE_A;
  const raw = DIRS[key] ?? [];
  return {
    path: key,
    parent: null,
    entries: includeFiles ? raw : raw.filter((e) => e.is_dir),
    roots: ["D:\\"],
  };
};

store.readFile = async (
  path: string,
): Promise<{ content: string; truncated: boolean }> => {
  if (path in FILE_CONTENTS) {
    return { content: FILE_CONTENTS[path], truncated: false };
  }
  throw new Error(`Not found: ${path}`);
};

store.searchFiles = (query: string, overrideCwd?: string | null) => {
  const root = overrideCwd?.trim() || store.cwd();
  const needle = query.trim().toLowerCase();
  const all = Object.keys(FILE_CONTENTS)
    .filter((full) => full.startsWith(`${root}\\`))
    .map((full) => full.slice(root.length + 1).replace(/\\/g, "/"))
    .filter((rel) => !needle || rel.toLowerCase().includes(needle));
  store.fileSearchResults.set({ query, results: all });
};

store.openWorkspaceFiles(WORKSPACE_A, null);

function Fixture() {
  return (
    <View class="flex-1 bg-background text-foreground">
      <View class="flex-row items-center gap-2 border-b border-border px-3 py-1.5">
        <Button
          testID="switch-workspace-b"
          class="h-7 items-center justify-center rounded border border-border px-2"
          onPress={() => store.openWorkspaceFiles(WORKSPACE_B, null)}
        >
          <Text class="text-xs text-foreground">Open B</Text>
        </Button>
        <Text testID="quoted-files-readout" class="font-mono text-xs text-muted-foreground">
          {`quoted:${store.draftFiles().join(",")}|draft:${store.draft().trim()}`}
        </Text>
        <Text testID="list-calls-readout" class="font-mono text-xs text-muted-foreground">
          {`lists:${listCalls()}`}
        </Text>
      </View>
      <View class="min-h-0 flex-1">
        <RightPanel
          store={store}
          themeStore={themeStore}
          maximized={false}
          onClose={() => {}}
          onToggleMaximize={() => {}}
        />
      </View>
    </View>
  );
}

mount(Fixture);
