import { colorScheme, Text, View } from "nsh";
import { resolveTerminalTheme } from "./themes";
import type { TerminalStatusBarProps } from "./types";

/**
 * Compact, theme-matched status bar footer for `<GhosttyTerminal>`.
 *
 * Displays live title (OSC 2), working directory (OSC 7), progress state
 * (OSC 9;4), bell badge, grid dimensions (`cols×rows`), theme name, and font size.
 */
export function TerminalStatusBar(props: TerminalStatusBarProps) {
  const palette = () =>
    resolveTerminalTheme(props.theme ?? props.controller.theme(), colorScheme());

  const progressLabel = () => {
    const p = props.controller.progress();
    if (!p) return "";
    if (p.progress >= 0) {
      return `${p.state} ${p.progress}%`;
    }
    return p.state;
  };

  const progressColor = () => {
    const p = props.controller.progress();
    if (!p) return palette().accent;
    const state = p.state.toLowerCase();
    if (state === "error") return palette().danger;
    if (state === "paused") return palette().warning;
    return palette().accent;
  };

  return (
    <View
      testID={props.testID ?? "terminal-status-bar"}
      style={[
        {
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          paddingHorizontal: 12,
          paddingVertical: 5,
          borderTopWidth: 1,
          backgroundColor: palette().surface,
          borderColor: palette().border,
        },
        props.style,
      ]}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 10,
          flexShrink: 1,
        }}
      >
        <Text
          testID="terminal-status-title"
          style={{
            fontSize: 11,
            fontWeight: "bold",
            color: palette().foreground,
            numberOfLines: 1,
          }}
        >
          {props.controller.title() || "Ghostty"}
        </Text>

        <If when={props.controller.pwd().length > 0}>
          <Text
            testID="terminal-status-pwd"
            style={{
              fontSize: 11,
              color: palette().muted,
              numberOfLines: 1,
            }}
          >
            {props.controller.pwd()}
          </Text>
        </If>

        <If when={props.controller.progress() !== null}>
          <View
            testID="terminal-status-progress"
            style={{
              paddingHorizontal: 6,
              paddingVertical: 1,
              borderRadius: 4,
              backgroundColor: palette().surfaceElevated,
              borderWidth: 1,
              borderColor: progressColor(),
            }}
          >
            <Text style={{ fontSize: 10, fontWeight: "bold", color: progressColor() }}>
              {progressLabel()}
            </Text>
          </View>
        </If>
      </View>

      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
        <If when={props.controller.bellCount() > 0}>
          <Text
            testID="terminal-status-bell"
            style={{ fontSize: 11, color: palette().warning }}
          >
            {`🔔 ${props.controller.bellCount()}`}
          </Text>
        </If>

        <Text
          testID="terminal-status-size"
          style={{ fontSize: 11, color: palette().muted }}
        >
          {`${props.controller.size().cols}×${props.controller.size().rows}`}
        </Text>

        <Text
          testID="terminal-status-renderer"
          style={{ fontSize: 11, color: palette().muted }}
        >
          {props.controller.renderer()}
        </Text>

        <Text
          testID="terminal-status-theme"
          style={{ fontSize: 11, color: palette().muted }}
        >
          {palette().name}
        </Text>

        <Text
          testID="terminal-status-font"
          style={{ fontSize: 11, color: palette().muted }}
        >
          {`${props.controller.fontSize()}pt`}
        </Text>

        {props.extra}
      </View>
    </View>
  );
}
