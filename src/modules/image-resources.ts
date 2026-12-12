export interface ImageLease {
  url: Promise<string | null>;
  release(): void;
}

export class ImageResources {
  private readonly entries = new Map<
    string,
    { refs: number; objectUrl: string | null; url: Promise<string | null> }
  >();
  private disposed = false;
  private readonly fetchImage: (url: string) => Promise<ArrayBuffer>;

  constructor(fetchImage: (url: string) => Promise<ArrayBuffer>) {
    this.fetchImage = fetchImage;
  }

  acquire(source: string): ImageLease {
    if (this.disposed) return { url: Promise.resolve(null), release() {} };
    let entry = this.entries.get(source);
    if (!entry) {
      entry = { refs: 0, objectUrl: null, url: Promise.resolve(null) };
      const current = entry;
      entry.url = Promise.resolve()
        .then(() => this.fetchImage(source))
        .then((bytes) => {
          if (this.disposed || current.refs === 0 || this.entries.get(source) !== current)
            return null;
          current.objectUrl = URL.createObjectURL(new Blob([bytes]));
          return current.objectUrl;
        })
        .catch(() => null);
      this.entries.set(source, entry);
    }
    const current = entry;
    current.refs += 1;
    let released = false;
    return {
      url: current.url,
      release: () => {
        if (released) return;
        released = true;
        current.refs -= 1;
        if (current.refs !== 0) return;
        if (this.entries.get(source) === current) this.entries.delete(source);
        if (current.objectUrl) URL.revokeObjectURL(current.objectUrl);
        current.objectUrl = null;
      },
    };
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    for (const entry of this.entries.values()) {
      if (entry.objectUrl) URL.revokeObjectURL(entry.objectUrl);
      entry.objectUrl = null;
    }
    this.entries.clear();
  }
}

export function createImageLoader(
  images: ImageResources,
  image: HTMLImageElement,
  setLoading?: (loading: boolean) => void,
) {
  let requested = "";
  let revision = 0;
  let disposed = false;
  let lease: ImageLease | null = null;
  let assignedUrl = "";
  const isCurrent = (): boolean =>
    !disposed && Boolean(assignedUrl) && image.currentSrc === assignedUrl;
  const onError = (): void => {
    if (!isCurrent()) return;
    image.hidden = true;
    setLoading?.(false);
  };
  const onLoad = (): void => {
    if (!isCurrent()) return;
    image.hidden = false;
    setLoading?.(false);
  };
  image.addEventListener("error", onError);
  image.addEventListener("load", onLoad);
  const update = (url: string | null, fallback?: string): void => {
    const next = url ?? "";
    if (disposed || next === requested) return;
    requested = next;
    const requestRevision = ++revision;
    assignedUrl = "";
    image.hidden = true;
    image.removeAttribute("src");
    lease?.release();
    lease = null;
    setLoading?.(Boolean(next));
    if (!next) return;
    lease = images.acquire(next);
    void lease.url.then(async (objectUrl) => {
      if (revision !== requestRevision) return;
      if (!objectUrl && fallback && fallback !== next) {
        lease?.release();
        lease = images.acquire(fallback);
        objectUrl = await lease.url;
        if (revision !== requestRevision) return;
      }
      if (objectUrl) {
        assignedUrl = objectUrl;
        image.src = objectUrl;
      } else setLoading?.(false);
    });
  };
  return {
    update,
    isCurrent,
    dispose: () => {
      if (disposed) return;
      disposed = true;
      revision += 1;
      assignedUrl = "";
      image.removeEventListener("load", onLoad);
      image.removeEventListener("error", onError);
      image.removeAttribute("src");
      lease?.release();
      lease = null;
    },
  };
}
