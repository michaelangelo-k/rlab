// Preserve every client configuration. No conversion between configured
// operation counts and sample traffic, even when both layers share actors.
export const pairId = (a, b) => JSON.stringify([a, b]);
export const poolId = (e) => JSON.stringify([e.source, e.target, e.protocol]);
export const keyFor = (edge) => pairId(edge.source, edge.target);
export function connections(edges) {
  const links = new Map();
  for (const edge of edges) {
    const key = keyFor(edge);
    if (!links.has(key)) links.set(key, { source: edge.source, target: edge.target, config: [] });
    links.get(key).config.push(edge);
  }
  return [...links.values()];
}

export function scopeLinks(edges, min, slow) {
  return edges.filter((e) => e.calls >= min && (!slow || e.slow));
}
export function indexLinks(nodes, edges) {
  const index = new Map(nodes.map((n) => [n.id, { ...n, in: [], out: [], calls: 0, slow: 0 }]));
  for (const e of edges) {
    const a = index.get(e.source),
      b = index.get(e.target);
    a.out.push(e);
    b.in.push(e);
    for (const node of a === b ? [a] : [a, b]) {
      node.calls += e.calls ?? 0;
      node.slow += e.slow ?? 0;
    }
  }
  return index;
}

// A shortest-path corridor is a DAG. Its horizontal coordinate is distance
// from the source. Align siblings by the average rank of their parents.
export function layered(root, edges) {
  const depth = new Map([[root, 0]]),
    columns = [[root]],
    parents = new Map();
  for (const { source, target } of edges) {
    const i = depth.get(source) + 1;
    if (!parents.has(target)) parents.set(target, []);
    parents.get(target).push(source);
    if (depth.has(target)) continue;
    depth.set(target, i);
    (columns[i] ??= []).push(target);
  }
  const placed = new Map();
  columns.forEach((column, i) => {
    function average(id) {
      const prev = parents.get(id) ?? [];
      return prev.reduce((v, p) => v + placed.get(p).y, 0) / (prev.length || 1);
    }
    column.sort((a, b) => average(a) - average(b));
    column.forEach((id, j) => placed.set(id, { id, x: i * 260, y: (j - (column.length - 1) / 2) * 112 }));
  });
  return [...placed.values()];
}
