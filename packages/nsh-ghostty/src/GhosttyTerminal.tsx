import { cleanup, colorScheme, platform, View } from "nsh";
import {
  GhosttyProvider,
  GhosttyTerminal as NativeGhosttyTerminal,
  type GhosttyTerminalRef as NativeGhosttyTerminalRef,
} from "nsh-ghostty/native";
import { serializeCustomTheme } from "./controller";
import { TerminalContextMenu } from "./TerminalContextMenu";
import { TerminalSearchBar } from "./TerminalSearchBar";
import { TerminalStatusBar } from "./TerminalStatusBar";
import { TerminalTouchBar } from "./TerminalTouchBar";
import { resolveTerminalTheme } from "./themes";
import type {
  GhosttyTerminalProps,
  TerminalRendererMode,
  TerminalThemeName,
} from "./types";

export { GhosttyProvider };

/**
 * Ergonomic Ghostty (`libghostty-vt`) terminal component for Native Shell.
 *
 * Wraps the native `<GhosttyTerminal>` GPU/Canvas component, optionally binding a
 * `TerminalController` to mirror all VT events into reactive NSH signals and
 * render built-in `<TerminalSearchBar>`, `<TerminalContextMenu>`,
 * `<TerminalTouchBar>`, and `<TerminalStatusBar>` chrome.
 */
