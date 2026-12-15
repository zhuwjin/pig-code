import { mount } from "nsh";
import { MobileApp } from "../app/root";
import { MobileAppController } from "../app/connection";
import { AgentStore } from "../../../packages/client-core";

export function ConnectedMobileFixture() {
  const store = new AgentStore(true, false);
  const controller = new MobileAppController(store);
  controller.hydrated.set(true);
  controller.activeTarget.set({
    kind: "lan",
    url: "ws://192.168.1.42:54321/",
    token: "test-token-123456",
    deviceName: "Office PC",
  });
  store.connectionState.set("connected");
  store.workspaces.set([
    { path: "/work/pig-code", alias: "Pig Code", added_at: 1, hidden: false, remote_device_id: null },
  ]);
  store.sessions.set([
    {
      id: "s-mobile-1",
      title: "Fix mobile layout",
      cwd: "/work/pig-code",
      created_at: Math.floor(Date.now() / 1000) - 300,
      updated_at: Math.floor(Date.now() / 1000) - 120,
      pinned: false,
      archived: false,
      global: false,
    },
  ]);
  store.turns.set({
    "s-mobile-1": [
      {
        id: "turn-1",
        status: "running",
        startedAt: Date.now() - 45_000,
        changes: [],
        hooks: [],
      },
    ],
  });
  store.items.set({
    "s-mobile-1": [
      {
        kind: "user",
        id: "u1",
        text: "Check the build status",
        files: [],
        imageNums: [],
        sentAtMs: Date.now() - 60_000,
      },
      {
        kind: "reasoning",
        id: "r1",
        turnId: "turn-1",
        text: "Inspecting workspace crates and build logs.",
        streaming: false,
      },
      {
        kind: "tool",
        id: "t1",
        turnId: "turn-1",
        tool: "Read",
        summary: "Cargo.toml",
        detail: '{"path":"Cargo.toml"}',
        output: "[workspace]\nmembers = [\"crates/*\"]",
        status: "done",
      },
      {
        kind: "markdown",
        id: "m1",
        turnId: "turn-1",
        text: "Everything is **green** across all crates.",
        streaming: false,
      },
    ],
  });
  store.approvals.set({
    "s-mobile-1": [
      {
        requestId: "apr-1",
        tool: "ExecCommand",
        detail: "cargo test --workspace",
        requestedWriteRoots: [],
        availableDecisions: ["Allow", "ApprovedForSession", "Reject"],
      },
    ],
  });
  store.contextUsage.set({
    "s-mobile-1": {
      used: 24_000,
      total: 1_000_000,
      cacheRead: 18_000,
      input: 6_000,
      output: 1_200,
      steps: 4,
      decodeMs: 4_000,
      recentOutput: 1_000,
      recentDecodeMs: 3_000,
      recentTtftMs: 420,
    },
  });
  store.bots.set([
    {
      bot_id: "bot-arch",
      name: "Architect",
      description: "Systems architect",
      model: null,
      provider_id: null,
      model_id: null,
      reasoning_level: null,
      system_prompt: "",
      persona: "",
      avatar: null,
      accent_color: null,
      private_workspace: null,
      allowed_folders: [],
      mcp_servers: [],
      skills: [],
      capabilities: {
        session_dispatch: true,
        control_plane: false,
        subagents: false,
        browser: false,
        desktop: false,
      },
    } as never,
  ]);
  store.teamChannels.set([
    {
      channel_id: "ch-eng",
      name: "engineering",
      description: "Main team room",
      member_bot_ids: ["bot-arch"],
      workspace: "/work/pig-code",
      created_at_ms: Date.now() - 1000,
      updated_at_ms: Date.now(),
    } as never,
  ]);

  return <MobileApp controller={controller} />;
}

mount(ConnectedMobileFixture);
