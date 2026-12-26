// Layout uses undirected affinity only. The caller retains the original
// directed edges for evidence, investigation and rendering.
const turn = Math.PI * (3 - Math.sqrt(5));
const clamp = (x, bound) => Math.min(bound, Math.max(-bound, x));

function join(links, a, b, weight) {
  const w = (links[a].get(b) ?? 0) + weight;
  links[a].set(b, w);
  links[b].set(a, w);
}

// Greedy modularity on square-root call counts. A pair merges only if its
// affinity exceeds the expectation given each group's share of all traffic.
function communities(nodes, edges) {
  const links = nodes.map(() => new Map()),
    volume = nodes.map(() => 0),
    groups = nodes.map((_, i) => [i]);
  let total = 0;
  for (const [a, b, w] of edges) {
    volume[a] += w;
    volume[b] += w;
    total += 2 * w;
    join(links, a, b, w);
  }
  for (let pass = 0; pass < 20; pass++) {
    // Let hubs accept many leaves, but defer moving the resulting group to
    // the next sweep. Otherwise the visit order can collapse an entire chain.
    const grown = new Set();
    for (const a of groups.map((_, i) => i).sort((a, b) => volume[a] - volume[b])) {
      if (grown.has(a) || !groups[a].length) continue;
      let gain = 0,
        b;
      for (const [peer, w] of links[a]) {
        const delta = w - (volume[a] * volume[peer]) / total;
        if (delta > gain) {
          gain = delta;
          b = peer;
        }
      }
      if (!gain) continue;
      grown.add(b);
      groups[b].push(...groups[a]);
      groups[a] = [];
      volume[b] += volume[a];
      links[b].delete(a);
      for (const [peer, w] of links[a]) {
        if (peer === b) continue;
        links[peer].delete(a);
        join(links, b, peer, w);
      }
      links[a].clear();
    }
    if (!grown.size) break;
  }
  return groups.filter((g) => g.length).sort((a, b) => b.length - a.length);
}

// Use the same packing pass at both scales. Springs bring linked pairs
// together and disk collisions reserve space for each neighborhood.
function pack(points, springs, { aspect, gravity, initialRadius }) {
  const n = points.length;
  if (n < 2) {
    if (n === 1) points[0].x = points[0].y = 0;
    return;
  }
  let area = 0;
  for (const [i, p] of points.entries()) {
    const d = Math.sqrt(area + p.r ** 2 / 2);
    p.x = aspect * d * Math.cos(i * turn);
    p.y = d * Math.sin(i * turn);
    area += p.r ** 2;
  }
  const span = Math.sqrt(area);
  // Cap the pairwise work for very large regions.
  const rounds = Math.min(120, Math.ceil(30000 / n));
  for (let k = 0; k < rounds; k++) {
    const cool = 1 - k / rounds;
    // Services initially move past one another to untangle links. The
    // second half of the solve reserves their full footprint.
    const scale = initialRadius + (1 - initialRadius) * Math.min(1, (2 * k) / rounds);
    for (const p of points) {
      p.dx = (p.tx - p.x / aspect ** 2) * gravity;
      p.dy = (p.ty - p.y) * gravity;
    }
    for (const [a, b, w] of springs) {
      const fx = (a.x - b.x) * w * cool;
      const fy = (a.y - b.y) * w * cool;
      a.dx -= fx;
      a.dy -= fy;
      b.dx += fx;
      b.dy += fy;
    }
    for (let i = 0; i < n; i++) {
      const a = points[i];
      for (let j = 0; j < i; j++) {
        const b = points[j];
        const dx = a.x - b.x,
          dy = a.y - b.y,
          d2 = dx * dx + dy * dy;
        const r = (a.r + b.r) * scale;
        if (d2 >= r * r) continue;
        const f = 0.38 * (r / Math.sqrt(d2 || 1) - 1);
        a.dx += dx * f;
        a.dy += dy * f;
        b.dx -= dx * f;
        b.dy -= dy * f;
      }
    }
    for (const p of points) {
      const step = Math.min(1, (span * (0.08 * cool + 0.003)) / (Math.sqrt(p.dx ** 2 + p.dy ** 2) || 1));
      p.x += p.dx * step;
      p.y += p.dy * step;
    }
  }
}

function fit(points, key, half, limit) {
  let lo = Infinity,
    hi = -Infinity;
  for (const p of points) {
    lo = Math.min(lo, p[key]);
    hi = Math.max(hi, p[key]);
  }
  const scale = Math.min(limit, (2 * half) / (hi - lo));
  for (const p of points) p[key] = (p[key] - (lo + hi) / 2) * scale;
}

// A final horizontal sweep resolves collisions across group boundaries
// after fitting to the padded 1200 by 720 viewport.
function separate(nodes) {
  const space = Math.min(15, Math.sqrt(300000 / nodes.length));
  const order = [...nodes];
  for (let pass = 0; pass < 30; pass++) {
    order.sort((a, b) => a.x - b.x);
    let change = false;
    for (let i = 0; i < order.length; i++) {
      const a = order[i];
      for (let j = i + 1; j < order.length; j++) {
        const b = order[j];
        if (b.x - a.x > space) break;
        const x = b.x - a.x,
          y = b.y - a.y,
          d = Math.sqrt(x * x + y * y);
        if (d >= space - 0.05) continue;
        const dx = d ? x * 0.52 * (space / d - 1) : space / 2;
        const dy = d ? y * 0.52 * (space / d - 1) : 0;
        a.x = clamp(a.x - dx, 560);
        a.y = clamp(a.y - dy, 320);
        b.x = clamp(b.x + dx, 560);
        b.y = clamp(b.y + dy, 320);
        change = true;
      }
    }
    if (!change) break;
  }
}

