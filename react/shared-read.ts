// A stalled fetch has one promise reaction. Superseded visits unsubscribe
// immediately while the prefetch owner retains the underlying request.
export function shareRead<T>(loading: Promise<T>) {
  const waiters = new Set<() => void>();
  let settled = false;
  function finish() {
    settled = true;
    for (const notify of waiters) notify();
  }
  void loading.then(finish, finish);
  return (signal: AbortSignal): Promise<T> => {
    if (signal.aborted) return Promise.reject(signal.reason);
    if (settled) return loading;
    return new Promise<T>((resolve, reject) => {
      function abort() {
        waiters.delete(notify);
        reject(signal.reason);
      }
      function notify() {
        waiters.delete(notify);
        signal.removeEventListener("abort", abort);
        resolve(loading);
      }
      waiters.add(notify);
      signal.addEventListener("abort", abort, { once: true });
    });
  };
}
