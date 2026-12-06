export type PageStamp = { cursor: string; keys: string[] };
export type PageData = { lang: string; buildId: string; mount?: string; sessionIndependent?: boolean; view: string; props: unknown; head: string; cacheSeconds?: number; revalidation?: PageStamp };
export type LoadedPage = { page: PageData; href: string; expiresAt: number; noStore: boolean };

const entries = new Map<string, LoadedPage>();
export function forgetPage(key?: string) {
  if (key === undefined) entries.clear();
  else if (key.startsWith("p:")) {
    for (const [url, entry] of entries) {
      if (entry.page.revalidation?.keys.includes(key)) entries.delete(url);
    }
  } else entries.delete(key);
}

export function cachedPage(key: string) {
  const entry = entries.get(key);
  if (!entry) return;
  entries.delete(key);
  if (entry.expiresAt <= Date.now()) return;
  entries.set(key, entry);
  return entry;
}

export function rememberPage(key: string, entry: LoadedPage) {
  entries.delete(key);
  if (entry.noStore || entry.expiresAt <= Date.now()) return;
  entries.set(key, entry);
  if (entries.size > 32) entries.delete(entries.keys().next().value!);
}
