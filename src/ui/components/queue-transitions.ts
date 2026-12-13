import { cssTimeToMilliseconds } from "../primitives/css-time";

export interface QueueTransitionHost {
  readonly element: HTMLElement;
  readonly width: number;
  readonly prefersReducedMotion: boolean;
  getCards(): IterableIterator<[string, { frame: HTMLElement }]>;
  getCardFrame(id: string): HTMLElement | undefined;
}

export class QueueTransitionManager {
  private readonly animations = new Map<HTMLElement, Animation>();

  cancelAll(): void {
    for (const animation of this.animations.values()) animation.cancel();
    this.animations.clear();
  }

  animateChange(
    host: QueueTransitionHost,
    update: (rebuild?: boolean) => void,
    rebuild = false,
  ): void {
    const { element } = host;
    if (!element.isConnected || element.hidden || host.prefersReducedMotion) {
      update();
      return;
    }
    const before = new Map(
      [...host.getCards()].flatMap(([id, { frame }]) =>
        frame.style.visibility === "hidden"
          ? []
          : [[id, { frame, rect: frame.getBoundingClientRect() }] as const],
      ),
    );
    this.cancelAll();
    update(rebuild);

    const style = getComputedStyle(element);
    const milliseconds = cssTimeToMilliseconds(style.getPropertyValue("--motion-focus"));
    const easing = style
      .getPropertyValue(rebuild ? "--motion-ease-in-out" : "--motion-ease-out")
      .trim();
    if (!(milliseconds > 0)) return;

    const viewport = rebuild ? element.getBoundingClientRect() : null;
    const waveHeight = parseFloat(style.getPropertyValue("--primitive-space-1")) || 0;
    const width = host.width;
    const sweep = (rect: DOMRect, outgoing: boolean): Keyframe[] => {
      const start = viewport ? viewport.left + (viewport.width - width) / 2 : 0;
      const left = rect.left - start;
      const rectWidth = Math.max(1, rect.width);
      const clamp = (value: number): number => Math.max(0, Math.min(1, value));
      const offsets = new Set([0, clamp(left / width), clamp((left + rectWidth) / width), 1]);
      return [...offsets].map((offset) => {
        const progress = clamp((offset * width - left) / rectWidth);
        const covered = progress * 100;
        const y = waveHeight * (outgoing ? -progress : 1 - progress);
        return {
          offset,
          clipPath: outgoing ? `inset(0 0 0 ${covered}%)` : `inset(0 ${100 - covered}% 0 0)`,
          translate: `0 ${y}px`,
        };
      });
    };

    const play = (frame: HTMLElement, frames: Keyframe[], departing = false): void => {
      const animation = frame.animate(frames, { duration: milliseconds, easing });
      frame.toggleAttribute("data-fading-out", departing || frames[1]?.opacity === 0);
      this.animations.set(frame, animation);
      const cleanup = (): void => {
        const current = this.animations.get(frame);
        if (current === animation) this.animations.delete(frame);
        if (!current || current === animation) frame.removeAttribute("data-fading-out");
        if (departing) frame.remove();
      };
      void animation.finished.then(cleanup, cleanup);
    };

    for (const [id, { frame }] of host.getCards()) {
      const snapshot = before.get(id);
      const previous = snapshot?.rect;
      if (rebuild && snapshot?.frame !== frame) {
        if (frame.style.visibility !== "hidden") {
          play(frame, sweep(frame.getBoundingClientRect(), false));
        }
        continue;
      }
      if (frame.style.visibility === "hidden") {
        if (previous) {
          const next = frame.getBoundingClientRect();
          const translate = `${previous.left - next.left}px ${previous.top - next.top}px`;
          play(frame, [
            { translate, visibility: "visible", opacity: 1 },
            { translate, visibility: "visible", opacity: 0 },
          ]);
        }
        continue;
      }
      if (!previous) {
        play(frame, [{ opacity: 0 }, { opacity: Number(frame.style.opacity || 1) }]);
        continue;
      }
      const next = frame.getBoundingClientRect();
      const x = previous.left - next.left;
      const y = previous.top - next.top;
      if (Math.abs(x) >= 0.5 || Math.abs(y) >= 0.5) {
        play(frame, [{ translate: `${x}px ${y}px` }, { translate: "none" }]);
      }
    }

    // Shuffle can move a visible card outside the whole mounted range.
    const departing = [...before].filter(([id, { frame }]) => host.getCardFrame(id) !== frame);
    for (const [, { frame }] of departing) {
      frame.removeAttribute("style");
      frame.setAttribute("data-departing", "");
      frame.inert = true;
      element.append(frame);
    }
    const bounds = departing.length ? element.getBoundingClientRect() : null;
    if (bounds) {
      const scroll = element.scrollLeft;
      for (const [, { frame, rect }] of departing) {
        frame.style.left = `${rect.left - bounds.left + scroll}px`;
        frame.style.top = `${rect.top - bounds.top}px`;
        frame.style.width = `${rect.width}px`;
        play(
          frame,
          rebuild
            ? sweep(rect, true)
            : [
                { opacity: 1, scale: "1" },
                { opacity: 0, scale: "0.9" },
              ],
          true,
        );
      }
    }
  }
}
