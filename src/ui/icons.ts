import components from "../assets/icons/components.svg?raw";
import cross from "../assets/icons/cross.svg?raw";
import dash from "../assets/icons/dash.svg?raw";
import file from "../assets/icons/file.svg?raw";
import grid from "../assets/icons/grid.svg?raw";
import loop from "../assets/icons/loop.svg?raw";
import shuffle from "../assets/icons/shuffle.svg?raw";
import log from "../assets/icons/log.svg?raw";
import maximise from "../assets/icons/maximise.svg?raw";
import next from "../assets/icons/next.svg?raw";
import previous from "../assets/icons/previous.svg?raw";
import minimise from "../assets/icons/minimise.svg?raw";
import play from "../assets/icons/play.svg?raw";
import pause from "../assets/icons/pause.svg?raw";
import search from "../assets/icons/search.svg?raw";
import volume from "../assets/icons/volume.svg?raw";
import volume_max from "../assets/icons/volume_max.svg?raw";
import volume_mute from "../assets/icons/volume_mute.svg?raw";

export const icons: Record<string, string> = {
  components,
  cross,
  dash,
  file,
  grid,
  log,
  loop,
  shuffle,
  maximise,
  minimise,
  next,
  previous,
  search,
  play,
  pause,
  volume,
  volume_max,
  volume_mute,
};

export function iconMarkup(name: string): string {
  return (icons[name] ?? "")
    .replaceAll('stroke="black"', 'stroke="currentColor"')
    .replaceAll('fill="black"', 'fill="currentColor"');
}
