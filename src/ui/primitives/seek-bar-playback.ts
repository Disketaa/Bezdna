import { seekBackwardShortcuts, seekForwardShortcuts } from "../../core/shortcuts";
import { formatPlaybackTime } from "../../core/time";

export const playbackBehavior = {
  wheelStep: 5000,
  continuous: false,
  preview: (target: number, position: number) => {
    const difference = target - position;
    return {
      text: formatPlaybackTime(target),
      shortcuts: (difference < 0 ? seekBackwardShortcuts : seekForwardShortcuts).join(" "),
      detail: ` (${difference < 0 ? "−" : "+"}${formatPlaybackTime(difference)})`,
    };
  },
};
