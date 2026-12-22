import { colorScheme, token, View } from "nsh";
import { BorderBeam, ThinkingOrb } from "nsh-thinking-orbs";
import {
  resolveOrbVariant,
  type BorderBeamPreference,
  type OrbVariant,
} from "../../../../packages/client-core";
import type { MobileAppController } from "../connection";
import { Icon } from "./icon";

export function ActivityOrb(props: {
  variant?: OrbVariant;
  size?: number;
  active?: boolean;
  phase?: number | null;
  controller?: MobileAppController;
  color?: string | null;
  ignorePreference?: boolean;
}) {
  const edge = () => props.size ?? 18;
  const darkSurface = () => {
    const pref = props.controller?.appearance();
    if (pref === "dark") return true;
    if (pref === "light") return false;
    return colorScheme() === "dark";
  };
  const resolvedVariant = (): OrbVariant | null => {
    const semantic = props.variant ?? "working";
    if (props.ignorePreference) return semantic;
    const pref = props.controller?.orbStyle() ?? "auto";
    return resolveOrbVariant(pref, semantic);
  };

  return (
    <View
      class="shrink-0 items-center justify-center"
      style={{ width: edge(), height: edge() }}
    >
      <If when={resolvedVariant() === null}>
        <Icon
          name="loader-circle"
          size={Math.max(12, Math.round(edge() * 0.85))}
          class="animate-spin"
          color={token("muted-foreground")}
        />
      </If>
      <If when={resolvedVariant() !== null}>
        <ThinkingOrb
          variant={resolvedVariant()!}
          size={edge() >= 30 ? "small" : "compact"}
          edge={edge()}
          darkSurface={darkSurface()}
          color={props.color ?? null}
          active={props.active ?? true}
          phase={props.phase ?? null}
        />
      </If>
    </View>
  );
}

export function ActiveBorderBeam(props: {
  controller?: MobileAppController;
  variant?: BorderBeamPreference;
  borderRadius?: number;
  strength?: number;
  active?: boolean;
}) {
  const beam = (): BorderBeamPreference => props.variant ?? props.controller?.borderBeam() ?? "off";
  const theme = () => {
    const pref = props.controller?.appearance();
    if (pref === "dark") return "dark";
    if (pref === "light") return "light";
    return colorScheme() === "dark" ? "dark" : "light";
  };

  return (
    <If when={beam() !== "off"}>
      <BorderBeam
        borderRadius={props.borderRadius ?? 20}
        colorVariant={beam()}
        size="md"
        strength={props.strength ?? 0.85}
        theme={theme()}
        active={props.active ?? true}
      />
    </If>
  );
}
