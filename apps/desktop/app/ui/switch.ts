export type SwitchSize = "sm" | "md" | "lg";

export interface SwitchClassSet {
  readonly trackClass: string;
  readonly thumbClass: string;
}

const SWITCH_CLASSES: Record<SwitchSize, SwitchClassSet> = {
  sm: {
    trackClass:
      "h-4 w-7 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary disabled:opacity-40 motion-reduce:transition-none",
    thumbClass:
      "size-4 translate-x-0 scale-75 rounded-full bg-background shadow-sm transition-transform checked:translate-x-3 motion-reduce:transition-none",
  },
  md: {
    trackClass:
      "h-5 w-9 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary disabled:opacity-40 motion-reduce:transition-none",
    thumbClass:
      "size-5 translate-x-0 scale-[0.8] rounded-full bg-background shadow-sm transition-transform checked:translate-x-4 motion-reduce:transition-none",
  },
  lg: {
    trackClass:
      "h-6 w-10 shrink-0 rounded-full bg-muted transition-colors checked:bg-primary disabled:opacity-40 motion-reduce:transition-none",
    thumbClass:
      "size-6 translate-x-0 scale-[0.8333] rounded-full bg-background shadow-sm transition-transform checked:translate-x-4 motion-reduce:transition-none",
  },
};

/**
 * Returns DPI-concentric `trackClass` / `thumbClass` pairs for `nsh/base`'s
 * `<Switch>`. Uses a full-height thumb scaled from its geometric center
 * instead of `p-0.5` so fractional scales (125%, 175%) stay concentric without
 * 1px layout pixel-snapping drift, and keeps an explicit `translate-x-0` base
 * op so `transition-transform` interpolates smoothly between checked states.
 */
export function switchClasses(size: SwitchSize = "md"): SwitchClassSet {
  return SWITCH_CLASSES[size];
}
