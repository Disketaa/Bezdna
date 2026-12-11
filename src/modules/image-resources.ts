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
