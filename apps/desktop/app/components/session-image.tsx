import { Image, View, computed, linkedSignal, token } from "nsh";
import { Button } from "nsh/base";
import type { AgentStore } from "../../../../packages/client-core";
import { Icon } from "./icon";

/**
 * Thumbnail tile for session images that shows a pulsing placeholder while
 * fetching or decoding, cross-fades the loaded image in, and retries on tap
 * if loading failed.
 */
export function SessionImageTile(props: {
  store: AgentStore;
  sessionId: () => string | null;
  imageNumber: () => number;
  class: string;
  imageClass?: string;
  objectFit?: "cover" | "contain";
  iconSize?: number;
  testID?: string;
  accessibilityLabel?: string;
  onPress: (src: string) => void;
}) {
  const src = () => {
    const sid = props.sessionId();
    return sid ? props.store.sessionImageSource(sid, props.imageNumber()) : "";
  };
  const status = () => {
    const sid = props.sessionId();
    return sid ? props.store.sessionImageStatus(sid, props.imageNumber()) : "loading";
  };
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
  const iconSize = props.iconSize ?? 16;

  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.accessibilityLabel}
      class={`relative overflow-hidden bg-muted/70 ${props.class}`}
      onPress={() => {
        const sid = props.sessionId();
        if (isError()) {
          if (sid) props.store.retrySessionImage(sid, props.imageNumber());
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
