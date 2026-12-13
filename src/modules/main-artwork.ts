import { onPlayerPeaks, type AudioPeaks, type Track } from "../core/ipc";
import type { BezdnaSkeleton } from "../ui/primitives/skeleton";
import type { BezdnaText } from "../ui/primitives/text";
import { createImageLoader, type ImageResources } from "./image-resources";
import { attachArtworkGlow } from "./artwork-glow";
import { mountArtworkBackground } from "./artwork-background";
import { updateArtworkPeaks } from "./artwork-peaks";
import { extractAccentFromImageData } from "../core/averagecolor";
import { attachMarquee } from "../core/marquee";
import { renderTrackTitle } from "../core/track-format";
import { isVisualVisible, subscribeVisualVisibility } from "../core/visual-visibility";

function largeCoverUrl(source: string): string {
  try {
    const url = new URL(source);
    if (
      (url.hostname === "music-avatars.music.yandex.net" ||
        url.hostname === "avatars.yandex.net") &&
      url.pathname.endsWith("/200x200")
    ) {
      url.pathname = url.pathname.replace(/\/200x200$/, "/1000x1000");
      return url.toString();
    }
  } catch {
    return source;
  }
  return source.includes("-large.") ? source.replace("-large.", "-t500x500.") : source;
}

export function mountMainArtwork(
  main: HTMLElement,
  Text: typeof BezdnaText,
  Skeleton: typeof BezdnaSkeleton,
  images: ImageResources,
) {
  const artworkStage = main.ownerDocument.createElement("div");
  artworkStage.className = "main-artwork-stage";
  artworkStage.hidden = true;
  const glow = main.ownerDocument.createElement("canvas");
  glow.className = "main-artwork-glow";
  glow.setAttribute("aria-hidden", "true");
  const mainArtworkFrame = main.ownerDocument.createElement("div");
  mainArtworkFrame.className = "artwork-frame main-artwork-frame";
  const artworkClip = main.ownerDocument.createElement("div");
  artworkClip.className = "main-artwork-clip";
  const artworkImage = main.ownerDocument.createElement("div");
  artworkImage.className = "main-artwork-image";
  const skeleton = new Skeleton();
  skeleton.hidden = true;
  const previousCover = main.ownerDocument.createElement("canvas");
  previousCover.className = "main-artwork-previous";
  previousCover.hidden = true;
  previousCover.setAttribute("aria-hidden", "true");
  const mainCover = main.ownerDocument.createElement("img");
  mainCover.className = "main-artwork";
  mainCover.alt = "";
  mainCover.draggable = false;
  mainCover.hidden = true;
  const bassLight = main.ownerDocument.createElement("canvas");
  bassLight.className = "artwork-peak-bass";
  const highLight = main.ownerDocument.createElement("canvas");
  highLight.className = "artwork-peak-high";
  const darkBlurMask = main.ownerDocument.createElement("div");
  darkBlurMask.className = "main-artwork-dark-mask";
  darkBlurMask.setAttribute("aria-hidden", "true");
  const darkBlur = main.ownerDocument.createElement("img");
  darkBlur.className = "main-artwork-dark-blur";
  darkBlur.alt = "";
  darkBlurMask.append(darkBlur);
  const lightScaleMask = main.ownerDocument.createElement("div");
  lightScaleMask.className = "main-artwork-light-mask";
  lightScaleMask.setAttribute("aria-hidden", "true");
  const lightScaleImage = main.ownerDocument.createElement("img");
  lightScaleImage.className = "main-artwork-light-image";
  lightScaleImage.alt = "";
  lightScaleMask.append(lightScaleImage);
  const mainDetails = main.ownerDocument.createElement("div");
  mainDetails.className = "main-track-details text-appear";
  const mainTitleFrame = main.ownerDocument.createElement("div");
  mainTitleFrame.className = "main-track-title marquee-viewport";
  const mainTitle = new Text();
  mainTitle.variant = "display-track";
  const mainArtistFrame = main.ownerDocument.createElement("div");
  mainArtistFrame.className = "main-track-artist marquee-viewport";
  const mainArtist = new Text();
  mainArtist.variant = "display-artist";
  mainTitleFrame.append(mainTitle);
  mainArtistFrame.append(mainArtist);
  const titleMarquee = attachMarquee(mainTitleFrame, mainTitle);
  const artistMarquee = attachMarquee(mainArtistFrame, mainArtist);
  mainDetails.append(mainTitleFrame, mainArtistFrame);
  artworkImage.append(
    skeleton,
    previousCover,
    mainCover,
    darkBlurMask,
    lightScaleMask,
    bassLight,
    highLight,
  );
  artworkClip.append(artworkImage);
  mainArtworkFrame.append(artworkClip);
  artworkStage.append(glow, mainArtworkFrame, mainDetails);
  main.append(artworkStage);
  const artworkBackground = mountArtworkBackground(main);
  let maskUrl: string | undefined;
  let lightMaskUrl: string | undefined;
  let maskRevision = 0;
  let disposed = false;
  const clearMask = (): void => {
    maskRevision += 1;
    darkBlurMask.style.removeProperty("mask-image");
    if (maskUrl) URL.revokeObjectURL(maskUrl);
    lightScaleMask.style.removeProperty("mask-image");
    if (lightMaskUrl) URL.revokeObjectURL(lightMaskUrl);
    maskUrl = undefined;
    lightMaskUrl = undefined;
  };
  attachArtworkGlow(
    mainCover,
    glow,
    (data, size, pixels) => {
      clearMask();
      const revision = maskRevision;
      main.ownerDocument.documentElement.style.setProperty(
        "--color-interaction",
        extractAccentFromImageData(data),
      );
      artworkBackground.setArtwork(data, size);
      darkBlur.src = mainCover.src;
      lightScaleImage.src = mainCover.src;
      updateArtworkPeaks(
        pixels,
        [bassLight, highLight],
        (blob) => {
          if (disposed || revision !== maskRevision) return;
          if (blob) {
            maskUrl = URL.createObjectURL(blob);
            darkBlurMask.style.maskImage = `url("${maskUrl}")`;
          }
        },
        (blob) => {
          if (!blob || disposed || revision !== maskRevision) return;
          lightMaskUrl = URL.createObjectURL(blob);
          lightScaleMask.style.maskImage = `url("${lightMaskUrl}")`;
        },
      );
    },
    () => coverLoader.isCurrent(),
  );
  const document = main.ownerDocument;
  const reducedMotion = document.defaultView!.matchMedia("(prefers-reduced-motion: reduce)");
  const compactHeight = document.defaultView!.matchMedia("(max-height: 600px)");
  const updateTextSize = (): void => {
    mainTitle.variant = compactHeight.matches ? "track-title" : "display-track";
    if (compactHeight.matches) mainArtist.removeAttribute("variant");
    else mainArtist.variant = "display-artist";
  };
  updateTextSize();
  compactHeight.addEventListener("change", updateTextSize);
  let artworkPlaying = false;
  const view = document.defaultView!;
  let frame: number | undefined;
  let latestPeaks: AudioPeaks | undefined;
  let lastEvent = 0;
  let ambientLevel = -1;
  let bassAverage = 0;
  let highAverage = 0;
  let bassLevelPrevious = 0;
  let highLevelPrevious = 0;
  let peakTime = 0;
  let peakTimeout: number | undefined;
  let accentTimeout: number | undefined;
  let lastAccent = -Infinity;
  const resetArtworkPeak = (): void => {
    if (frame !== undefined) view.cancelAnimationFrame(frame);
    frame = undefined;
    latestPeaks = undefined;
    ambientLevel = -1;
    bassAverage = 0;
    highAverage = 0;
    bassLevelPrevious = 0;
    highLevelPrevious = 0;
    mainArtworkFrame.removeAttribute("data-bass-attack");
    mainArtworkFrame.removeAttribute("data-high-attack");
    peakTime = 0;
    if (peakTimeout !== undefined) view.clearTimeout(peakTimeout);
    peakTimeout = undefined;
    if (accentTimeout !== undefined) view.clearTimeout(accentTimeout);
    accentTimeout = undefined;
    lastAccent = -Infinity;
    artworkStage.removeAttribute("data-artwork-accent");
    artworkStage.style.removeProperty("--artwork-bass");
    artworkStage.style.removeProperty("--artwork-high");
    bassLight.style.removeProperty("opacity");
    highLight.style.removeProperty("opacity");
    glow.style.removeProperty("opacity");
    artworkBackground.clearPeaks();
  };
  const renderPeaks = (now: number): void => {
    frame = undefined;
    if (!latestPeaks) return;
    const [bass, , highMid, treble] = latestPeaks;
    latestPeaks = undefined;
    const elapsed = peakTime ? Math.min((now - peakTime) / 1000, 1) : 0;
    peakTime = now;
    const bassInput = bass / 255;
    const highInput = Math.max(treble, highMid * 0.6) / 255;
    const smoothing = 1 - Math.exp(-elapsed / 0.65);
    bassAverage += (bassInput - bassAverage) * smoothing;
    highAverage += (highInput - highAverage) * smoothing;
    const bassLevel = Math.round(Math.min(1, Math.max(0, bassInput - bassAverage) * 3) * 32) / 32;
    const highLevel = Math.round(Math.min(1, Math.max(0, highInput - highAverage) * 3) * 32) / 32;
    if (bassInput > 0.8 && bassLevel > 0.55 && now - lastAccent >= 2400) {
      lastAccent = now;
      artworkStage.setAttribute("data-artwork-accent", "");
      accentTimeout = view.setTimeout(() => {
        artworkStage.removeAttribute("data-artwork-accent");
        accentTimeout = undefined;
      }, 140);
    }
    if (bassLevel !== bassLevelPrevious) {
      mainArtworkFrame.toggleAttribute("data-bass-attack", bassLevel > bassLevelPrevious);
      bassLevelPrevious = bassLevel;
      artworkStage.style.setProperty("--artwork-bass", String(bassLevel));
      bassLight.style.opacity = String(0.24 * bassLevel);
    }
    if (highLevel !== highLevelPrevious) {
      mainArtworkFrame.toggleAttribute("data-high-attack", highLevel > highLevelPrevious);
      highLevelPrevious = highLevel;
      artworkStage.style.setProperty("--artwork-high", String(highLevel));
      highLight.style.opacity = String(0.24 * highLevel);
    }
    const ambient = Math.max(bassLevel, highLevel);
    if (ambient !== ambientLevel) {
      ambientLevel = ambient;
      glow.style.opacity = String(0.24 + 0.76 * ambient);
    }
  };

  const checkInactivity = (): void => {
    peakTimeout = undefined;
    const remaining = 500 - (view.performance.now() - lastEvent);
    if (remaining > 0) peakTimeout = view.setTimeout(checkInactivity, remaining);
    else resetArtworkPeak();
  };

  const unlistenArtworkPeaks = onPlayerPeaks((peaks) => {
    if (!artworkPlaying || !isVisualVisible() || reducedMotion.matches || mainCover.hidden) return;
    artworkBackground.setPeaks(peaks);
    latestPeaks = peaks;
    lastEvent = view.performance.now();
    frame ??= view.requestAnimationFrame(renderPeaks);
    peakTimeout ??= view.setTimeout(checkInactivity, 500);
  });
  const unlistenVisibility = subscribeVisualVisibility((visible) => {
    artworkBackground.setPlaying(artworkPlaying && visible);
    if (!visible) resetArtworkPeak();
  });
  reducedMotion.addEventListener("change", resetArtworkPeak);

  const ARTWORK_STAGE_PADDING = 16;
  let lastPaddingTop = -1;
  let lastPaddingBottom = -1;
  let layoutRaf: number | undefined;
  const observedLayoutTargets = new Set<Element>();

  const updateArtworkLayout = (): void => {
    layoutRaf = undefined;
    if (disposed) return;
    const doc = main.ownerDocument;
    const mainRect = main.getBoundingClientRect();
    if (mainRect.height <= 0 || main.offsetHeight <= 0) return;
    const invScaleY = main.offsetHeight / mainRect.height;

    const dragEl = doc.querySelector<HTMLElement>(".bezdna-titlebar__drag");
    const queueHeaderEl = doc.querySelector<HTMLElement>(".dock-queue-header");
    const queueCardsEl = doc.querySelector<HTMLElement>(".dock-queue-cards");
    for (const target of [main, mainDetails, dragEl, queueHeaderEl, queueCardsEl]) {
      if (target && !observedLayoutTargets.has(target)) {
        observedLayoutTargets.add(target);
        layoutObserver?.observe(target);
      }
    }

    const dragRect = dragEl?.getBoundingClientRect();
    const queueHeaderRect = queueHeaderEl?.getBoundingClientRect();
    const topBound =
      dragRect && dragRect.height > 0 ? Math.max(mainRect.top, dragRect.bottom) : mainRect.top;
    const bottomBound =
      queueHeaderRect && queueHeaderRect.height > 0
        ? Math.min(mainRect.bottom, queueHeaderRect.top)
        : mainRect.bottom;

    const detailsExtra =
      !artworkStage.hidden && mainDetails.offsetHeight > 0 && artworkStage.offsetHeight > 0
        ? Math.max(0, mainDetails.offsetTop + mainDetails.offsetHeight - artworkStage.offsetHeight)
        : 0;

    const paddingTop = Math.max(0, topBound - mainRect.top) * invScaleY + ARTWORK_STAGE_PADDING;
    const paddingBottom =
      Math.max(0, mainRect.bottom - bottomBound) * invScaleY + ARTWORK_STAGE_PADDING + detailsExtra;

    if (
      Math.abs(paddingTop - lastPaddingTop) > 0.5 ||
      Math.abs(paddingBottom - lastPaddingBottom) > 0.5
    ) {
      lastPaddingTop = paddingTop;
      lastPaddingBottom = paddingBottom;
      main.style.paddingTop = `${paddingTop}px`;
      main.style.paddingBottom = `${paddingBottom}px`;
    }
  };

  const scheduleArtworkLayout = (): void => {
    if (disposed || layoutRaf !== undefined) return;
    layoutRaf = view.requestAnimationFrame(updateArtworkLayout);
  };

  const onQueueTransitionEnd = (event: TransitionEvent): void => {
    if (
      event.target instanceof Element &&
      event.target.closest(".dock-queue-header, .dock-queue-cards")
    ) {
      scheduleArtworkLayout();
    }
  };

  const layoutObserver =
    typeof ResizeObserver !== "undefined"
      ? new ResizeObserver(() => scheduleArtworkLayout())
      : undefined;
  layoutObserver?.observe(main);
  layoutObserver?.observe(mainDetails);
  observedLayoutTargets.add(main);
  observedLayoutTargets.add(mainDetails);
  view.addEventListener("resize", scheduleArtworkLayout);
  document.addEventListener("transitionend", onQueueTransitionEnd);
  scheduleArtworkLayout();

  const coverLoader = createImageLoader(images, mainCover, (loading) => {
    skeleton.hidden = !loading;
    if (mainCover.hidden) {
      resetArtworkPeak();
      clearMask();
      darkBlur.removeAttribute("src");
      lightScaleImage.removeAttribute("src");
      if (!loading) {
        main.ownerDocument.documentElement.style.removeProperty("--color-interaction");
        artworkBackground.setArtwork();
      }
    }
  });
  mainCover.addEventListener("load", () => {
    if (!coverLoader.isCurrent()) return;
    mainCover.classList.remove("main-artwork-entering");
    if (previousCover.hidden || reducedMotion.matches) {
      previousCover.hidden = true;
      return;
    }
    void mainCover.offsetWidth;
    mainCover.classList.add("main-artwork-entering");
  });
  mainCover.addEventListener("animationend", (event) => {
    if (event.target !== mainCover || event.animationName !== "artwork-crossfade") return;
    mainCover.classList.remove("main-artwork-entering");
    previousCover.hidden = true;
  });
  let trackId: string | undefined;
  let source: string | undefined;
  let renderedTitle = "";
  let renderedArtist = "";
  return {
    update(playing: boolean, track: Track | null, hydrating = false): void {
      if (playing !== artworkPlaying) {
        artworkPlaying = playing;
        if (!playing) resetArtworkPeak();
        artworkBackground.setPlaying(playing && isVisualVisible());
      }
      if (source !== track?.thumbnail_url) {
        if (!mainCover.hidden && mainCover.naturalWidth && !reducedMotion.matches) {
          const side = Math.min(mainCover.naturalWidth, mainCover.naturalHeight);
          const size = Math.min(
            side,
            Math.ceil(mainCover.getBoundingClientRect().width * view.devicePixelRatio),
          );
          if (size > 0) {
            previousCover.width = size;
            previousCover.height = size;
            previousCover
              .getContext("2d")
              ?.drawImage(
                mainCover,
                (mainCover.naturalWidth - side) / 2,
                (mainCover.naturalHeight - side) / 2,
                side,
                side,
                0,
                0,
                size,
                size,
              );
            previousCover.hidden = false;
          }
        }
        source = track?.thumbnail_url;
        if (!source) previousCover.hidden = true;
        coverLoader.update(source ? largeCoverUrl(source) : null, source);
      }
      if (source) {
        artworkStage.hidden = false;
      } else if (hydrating) {
        artworkStage.hidden = false;
        skeleton.hidden = false;
      } else {
        artworkStage.hidden = true;
        skeleton.hidden = true;
      }
      if (!track?.thumbnail_url)
        main.ownerDocument.documentElement.style.removeProperty("--color-interaction");
      const nextTitle = track?.title ?? "";
      const nextArtist = track?.artist ?? "";
      const detailsChanged = renderedTitle !== nextTitle || renderedArtist !== nextArtist;
      if (detailsChanged) {
        renderedTitle = nextTitle;
        renderedArtist = nextArtist;
        renderTrackTitle(mainTitle, nextTitle, nextArtist);
        mainArtist.value = nextArtist;
        titleMarquee.update();
        artistMarquee.update();
      }
      if (trackId !== track?.id || detailsChanged) {
        trackId = track?.id;
        mainDetails.classList.remove("text-appear");
        if (trackId) {
          void mainDetails.offsetWidth;
          mainDetails.classList.add("text-appear");
        }
      }
      scheduleArtworkLayout();
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      if (layoutRaf !== undefined) view.cancelAnimationFrame(layoutRaf);
      layoutObserver?.disconnect();
      observedLayoutTargets.clear();
      view.removeEventListener("resize", scheduleArtworkLayout);
      document.removeEventListener("transitionend", onQueueTransitionEnd);
      main.style.removeProperty("padding-top");
      main.style.removeProperty("padding-bottom");
      main.ownerDocument.documentElement.style.removeProperty("--color-interaction");
      clearMask();
      unlistenArtworkPeaks();
      resetArtworkPeak();
      unlistenVisibility();
      reducedMotion.removeEventListener("change", resetArtworkPeak);
      compactHeight.removeEventListener("change", updateTextSize);
      coverLoader.dispose();
      titleMarquee.stop();
      artistMarquee.stop();
      artworkBackground.dispose();
      artworkStage.remove();
    },
  };
}
