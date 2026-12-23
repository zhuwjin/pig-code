import { mount, View } from "nsh";
import { Button } from "nsh/base";
import { Workspace } from "../app/components/workspace";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { Payload } from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();

// Intercept daemon commands so we can verify instant optimistic UI transition
// BEFORE any daemon SessionConfigured / ConversationUpdate event arrives.
const commands: Payload[] = [];
(store as unknown as { command: (op: Payload) => boolean }).command = (op: Payload) => {
  commands.push(op);
  return true;
};

store.current.set(null);
store.cwd.set("D:/Code/Demo");

mount(() => (
  <View class="h-full w-full">
    <Workspace store={store} themeStore={themeStore} />
    <Button
      testID="trigger-server-confirm"
      class="h-1 w-1 opacity-0"
      onPress={() => {
        const reduce = (store as unknown as { reduce: (ev: Record<string, unknown>) => void }).reduce.bind(store);
        reduce({
          SessionConfigured: {
            session_id: "s-demo-1",
            cwd: "D:/Code/Demo",
            model: "demo-model",
            provider_name: "Demo",
            provider_id: "demo",
            model_id: "demo-model",
            global: false,
          },
        });
        reduce({
          ConversationUpdate: {
            session_id: "s-demo-1",
            item: {
              kind: "user",
              id: "user-1",
              text: "你好，测试即时过渡",
              files: [],
              skills: [],
              imageNums: [],
              sentAtMs: Date.now(),
            },
          },
        });
      }}
    />
    <Button
      testID="trigger-new-task"
      class="h-1 w-1 opacity-0"
      onPress={() => store.newTask()}
    />
    <Button
      testID="trigger-open-long-session"
      class="h-1 w-1 opacity-0"
      onPress={() => {
        (store as unknown as { agent: { openSession: (id: string) => void } }).agent.openSession = () => {};
        store.openSession("s-long-99");
      }}
    />
    <Button
      testID="trigger-long-session-loaded"
      class="h-1 w-1 opacity-0"
      onPress={() => {
        const reduce = (store as unknown as { reduce: (ev: Record<string, unknown>) => void }).reduce.bind(store);
        reduce({
          SessionConfigured: {
            session_id: "s-long-99",
            cwd: "D:/Code/Demo",
            model: "demo-model",
            provider_name: "Demo",
            provider_id: "demo",
            model_id: "demo-model",
            global: false,
          },
        });
        reduce({
          ConversationSnapshot: {
            session_id: "s-long-99",
            items: Array.from({ length: 40 }, (_, i) => ({
              kind: i % 2 === 0 ? "user" : "markdown",
              id: i % 2 === 0 ? `user-${i}` : `md-${i}`,
              text: i % 2 === 0 ? `Long thread prompt ${i}` : `Long thread reply ${i}`,
              ...(i % 2 === 0
                ? { files: [], skills: [], imageNums: [], sentAtMs: 1000 + i }
                : { streaming: false }),
            })),
            running: false,
          },
        });
      }}
    />
  </View>
));
