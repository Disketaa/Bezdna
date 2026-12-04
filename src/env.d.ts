declare module "*.css";

declare module "*.svg" {
  const src: string;
  export default src;
}

declare module "*.svg?url" {
  const src: string;
  export default src;
}

declare module "*.svg?raw" {
  const svg: string;
  export default svg;
}

declare const __APP_VERSION__: string;

interface ImportMeta {
  readonly env: { readonly DEV: boolean };
  readonly hot?: {
    dispose(callback: () => void): void;
  };
  readonly glob: <T = unknown>(
    pattern: string,
    options?: { eager?: boolean; import?: string },
  ) => Record<string, T>;
}
