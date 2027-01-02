let renders = 0;

// `renders` is module state. A restored snapshot must start again from 0.
export default function Page({ title, rows }) {
  renders += 1;
  return (
    <main>
      <h1>{title}</h1>
      <p data-renders={renders}>Rendered {renders} time(s) in this realm</p>
      <table>
        <tbody>
          {rows.map((row, index) => (
            <tr key={index}>
              <td>{row.name}</td>
              <td>{row.value}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </main>
  );
}
