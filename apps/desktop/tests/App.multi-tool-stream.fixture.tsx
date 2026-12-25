import { mount, Text, View } from "nsh";
import { Button } from "nsh/base";
import { MessageList } from "../app/components/messages";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { ChatItem, TurnState } from "../app/protocol";

const SESSION_ID = "multi-tool-stream";
const TURN_ID = "turn-multi";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

const turn: TurnState = {
  id: TURN_ID,
  status: "running",
  startedAt: 0,
  changes: [],
  hooks: [],
};

const initialItems: ChatItem[] = [
  { kind: "user", id: "user-1", text: "Batch edit index.html", files: [], imageNums: [], sentAtMs: 1 },
  { kind: "reasoning", id: "r1", text: "Plan 4 edits on index.html", streaming: false, turnId: TURN_ID },
];

store.current.set(SESSION_ID);
store.items.set({ [SESSION_ID]: initialItems });
store.turns.set({ [SESSION_ID]: [turn] });
store.running.set({ [SESSION_ID]: true });

type RawReducer = { reduce(event: Record<string, unknown>): void };

function dispatch(event: Record<string, unknown>): void {
  (store as unknown as RawReducer).reduce(event);
}

function startToolInput(itemId: string, tool = "Edit"): void {
  dispatch({
    ConversationUpdate: {
      session_id: SESSION_ID,
      item: {
        kind: "tool",
        id: itemId,
        tool,
        summary: "",
        detail: "",
        output: "",
        status: "input",
        turnId: TURN_ID,
      },
    },
  });
}

function pushDetailDelta(itemId: string, delta: string): void {
  dispatch({
    ConversationTextDelta: {
      session_id: SESSION_ID,
      item_id: itemId,
      field: "detail",
      delta,
    },
  });
}

function setToolStatus(
  itemId: string,
  status: "running" | "done",
  summary: string,
  detail: string,
  edit?: { path: string; additions: number; deletions: number },
): void {
  dispatch({
    ConversationUpdate: {
      session_id: SESSION_ID,
      item: {
        kind: "tool",
        id: itemId,
        tool: "Edit",
        summary,
        detail,
        output: status === "done" ? "ok" : "",
        status,
        turnId: TURN_ID,
        ...(edit ? { edit } : {}),
      },
    },
  });
}

const tool1Detail = JSON.stringify({ path: "index.html", old_string: "a\nb", new_string: "c\nd" });
const tool2Detail = JSON.stringify({ path: "index.html", old_string: "x", new_string: "y" });
const tool3Detail = JSON.stringify({
  path: "index.html",
  old_string: Array.from({ length: 11 }, (_, i) => `old-${i + 1}`).join("\n"),
  new_string: Array.from({ length: 20 }, (_, i) => `new-${i + 1}`).join("\n"),
});
const tool4PartialDetail = "{\"new_string\":\"/* ====\\nline 2\\nline 3";

mount(() => (
  <View class="h-full w-full">
    <View class="flex-row flex-wrap gap-2 border-b border-border p-2">
      <Button
        testID="stream-tool-1"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          startToolInput("tool-1");
          pushDetailDelta("tool-1", tool1Detail);
        }}
      >
        <Text class="text-xs text-foreground">Tool 1</Text>
      </Button>
      <Button
        testID="stream-tool-2"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          startToolInput("tool-2");
          pushDetailDelta("tool-2", tool2Detail);
        }}
      >
        <Text class="text-xs text-foreground">Tool 2</Text>
      </Button>
      <Button
        testID="stream-tool-3"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          startToolInput("tool-3");
          pushDetailDelta("tool-3", tool3Detail);
        }}
      >
        <Text class="text-xs text-foreground">Tool 3</Text>
      </Button>
      <Button
        testID="stream-tool-4-late-path"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          startToolInput("tool-4");
          pushDetailDelta("tool-4", tool4PartialDetail);
        }}
      >
        <Text class="text-xs text-foreground">Tool 4 Late Path</Text>
      </Button>
      <Button
        testID="run-tool-1"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          setToolStatus("tool-1", "running", "src/first.html", tool1Detail);
        }}
      >
        <Text class="text-xs text-foreground">Run Tool 1</Text>
      </Button>
      <Button
        testID="finish-all"
        class="rounded border border-border px-2 py-1"
        onPress={() => {
          setToolStatus("tool-1", "done", "index.html", tool1Detail, { path: "index.html", additions: 2, deletions: 2 });
          setToolStatus("tool-2", "done", "index.html", tool2Detail, { path: "index.html", additions: 1, deletions: 1 });
          setToolStatus("tool-3", "done", "index.html", tool3Detail, { path: "index.html", additions: 20, deletions: 11 });
          setToolStatus("tool-4", "done", "index.html", tool4PartialDetail, { path: "index.html", additions: 3, deletions: 0 });
        }}
      >
        <Text class="text-xs text-foreground">Finish All</Text>
      </Button>
    </View>
    <MessageList store={store} themeStore={themeStore} items={store.items()[SESSION_ID] ?? []} />
  </View>
));
