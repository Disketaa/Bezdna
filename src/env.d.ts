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

interface ImportMeta {
  readonly hot?: {
    dispose(callback: () => void): void;
  };
}