import { mount, signal, Text, View } from "nsh";
import { MessageList } from "../app/components/messages";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";
import type { ChatItem } from "../app/protocol";

const store = new AgentStore(true);
const themeStore = new ThemeStore();
const openedFiles = signal<string[]>([]);
store.openFile = (path: string) => {
  openedFiles.update((prev) => [...prev, path]);
};

const items: ChatItem[] = [
  {
    kind: "user",
    id: "user-short",
    text: "你好",
    files: [],
    imageNums: [],
    sentAtMs: 1,
  },
  {
    kind: "user",
    id: "user-long",
    text: "帮我看看这个项目11月份的报工趋势，连接的数据库是sqlcmd -S 192.168.88.21,1433 -U u_sp_7h8c4 -P secret_pass_12345 -d MesDb -Q \"SELECT TOP 100 * FROM Mes_ReportSheet\"",
    files: [],
    imageNums: [],
    sentAtMs: 2,
  },
  {
    kind: "user",
    id: "user-mixed",
    text: "/review 请帮我一起检查一下 @crates/pig-core/src/usage.rs 里面的统计逻辑，确认长句子带内联标签时也能正常换行不会裁切，并且继续补充一段足够长的说明文字用于验证跨行排版与内联点击交互在各种窗口宽度下都完全正常",
    files: ["crates/pig-core/src/usage.rs"],
    skills: ["review"],
    imageNums: [],
    sentAtMs: 3,
  },
];

store.current.set("wrap");
store.items.set({ wrap: items });
store.turns.set({ wrap: [] });
store.running.set({ wrap: false });

mount(() => (
  <View class="h-full w-full">
    <Text testID="opened-files">{openedFiles().join(",")}</Text>
    <View class="min-h-0 flex-1">
      <MessageList store={store} themeStore={themeStore} items={store.items().wrap ?? []} />
    </View>
  </View>
));
