import { Image, View, computed, linkedSignal, token } from "nsh";
import { Button } from "nsh/base";
import type { AgentStore } from "../../../../packages/client-core";
import { Icon } from "./icon";

/**
 * Thumbnail tile for session images that reserves its layout box immediately,
 * shows a pulsing placeholder while fetching or decoding, fades the image in,
 * and supports tap-to-retry if loading fails.
 */
export function SessionImageTile(props: {
  store: AgentStore;
  sessionId: string;
  imageNumber: number;
  class: string;
  imageClass?: string;
  objectFit?: "cover" | "contain";
  iconSize?: number;
  testID?: string;
  accessibilityLabel?: string;
  onPress: (src: string) => void;
}) {
  const src = () => props.store.sessionImageSource(props.sessionId, props.imageNumber);
  const status = () => props.store.sessionImageStatus(props.sessionId, props.imageNumber);
  const srcKey = computed(() => src());
  const decoded = linkedSignal(() => {
    void srcKey();
    return false;
  });
  const decodeFailed = linkedSignal(() => {
    void srcKey();
    return false;
  });

  const isError = () => status() === "error" || decodeFailed();
  const showPlaceholder = () => !isError() && (status() === "loading" || !decoded());
  const iconSize = props.iconSize ?? 18;

  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      class={`relative overflow-hidden bg-muted/70 ${props.class}`}
      onPress={() => {
        if (isError()) {
          props.store.retrySessionImage(props.sessionId, props.imageNumber);
          return;
        }
        const current = src();
        if (current) props.onPress(current);
      }}
    >
      <If when={showPlaceholder()}>
        <View
          testID={props.testID ? `${props.testID}-placeholder` : undefined}
          class="absolute inset-0 items-center justify-center bg-muted/85 animate-pulse"
          style={{ pointerEvents: "none" }}
        >
          <Icon name="image" size={iconSize} color={token("muted-foreground")} />
        </View>
      </If>
      <If when={isError()}>
        <View
          testID={props.testID ? `${props.testID}-error` : undefined}
          class="absolute inset-0 items-center justify-center bg-muted/90"
          style={{ pointerEvents: "none" }}
        >
          <Icon name="image-off" size={iconSize} color={token("muted-foreground")} />
        </View>
      </If>
      <If when={src().length > 0 && !decodeFailed()}>
        <Image
          src={src()}
          fadeDuration={150}
          class={props.imageClass ?? "h-full w-full"}
          style={{ objectFit: props.objectFit ?? "cover" }}
          onLoad={() => decoded.set(true)}
          onError={() => decodeFailed.set(true)}
        />
      </If>
    </Button>
  );
}
