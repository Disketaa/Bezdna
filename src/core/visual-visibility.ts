type NativeVisibility = {
  listenResize: (callback: () => void) => Promise<() => void>;
  listenMinimized?: (callback: (minimized: boolean) => void) => Promise<() => void>;
  listenOccluded?: (callback: (occluded: boolean) => void) => Promise<() => void>;
  isMinimized: () => Promise<boolean>;
  isOccluded?: () => Promise<boolean>;
};

let visible = typeof document === "undefined" || !document.hidden;
const subscribers = new Set<(visible: boolean) => void>();

export function isVisualVisible(): boolean {
  return visible && (typeof document === "undefined" || !document.hidden);
}

export function subscribeVisualVisibility(callback: (visible: boolean) => void): () => void {
  subscribers.add(callback);
  callback(visible);
  return () => subscribers.delete(callback);
}

function nativeVisibility(): NativeVisibility | undefined {
  if (typeof window === "undefined") return undefined;
  const api = (
    window as unknown as {
      __TAURI__?: {
        event?: {
          listen: <T = unknown>(
            name: string,
            callback: (event: { payload: T }) => void,
          ) => Promise<() => void>;
        };
        core?: { invoke: (name: string) => Promise<unknown> };
      };
    }
  ).__TAURI__;
  if (!api?.event || !api.core) return undefined;
  const event = api.event;
  const core = api.core;
  return {
    listenResize: (callback) => event.listen("tauri://resize", () => callback()),
    listenMinimized: (callback) =>
      event.listen<boolean>("window:minimized", (msg) => callback(Boolean(msg.payload))),
    listenOccluded: (callback) =>
      event.listen<boolean>("window:occluded", (msg) => callback(Boolean(msg.payload))),
    isMinimized: async () => Boolean(await core.invoke("window_is_minimized")),
    isOccluded: async () => Boolean(await core.invoke("window_is_occluded")),
  };
}

export function watchVisualVisibility(
  doc: Document,
  onChange: (visible: boolean) => void,
  native: NativeVisibility | undefined = nativeVisibility(),
): () => void {
  let stopped = false;
  let minimized = false;
  let occluded = false;
  let sequence = 0;
  let unlisten: (() => void) | undefined;
  let unlistenMinimized: (() => void) | undefined;
  let unlistenOccluded: (() => void) | undefined;
  let reported: boolean | undefined;
  const update = (): void => {
    const next = !doc.hidden && !minimized && !occluded;
    if (visible !== next) {
      visible = next;
      for (const callback of subscribers) callback(next);
    }
    if (reported !== next) {
      reported = next;
      onChange(next);
    }
  };
  const refresh = (): void => {
    if (!native) return;
    const request = ++sequence;
    void native
      .isMinimized()
      .then((value) => {
        if (stopped || request !== sequence) return;
        minimized = value;
        update();
      })
      .catch((error: unknown) => {
        if (!stopped && request === sequence) {
          console.error("Failed to query window minimized state", error);
          minimized = false;
          update();
        }
      });
    if (native.isOccluded) {
      void native
        .isOccluded()
        .then((value) => {
          if (stopped || request !== sequence) return;
          occluded = value;
          update();
        })
        .catch((error: unknown) => {
          if (!stopped && request === sequence) {
            console.error("Failed to query window occlusion state", error);
            occluded = false;
            update();
          }
        });
    }
  };
  doc.addEventListener("visibilitychange", update);
  update();
  if (native) {
    void native
      .listenResize(refresh)
      .then((dispose) => {
        if (stopped) {
          dispose();
          return;
        }
        unlisten = dispose;
        refresh();
      })
      .catch((error: unknown) => {
        if (!stopped) {
          console.error("Failed to listen for window resize", error);
          minimized = false;
          occluded = false;
          update();
        }
      });
    if (native.listenMinimized) {
      void native
        .listenMinimized((value) => {
          if (stopped) return;
          sequence++;
          minimized = value;
          update();
        })
        .then((dispose) => {
          if (stopped) {
            dispose();
            return;
          }
          unlistenMinimized = dispose;
        })
        .catch(() => {});
    }
    if (native.listenOccluded) {
      void native
        .listenOccluded((value) => {
          if (stopped) return;
          sequence++;
          occluded = value;
          update();
        })
        .then((dispose) => {
          if (stopped) {
            dispose();
            return;
          }
          unlistenOccluded = dispose;
        })
        .catch((error: unknown) => {
          if (!stopped) console.error("Failed to listen for window occlusion", error);
        });
    }
  }
  return () => {
    stopped = true;
    sequence++;
    doc.removeEventListener("visibilitychange", update);
    unlisten?.();
    unlistenMinimized?.();
    unlistenOccluded?.();
  };
}
