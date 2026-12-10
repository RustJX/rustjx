type Props = {
  renderedAt: string;
};

export default function Live({ renderedAt }: Props) {
  return (
    <main>
      <nav>
        <a href="/">Home</a>
        <a href="/about">About</a>
        <a href="/live">Live SSR</a>
      </nav>
      <h1>Live SSR</h1>
      <p>
        This route has a Rust <code>page.rs</code> loader that is not session-independent,
        so RustJX renders HTML on each request.
      </p>
      <div className="panel">
        <p>
          Rendered at <code>{renderedAt}</code>
        </p>
      </div>
    </main>
  );
}
