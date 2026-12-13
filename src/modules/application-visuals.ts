import { mountDockPlayback as mount } from "../modules/dock";
import { BezdnaButton } from "../ui/primitives/button";
import { BezdnaSeekBar } from "../ui/primitives/seek-bar";
import { BezdnaIcon } from "../ui/primitives/icon";
import { BezdnaSkeleton } from "../ui/primitives/skeleton";
import { BezdnaText } from "../ui/primitives/text";
import { BezdnaQueueStrip } from "../ui/components/queue-strip";
import { BezdnaNotification } from "../ui/components/notification";

import { mountMainArtwork as mountArtwork } from "../modules/main-artwork";
import type { ImageResources } from "../modules/image-resources";

export const mountMainArtwork = (main: HTMLElement, images: ImageResources) =>
  mountArtwork(main, BezdnaText, BezdnaSkeleton, images);

export const mountDockPlayback: (
  ...args: Parameters<typeof mount> extends [unknown, ...infer Rest] ? Rest : never
) => ReturnType<typeof mount> = (...args) =>
  mount(
    {
      button: BezdnaButton,
      icon: BezdnaIcon,
      seekBar: BezdnaSeekBar,
      text: BezdnaText,
      skeleton: BezdnaSkeleton,
      queueStrip: BezdnaQueueStrip,
      notification: BezdnaNotification,
    },
    ...args,
  );
