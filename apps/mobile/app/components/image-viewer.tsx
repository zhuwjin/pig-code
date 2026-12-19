import {
  cleanup,
  createAnimatedValue,
  effect,
  Image,
  linkedSignal,
  reduceMotion,
  safeAreaInsets,
  signal,
  Text,
  View,
} from "nsh";
import { Button, Dialog } from "nsh/base";
import { MediaSaver } from "pig-media";
import { t } from "../../../../packages/client-core/i18n";
import type { MobileAppController } from "../connection";
import { Icon } from "./icon";

export interface MobileImageViewerItem {
  src: string;
  label?: string;
}

const MIN_ZOOM = 1;
const MAX_ZOOM = 5;
const DOUBLE_TAP_ZOOM = 2.5;
const DOUBLE_TAP_MS = 260;
const SWIPE_CLOSE_Y = 100;
const SWIPE_CLOSE_VY = 900;
const SWIPE_NAV_X = 72;
const SWIPE_NAV_VX = 680;

const clamp = (value: number, bound: number) => Math.max(-bound, Math.min(bound, value));

export function MobileImageViewer(props: {
  controller: MobileAppController;
  images: MobileImageViewerItem[];
  index: number | null;
  onIndexChange: (index: number) => void;
  onClose: () => void;
}) {
  const insets = safeAreaInsets();
  const current = () => (props.index === null ? undefined : props.images[props.index]);
  const activeSrc = () => current()?.src ?? "";
  const natural = linkedSignal<{ width: number; height: number } | null>(() => {
    void activeSrc();
    return null;
  });
  const loadFailed = linkedSignal(() => {
    void activeSrc();
    return false;
  });
  const viewport = signal({ width: 0, height: 0 });
  const settledScale = linkedSignal(() => {
    void activeSrc();
    return 1;
  });
  const chromeVisible = linkedSignal(() => {
    void activeSrc();
    return true;
  });
  const saving = linkedSignal(() => {
    void activeSrc();
    return false;
  });
  const saved = linkedSignal(() => {
    void activeSrc();
    return false;
  });

  const scale = createAnimatedValue(1);
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  const enter = createAnimatedValue(0);
  const panActive = signal(true);

  let at = { scale: 1, x: 0, y: 0 };
  let lastTapAt = 0;
  let singleTapTimer: ReturnType<typeof setTimeout> | null = null;
  let savedTimer: ReturnType<typeof setTimeout> | null = null;
  let panResumeTimer: ReturnType<typeof setTimeout> | null = null;
  let pinching = false;
  let pinchEndedAt = 0;
  let pinchGen = 0;
  let tap = { x: 0, y: 0 };

  const clearTimers = () => {
    if (singleTapTimer !== null) {
      clearTimeout(singleTapTimer);
      singleTapTimer = null;
    }
    if (savedTimer !== null) {
      clearTimeout(savedTimer);
      savedTimer = null;
    }
    if (panResumeTimer !== null) {
      clearTimeout(panResumeTimer);
      panResumeTimer = null;
    }
  };
  cleanup(clearTimers);

  const resumePan = () => {
    if (panResumeTimer !== null) {
      clearTimeout(panResumeTimer);
      panResumeTimer = null;
    }
    if (!pinching && !panActive()) {
      panActive.set(true);
    }
  };

  effect(() => {
    if (props.index !== null && !current()) {
      queueMicrotask(() => props.onClose());
    }
  });

  effect(() => {
    const image = current();
    if (!image) {
      clearTimers();
      pinching = false;
      pinchEndedAt = 0;
      queueMicrotask(() => panActive.set(true));
      return;
    }
    pinching = false;
    pinchEndedAt = 0;
    queueMicrotask(() => panActive.set(true));
    at = { scale: 1, x: 0, y: 0 };
    scale.set(1);
    x.set(0);
    y.set(0);
    enter.set(reduceMotion() ? 1 : 0);
    if (!reduceMotion()) {
      enter.spring(1, { stiffness: 300, damping: 28 });
    }
  });

  const fitScale = () => {
    const v = viewport();
    const n = natural();
    if (!n || !n.width || !n.height || !v.width || !v.height) return 1;
    return Math.min(v.width / n.width, v.height / n.height);
  };

  const box = () => {
    const v = viewport();
    const n = natural();
    if (!n || !n.width || !n.height || !v.width || !v.height) {
      return { width: v.width || 360, height: v.height || 360 };
    }
    const k = fitScale();
    return { width: n.width * k, height: n.height * k };
  };

  const settle = (
    next: { scale: number; x: number; y: number },
    options?: { springOnlyIfClamped?: boolean },
  ) => {
    const s = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, next.scale));
    const b = box();
    const v = viewport();
    const boundX = Math.max(0, (b.width * s - v.width) / 2);
    const boundY = Math.max(0, (b.height * s - v.height) / 2);
    const clampedX = s <= 1.01 ? 0 : clamp(next.x, boundX);
    const clampedY = s <= 1.01 ? 0 : clamp(next.y, boundY);
    at = { scale: s, x: clampedX, y: clampedY };
    settledScale.set(at.scale);

    const onlyClamped = options?.springOnlyIfClamped === true;
    const scaleClamped = Math.abs(s - next.scale) > 0.005;
    const xClamped = Math.abs(clampedX - next.x) > 0.5;
    const yClamped = Math.abs(clampedY - next.y) > 0.5;

    if (!onlyClamped || scaleClamped) {
      scale.spring(at.scale, { stiffness: 320, damping: 30 });
    }
    if (!onlyClamped || xClamped) {
      x.spring(at.x, { stiffness: 320, damping: 30 });
    }
    if (!onlyClamped || yClamped) {
      y.spring(at.y, { stiffness: 320, damping: 30 });
    }
  };

  const navigate = (direction: -1 | 1) => {
    if (props.index === null) return;
    const next = props.index + direction;
    if (next >= 0 && next < props.images.length) {
      props.controller.hapticSelect();
      props.onIndexChange(next);
    }
  };

  const handleImagePress = () => {
    const now = Date.now();
    if (now - lastTapAt <= DOUBLE_TAP_MS) {
      if (singleTapTimer !== null) {
        clearTimeout(singleTapTimer);
        singleTapTimer = null;
      }
      lastTapAt = 0;
      props.controller.hapticSelect();
      if (at.scale > 1.05) {
        settle({ scale: 1, x: 0, y: 0 });
        return;
      }
      const v = viewport();
      const dx = tap.x - v.width / 2;
      const dy = tap.y - v.height / 2;
      settle({
        scale: DOUBLE_TAP_ZOOM,
        x: at.x + (at.scale - DOUBLE_TAP_ZOOM) * dx,
        y: at.y + (at.scale - DOUBLE_TAP_ZOOM) * dy,
      });
      return;
    }

    lastTapAt = now;
    if (singleTapTimer !== null) clearTimeout(singleTapTimer);
    singleTapTimer = setTimeout(() => {
      singleTapTimer = null;
      chromeVisible.update((visible) => !visible);
    }, DOUBLE_TAP_MS);
  };

  const handleSave = async () => {
    const image = current();
    if (!image || saving()) return;
    saving.set(true);
    try {
      const filename = image.label ? image.label : null;
      let result;
      if (image.src.startsWith("data:")) {
        result = await MediaSaver.saveDataUrl(image.src, filename);
      } else {
        const res = await fetch(image.src);
        if (!res.ok) {
          throw new Error(`HTTP ${res.status}`);
        }
        const buf = new Uint8Array(await res.arrayBuffer());
        const mime = res.headers.get("content-type")?.split(";")[0]?.trim() || "image/png";
        result = await MediaSaver.saveImage(buf, mime, filename);
      }

      if (result.saved) {
        props.controller.hapticNotify("success");
        saved.set(true);
        props.controller.showToast(t("image_viewer.saved_to_gallery"), "success");
        if (savedTimer !== null) clearTimeout(savedTimer);
        savedTimer = setTimeout(() => {
          savedTimer = null;
          saved.set(false);
        }, 2000);
      } else {
        props.controller.hapticNotify("error");
        props.controller.showToast(result.error || t("image_viewer.save_failed"), "error");
      }
    } catch (error) {
      props.controller.hapticNotify("error");
      const msg = error instanceof Error ? error.message : String(error);
      props.controller.showToast(msg || t("image_viewer.save_failed"), "error");
    } finally {
      saving.set(false);
    }
  };

  const zoomPercent = () => `${Math.round(settledScale() * 100)}%`;

  return (
    <If when={Boolean(current())}>
      <Dialog
        open
        android={{ statusBarTranslucent: true }}
        statusBar={{ hidden: true, foreground: "light", animated: true }}
        animation={reduceMotion() ? "none" : "fade"}
        backdropStyle={{ backgroundColor: "#000000" }}
        style={{ flex: 1 }}
        accessibilityLabel={t("mobile.chat.image_preview")}
        onOpenChange={({ open }) => {
          if (!open) props.onClose();
        }}
      >
        <View
          testID="mobile-image-viewer"
          style={{ flex: 1, backgroundColor: "#000000" }}
        >
          {/* Full-screen gesture surface kept free of interactive children so Android Box.java
              always delivers ACTION_DOWN directly here (avoids onInterceptTouchEvent pinch NPE). */}
          <View
            testID="mobile-image-viewer-surface"
            focusable={false}
            onLayout={({ bounds }) => viewport.set({ width: bounds.size.width, height: bounds.size.height })}
            onTouchStart={(event) => {
              tap = { x: event.locationX, y: event.locationY };
              if (!pinching && !panActive()) panActive.set(true);
            }}
            onTouchEnd={resumePan}
            onTouchCancel={resumePan}
            onPress={handleImagePress}
            pinch={{ scale }}
            pan={panActive() ? { x, y } : undefined}
            onPinchStart={() => {
              pinching = true;
              pinchGen += 1;
              if (panResumeTimer !== null) {
                clearTimeout(panResumeTimer);
                panResumeTimer = null;
              }
              if (panActive()) panActive.set(false);
            }}
            onPinchEnd={async (event) => {
              const gen = pinchGen;
              pinching = false;
              pinchEndedAt = Date.now();
              const liveScale = await scale.getValue();
              if (gen !== pinchGen) return;
              const fallbackScale = at.scale * (Number.isFinite(event.scale) && event.scale > 0 ? event.scale : 1);
              const rawScale = Number.isFinite(liveScale) && liveScale > 0 ? liveScale : fallbackScale;
              settle({ ...at, scale: rawScale }, { springOnlyIfClamped: true });
              if (panResumeTimer !== null) clearTimeout(panResumeTimer);
              panResumeTimer = setTimeout(() => {
                panResumeTimer = null;
                resumePan();
              }, 240);
            }}
            onPanEnd={(event) => {
              if (pinching || (pinchEndedAt > 0 && Date.now() - pinchEndedAt < 350)) {
                x.set(at.x);
                y.set(at.y);
                return;
              }
              const nextX = event.value?.x ?? at.x;
              const nextY = event.value?.y ?? at.y;
              const dx = nextX - at.x;
              const dy = nextY - at.y;
              if (at.scale <= 1.05) {
                if (dy > SWIPE_CLOSE_Y || event.velocity.y > SWIPE_CLOSE_VY) {
                  props.onClose();
                  return;
                }
                if (props.images.length > 1) {
                  if (dx < -SWIPE_NAV_X || event.velocity.x < -SWIPE_NAV_VX) {
                    navigate(1);
                    settle({ scale: 1, x: 0, y: 0 });
                    return;
                  }
                  if (dx > SWIPE_NAV_X || event.velocity.x > SWIPE_NAV_VX) {
                    navigate(-1);
                    settle({ scale: 1, x: 0, y: 0 });
                    return;
                  }
                }
                settle({ scale: 1, x: 0, y: 0 });
                return;
              }
              settle({ scale: at.scale, x: nextX, y: nextY }, { springOnlyIfClamped: true });
            }}
            class="absolute inset-0 items-center justify-center"
          >
            {/* Centered Loading / Error Indicator while Full-Screen Image Decodes */}
            <If when={natural() === null && !loadFailed()}>
              <View
                testID="mobile-image-viewer-loading"
                class="pointer-events-none absolute inset-0 items-center justify-center"
              >
                <View class="h-14 w-14 items-center justify-center rounded-2xl border border-white/15 bg-white/10">
                  <Icon name="loader-circle" size={22} class="animate-spin" color="#ffffff" />
                </View>
              </View>
            </If>
            <If when={loadFailed()}>
              <View
                testID="mobile-image-viewer-error"
                class="pointer-events-none absolute inset-0 items-center justify-center"
              >
                <View class="h-16 w-16 items-center justify-center rounded-2xl border border-white/15 bg-white/10">
                  <Icon name="image-off" size={26} color="#ffffff" />
                </View>
              </View>
            </If>

            {/* Zoomable & Pannable Image Frame (non-interactive so gestures stay on surface) */}
            <View
              testID="mobile-image-viewer-frame"
              class="pointer-events-none"
              accessibilityLabel={current()?.label ?? t("mobile.chat.image_preview")}
              role="image"
              style={{
                width: box().width,
                height: box().height,
                opacity: enter,
                translate: [x, y],
                scale: scale.mul(enter.interpolate({ inputRange: [0, 1], outputRange: [0.94, 1] })),
              }}
            >
              <Image
                src={current()?.src ?? ""}
                fadeDuration={120}
                onLoad={({ size }) => {
                  loadFailed.set(false);
                  natural.set({ width: size.width, height: size.height });
                }}
                onError={() => loadFailed.set(true)}
                style={{ width: "100%", height: "100%", objectFit: "contain" }}
              />
            </View>
          </View>

          {/* Top Floating Bar */}
          <If when={chromeVisible()}>
            <View
              onPress={() => {}}
              class="absolute left-3.5 right-3.5 z-10 flex-row items-center justify-between gap-2"
              style={{ top: Math.max(insets().top, 12) + 10 }}
            >
              <Button
                testID="mobile-image-viewer-close"
                accessibilityLabel={t("mobile.chat.close")}
                class="h-9 w-9 items-center justify-center rounded-full border border-white/15 bg-black/70"
                style={{ glassEffect: "regular interactive", backdropFilter: "blur(16px)" }}
                onPress={props.onClose}
              >
                <Icon name="x" size={18} color="#ffffff" />
              </Button>

              <If when={props.images.length > 1 || Boolean(current()?.label)}>
                <View
                  class="max-w-[55%] flex-row items-center gap-1.5 rounded-full border border-white/15 bg-black/70 px-3 py-1.5"
                  style={{ glassEffect: "regular", backdropFilter: "blur(16px)" }}
                >
                  <If when={Boolean(current()?.label)}>
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs font-medium text-white/95">
                      {current()?.label ?? ""}
                    </Text>
                  </If>
                  <If when={props.images.length > 1 && props.index !== null}>
                    <Text class="shrink-0 text-xs text-white/65">
                      {`${(props.index ?? 0) + 1}/${props.images.length}`}
                    </Text>
                  </If>
                </View>
              </If>

              <Button
                testID="mobile-image-viewer-zoom-label"
                accessibilityLabel={t("image_viewer.reset_zoom")}
                class="h-9 min-w-[54px] items-center justify-center rounded-full border border-white/15 bg-black/70 px-3"
                style={{ glassEffect: "regular interactive", backdropFilter: "blur(16px)" }}
                onPress={() => {
                  props.controller.hapticSelect();
                  settle({ scale: 1, x: 0, y: 0 });
                }}
              >
                <Text class="text-xs font-medium text-white/90">{zoomPercent()}</Text>
              </Button>
            </View>
          </If>

          {/* Bottom Floating Controls Pill */}
          <If when={chromeVisible()}>
            <View
              onPress={() => {}}
              class="absolute left-4 right-4 z-10 items-center"
              style={{ bottom: insets().bottom + 18 }}
            >
              <View
                class="flex-row items-center gap-1 rounded-full border border-white/15 bg-black/75 px-2 py-1.5"
                style={{ glassEffect: "regular", backdropFilter: "blur(16px)" }}
              >
                <If when={props.images.length > 1 && props.index !== null}>
                  <Button
                    testID="mobile-image-viewer-prev"
                    accessibilityLabel={t("image_viewer.previous")}
                    disabled={props.index === 0}
                    class="h-9 w-9 items-center justify-center rounded-full disabled:opacity-35"
                    onPress={() => navigate(-1)}
                  >
                    <Icon name="chevron-left" size={18} color="#ffffff" />
                  </Button>
                  <Button
                    testID="mobile-image-viewer-next"
                    accessibilityLabel={t("image_viewer.next")}
                    disabled={props.index === null || props.index + 1 >= props.images.length}
                    class="h-9 w-9 items-center justify-center rounded-full disabled:opacity-35"
                    onPress={() => navigate(1)}
                  >
                    <Icon name="chevron-right" size={18} color="#ffffff" />
                  </Button>
                  <View class="mx-0.5 h-4 w-px bg-white/20" />
                </If>

                <Button
                  testID="mobile-image-viewer-zoom-out"
                  accessibilityLabel={t("image_viewer.zoom_out")}
                  disabled={settledScale() <= MIN_ZOOM + 0.01}
                  class="h-9 w-9 items-center justify-center rounded-full disabled:opacity-35"
                  onPress={() => {
                    props.controller.hapticSelect();
                    settle({ ...at, scale: at.scale / 1.4 });
                  }}
                >
                  <Icon name="zoom-out" size={17} color="#ffffff" />
                </Button>

                <Button
                  testID="mobile-image-viewer-fit"
                  accessibilityLabel={t("image_viewer.fit")}
                  disabled={settledScale() <= MIN_ZOOM + 0.01}
                  class="h-9 w-9 items-center justify-center rounded-full disabled:opacity-35"
                  onPress={() => {
                    props.controller.hapticSelect();
                    settle({ scale: 1, x: 0, y: 0 });
                  }}
                >
                  <Icon name="rotate-ccw" size={16} color="#ffffff" />
                </Button>

                <Button
                  testID="mobile-image-viewer-zoom-in"
                  accessibilityLabel={t("image_viewer.zoom_in")}
                  disabled={settledScale() >= MAX_ZOOM - 0.01}
                  class="h-9 w-9 items-center justify-center rounded-full disabled:opacity-35"
                  onPress={() => {
                    props.controller.hapticSelect();
                    settle({ ...at, scale: at.scale * 1.4 });
                  }}
                >
                  <Icon name="zoom-in" size={17} color="#ffffff" />
                </Button>

                <View class="mx-0.5 h-4 w-px bg-white/20" />

                <Button
                  testID="mobile-image-viewer-save"
                  accessibilityLabel={t("image_viewer.save")}
                  disabled={saving()}
                  class="h-9 flex-row items-center gap-1.5 rounded-full bg-white/15 px-3.5 disabled:opacity-50"
                  onPress={() => void handleSave()}
                >
                  <Icon name={saved() ? "check" : "download"} size={15} color="#ffffff" />
                  <Text class="text-xs font-medium text-white">
                    {saving()
                      ? t("image_viewer.saving")
                      : saved()
                        ? t("image_viewer.saved")
                        : t("image_viewer.save")}
                  </Text>
                </Button>
              </View>
            </View>
          </If>
        </View>
      </Dialog>
    </If>
  );
}
