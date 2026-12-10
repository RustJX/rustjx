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
        Routes with a Rust <code>page.rs</code> loader are not automatically prerendered.
        This loader computes the timestamp at request time.
      </p>
      <div className="panel">
        <p>
          Rendered at <code>{renderedAt}</code>
        </p>
      </div>
    </main>
  );
}
