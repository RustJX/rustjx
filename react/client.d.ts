interface Window {
  RustJX: {
    /** Evict one same-origin URL (including its query), or every page in this tab. */
    clearPageCache(url?: string | URL): void;
  };
}
