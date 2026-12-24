import { colorScheme, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { TerminalController } from "./controller";
import { resolveTerminalTheme } from "./themes";
import type {
  TerminalContextMenuAction,
  TerminalContextMenuProps,
} from "./types";

export interface BuildTerminalContextMenuOptions {
  /** Currently selected text at the time the context menu was opened. */
  selection?: string;
  /** Optional copy handler invoked with the selected text. */
  onCopy?: (text: string) => void;
  /** Optional paste handler (called when the user selects Paste). */
  onPaste?: () => void | Promise<void>;
  /** Optional callback invoked after any action runs (defaults to closing menu). */
  onDone?: () => void;
}

/**
 * Builds the standard ordered set of terminal context-menu actions
 * (Copy, Paste, Find, Select All, Previous Prompt, Next Prompt,
 * Clear Scrollback, Reset) bound to a `TerminalController`.
 */
export function buildTerminalContextMenuItems(
  controller: TerminalController,
  options: BuildTerminalContextMenuOptions = {},
): TerminalContextMenuAction[] {
  const selection = options.selection ?? controller.selection();
  const finish = () => {
    if (options.onDone) {
      options.onDone();
    } else {
      controller.closeContextMenu();
    }
  };

  return [
    {
      id: "copy",
      label: "Copy Selection",
      shortcut: "⌘C",
      disabled: selection.length === 0,
      onSelect: () => {
        if (selection.length > 0) {
          options.onCopy?.(selection);
        }
        finish();
      },
    },
    {
      id: "paste",
      label: "Paste",
      shortcut: "⌘V",
      disabled: !options.onPaste,
      onSelect: () => {
        void options.onPaste?.();
        finish();
      },
    },
    {
      id: "find",
      label: "Find…",
      shortcut: "⌘F",
      dividerBefore: true,
      onSelect: () => {
        finish();
        controller.openSearch();
      },
    },
    {
      id: "select-all",
      label: "Select All",
      shortcut: "⌘A",
      onSelect: () => {
        controller.selectAll();
        finish();
      },
    },
    {
      id: "prev-prompt",
      label: "Previous Prompt",
      shortcut: "⌘↑",
      dividerBefore: true,
      onSelect: () => {
        void controller.jumpToPrevPrompt();
        finish();
      },
    },
    {
      id: "next-prompt",
      label: "Next Prompt",
      shortcut: "⌘↓",
      onSelect: () => {
        void controller.jumpToNextPrompt();
        finish();
      },
    },
    {
      id: "clear-scrollback",
      label: "Clear Scrollback",
      dividerBefore: true,
      onSelect: () => {
        controller.clearScrollback();
        finish();
      },
    },
    {
      id: "reset",
      label: "Reset Terminal",
      danger: true,
      onSelect: () => {
        controller.reset();
        finish();
      },
    },
  ];
}

/**
 * Ready-to-use, theme-matched right-click context menu overlay for `<GhosttyTerminal>`.
 *
 * Supports Copy, Paste, Find, Select All, OSC 133 Previous/Next Prompt jumps,
 * Clear Scrollback, and Reset Terminal.
 */
export function TerminalContextMenu(props: TerminalContextMenuProps) {
  const palette = () =>
    resolveTerminalTheme(props.theme ?? props.controller.theme(), colorScheme());

  const items = () =>
    props.items ??
    buildTerminalContextMenuItems(props.controller, {
      selection: props.selection,
      onCopy: props.onCopy,
      onPaste: props.onPaste,
      onDone: props.onClose ?? (() => props.controller.closeContextMenu()),
    });

  return (
    <View
      testID={props.testID ?? "terminal-context-menu"}
      style={[
        {
          minWidth: 210,
          paddingVertical: 5,
          borderRadius: 8,
          borderWidth: 1,
          backgroundColor: palette().surfaceElevated,
          borderColor: palette().border,
        },
        props.style,
      ]}
    >
      {items().map((item) => (
        <View>
          <If when={Boolean(item.dividerBefore)}>
            <View
              style={{
                height: 1,
                marginVertical: 4,
                backgroundColor: palette().border,
              }}
            />
          </If>
          <Button
            testID={`ctx-${item.id}`}
            disabled={Boolean(item.disabled)}
            accessibilityLabel={item.label}
            onPress={() => item.onSelect()}
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 16,
              paddingHorizontal: 12,
              paddingVertical: 6,
              opacity: item.disabled ? 0.45 : 1,
            }}
          >
            <Text
              style={{
                fontSize: 12,
                color: item.danger ? palette().danger : palette().foreground,
              }}
            >
              {item.label}
            </Text>
            <If when={Boolean(item.shortcut)}>
              <Text style={{ fontSize: 11, color: palette().muted }}>
                {item.shortcut ?? ""}
              </Text>
            </If>
          </Button>
        </View>
      ))}
    </View>
  );
}
