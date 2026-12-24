import { colorScheme, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { resolveTerminalTheme } from "./themes";
import type { TerminalTouchBarProps } from "./types";

interface TouchKeySpec {
  id: string;
  label: string;
  accessibilityLabel: string;
  sequence: string;
  ctrlSequence?: string;
}

const NAV_KEYS: readonly TouchKeySpec[] = [
  { id: "esc", label: "ESC", accessibilityLabel: "Escape", sequence: "\x1b" },
  { id: "tab", label: "TAB", accessibilityLabel: "Tab", sequence: "\t" },
  { id: "ctrl-c", label: "^C", accessibilityLabel: "Control C", sequence: "\x03" },
  {
    id: "up",
    label: "↑",
    accessibilityLabel: "Arrow Up",
    sequence: "\x1b[A",
    ctrlSequence: "\x1b[1;5A",
  },
  {
    id: "down",
    label: "↓",
    accessibilityLabel: "Arrow Down",
    sequence: "\x1b[B",
    ctrlSequence: "\x1b[1;5B",
  },
  {
    id: "left",
    label: "←",
    accessibilityLabel: "Arrow Left",
    sequence: "\x1b[D",
    ctrlSequence: "\x1b[1;5D",
  },
  {
    id: "right",
    label: "→",
    accessibilityLabel: "Arrow Right",
    sequence: "\x1b[C",
    ctrlSequence: "\x1b[1;5C",
  },
];

const CTRL_COMBO_KEYS: readonly TouchKeySpec[] = [
  { id: "ctrl-a", label: "^A", accessibilityLabel: "Control A (Line Start)", sequence: "\x01" },
  { id: "ctrl-e", label: "^E", accessibilityLabel: "Control E (Line End)", sequence: "\x05" },
  { id: "ctrl-l", label: "^L", accessibilityLabel: "Control L (Clear Screen)", sequence: "\x0c" },
  { id: "ctrl-d", label: "^D", accessibilityLabel: "Control D (EOF)", sequence: "\x04" },
  { id: "ctrl-z", label: "^Z", accessibilityLabel: "Control Z (Suspend)", sequence: "\x1a" },
];

/**
 * Reusable mobile & touch keyboard accessory bar (`ESC`, `TAB`, sticky `CTRL`,
 * `^C`, `↑`, `↓`, `←`, `→`, plus quick scroll-to-top / bottom controls).
 *
 * Designed for touch devices (iOS, Android, HarmonyOS, tablets, Mini-Programs)
 * where hardware Escape, Tab, Control, and arrow keys are absent.
 */
export function TerminalTouchBar(props: TerminalTouchBarProps) {
  const ctrlArmed = signal(false);

  const palette = () =>
    resolveTerminalTheme(
      props.theme ?? props.controller?.theme() ?? "auto",
      colorScheme(),
    );

  const sendKey = (spec: TouchKeySpec) => {
    const armed = ctrlArmed();
    const seq = armed && spec.ctrlSequence ? spec.ctrlSequence : spec.sequence;
    if (armed) {
      ctrlArmed.set(false);
    }
    props.onSendKey(seq);
    props.controller?.focus();
  };

  const sendCombo = (spec: TouchKeySpec) => {
    ctrlArmed.set(false);
    props.onSendKey(spec.sequence);
    props.controller?.focus();
  };

  return (
    <View
      testID={props.testID ?? "terminal-touch-bar"}
      style={[
        {
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 6,
          paddingHorizontal: 10,
          paddingVertical: 6,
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
          flexWrap: "wrap",
          gap: 5,
        }}
      >
        <Button
          testID="touch-key-ctrl"
          selected={ctrlArmed()}
          accessibilityLabel="Toggle Control modifier"
          onPress={() => ctrlArmed.update((v) => !v)}
          style={{
            paddingHorizontal: 9,
            paddingVertical: 5,
            borderRadius: 6,
            borderWidth: 1,
            borderColor: ctrlArmed() ? palette().accent : palette().border,
            backgroundColor: ctrlArmed()
              ? palette().accent
              : palette().surfaceElevated,
          }}
        >
          <Text
            style={{
              fontSize: 11,
              fontWeight: "bold",
              color: ctrlArmed() ? palette().accentText : palette().foreground,
            }}
          >
            {ctrlArmed() ? "CTRL ●" : "CTRL"}
          </Text>
        </Button>

        {NAV_KEYS.map((spec) => (
          <Button
            testID={`touch-key-${spec.id}`}
            accessibilityLabel={spec.accessibilityLabel}
            onPress={() => sendKey(spec)}
            style={{
              paddingHorizontal: 9,
              paddingVertical: 5,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: palette().border,
              backgroundColor: palette().surfaceElevated,
            }}
          >
            <Text
              style={{
                fontSize: 11,
                fontWeight: "bold",
                color: palette().foreground,
              }}
            >
              {spec.label}
            </Text>
          </Button>
        ))}

        <If when={ctrlArmed()}>
          {CTRL_COMBO_KEYS.map((spec) => (
            <Button
              testID={`touch-key-${spec.id}`}
              accessibilityLabel={spec.accessibilityLabel}
              onPress={() => sendCombo(spec)}
              style={{
                paddingHorizontal: 8,
                paddingVertical: 5,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: palette().accent,
                backgroundColor: palette().background,
              }}
            >
              <Text
                style={{
                  fontSize: 11,
                  fontWeight: "bold",
                  color: palette().accent,
                }}
              >
                {spec.label}
              </Text>
            </Button>
          ))}
        </If>
      </View>

      <If when={props.controller !== undefined}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
          <Button
            testID="touch-key-top"
            accessibilityLabel="Scroll to top"
            onPress={() => props.controller?.scrollToTop()}
            style={{
              paddingHorizontal: 8,
              paddingVertical: 5,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: palette().border,
              backgroundColor: palette().surfaceElevated,
            }}
          >
            <Text style={{ fontSize: 11, color: palette().muted }}>Top</Text>
          </Button>

          <Button
            testID="touch-key-bottom"
            accessibilityLabel="Scroll to bottom"
            onPress={() => props.controller?.scrollToBottom()}
            style={{
              paddingHorizontal: 8,
              paddingVertical: 5,
              borderRadius: 6,
              borderWidth: 1,
              borderColor: palette().border,
              backgroundColor: palette().surfaceElevated,
            }}
          >
            <Text style={{ fontSize: 11, color: palette().muted }}>Bottom</Text>
          </Button>
        </View>
      </If>
    </View>
  );
}
