import { mount, signal, Text, View } from "nsh";
import { RightPanel } from "../app/components/right-panel";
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
  checksPassed: 3,
  checksFailed: 0,
  checksPending: 0,
  checksTotal: 3,
});

store.refreshGitStatus = () => true;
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
  </View>
));
