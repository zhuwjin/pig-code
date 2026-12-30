import { mount, View } from "nsh";
import { SubagentsSettings } from "../app/components/settings/subagents-settings";
import type {
  SubagentProfileSnapshot,
  SubagentSaveInput,
  SubagentsSnapshot,
} from "../app/protocol";
import { AgentStore } from "../app/store";
import { ThemeStore } from "../app/theme";

const store = new AgentStore(true, false);
const themeStore = new ThemeStore();

store.cwd.set("D:\\Projects\\Demo");
store.config.set({
  providers: [
    {
      id: "deepseek",
      name: "DeepSeek",
      api_format: "AnthropicMessages",
      base_url: "https://api.deepseek.com",
      enabled: true,
      models: [
        {
          id: "deepseek-flash",
          name: "deepseek-flash",
          enabled: true,
          context_window: 128000,
          max_output_tokens: 8192,
        },
      ],
    },
  ],
  default_provider_id: "deepseek",
  default_model_id: "deepseek-flash",
});

let profiles: SubagentProfileSnapshot[] = [
  {
    name: "explore",
    description: "Read-only codebase exploration subagent.",
    source: "built_in",
    tools: ["Read", "Glob", "Grep"],
    subagents: null,
    declared_model: null,
    declared_thought_level: null,
    override_model: null,
    override_thought_level: null,
    effective_model: null,
    effective_thought_level: null,
    max_turns: null,
    inject_agents_md: true,
    system_prompt: "You are explore, a read-only search subagent.",
    editable: false,
    shadows_builtin: false,
  },
  {
    name: "general-purpose",
    description: "General research and multi-step execution subagent.",
    source: "built_in",
    tools: null,
    subagents: null,
    declared_model: null,
    declared_thought_level: null,
    override_model: null,
    override_thought_level: null,
    effective_model: null,
    effective_thought_level: null,
    max_turns: null,
    inject_agents_md: true,
    system_prompt: "You are general-purpose.",
    editable: false,
    shadows_builtin: false,
  },
];

function makeSnapshot(): SubagentsSnapshot {
  return {
    cwd: "D:\\Projects\\Demo",
    user_dir: "C:\\Users\\jin\\.pigcode\\agents",
    project_dir: "D:\\Projects\\Demo\\.pigcode\\agents",
    project_trusted: true,
    untrusted_project_count: 0,
    profiles: [...profiles],
    available_tools: ["Read", "Write", "Edit", "Glob", "Grep", "ExecCommand"],
  };
}

store.subagentsSnapshot.set(makeSnapshot());
store.refreshSubagents = async () => {
  const snap = makeSnapshot();
  store.subagentsSnapshot.set(snap);
  return snap;
};

store.saveSubagent = async (input: SubagentSaveInput) => {
  profiles = profiles.filter((p) => p.name !== input.name && p.name !== input.previous_name);
  profiles.push({
    name: input.name,
    description: input.description,
    source: input.scope,
    path: `C:\\Users\\jin\\.pigcode\\agents\\${input.name}.md`,
    tools: input.tools ?? null,
    subagents: input.subagents ?? null,
    declared_model: input.model ?? null,
    declared_thought_level: input.thought_level ?? null,
    override_model: null,
    override_thought_level: null,
    effective_model: input.model ?? null,
    effective_thought_level: input.thought_level ?? null,
    max_turns: input.max_turns ?? null,
    inject_agents_md: input.inject_agents_md,
    system_prompt: input.system_prompt,
    editable: true,
    shadows_builtin: input.name === "explore" || input.name === "general-purpose",
  });
  const snap = makeSnapshot();
  store.subagentsSnapshot.set(snap);
  return snap;
};

store.deleteSubagent = async (_scope, name) => {
  profiles = profiles.filter((p) => p.name !== name);
  const snap = makeSnapshot();
  store.subagentsSnapshot.set(snap);
  return snap;
};

store.setSubagentModelOverride = async (name, model, thoughtLevel) => {
  profiles = profiles.map((p) =>
    p.name === name
      ? {
          ...p,
          override_model: model,
          override_thought_level: thoughtLevel,
          effective_model: p.declared_model ?? model,
          effective_thought_level: p.declared_thought_level ?? thoughtLevel,
        }
      : p,
  );
  const snap = makeSnapshot();
  store.subagentsSnapshot.set(snap);
  return snap;
};

function Fixture() {
  return (
    <View class="flex-1 bg-background text-foreground">
      <SubagentsSettings store={store} themeStore={themeStore} />
    </View>
  );
}

mount(Fixture);
