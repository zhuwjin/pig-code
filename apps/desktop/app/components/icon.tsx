import { Image, token, type TextStyle } from "nsh";
import { Icon as NshIcon } from "nsh-icon";
import { ICON_URIS, type IconName, type LucideIconName } from "../../../../packages/client-core";
import pigIcon from "../../assets/icons/pig.svg";

export type { IconName };

export function iconTint(name: IconName, color?: string): string | undefined {
  return name === "pig" ? undefined : (color ?? token("foreground"));
}

export function Icon(props: {
  name: IconName;
  color?: string;
  size?: number;
  class?: string;
  testID?: string;
}) {
  const size = props.size ?? 16;
  if (props.name === "pig") {
    return (
      <Image
        testID={props.testID}
        src={pigIcon}
        accessibilityLabel="Pig Code"
        class={props.class ?? "shrink-0"}
        style={{ objectFit: "contain", width: size, height: size }}
      />
    );
  }
  return (
    <NshIcon
      testID={props.testID}
      icon={ICON_URIS[props.name as LucideIconName]}
      size={size}
      class={props.class ?? "shrink-0"}
      style={{ color: iconTint(props.name, props.color), pointerEvents: "none" } as TextStyle}
    />
  );
}
