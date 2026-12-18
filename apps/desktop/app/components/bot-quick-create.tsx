import { Scroll, Text, View, signal, token } from "nsh";
import { Button, Dialog, Input } from "nsh/base";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE } from "../ui/glass";
import { t, type MessageKey } from "../i18n";
import type { BotCapabilities } from "../protocol";
import type { UiContext } from "../ui-context";
import { BotAvatar, BotAvatarPicker, botIdentityColor, encodePresetAvatar } from "./bot-avatar";
import { Icon } from "./icon";

export { BotAvatar, botIdentityColor };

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
      session_dispatch: true,
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      desktop: false,
      subagents: false,
    },
  },
  {
    id: "coder",
    labelKey: "bot.quick_create.template.coder",
    descKey: "bot.quick_create.template.coder_desc",
    prompt: "You are a pragmatic engineering specialist. Review designs and code carefully, dispatch isolated project worktree sessions for repo changes, and explain trade-offs concisely.",
    capabilities: {
      session_dispatch: true,
      control_plane: false,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      desktop: false,
      subagents: false,
    },
  },
  {
    id: "advisor",
    labelKey: "bot.quick_create.template.advisor",
    descKey: "bot.quick_create.template.advisor_desc",
    prompt: "You are a personal thinking and writing partner. Help organize ideas, review plans, and remember durable user preferences cleanly.",
    capabilities: {
      session_dispatch: false,
      control_plane: false,
      mcp: false,
      skills: true,
      network: true,
      browser: true,
      desktop: false,
      subagents: false,
    },
  },
  {
    id: "orchestrator",
    labelKey: "bot.quick_create.template.orchestrator",
    descKey: "bot.quick_create.template.orchestrator_desc",
    prompt: "You coordinate multi-session and cross-device workflows. Summarize status clearly and always confirm before triggering high-impact actions.",
    capabilities: {
      session_dispatch: true,
      control_plane: true,
      mcp: true,
      skills: true,
      network: true,
      browser: true,
      desktop: false,
      subagents: false,
    },
  },
];

export function BotQuickCreateDialog(props: UiContext & {
  open: boolean;
  onClose: () => void;
}) {
  const name = signal("");
  const avatar = signal<string>(encodePresetAvatar("piglet", "sky"));
  const templateId = signal("blank");
  const error = signal("");

  const reset = () => {
    name.set("");
    avatar.set(encodePresetAvatar("piglet", "sky"));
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
      avatar: avatar(),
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
        backdropClass="bg-popover/80"
        backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
        onOpenChange={({ open }) => { if (!open) close(); }}
        testID="bot-quick-create-dialog"
        class="mx-auto mt-[56px] w-[460px] max-w-[92%] overflow-hidden rounded-xl border border-border bg-popover/95 shadow-xl"
        style={FLOATING_GLASS_STYLE}
      >
        <View class="flex-row items-center justify-between gap-2 border-b border-border/70 px-5 py-3.5">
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

        <Scroll style={{ maxHeight: 540 }} contentClass="gap-4 px-5 py-4">
          <Text class="text-xs text-muted-foreground">{t("bot.quick_create.subtitle")}</Text>
          <BotAvatarPicker
            compact
            value={avatar()}
            botId={name().trim() || "new-bot"}
            onChange={(next) => avatar.set(next)}
          />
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
        </Scroll>

        <View class="flex-row items-center justify-end gap-2 border-t border-border px-5 py-3.5">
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
      </Dialog>
    </If>
  );
}
