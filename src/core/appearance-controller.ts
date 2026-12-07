import type { AppearanceSettings } from "./appearance-settings";
import { applyAccentColor, type CoverPalette } from "./averagecolor";

export interface AppearanceTargets {
  cover: {
    setBlurEnabled: (enabled: boolean) => void;
    setAppearance: (coverFlash: boolean, vinylSpin: boolean) => void;
  };
  dive: { setFlashEnabled: (enabled: boolean) => void };
  searchView: { setFlashEnabled: (enabled: boolean) => void };
  transport: {
    setFlashEnabled: (enabled: boolean) => void;
    setSpectrumEnabled: (enabled: boolean) => void;
  };
  gradientCanvas: {
    setPalette: (palette: CoverPalette | null) => void;
    setFlashEnabled: (enabled: boolean) => void;
    setGradientEnabled: (enabled: boolean) => void;
  };
}

export interface AppearanceController {
  applyAppearance: (settings: AppearanceSettings) => void;
  setPalette: (palette: CoverPalette | null) => void;
  resetTheme: () => void;
}

export function createAppearanceController(targets: AppearanceTargets): AppearanceController {
  let currentPalette: CoverPalette | null = null;
  let adaptiveColorEnabled = true;

  const syncPalette = (): void => {
    const active = adaptiveColorEnabled ? currentPalette : null;
    applyAccentColor(active);
    targets.gradientCanvas.setPalette(active);
  };

  const applyAppearance = (settings: AppearanceSettings): void => {
    const adaptive = settings.adaptiveColor;
    if (adaptive !== adaptiveColorEnabled) {
      adaptiveColorEnabled = adaptive;
      syncPalette();
    }
    const blurEnabled = settings.blur;
    document.documentElement.toggleAttribute("data-no-blur", !blurEnabled);
    document.documentElement.toggleAttribute("data-no-reveal", !settings.flashlight);
    document.documentElement.toggleAttribute("data-no-glint", !settings.glint);
    document.documentElement.toggleAttribute("data-no-tooltips", !settings.tooltips);
    targets.cover.setBlurEnabled(blurEnabled);
    targets.cover.setAppearance(settings.coverFlash, settings.vinylSpin);
    targets.dive.setFlashEnabled(settings.coverFlash);
    targets.searchView.setFlashEnabled(settings.coverFlash);
    targets.transport.setFlashEnabled(settings.coverFlash);
    targets.gradientCanvas.setFlashEnabled(settings.backgroundFlash);
    targets.gradientCanvas.setGradientEnabled(settings.backgroundGradient);
    targets.transport.setSpectrumEnabled(settings.pauseSpectrum);
  };

  return {
    applyAppearance,
    setPalette: (palette) => {
      currentPalette = palette;
      if (adaptiveColorEnabled) {
        applyAccentColor(palette);
        targets.gradientCanvas.setPalette(palette);
      }
    },
    resetTheme: () => {
      currentPalette = null;
      applyAccentColor(null);
      targets.gradientCanvas.setPalette(null);
    },
  };
}
