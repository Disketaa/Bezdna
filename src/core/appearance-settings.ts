export interface AppearanceSettings {
  animations: boolean;
  design: boolean;
  blur: boolean;
  flashlight: boolean;
  glint: boolean;
  tooltips: boolean;
  adaptiveColor: boolean;
  backgroundGradient: boolean;
  coverFlash: boolean;
  backgroundFlash: boolean;
  vinylSpin: boolean;
  pauseSpectrum: boolean;
}

const STORAGE_KEY = "bezdna:appearance-settings";
const defaults: AppearanceSettings = {
  animations: true,
  design: true,
  blur: true,
  flashlight: true,
  glint: true,
  tooltips: true,
  adaptiveColor: true,
  backgroundGradient: true,
  coverFlash: true,
  backgroundFlash: true,
  vinylSpin: true,
  pauseSpectrum: true,
};

export function getAppearanceSettings(): AppearanceSettings {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    if (!saved || typeof saved !== "object") return { ...defaults };
    const values = saved as Record<string, unknown>;
    return {
      animations: typeof values.animations === "boolean" ? values.animations : defaults.animations,
      design: typeof values.design === "boolean" ? values.design : defaults.design,
      blur: typeof values.blur === "boolean" ? values.blur : defaults.blur,
      flashlight: typeof values.flashlight === "boolean" ? values.flashlight : defaults.flashlight,
      glint: typeof values.glint === "boolean" ? values.glint : defaults.glint,
      tooltips: typeof values.tooltips === "boolean" ? values.tooltips : defaults.tooltips,
      adaptiveColor:
        typeof values.adaptiveColor === "boolean" ? values.adaptiveColor : defaults.adaptiveColor,
      backgroundGradient:
        typeof values.backgroundGradient === "boolean"
          ? values.backgroundGradient
          : defaults.backgroundGradient,
      coverFlash: typeof values.coverFlash === "boolean" ? values.coverFlash : defaults.coverFlash,
      backgroundFlash:
        typeof values.backgroundFlash === "boolean"
          ? values.backgroundFlash
          : defaults.backgroundFlash,
      vinylSpin: typeof values.vinylSpin === "boolean" ? values.vinylSpin : defaults.vinylSpin,
      pauseSpectrum:
        typeof values.pauseSpectrum === "boolean" ? values.pauseSpectrum : defaults.pauseSpectrum,
    };
  } catch {
    return { ...defaults };
  }
}

export function saveAppearanceSettings(settings: AppearanceSettings): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Effects still change for the current session if storage is unavailable.
  }
}
