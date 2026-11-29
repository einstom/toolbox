import { Duplicates } from "./Duplicates";

// Each tool is one entry here plus one page component; add new tools to this list.
const tools = [{ id: "duplicates", name: "Duplicates", page: Duplicates }];

export function App() {
  const active = tools[0];
  return (
    <div className="shell">
      <nav className="sidebar" aria-label="Tools">
        <div className="brand">Toolbox</div>
        {tools.map((tool) => (
          <button key={tool.id} className="tool" aria-current={tool === active ? "page" : undefined}>
            {tool.name}
          </button>
        ))}
      </nav>
      <main className="page">
        <active.page />
      </main>
    </div>
  );
}
