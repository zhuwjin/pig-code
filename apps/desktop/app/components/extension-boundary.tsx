import { ErrorBoundary, Text, View, computed, signal, type JSX } from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";

function errorSummary(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return String(error ?? "");
}

/**
 * Isolates every UI extension slot with two layers of protection:
 * 1. Reactive `try/catch` inside `computed` for `render()` callbacks (so switching
 *    tabs or props re-evaluates cleanly and catches synchronous render errors).
 * 2. NSH `<ErrorBoundary>` around the rendered child tree.
 */
export function ExtensionBoundary(props: {
  extensionId: string;
  slot: string;
  /** When true, errors render nothing (or `fallback`) instead of an inline card. */
  silent?: boolean;
  /** Custom fallback rendered if the extension throws. */
  fallback?: () => JSX.Element;
  render?: () => JSX.Element | null;
  children?: JSX.Element;
}) {
  const retryTick = signal(0);
  const renderFallback = (error: unknown, reset: () => void) => {
    if (props.fallback) return props.fallback();
    if (props.silent) return <></>;
    return (
      <View
        testID={`extension-error-${props.slot}`}
        class="gap-1.5 rounded-xl border border-destructive/30 bg-destructive/10 p-3"
      >
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-medium text-destructive">
            {t("ui_extensions.slot_error_title", { id: props.extensionId })}
          </Text>
          <Button
            testID={`extension-retry-${props.slot}`}
            class="rounded px-2 py-0.5 hover:bg-destructive/20"
            onPress={reset}
          >
            <Text class="text-[11px] text-destructive">{t("ui_extensions.retry")}</Text>
          </Button>
        </View>
        <Text style={{ numberOfLines: 3 }} class="font-mono text-[11px] text-destructive/90">
          {errorSummary(error)}
        </Text>
      </View>
    );
  };

  if (!props.render) {
    return (
      <ErrorBoundary fallback={renderFallback}>
        {props.children}
      </ErrorBoundary>
    );
  }

  const outcome = computed<
    { ok: true; element: JSX.Element | null } | { ok: false; error: unknown }
  >(() => {
    void retryTick();
    try {
      return { ok: true as const, element: props.render!() };
    } catch (error) {
      return { ok: false as const, error };
    }
  });

  return (
    <ErrorBoundary fallback={renderFallback}>
      <If when={outcome().ok}>
        {() => (outcome() as { ok: true; element: JSX.Element | null }).element ?? <></>}
      </If>
      <If when={!outcome().ok}>
        {() =>
          renderFallback(
            (outcome() as { ok: false; error: unknown }).error,
            () => retryTick.update((n) => n + 1),
          )
        }
      </If>
    </ErrorBoundary>
  );
}
