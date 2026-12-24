import { colorScheme, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
import { resolveTerminalTheme } from "./themes";
import type { TerminalSearchBarProps } from "./types";

/**
 * Floating, theme-matched search overlay bar for `<GhosttyTerminal>`.
 *
 * Binds directly to a `TerminalController`, updating matches as you type,
 * stepping through matches with Enter / Shift+Enter or buttons, and closing
 * cleanly on Escape.
 */
export function TerminalSearchBar(props: TerminalSearchBarProps) {
  const palette = () =>
    resolveTerminalTheme(props.theme ?? props.controller.theme(), colorScheme());

  const countLabel = () => {
    const query = props.controller.searchQuery();
    if (!query) return "";
    const count = props.controller.searchMatches();
    if (count === 0) return "No matches";
    return count === 1 ? "1 match" : `${count} matches`;
  };

  return (
    <View
      testID={props.testID ?? "terminal-search-bar"}
      style={[
        {
          flexDirection: "row",
          alignItems: "center",
          gap: 6,
          paddingHorizontal: 10,
          paddingVertical: 6,
          borderRadius: 8,
          borderWidth: 1,
          backgroundColor: palette().surfaceElevated,
          borderColor: palette().border,
        },
        props.style,
      ]}
    >
      <Input
        testID="terminal-search-input"
        value={props.controller.searchQuery()}
        placeholder="Find in terminal…"
        autoFocus
        autoCorrect={false}
        autoCapitalize="none"
        onChange={({ value }) => {
          void props.controller.search(value);
        }}
        onSubmit={() => {
          void props.controller.findNext();
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            props.controller.closeSearch();
          } else if (e.key === "Enter" && e.modifiers.shift) {
            void props.controller.findPrev();
          }
        }}
        style={{
          width: 190,
          height: 26,
          paddingHorizontal: 8,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().background,
          color: palette().foreground,
          fontSize: 12,
        }}
      />

      <If when={props.controller.searchQuery().length > 0}>
        <Text
          testID="terminal-search-count"
          style={{
            fontSize: 11,
            color:
              props.controller.searchMatches() > 0
                ? palette().muted
                : palette().danger,
            paddingHorizontal: 4,
          }}
        >
          {countLabel()}
        </Text>
      </If>

      <Button
        testID="terminal-search-prev"
        accessibilityLabel="Previous match"
        onPress={() => {
          void props.controller.findPrev();
        }}
        style={{
          paddingHorizontal: 7,
          paddingVertical: 4,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().surface,
        }}
      >
        <Text style={{ fontSize: 12, color: palette().foreground }}>↑</Text>
      </Button>

      <Button
        testID="terminal-search-next"
        accessibilityLabel="Next match"
        onPress={() => {
          void props.controller.findNext();
        }}
        style={{
          paddingHorizontal: 7,
          paddingVertical: 4,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().surface,
        }}
      >
        <Text style={{ fontSize: 12, color: palette().foreground }}>↓</Text>
      </Button>

      <Button
        testID="terminal-search-close"
        accessibilityLabel="Close search"
        onPress={() => props.controller.closeSearch()}
        style={{
          paddingHorizontal: 7,
          paddingVertical: 4,
          borderRadius: 5,
          borderWidth: 1,
          borderColor: palette().border,
          backgroundColor: palette().surface,
        }}
      >
        <Text style={{ fontSize: 12, color: palette().muted }}>✕</Text>
      </Button>
    </View>
  );
}
