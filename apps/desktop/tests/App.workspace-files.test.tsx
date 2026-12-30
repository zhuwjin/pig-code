import { expect, open, test } from "nsh/test";
import {
  buildGitStatusMaps,
  buildWorkspaceTreeItems,
  isBinaryPreviewContent,
  joinWorkspacePath,
  toRelativeWorkspacePath,
} from "../app/components/workspace-files-helpers";

test("workspace-files helpers normalize paths, propagate git status to parent folders, and filter dotfiles", () => {
  expect(toRelativeWorkspacePath("D:\\Projects\\Demo", "d:/projects/demo/src/main.ts")).toBe(
    "src/main.ts",
  );
  expect(joinWorkspacePath("D:\\Projects\\Demo", "src/main.ts")).toBe(
    "D:\\Projects\\Demo\\src\\main.ts",
  );
  expect(joinWorkspacePath("/home/user/demo", "src/main.ts")).toBe("/home/user/demo/src/main.ts");

  const maps = buildGitStatusMaps([
    { path: "src/nested/app.ts", status: "M", additions: 2, deletions: 0 },
    { path: "docs/new.md", status: "??", additions: 1, deletions: 0 },
  ]);
  expect(maps.files.get("src/nested/app.ts")).toBe("modified");
  expect(maps.dirs.get("src/nested")).toBe("modified");
  expect(maps.dirs.get("src")).toBe("modified");
  expect(maps.files.get("docs/new.md")).toBe("untracked");
  expect(maps.dirs.get("docs")).toBe("untracked");

  const entries = {
    "/repo": [
      { name: ".git", path: "/repo/.git", is_dir: true },
      { name: "src", path: "/repo/src", is_dir: true },
      { name: "README.md", path: "/repo/README.md", is_dir: false },
    ],
    "/repo/src": [{ name: "main.ts", path: "/repo/src/main.ts", is_dir: false }],
  };
  const visible = buildWorkspaceTreeItems("/repo", entries, false);
  expect(visible.map((i) => i.label)).toEqual(["src", "README.md"]);
  expect(visible[0].children?.map((i) => i.label)).toEqual(["main.ts"]);

  const withHidden = buildWorkspaceTreeItems("/repo", entries, true);
  expect(withHidden.map((i) => i.label)).toEqual([".git", "src", "README.md"]);

  expect(isBinaryPreviewContent("logo.png", "plain")).toBe(true);
  expect(isBinaryPreviewContent("data.dat", "hello\0world")).toBe(true);
  expect(isBinaryPreviewContent("main.ts", "export const x = 1;")).toBe(false);
});

test("WorkspaceFilesPanel browses tree, lazy-loads directories, previews text/binary files, searches, and switches workspaces", async () => {
  const app = await open("./App.workspace-files.fixture.tsx", {
    platform: "windows",
    locale: "zh-CN",
    width: 1024,
    height: 768,
  });

  await app.waitFor("id:workspace-files-panel");
  await app.waitFor("id:workspace-files-empty-selection");
  expect(app.count("text:从目录中选择一个文件")).toBeGreaterThan(0);
  await app.waitFor("id:workspace-file-row-AGENTS.md");
  await app.waitFor("id:workspace-file-row-src");

  // Click a root file to preview its content and quote it into the composer
  await app.press("id:workspace-file-row-AGENTS.md");
  await app.waitFor("id:workspace-files-editor");
  await app.waitFor("text:AGENTS.md");
  await app.press("id:workspace-files-quote");
  await app.waitFor("text:quoted:AGENTS.md|draft:@AGENTS.md");

  // Expanding a folder lazy-loads its child entries
  await app.press("id:workspace-file-row-src");
  await app.waitFor("id:workspace-file-row-src/main.ts");
  await app.press("id:workspace-file-row-src/main.ts");
  await app.waitFor("text:src/main.ts");

  // Clicking a binary file shows the non-text notice instead of raw garbage
  await app.press("id:workspace-file-row-logo.png");
  await app.waitFor("text:二进制文件暂不支持文本预览。");

  // Searching filters across the workspace and opens a matched nested file
  await app.type("id:workspace-files-search", "guide");
  await app.waitFor("id:workspace-files-search-hit-docs/guide.md");
  await app.press("id:workspace-files-search-hit-docs/guide.md");
  await app.waitFor("id:workspace-files-editor");
  await app.waitFor("text:docs/guide.md");
  await app.press("id:workspace-files-search-clear");
  await app.waitFor("id:workspace-files-tree");

  // Switching workspaces via store.openWorkspaceFiles reloads the panel cleanly
  await app.press("id:switch-workspace-b");
  await app.waitFor("id:workspace-file-row-index.rs");
  await app.waitFor("id:workspace-files-empty-selection");
});
