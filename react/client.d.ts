interface Window {
  /** Installed when the browser router starts, after route modules are evaluated. */
  RustJX?: {
    /** Evict one same-origin URL (including its query), or every page in this tab. */
    clearPageCache(url?: string | URL): void;
  };
}