/** Compute one stable position per service. Group labels use the member
 * with the most unique neighbors inside that group. */
export function territory(nodes, edges) {
  const ids = nodes.map((n) => n.id).sort();
  if (!ids.length) return { nodes: [], groups: [] };
  const index = new Map(ids.map((id, i) => [id, i]));
  const links = edges
    .map((e) => [index.get(e.source), index.get(e.target), Math.sqrt(e.calls)])
    .filter(([a, b, w]) => a !== undefined && b !== undefined && a !== b && w > 0)
    .sort(([a, b, w], [x, y, t]) => a - x || b - y || w - t);
  const points = ids.map((id) => ({ id, tx: 0, ty: 0, r: 9, peers: new Set() }));
  const groups = communities(ids, links).map((members, id) => {
    const items = members.map((i) => points[i]);
    for (const p of items) p.group = id;
    return {
      id,
      items,
      count: items.length,
      tx: 0,
      ty: 0,
      r: 14 * Math.sqrt(items.length) + 15,
      springs: [],
    };
  });
  const network = groups.map(() => new Map());
  for (const [i, j, w] of links) {
    const a = points[i],
      b = points[j];
    if (a.group !== b.group) join(network, a.group, b.group, w);
    else {
      a.peers.add(j);
      b.peers.add(i);
      groups[a.group].springs.push([a, b, 0.065 * Math.log1p(w)]);
    }
  }
  const springs = [];
  for (const g of groups)
    for (const [j, w] of network[g.id]) if (g.id < j) springs.push([g, groups[j], 0.002 * Math.log1p(w)]);
  pack(groups, springs, { aspect: 1.6, gravity: 0.018, initialRadius: 1 });
  fit(groups, "x", 455, 4);
  fit(groups, "y", 240, 4);
  // Let border services face the neighborhoods they communicate with.
  for (const [i, j] of links) {
    const a = points[i],
      b = points[j];
    const g = groups[a.group],
      h = groups[b.group];
    if (g === h) continue;
    a.tx += h.x - g.x;
    a.ty += h.y - g.y;
    b.tx += g.x - h.x;
    b.ty += g.y - h.y;
  }
  for (const g of groups) {
    g.items.sort((a, b) => b.peers.size - a.peers.size);
    for (const p of g.items) {
      const factor = (g.r * 1.5) / (100 + Math.hypot(p.tx, p.ty));
      p.tx *= factor;
      p.ty *= factor;
    }
    pack(g.items, g.springs, { aspect: 1.1, gravity: 0.003, initialRadius: 0.27 });
    for (const p of g.items) {
      p.x += g.x;
      p.y += g.y;
    }
  }
  fit(points, "x", 560, 3);
  fit(points, "y", 320, 3);
  separate(points);
  return {
    nodes: points.map(({ id, x, y, group }) => ({ id, x: x + 600, y: y + 360, group })),
    groups: groups.map(({ id, items, count }) => ({
      id,
      lead: items[0].id,
      count,
      x: 600 + items.reduce((sum, p) => sum + p.x, 0) / count,
      y: 360 + items.reduce((sum, p) => sum + p.y, 0) / count,
    })),
  };
}

// Give identical, disconnected two-stage fan-ins the same left-to-right
// reading order. Anything cross-linked or asymmetric keeps the force layout.
export function alignTrees(nodes, edges) {
  const groups = new Map();
  const parents = new Map(nodes.map((n) => [n.id, []]));
  const seen = new Set();
  for (const n of nodes) {
    if (!groups.has(n.group)) groups.set(n.group, []);
    groups.get(n.group).push(n);
  }
  if (groups.size < 4 || groups.size > 36) return false;
  const byId = new Map(nodes.map((n) => [n.id, n]));
  for (const e of edges) {
    if (seen.has(e.source) || byId.get(e.source).group !== byId.get(e.target).group) return false;
    seen.add(e.source);
    parents.get(e.target).push(byId.get(e.source));
  }
  const trees = [];
  let breadth = 0,
    depth = 0;
  for (const rows of groups.values()) {
    const sinks = rows.filter((n) => !seen.has(n.id));
    if (sinks.length !== 1) return false;
    const sink = sinks[0],
      hubs = parents.get(sink.id);
    if (hubs.length < 2 || hubs.length > 4) return false;
    breadth ||= hubs.length;
    depth ||= parents.get(hubs[0].id).length;
    if (
      depth < 2 ||
      breadth * depth > 24 ||
      breadth !== hubs.length ||
      rows.length !== 1 + breadth * (depth + 1)
    )
      return false;
    if (
      hubs.some(
        (h) =>
          parents.get(h.id).length !== depth ||
          parents.get(h.id).some((child) => parents.get(child.id).length),
      )
    )
      return false;
    trees.push({ sink, hubs });
  }
  const byName = (a, b) => a.id.localeCompare(b.id);
  const cols = Math.ceil(Math.sqrt(trees.length));
  trees
    .sort((a, b) => byName(a.sink, b.sink))
    .forEach(({ sink, hubs }, index) => {
      const x = (index % cols) * 252,
        y = Math.floor(index / cols) * 128;
      Object.assign(sink, { x: x + 175, y, tree: true });
      hubs.sort(byName).forEach((hub, j) => {
        const top = y - 48 + (j * 96) / breadth;
        Object.assign(hub, { x: x + 86, y: top + 48 / breadth, tree: true });
        parents
          .get(hub.id)
          .sort(byName)
          .forEach((n, i) => {
            const fraction = (i + 0.5) / depth;
            Object.assign(n, {
              x: x + Math.pow(2 * fraction - 1, 2) * 30,
              y: top + (3 + 90 * fraction) / breadth,
              tree: true,
            });
          });
      });
    });
  return true;
}
