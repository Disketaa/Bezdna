import { translations } from "../assets/translations";

function words(value: string): string[] {
  return (
    value
      .toLocaleLowerCase()
      .replace(/ё/g, "е")
      .match(/[\p{L}\p{N}]+/gu) ?? []
  );
}

function similar(query: string, word: string): boolean {
  if (word.includes(query)) return true;
  const limit = query.length >= 8 ? 2 : query.length >= 4 ? 1 : 0;
  if (!limit || Math.abs(query.length - word.length) > limit) return false;
  let previous = Array.from({ length: word.length + 1 }, (_, index) => index);
  for (let i = 1; i <= query.length; i++) {
    const current = [i];
    for (let j = 1; j <= word.length; j++) {
      current[j] = Math.min(
        current[j - 1]! + 1,
        previous[j]! + 1,
        previous[j - 1]! + (query[i - 1] === word[j - 1] ? 0 : 1),
      );
    }
    previous = current;
  }
  return previous[word.length]! <= limit;
}

export function matchesSettingsSearch(query: string, keys: string): boolean {
  const terms = words(query);
  if (!terms.length) return true;
  const text = keys
    .split(/\s+/)
    .flatMap((key) => {
      if (!(key in translations.en)) return [];
      const translationKey = key as keyof typeof translations.en;
      return [translations.en[translationKey], translations.ru[translationKey]];
    })
    .join(" ");
  const candidates = words(text);
  return terms.every((term) => candidates.some((candidate) => similar(term, candidate)));
}
