import { reduceMotion } from "nsh";
import type { MacOSProps, ViewStyle, WindowsProps } from "nsh";

/** Native macOS menu material behind popup windows (AppKit NSVisualEffectView). */
export const POPUP_MACOS: MacOSProps = {
  backdrop: { material: "menu", blending: "behindWindow" },
};

/** Native macOS popover material behind floating panels. */
export const POPOVER_MACOS: MacOSProps = {
  backdrop: { material: "popover", blending: "behindWindow" },
};

/** Native macOS sidebar vibrancy behind the left navigation rail. */
export const SIDEBAR_MACOS: MacOSProps = {
  backdrop: { material: "sidebar", blending: "behindWindow" },
};

/** Native Windows 11 flyout Acrylic blur behind popup menus and popovers. */
export const POPUP_WINDOWS: WindowsProps = {
  backdrop: { material: "blur" },
};

/** Translucent glass fallback for Linux / older macOS / Win10 popups. */
export const POPUP_GLASS_STYLE: ViewStyle = {
  backdropFilter: "blur(18px)",
};

/** Subtle modal backdrop blur for dialogs so foreground panels pop cleanly. */
export const DIALOG_BACKDROP_BLUR_STYLE: ViewStyle = {
  backdropFilter: "blur(6px)",
};

/** macOS 26+ Liquid Glass + Windows/Linux translucent blur for floating chrome. */
export const FLOATING_GLASS_STYLE: ViewStyle = {
  glassEffect: "regular",
  backdropFilter: "blur(18px)",
};

/** Interactive Liquid Glass (press swell & highlight on macOS 27+) + blur fallback. */
export const FLOATING_INTERACTIVE_GLASS_STYLE: ViewStyle = {
  glassEffect: "regular interactive",
  backdropFilter: "blur(18px)",
};

/** Smooth 150ms scale+fade transition class for native popup menus and popovers. */
export const POPUP_MOTION_CLASS = "transition-[opacity,transform] duration-150 ease-out";

/** Spread onto `<Menu>`, `<ContextMenu>`, `<Popover>`, or `<Select>` for native Acrylic/Vibrancy + subtle entrance motion. */
export function popupGlassProps(kind: "menu" | "popover" = "menu"): {
  popupMacos: MacOSProps;
  popupWindows: WindowsProps;
  popupStyle: ViewStyle;
  popupStartingClass?: string;
  popupEndingClass?: string;
} {
  const base = {
    popupMacos: kind === "popover" ? POPOVER_MACOS : POPUP_MACOS,
    popupWindows: POPUP_WINDOWS,
    popupStyle: POPUP_GLASS_STYLE,
  };
  if (reduceMotion()) return base;
  return {
    ...base,
    popupStartingClass: "opacity-0 scale-95",
    popupEndingClass: "opacity-0 scale-95",
  };
}
