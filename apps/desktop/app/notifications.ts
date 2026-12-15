import { currentWindow } from "nsh/desktop";
import { setDefaultCriticalAttention } from "../../../packages/client-core/notifications";

setDefaultCriticalAttention(() => {
  currentWindow()?.requestAttention({ critical: true });
});

export * from "../../../packages/client-core/notifications";
