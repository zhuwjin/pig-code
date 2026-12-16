import { Text, View, cleanup, platform, safeArea, signal, token } from "nsh";
import { Button } from "nsh/base";
import { BackHandler } from "nsh/mobile";
import { QrScanner, QrScannerView } from "pig-qr-scanner";
import { t } from "../../../../packages/client-core";
import { Icon } from "./icon";

export type ScannerUnavailableReason = "unavailable" | "denied" | "error";

export function NativeQrScannerOverlay(props: {
  onCode: (code: string) => void;
  onClose: () => void;
  onUnavailable: (reason: ScannerUnavailableReason, detail?: string) => void;
}) {
  const ready = signal(false);
  const torch = signal(false);
  let closed = false;

  cleanup(() => {
    closed = true;
  });

  if (platform.os === "android") {
    cleanup(
      BackHandler.on("press", () => {
        if (!closed) {
          closed = true;
          props.onClose();
        }
        return true;
      }),
    );
  }

  void (async () => {
    try {
      const available = await QrScanner.available();
      if (closed) return;
      if (!available) {
        closed = true;
        props.onUnavailable("unavailable");
        return;
      }
      const granted = await QrScanner.requestPermission();
      if (closed) return;
      if (!granted) {
        closed = true;
        props.onUnavailable("denied");
        return;
      }
      ready.set(true);
    } catch (err) {
      if (!closed) {
        closed = true;
        props.onUnavailable("error", err instanceof Error ? err.message : String(err));
      }
    }
  })();

  const insets = () => safeArea();

  return (
    <View
      testID="mobile-qr-scanner"
      style={{
        position: "absolute",
        top: 0,
        right: 0,
        bottom: 0,
        left: 0,
        zIndex: 50,
        backgroundColor: "#09090b",
      }}
    >
      {/* Live native camera viewfinder (Android TextureView / iOS AVFoundation) */}
      <If when={ready()}>
        <QrScannerView
          testID="mobile-qr-scanner-native-view"
          active={ready()}
          torch={torch()}
          style={{
            position: "absolute",
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
          }}
          onScan={({ code }) => {
            const trimmed = code.trim();
            if (!closed && trimmed) {
              closed = true;
              props.onCode(trimmed);
            }
          }}
          onError={({ message }) => {
            if (!closed) {
              closed = true;
              props.onUnavailable("error", message);
            }
          }}
        />
      </If>

      {/* Top controls: Close + Torch */}
      <View
        class="flex-row items-center justify-between px-4"
        style={{ paddingTop: Math.max(16, insets().top + 10) }}
      >
        <Button
          testID="mobile-qr-scanner-close"
          accessibilityLabel={t("mobile.connect.scanner_close")}
          class="flex-row items-center gap-1.5 rounded-full border border-white/25 bg-black/55 px-3.5 py-2"
          onPress={() => {
            if (!closed) {
              closed = true;
              props.onClose();
            }
          }}
        >
          <Icon name="x" size={15} color="#ffffff" />
          <Text class="text-xs font-medium text-white">{t("mobile.connect.scanner_close")}</Text>
        </Button>

        <Button
          testID="mobile-qr-scanner-torch"
          accessibilityLabel={t("mobile.connect.scanner_torch")}
          class={torch()
            ? "flex-row items-center gap-1.5 rounded-full border border-white bg-white px-3.5 py-2"
            : "flex-row items-center gap-1.5 rounded-full border border-white/25 bg-black/55 px-3.5 py-2"}
          onPress={() => torch.update((v) => !v)}
        >
          <Icon name="flashlight" size={15} color={torch() ? "#09090b" : "#ffffff"} />
          <Text class={torch() ? "text-xs font-semibold text-black" : "text-xs font-medium text-white"}>
            {t("mobile.connect.scanner_torch")}
          </Text>
        </Button>
      </View>

      {/* Center reticle frame & helper copy (pointerEvents=none so taps focus Camera2) */}
      <View style={{ pointerEvents: "none" }} class="flex-1 items-center justify-center gap-6 px-6">
        <View
          class="relative h-60 w-60 rounded-2xl border-2 border-white/80"
          style={{ backgroundColor: "transparent" }}
        >
          {/* Four corner accent markers */}
          <View class="absolute -left-0.5 -top-0.5 h-7 w-7 rounded-tl-2xl border-l-4 border-t-4 border-white" />
          <View class="absolute -right-0.5 -top-0.5 h-7 w-7 rounded-tr-2xl border-r-4 border-t-4 border-white" />
          <View class="absolute -bottom-0.5 -left-0.5 h-7 w-7 rounded-bl-2xl border-b-4 border-l-4 border-white" />
          <View class="absolute -bottom-0.5 -right-0.5 h-7 w-7 rounded-br-2xl border-b-4 border-r-4 border-white" />
        </View>

        <View class="items-center gap-1.5 rounded-2xl bg-black/55 px-4 py-3">
          <Text class="text-center text-sm font-semibold text-white">
            {t("mobile.connect.scanner_title")}
          </Text>
          <Text class="text-center text-xs leading-5 text-white/75">
            {t("mobile.connect.scanner_hint")}
          </Text>
        </View>
      </View>

      {/* Bottom safe spacer */}
      <View style={{ height: Math.max(24, insets().bottom + 12) }}>
        <Text class="hidden">{token("background")}</Text>
      </View>
    </View>
  );
}
