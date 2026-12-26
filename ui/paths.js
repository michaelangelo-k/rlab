// A route through observed pairs need not occur within a single trace.
// Count shortest routes without materializing every combination of branches.
export function corridors(edges, source, target) {
  const incoming = new Map();
  for (const edge of edges) {
    if (!incoming.has(edge.target)) incoming.set(edge.target, []);
    incoming.get(edge.target).push(edge);
  }

  // Reverse breadth-first search. Map insertion order forms the queue.
  // Each layer has received all shortest suffixes before we visit it.
  const routes = new Map([[target, { hops: 0, count: 1, next: [] }]]);
  for (const [actor, route] of routes) {
    if (actor === source) break;
    const hops = route.hops + 1;
    for (const edge of incoming.get(actor) ?? []) {
      if (!routes.has(edge.source)) routes.set(edge.source, { hops, count: 0, next: [] });
      const previous = routes.get(edge.source);
      if (previous.hops !== hops) continue;
      previous.count += route.count;
      previous.next.push(edge);
    }
  }

  // Only keep branches reachable from the chosen source.
  const nodes = new Set(), selected = new Set();
  const route = routes.get(source);
  if (!route) return { hops: null, count: 0, nodes, edges: selected };
  nodes.add(source);
  for (const actor of nodes) {
    for (const edge of routes.get(actor).next) {
      nodes.add(edge.target);
      selected.add(edge);
    }
  }
  return { hops: route.hops, count: route.count, nodes, edges: selected };
}

export function neighborhood(edges, actor, depth, direction) {
  if (depth !== 1 && depth !== 2) throw new RangeError("Expected one or two hops");
  if (!["in", "out", "both"].includes(direction)) throw new RangeError("Unknown direction");

  // Keep the frontiers separate. Reversing direction at a shared dependency
  // would incorrectly select every other service calling that dependency.
  const sources = new Set(), targets = new Set();
  if (direction !== "in") sources.add(actor);
  if (direction !== "out") targets.add(actor);
  if (depth === 2) {
    for (const edge of edges) {
      if (direction !== "in" && edge.source === actor) sources.add(edge.target);
      if (direction !== "out" && edge.target === actor) targets.add(edge.source);
    }
  }
  const nodes = new Set([actor]), selected = new Set();
  for (const edge of edges) {
    if (!sources.has(edge.source) && !targets.has(edge.target)) continue;
    nodes.add(edge.source);
    nodes.add(edge.target);
    selected.add(edge);
  }
  return { nodes, edges: selected };
}
