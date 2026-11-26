export interface IpcEventMap {
  "player:state": unknown;
}

export async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const api = (window as unknown as { __TAURI__?: { core?: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> } } }).__TAURI__;
  if (!api?.core) {
    throw new Error("Tauri API unavailable");
  }
  return (await api.core.invoke(command, args)) as T;
}

export function listen<K extends keyof IpcEventMap>(
  event: K,
  handler: (payload: IpcEventMap[K]) => void,
): () => void {
  const api = (window as unknown as { __TAURI__?: { event?: { listen: (e: string, h: (msg: { payload: unknown }) => void) => Promise<() => void> } } }).__TAURI__;
  if (!api?.event) {
    return () => {};
  }
  let unlisten: (() => void) | undefined;
  void api.event.listen(event, (msg) => handler(msg.payload as IpcEventMap[K])).then((fn) => {
    unlisten = fn;
  });
  return () => unlisten?.();
}