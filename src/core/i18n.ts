import { translations } from "../assets/translations";

export type Language = keyof typeof translations;
type TranslationKey = keyof typeof translations.en;
const LANGUAGE_KEY = "bezdna:language";

export function getLanguage(): Language {
  try {
    return localStorage.getItem(LANGUAGE_KEY) === "ru" ? "ru" : "en";
  } catch {
    return "en";
  }
}

export function setLanguage(language: Language): void {
  try {
    localStorage.setItem(LANGUAGE_KEY, language);
  } catch {
    return;
  }
  window.location.reload();
}

export function t(key: TranslationKey, values: Record<string, string | number> = {}): string {
  return translations[getLanguage()][key].replace(/\{(\w+)\}/g, (match, name: string) =>
    String(values[name] ?? match),
  );
}

export function trackCount(count: number): string {
  const form = new Intl.PluralRules(getLanguage()).select(count);
  return `${count} ${t(form === "one" ? "trackOne" : form === "few" ? "trackFew" : "trackMany")}`;
}

document.documentElement.lang = getLanguage();
