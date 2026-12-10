export default function About() {
  return (
    <main>
      <nav>
        <a href="/">Home</a>
        <a href="/about">About</a>
        <a href="/live">Live SSR</a>
      </nav>
      <h1>About</h1>
      <p>
        Another normal page. Build and run use the native <code>cargo-rustjx</code> CLI
        and esbuild. Bun is not part of this example.
      </p>
    </main>
  );
}
