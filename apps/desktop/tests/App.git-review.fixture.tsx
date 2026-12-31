import { mount, signal, Text, View } from "nsh";
import { RightPanel } from "../app/components/right-panel";
import { Toaster } from "../app/components/toaster";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const store = new AgentStore(true);
const themeStore = new ThemeStore();
const lastAction = signal("idle");
const lastFeedback = signal("");

store.cwd.set("/repo/demo");
store.current.set("sess-review-1");
store.gitStatus.set({
  cwd: "/repo/demo",
  is_git: true,
  unstaged: [{ path: "src/app.rs", additions: 4, deletions: 1, status: "M" }],
  staged: [{ path: "README.md", additions: 2, deletions: 0, status: "M" }],
});
store.gitPrStatus.set({
  number: 34,
  title: "feat: inline diff review",
  url: "https://github.com/example/repo/pull/34",
  state: "OPEN",
  isDraft: false,
  checksPassed: 2,
  checksFailed: 1,
  checksPending: 0,
  checksTotal: 3,
});
store.worktrees.set([
  {
    worktree: {
      id: "wt-merged",
      repo_root: "/repo/demo",
      repo_name: "demo",
      worktree_path: "/repo/.worktrees/demo/merged-feature",
      branch: "pig/merged-feature",
      base_branch: "main",
      base_sha: "aaa111",
      created_at_ms: 1,
    },
    exists: true,
    commits_ahead: 0,
    dirty_files: 0,
    diff_files: [],
    disk_bytes: 2 * 1024 * 1024,
    merged_into_base: true,
  },
  {
    worktree: {
      id: "wt-active",
      repo_root: "/repo/demo",
      repo_name: "demo",
      worktree_path: "/repo/.worktrees/demo/active-wip",
      branch: "pig/active-wip",
      base_branch: "main",
      base_sha: "bbb222",
      created_at_ms: 2,
    },
    exists: true,
    commits_ahead: 2,
    dirty_files: 1,
    diff_files: [],
    disk_bytes: 512 * 1024,
    merged_into_base: false,
  },
]);

store.refreshGitStatus = () => true;
const mockAgent = (store as unknown as {
  agent: {
    worktreePrune: (repoRoot?: string | null, deleteBranches?: boolean) => Promise<unknown>;
    worktreeList: (repoRoot?: string | null) => Promise<unknown[]>;
    gitPrFailedLogs: (cwd: string, remoteDeviceId?: string | null) => Promise<unknown>;
  };
}).agent;
let remainingWorktrees = store.worktrees();
mockAgent.worktreePrune = async () => {
  remainingWorktrees = remainingWorktrees.filter((entry) => entry.worktree.id !== "wt-merged");
  return {
    removed_ids: ["wt-merged"],
    reclaimed_bytes: 2 * 1024 * 1024,
    skipped_dirty_ids: ["wt-active"],
    skipped_unmerged_ids: [],
    skipped_active_ids: [],
    skipped_errors: [],
  };
};
mockAgent.worktreeList = async () => remainingWorktrees;
mockAgent.gitPrFailedLogs = async () => ({
  prNumber: 34,
  prTitle: "feat: inline diff review",
  prUrl: "https://github.com/example/repo/pull/34",
  failedChecks: [
    {
      name: "rust-ci (ubuntu-latest)",
      workflow: "CI",
      state: "FAILURE",
      link: "https://github.com/example/repo/actions/runs/9001/job/4002",
      runId: "9001",
      jobId: "4002",
      logTail: "error[E0308]: mismatched types in crates/pig-core/src/git.rs:42",
    },
  ],
  truncated: false,
});
store.openGitDiff = (path: string, staged: boolean) => {
  store.gitDiff.set({
    cwd: "/repo/demo",
    path,
    staged,
    diff: "@@ -1,2 +1,3 @@\n fn main() {}\n+fn review() {}\n",
    note: null,
    old_content: "fn main() {}\n",
    new_content: "fn main() {}\nfn review() {}\n",
  });
  return true;
};
store.gitStage = async (paths: string[]) => {
  lastAction.set(`stage:${paths.join(",")}`);
  store.gitStatus.set({
    cwd: "/repo/demo",
    is_git: true,
    unstaged: [],
    staged: [
      { path: "README.md", additions: 2, deletions: 0, status: "M" },
      { path: "src/app.rs", additions: 4, deletions: 1, status: "M" },
    ],
  });
  return true;
};
store.gitUnstage = async (paths: string[]) => {
  lastAction.set(`unstage:${paths.join(",")}`);
  return true;
};
store.gitDiscard = async (paths: string[]) => {
  lastAction.set(`discard:${paths.join(",")}`);
  return true;
};
store.gitDraftCommitMessage = async () => "feat(core): update app.rs";
store.gitCommit = async (message: string) => {
  lastAction.set(`commit:${message}`);
  return { sha: "abc1234", subject: message, timestamp: 1 };
};
store.gitPush = async () => {
  lastAction.set("push:origin/main");
  return { branch: "main", upstream: "origin/main", summary: "" };
};
store.sendReviewFeedbackToCurrentSession = (markdown: string) => {
  lastFeedback.set(markdown);
  lastAction.set("review-sent");
  return true;
};

mount(() => (
  <View class="h-[680px] w-[520px]">
    <RightPanel
      store={store}
      themeStore={themeStore}
      maximized={false}
      onClose={() => {}}
      onToggleMaximize={() => {}}
    />
    <Text testID="git-last-action">{lastAction()}</Text>
    <Text testID="git-last-feedback">{lastFeedback()}</Text>
    <Toaster />
  </View>
));