export function GhosttyTerminal(props: GhosttyTerminalProps) {
  let attachedRef: NativeGhosttyTerminalRef | null = null;

  cleanup(() => {
    if (attachedRef) {
      props.controller?._detach(attachedRef);
      attachedRef = null;
    }
  });

  const activeTheme = (): TerminalThemeName =>
    props.theme ?? props.controller?.theme() ?? "auto";

  const activeRenderer = (): TerminalRendererMode =>
    props.renderer ?? props.controller?.renderer() ?? "auto";

  const activeFontSize = () => props.fontSize ?? props.controller?.fontSize();

  const activeLineHeight = () => {
    if (props.lineHeight !== undefined) return props.lineHeight;
    if (props.fontSize === undefined && props.controller) {
      return props.controller.lineHeight();
    }
    return undefined;
  };

  const activeLigatures = () =>
    props.ligatures ?? props.controller?.ligatures() ?? true;

  const activeCustomTheme = () => {
    if (props.customTheme !== undefined) {
      return serializeCustomTheme(props.customTheme);
    }
    return props.controller?.customTheme() ?? null;
  };

  const activePostProcessShader = () => {
    if (props.postProcessShader !== undefined) {
      return props.postProcessShader;
    }
    return props.controller?.postProcessShader() ?? null;
  };

  const palette = () => resolveTerminalTheme(activeTheme(), colorScheme());

  const handleRef = (nativeRef: NativeGhosttyTerminalRef) => {
    attachedRef = nativeRef;
    props.controller?._attach(nativeRef);
    const userRef = props.ref;
    if (typeof userRef === "function") {
      userRef(nativeRef);
    }
  };

  return (
    <View
      testID={props.testID}
      class={props.class}
      classList={props.classList}
      activeStyle={props.activeStyle}
      hoverStyle={props.hoverStyle}
      focusStyle={props.focusStyle}
      focusWithinStyle={props.focusWithinStyle}
      focusVisibleStyle={props.focusVisibleStyle}
      disabledStyle={props.disabledStyle}
      tooltip={props.tooltip}
      onLayout={props.onLayout}
      onFileDragEnter={props.onFileDragEnter}
      onFileDragLeave={props.onFileDragLeave}
      onFileDrop={props.onFileDrop}
      onMouseEnter={props.onMouseEnter}
      onMouseMove={props.onMouseMove}
      onMouseLeave={props.onMouseLeave}
      onMouseUp={props.onMouseUp}
      style={[
        {
          position: "relative",
          overflow: "hidden",
          backgroundColor: palette().background,
        },
        props.style,
      ]}
    >
      <View style={{ flex: 1, position: "relative" }}>
        <NativeGhosttyTerminal
          ref={handleRef}
          class={props.terminalClass}
          style={[{ flex: 1 }, props.terminalStyle]}
          scrollback={props.scrollback}
          fontFamily={props.fontFamily}
          fontSize={activeFontSize()}
          lineHeight={activeLineHeight()}
          theme={activeTheme()}
          renderer={activeRenderer()}
          ligatures={activeLigatures()}
          customTheme={activeCustomTheme()}
          autoDetectLinks={props.autoDetectLinks}
          clipboardRead={props.clipboardRead}
          postProcessShader={activePostProcessShader()}
          cursorStyle={props.cursorStyle}
          cursorBlink={props.cursorBlink}
          macosOptionAsAlt={props.macosOptionAsAlt}
          mouseReporting={props.mouseReporting}
          clipboardWrite={props.clipboardWrite}
          padding={props.padding}
          accessibilityLabel={props.accessibilityLabel}
          onData={(e) => {
            props.onData?.(e);
          }}
          onResize={(e) => {
            props.controller?._onResize(e.cols, e.rows);
            props.onResize?.(e);
          }}
          onTitleChange={(e) => {
            props.controller?._onTitleChange(e.title);
            props.onTitleChange?.(e);
          }}
          onPwdChange={(e) => {
            props.controller?._onPwdChange(e.pwd);
            props.onPwdChange?.(e);
          }}
          onBell={() => {
            props.controller?._onBell();
            props.onBell?.();
          }}
          onClipboardWrite={(e) => {
            props.onClipboardWrite?.(e);
          }}
          onClipboardRead={(e) => {
            props.onClipboardRead?.(e);
          }}
          onNotification={(e) => {
            props.controller?._onNotification(e.title, e.body);
            props.onNotification?.(e);
          }}
          onProgress={(e) => {
            props.controller?._onProgress(e.state, e.progress);
            props.onProgress?.(e);
          }}
          onSelectionChange={(e) => {
            props.controller?._onSelectionChange(e.text);
            props.onSelectionChange?.(e);
          }}
          onHyperlinkClick={(e) => {
            props.onHyperlinkClick?.(e);
          }}
          onContextMenu={(e) => {
            if (props.showContextMenu && props.controller) {
              props.controller._onContextMenu(e);
            }
            props.onContextMenu?.(e);
          }}
        />

        <If
          when={Boolean(
            props.controller &&
              props.showSearchBar !== false &&
              props.controller.searchOpen(),
          )}
        >
          <View
            style={{
              position: "absolute",
              top: 10,
              right: 12,
              zIndex: 20,
            }}
          >
            <TerminalSearchBar
              controller={props.controller!}
              theme={activeTheme()}
            />
          </View>
        </If>

        <If
          when={Boolean(
            props.controller &&
              props.showContextMenu &&
              props.controller.contextMenu() !== null,
          )}
        >
          <View
            style={{
              position: "absolute",
              top: 0,
              left: 0,
              right: 0,
              bottom: 0,
              zIndex: 30,
            }}
            onPress={() => props.controller?.closeContextMenu()}
          >
            <View
              style={{
                position: "absolute",
                top: Math.max(8, Math.min(260, props.controller?.contextMenu()?.y ?? 16)),
                left: Math.max(8, Math.min(480, props.controller?.contextMenu()?.x ?? 16)),
              }}
            >
              <TerminalContextMenu
                controller={props.controller!}
                selection={props.controller?.contextMenu()?.selection}
                theme={activeTheme()}
                onCopy={props.onCopy}
                onPaste={props.onPasteRequest}
                onClose={() => props.controller?.closeContextMenu()}
              />
            </View>
          </View>
        </If>
      </View>

      <If
        when={
          props.showTouchBar === true ||
          (props.showTouchBar === "auto" && !platform.desktop)
        }
      >
        <TerminalTouchBar
          controller={props.controller}
          theme={activeTheme()}
          onSendKey={(data) => props.onData?.({ data })}
        />
      </If>

      <If when={Boolean(props.controller && props.showStatusBar)}>
        <TerminalStatusBar
          controller={props.controller!}
          theme={activeTheme()}
          extra={props.statusBarExtra}
        />
      </If>
    </View>
  );
}
