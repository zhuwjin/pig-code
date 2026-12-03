import { Text, View, signal, token } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { t, type MessageKey } from "../i18n";
import type { BotCapabilities, BotProfile } from "../protocol";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";

const AVATAR_PALETTE = [
  "#3b82f6",
  "#8b5cf6",
  "#ec4899",
  "#f59e0b",
  "#10b981",
  "#06b6d4",
  "#ef4444",
  "#6366f1",
];

export function botIdentityColor(botId: string): string {
  let hash = 0;
  for (let i = 0; i < botId.length; i += 1) {
    hash = ((hash << 5) - hash + botId.charCodeAt(i)) | 0;
  }
  return AVATAR_PALETTE[Math.abs(hash) % AVATAR_PALETTE.length];
}

export function BotAvatar(props: {
  bot: Pick<BotProfile, "bot_id" | "name">;
  size?: "sm" | "md";
}) {
  const small = props.size === "sm";
  const color = () => botIdentityColor(props.bot.bot_id);
  const initial = () => {
    const trimmed = props.bot.name.trim();
    return trimmed ? Array.from(trimmed)[0]!.toUpperCase() : "B";
  };
  return (
    <View
      class={`shrink-0 items-center justify-center rounded-full ${small ? "h-5 w-5" : "h-8 w-8"}`}
      style={{ backgroundColor: `${color()}22`, borderWidth: 1, borderColor: `${color()}55` }}
    >
      <Text
        class={small ? "text-[10px] font-semibold" : "text-xs font-semibold"}
        style={{ color: color() }}
      >
        {initial()}
      </Text>
    </View>
  );
}

export interface BotStarterTemplate {
  id: string;
  labelKey: MessageKey;
  descKey: MessageKey;
  prompt: string;
  capabilities: BotCapabilities;
}

export const BOT_STARTER_TEMPLATES: BotStarterTemplate[] = [
  {
    id: "blank",
    labelKey: "bot.quick_create.template.blank",
    descKey: "bot.quick_create.template.blank_desc",
    prompt: "",
    capabilities: {
      workspace_tools: true,
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      subagents: true,
    },
  },
  {
    id: "coder",
    labelKey: "bot.quick_create.template.coder",
    descKey: "bot.quick_create.template.coder_desc",
    prompt: "You are a pragmatic software engineering partner. Keep diffs focused, verify changes with tests, and explain trade-offs concisely.",
    capabilities: {
      workspace_tools: true,
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      subagents: true,
    },
  },
  {
    id: "advisor",
    labelKey: "bot.quick_create.template.advisor",
    descKey: "bot.quick_create.template.advisor_desc",
    prompt: "You are a personal thinking and writing partner. Help organize ideas, review plans, and remember durable user preferences without modifying project files.",
    capabilities: {
      workspace_tools: false,
      control_plane: false,
      mcp: false,
      skills: true,
      network: true,
      browser: true,
      subagents: false,
    },
  },
  {
    id: "orchestrator",
    labelKey: "bot.quick_create.template.orchestrator",
    descKey: "bot.quick_create.template.orchestrator_desc",
    prompt: "You coordinate multi-session and cross-device workflows. Summarize status clearly and always confirm before triggering high-impact actions.",
    capabilities: {
      workspace_tools: false,
      control_plane: true,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      subagents: true,
    },
  },
];

export function BotQuickCreateDialog(props: UiContext & {
  open: boolean;
  onClose: () => void;
}) {
  const name = signal("");
  const templateId = signal("blank");
  const error = signal("");

  const reset = () => {
    name.set("");
    templateId.set("blank");
    error.set("");
  };

  const close = () => {
    reset();
    props.onClose();
  };

  const submit = () => {
    const trimmed = name().trim();
    if (!trimmed) {
      error.set(t("settings.bots.error_name_required"));
      return;
    }
    const template = BOT_STARTER_TEMPLATES.find((item) => item.id === templateId()) ?? BOT_STARTER_TEMPLATES[0];
    const created = props.store.quickCreateBot({
      name: trimmed,
      description: template.id === "blank" ? "" : t(template.descKey),
      systemPrompt: template.prompt,
      capabilities: { ...template.capabilities },
    });
    if (created) close();
  };

  return (
    <If when={props.open}>
      <Dialog
        open
        animation="fade"
        backdropClass="bg-popover/85"
        onOpenChange={({ open }) => { if (!open) close(); }}
        testID="bot-quick-create-dialog"
        class="mx-auto mt-[110px] w-[460px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover p-5 shadow-xl"
      >
        <View class="gap-4">
          <View class="flex-row items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Icon name="bot" size={16} color={token("primary")} />
              <Text class="text-base font-semibold text-foreground">{t("bot.quick_create.title")}</Text>
            </View>
            <Button
              testID="bot-quick-create-close"
              accessibilityLabel={t("common.cancel")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-accent"
              onPress={close}
            >
              <Icon name="x" size={14} color={token("muted-foreground")} />
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">{t("bot.quick_create.subtitle")}</Text>
          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("settings.bots.field_name")}</Text>
            <Input
              testID="bot-quick-name"
              autoFocus
              value={name()}
              placeholder={t("bot.quick_create.name_placeholder")}
              onChange={({ value }) => {
                name.set(value);
                if (error()) error.set("");
              }}
              onSubmit={submit}
              class="rounded-(--radius) border border-border bg-background px-3 py-2 text-sm text-foreground"
            />
            <If when={error().length > 0}>
              <Text testID="bot-quick-error" class="text-xs text-destructive">{error()}</Text>
            </If>
          </View>
          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("bot.quick_create.template_label")}</Text>
            <View class="gap-1.5">
              <Each of={BOT_STARTER_TEMPLATES} key={(tpl) => tpl.id}>
                {(tpl) => {
                  const active = () => templateId() === tpl().id;
                  return (
                    <Button
                      testID={`bot-quick-template-${tpl().id}`}
                      selected={active()}
                      class={`rounded-lg border px-3 py-2 text-left ${active() ? "border-primary bg-primary/10" : "border-border hover:bg-accent/50"}`}
                      onPress={() => templateId.set(tpl().id)}
                    >
                      <View class="gap-0.5">
                        <Text class="text-sm font-medium text-foreground">{t(tpl().labelKey)}</Text>
                        <Text class="text-xs text-muted-foreground">{t(tpl().descKey)}</Text>
                      </View>
                    </Button>
                  );
                }}
              </Each>
            </View>
          </View>
          <View class="flex-row items-center justify-end gap-2 pt-1">
            <Button
              testID="bot-quick-cancel"
              class="rounded-(--radius) border border-border px-3 py-1.5 hover:bg-accent"
              onPress={close}
            >
              <Text class="text-sm text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="bot-quick-create-submit"
              class="rounded-(--radius) bg-primary px-4 py-1.5 hover:opacity-90"
              onPress={submit}
            >
              <Text class="text-sm font-medium text-primary-foreground">{t("bot.quick_create.submit")}</Text>
            </Button>
          </View>
        </View>
      </Dialog>
    </If>
  );
}
