export default function Home() {
  return (
    <main>
      <nav>
        <a href="/">Home</a>
        <a href="/about">About</a>
        <a href="/live">Live SSR</a>
      </nav>
      <h1>RustJX without Bun</h1>
      <p>
        This home page is a normal file route. With default static HTML generation,
        the document is embedded at build time and served without running the
        JavaScript engine on each request.
      </p>
    </main>
  );
}
