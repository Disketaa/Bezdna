import components from "../assets/icons/components.svg?raw";
import cross from "../assets/icons/cross.svg?raw";
import dash from "../assets/icons/dash.svg?raw";
import file from "../assets/icons/file.svg?raw";
import grid from "../assets/icons/grid.svg?raw";
import log from "../assets/icons/log.svg?raw";
import maximise from "../assets/icons/maximise.svg?raw";
import minimise from "../assets/icons/minimise.svg?raw";
import search from "../assets/icons/search.svg?raw";

export const icons: Record<string, string> = {
  components,
  cross,
  dash,
  file,
  grid,
  log,
  maximise,
  minimise,
  search,
};

export function iconMarkup(name: string): string {
  return (icons[name] ?? "").replaceAll('stroke="black"', 'stroke="currentColor"');
}
