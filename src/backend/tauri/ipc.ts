import { invoke, type InvokeArgs } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export function reportTauriIpcError(error: unknown): void {
  // eslint-disable-next-line no-console
  console.error("Tauri IPC failed", error);
}

export async function invokeVoid(
  command: string,
  args?: InvokeArgs,
): Promise<void> {
  await invoke(command, args);
}

export function invokeNotification(command: string, args?: InvokeArgs): void {
  void invokeVoid(command, args).catch(reportTauriIpcError);
}

export function listenForPayload<Payload>(
  target: "main" | "welcome",
  event: string,
  listener: (payload: Payload) => void,
) {
  return listen<Payload>(event, ({ payload }) => listener(payload), { target });
}

export function logToBackend(
  command: string,
  level: "error" | "warn" | "info",
  params: unknown[],
): void {
  // eslint-disable-next-line no-console
  console[level](...params);
  invokeNotification(command, {
    params: params.map((param) =>
      param instanceof Error ? (param.stack ?? param.message) : param,
    ),
  });
}
