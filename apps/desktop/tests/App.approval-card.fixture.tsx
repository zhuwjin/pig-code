import { mount, signal, Text, View } from "nsh";
import { ApprovalCard } from "../app/components/approval-card";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { PendingApproval } from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();
const lastDecision = signal("none");

store.answerApproval = (decision) => {
  lastDecision.set(decision);
};

const approval: PendingApproval = {
  requestId: "sess-1-net-1",
  tool: "NetworkEgress",
  detail: "CONNECT crates.io:443",
  dangerKey: null,
  requestedWriteRoots: [],
  availableDecisions: ["Allow", "ApprovedForSession", "Reject"],
};

mount(() => (
  <View class="h-[420px] w-[760px] gap-3 p-4">
    <ApprovalCard store={store} themeStore={themeStore} approval={approval} />
    <Text testID="decision-out">{lastDecision()}</Text>
  </View>
));
