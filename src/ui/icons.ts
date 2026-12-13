import components from "../assets/icons/components.svg?raw";
import copy from "../assets/icons/copy.svg?raw";
import image from "../assets/icons/image.svg?raw";
import cross from "../assets/icons/cross.svg?raw";
import dash from "../assets/icons/dash.svg?raw";
import chevron_left from "../assets/icons/chevron_left.svg?raw";
import chevron_right from "../assets/icons/chevron_right.svg?raw";
import thick_chevron_stop_left from "../assets/icons/thick_chevron_stop_left.svg?raw";
import thick_chevron_stop_right from "../assets/icons/thick_chevron_stop_right.svg?raw";
import thick_chevron_up from "../assets/icons/thick_chevron_up.svg?raw";
import thick_chevron_down from "../assets/icons/thick_chevron_down.svg?raw";
import thick_location from "../assets/icons/thick_location.svg?raw";
import thick_chevron_left from "../assets/icons/thick_chevron_left.svg?raw";
import thick_chevron_right from "../assets/icons/thick_chevron_right.svg?raw";
import file from "../assets/icons/file.svg?raw";
import grid from "../assets/icons/grid.svg?raw";
import heart from "../assets/icons/heart.svg?raw";
import heart_filled from "../assets/icons/heart_filled.svg?raw";
import broken_heart from "../assets/icons/broken_heart.svg?raw";
import broken_heart_filled from "../assets/icons/broken_heart-1.svg?raw";
import thick_heart from "../assets/icons/thick_heart.svg?raw";
import thick_heart_filled from "../assets/icons/thick_heart_filled.svg?raw";
import thick_broken_heart from "../assets/icons/thick_broken_heart.svg?raw";
import thick_broken_heart_filled from "../assets/icons/thick_broken_heart_filled.svg?raw";
import loop from "../assets/icons/loop.svg?raw";
import shuffle from "../assets/icons/shuffle.svg?raw";
import log from "../assets/icons/log.svg?raw";
import maximise from "../assets/icons/maximise.svg?raw";
import next from "../assets/icons/next.svg?raw";
import previous from "../assets/icons/previous.svg?raw";
import minimise from "../assets/icons/minimise.svg?raw";
import play from "../assets/icons/play.svg?raw";
import pause from "../assets/icons/pause.svg?raw";
import profile from "../assets/icons/profile.svg?raw";
import send from "../assets/icons/send.svg?raw";
import signal from "../assets/icons/signal.svg?raw";
import thick_trash from "../assets/icons/thick_trash.svg?raw";
import thick_trash_filled from "../assets/icons/thick_trash_filled.svg?raw";
import trash from "../assets/icons/trash.svg?raw";
import trash_filled from "../assets/icons/trash_filled.svg?raw";
import search from "../assets/icons/search.svg?raw";
import volume from "../assets/icons/volume.svg?raw";
import volume_max from "../assets/icons/volume_max.svg?raw";
import volume_mute from "../assets/icons/volume_mute.svg?raw";

export const icons: Record<string, string> = {
  components,
  copy,
  image,
  cross,
  dash,
  chevron_left,
  chevron_right,
  thick_chevron_stop_left,
  thick_chevron_stop_right,
  thick_chevron_up,
  thick_chevron_down,
  thick_location,
  thick_chevron_left,
  thick_chevron_right,
  file,
  grid,
  heart,
  heart_filled,
  broken_heart,
  broken_heart_filled,
  thick_heart,
  thick_heart_filled,
  thick_broken_heart,
  thick_broken_heart_filled,
  log,
  loop,
  shuffle,
  maximise,
  minimise,
  next,
  previous,
  thick_trash,
  thick_trash_filled,
  trash,
  trash_filled,
  search,
  play,
  pause,
  profile,
  send,
  signal,
  volume,
  volume_max,
  volume_mute,
};

export function iconMarkup(name: string): string {
  return (icons[name] ?? "")
    .replaceAll('stroke="black"', 'stroke="currentColor"')
    .replaceAll('fill="black"', 'fill="currentColor"');
}
