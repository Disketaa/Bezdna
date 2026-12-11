import { mountDockPlayback as mount } from "../modules/dock";
import { BezdnaButton } from "../ui/primitives/button";
import { BezdnaSeekBar } from "../ui/primitives/seek-bar";
import { BezdnaIcon } from "../ui/primitives/icon";

export const mountDockPlayback: (
  ...args: Parameters<typeof mount> extends [unknown, ...infer Rest] ? Rest : never
) => ReturnType<typeof mount> = (...args) =>
  mount({ button: BezdnaButton, icon: BezdnaIcon, seekBar: BezdnaSeekBar }, ...args);
