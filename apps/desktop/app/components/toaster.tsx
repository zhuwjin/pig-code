import { Overlay, Text, View, token } from "nsh";
import { Button, Toast, ToastStack } from "nsh/base";
import { t } from "../i18n";
import {
  TOAST_MOTION,
  dismissNewestToast,
  dismissToast,
  setToastExpanded,
  triggerToastAction,
  visibleToasts,
  type ToastPayload,
} from "../toast";
import { Icon } from "./icon";

function toastPayload(raw: unknown): ToastPayload {
  if (raw && typeof raw === "object") {
    const obj = raw as Partial<ToastPayload>;
    return {
      message: typeof obj.message === "string" ? obj.message : "",
      kind: obj.kind === "error" || obj.kind === "success" ? obj.kind : "info",
      actionLabel: typeof obj.actionLabel === "string" ? obj.actionLabel : undefined,
      actionTestID: typeof obj.actionTestID === "string" ? obj.actionTestID : undefined,
      testID: typeof obj.testID === "string" ? obj.testID : undefined,
    };
  }
  return { message: String(raw ?? ""), kind: "info" };
}

export function Toaster() {
  return (
    <If when={visibleToasts().length > 0}>
      <Overlay
        testID="app-toaster-overlay"
        style={{ left: 0, right: 0, top: 48, alignItems: "center", pointerEvents: "box-none" }}
      >
        <ToastStack
          testID="app-toast-stack"
          placement="topCenter"
          motion={TOAST_MOTION}
          class="w-[380px]"
          style={{ pointerEvents: "auto" }}
          onExpandedChange={({ expanded }) => setToastExpanded(expanded)}
          onCancel={dismissNewestToast}
        >
          <Each of={visibleToasts()} key={(entry) => entry.id}>
            {(entry) => {
              const payload = () => toastPayload(entry().value);
              const isError = () => payload().kind === "error";
              const isSuccess = () => payload().kind === "success";
              return (
                <Toast
                  testID={payload().testID ?? `app-toast-${payload().kind}`}
                  transitionStatus={entry().status}
                  role={isError() ? "alert" : "status"}
                  accessibilityLabel={payload().message}
                  swipeDirection="right"
                  onDismissRequest={() => dismissToast(entry().id)}
                  startingClass="opacity-0 -translate-y-2 scale-95"
                  endingClass="opacity-0 translate-x-4 scale-95"
                  swipingClass="transition-none"
                  class={
                    isError()
                      ? "w-full flex-row items-start gap-2.5 rounded-xl border border-destructive/45 bg-popover px-3.5 py-3 shadow-lg transition-all duration-200"
                      : isSuccess()
                        ? "w-full flex-row items-start gap-2.5 rounded-xl border border-success/40 bg-popover px-3.5 py-3 shadow-lg transition-all duration-200"
                        : "w-full flex-row items-start gap-2.5 rounded-xl border border-border bg-popover px-3.5 py-3 shadow-lg transition-all duration-200"
                  }
                >
                  <View class="mt-0.5 shrink-0">
                    <Icon
                      name={isError() ? "circle-alert" : isSuccess() ? "circle-check" : "info"}
                      size={15}
                      color={token(isError() ? "destructive" : isSuccess() ? "success" : "primary")}
                    />
                  </View>
                  <View class="min-w-0 flex-1 gap-2">
                    <Text
                      style={{ userSelect: "text" }}
                      class={
                        isError()
                          ? "text-xs leading-5 text-destructive"
                          : "text-xs leading-5 text-foreground"
                      }
                    >
                      {payload().message}
                    </Text>
                    <If when={Boolean(payload().actionLabel)}>
                      <View class="flex-row">
                        <Button
                          testID={payload().actionTestID}
                          class={
                            isError()
                              ? "rounded-(--radius) border border-destructive/40 bg-destructive/10 px-2.5 py-1 hover:bg-destructive/20"
                              : "rounded-(--radius) bg-primary px-2.5 py-1 hover:opacity-90"
                          }
                          onPress={() => triggerToastAction(entry().id)}
                        >
                          <Text
                            class={
                              isError()
                                ? "text-[11px] font-medium text-destructive"
                                : "text-[11px] font-medium text-primary-foreground"
                            }
                          >
                            {payload().actionLabel!}
                          </Text>
                        </Button>
                      </View>
                    </If>
                  </View>
                  <Button
                    testID={payload().testID ? `${payload().testID}-dismiss` : `app-toast-dismiss-${entry().id}`}
                    accessibilityLabel={t("common.close")}
                    class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-muted"
                    onPress={() => dismissToast(entry().id)}
                  >
                    <Icon name="x" size={12} color={token("muted-foreground")} />
                  </Button>
                </Toast>
              );
            }}
          </Each>
        </ToastStack>
      </Overlay>
    </If>
  );
}
