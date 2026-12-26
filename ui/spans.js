// Blood owns the time scale, parent graph and display order. All temporary
// navigation state is scoped to this trace and leaves with the DOM fragment.
export function mountSpans(container, edge = null) {
  const view = container.querySelector(".spans");
  if (!view) return;
  const $ = (key) => view.querySelector(key);
  const rows = [...view.querySelectorAll(".sp-entry")];
  const index = new Map(rows.map((r) => [r.dataset.span, r]));
  const parent = (r) => index.get(r.dataset.parent);
  const button = (r) => r.querySelector(".sp-select");
  const fold = (r) => r.querySelector(".sp-fold");
  const query = $(".sp-search input");
  const next = $("[data-jump=next]"), prev = $("[data-jump=prev]");
  const ms = (n) => Number(n).toLocaleString("en-US") + " ms";
  const length = Number(view.dataset.window);
  const fields = [...view.querySelectorAll("[data-field]")];
  const axis = $(".sp-axis"), density = $(".sp-density"), zoom = $("[data-jump=zoom]");
  const reset = $("[data-jump=reset]"), cursor = $(".sp-cursor"), lens = $(".sp-range");
  const ticks = [...axis.querySelectorAll("text")];
  const longest = (a, b) => +b.dataset.ms > +a.dataset.ms ? b : a;
  const slowest = rows.reduce(longest);
  const selectedActors = rows.filter(({ dataset: r }) => r.d === view.dataset.focus || r.u === view.dataset.focus);
  // The graph uses absolute call starts. The waterfall uses offsets from the trace start.
  const matches = edge?.chain ? edge.chain.map(id=>index.get(id)) : edge ? rows.filter(({ dataset: r }) => {
    const time = +view.dataset.start + +r.at;
    return r.u === edge.source && r.d === edge.target && edge.from <= time && time < edge.to;
  }) : [];
  const onLink = matches.length ? matches.reduce(longest) : null;
  if (edge) {
    const link = $(".sp-link");
    const count = matches.length;
    link.hidden = false;
    link.disabled = !count;
    link.textContent = count.toLocaleString("en-US") + (count === 1 ? " call" : " calls") + (edge.chain ? " on this path" : " on this link");
    link.title = `${edge.source} → ${edge.target} · ${ms(edge.from)} to ${ms(edge.to)}` +
      (count ? " · Go to the longest matching call" : "");
    for (const r of matches) r.classList.add("sp-match");
  }
  let current, hits = matches;
  let start = 0, end = length;
  const active = (r) => +r.dataset.at <= end && +r.dataset.at + +r.dataset.ms >= start;

  function range(a, b) {
    lens.hidden = !length || (a === 0 && b === length);
    if (!lens.hidden) {
      lens.style.left = 100 * a / length + "%";
      lens.style.width = 100 * (b - a) / length + "%";
    }
  }

  // Keep the entire density plot visible while magnifying the waterfall.
  // Cap the magnification to limit rounding in the original SVG coordinates.
  function windowAt(a, b) {
    if (!length) return;
    const width = Math.min(length, Math.max(Math.ceil(length / 128), 8, Math.ceil(b - a)));
    start = Math.max(0, Math.min(length - width, Math.round((a + b - width) / 2)));
    end = start + width;
    range(start, end);
    reset.hidden = lens.hidden;
    zoom.textContent = lens.hidden ? "Zoom to span" : "Zoom out";
    zoom.hidden = lens.hidden && length <= Math.max(8, +current.dataset.ms * 1.4);
    view.style.setProperty("--sp-left", -100 * start / width + "%");
    view.style.setProperty("--sp-width", 100 * length / width + "%");
    $(".sp-overview b").textContent = "Span starts";
    const grid = [];
    ticks.forEach((tick, i) => {
      const offset = Math.floor(width * i / (ticks.length - 1));
      const x = 100 * offset / width + "%";
      tick.textContent = ms(start + offset);
      tick.setAttribute("x", x);
      grid.push(`linear-gradient(90deg, transparent ${x}, #dfe3ed ${x}, transparent calc(${x} + 1.5px))`);
    });
    view.style.setProperty("--sp-grid", grid.join(","));
  }

  function zoomToSpan() {
    const {at, ms} = current.dataset;
    const padding = Math.max(4, Math.ceil(+ms / 5));
    windowAt(+at - padding, +at + +ms + padding);
  }

  // A folded span hides its descendants. Preserve nested folds when an
  // outer branch is reopened. Parents always precede their children.
  function refresh() {
    for (const r of rows) {
      const p = parent(r);
      r.hidden = !!p && (p.hidden || p.classList.contains("sp-shut"));
    }
  }

  function reportMatches() {
    const i = hits.indexOf(current);
    $("output").textContent = query.value.trim() || matches.length
      ? hits.length ? `${i < 0 ? "–" : i + 1}/${hits.length}` : "No match"
      : "";
    prev.disabled = next.disabled = !hits.length;
  }

  function select(r, keyboard = false) {
    if (!r) return;
    if (current) {
      button(current).tabIndex = -1;
      button(current).removeAttribute("aria-current");
      current.classList.remove("sp-picked");
      for (let p = parent(current); p; p = parent(p)) p.classList.remove("sp-ancestor");
    }
    const hidden = r.hidden;
    for (let p = parent(r); p; p = parent(p)) {
      p.classList.add("sp-ancestor");
      if (hidden) {
        p.classList.remove("sp-shut");
        fold(p).setAttribute("aria-expanded", "true");
      }
    }
    if (hidden) refresh();
    current = r;
    r.classList.add("sp-picked");
    button(r).setAttribute("aria-current", "true");
    button(r).tabIndex = 0;
    const d = r.dataset;
    const values = {
      ...d, parent: d.parent || "Unlinked", time: ms(+view.dataset.start + +d.at),
      offset: "+" + ms(d.at), duration: ms(d.ms),
    };
    for (const el of fields) {
      const value = values[el.dataset.field];
      el.textContent = value;
      if (el.dataset.do === "actor") {
        el.dataset.value = value;
        el.title = "Show " + value + " in System";
      }
    }
    $("[data-jump=parent]").disabled = !d.parent;
    $("[data-jump=child]").disabled = d.children === "0";
    density.style.setProperty("--point", length ? (100 * d.at / length) + "%" : "50%");
    zoom.hidden = lens.hidden && length <= Math.max(8, +d.ms * 1.4);
    if (!active(r)) windowAt(0, length);
    reportMatches();
    if (keyboard) button(r).focus({ preventScroll: true });
    const list = $(".sp-rows");
    const y = r.getBoundingClientRect().top - list.getBoundingClientRect().top;
    if (y < 0 || y + r.offsetHeight > list.clientHeight) list.scrollTop += y - list.clientHeight / 3;
  }

  function toggle(r) {
    const collapsed = r.classList.toggle("sp-shut");
    fold(r).setAttribute("aria-expanded", String(!collapsed));
    refresh();
    select(r, true);
  }

  function move(step) {
    if (!hits.length) return;
    const pos = hits.indexOf(current);
    select(hits[((pos < 0 && step < 0 ? 0 : pos) + step + hits.length) % hits.length]);
  }

  function search() {
    const text = query.value.trim().toLowerCase();
    hits = rows.filter((r) => {
      const d = r.dataset;
      const match = !!text && [d.span, d.u, d.d, d.mode, d.iface].some((v) => v.toLowerCase().includes(text));
      r.classList.toggle("sp-hit", match);
      return match;
    });
    if (!text) hits = matches;
    if (text && hits.length) select(hits[0]);
    else reportMatches();
  }
  query.addEventListener("input", search);

  view.addEventListener("click", (e) => {
    const leaf = e.target.closest(".sp-entry");
    if (leaf) {
      if (e.target.closest(".sp-fold")) toggle(leaf);
      else select(leaf);
      return;
    }
    switch (e.target.closest("[data-jump]")?.dataset.jump) {
      case "longest": windowAt(0, length); select(slowest); break;
      case "link":
        if (query.value) { query.value = ""; search(); }
        windowAt(0, length);
        select(onLink, true);
        break;
      case "parent": select(parent(current), true); break;
      case "child": select(current.nextElementSibling, true); break;
      case "zoom": if (lens.hidden) zoomToSpan(); else windowAt(0, length); break;
      case "reset": windowAt(0, length); break;
      case "prev": move(-1); break;
      case "next": move(1); break;
    }
  });

  view.addEventListener("keydown", (e) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.target === query) {
      if (e.key === "Enter") move(e.shiftKey ? -1 : 1);
      else if (e.key === "Escape" && !query.value) button(current).focus();
      else return;
    } else if (e.key === "Escape" && !reset.hidden) {
      windowAt(0, length);
    } else if (e.key === "/") {
      query.select();
    } else if (e.target === button(current)) {
      const r = current;
      if (e.key === "ArrowRight" && fold(r)) {
        if (r.classList.contains("sp-shut")) toggle(r);
        else select(r.nextElementSibling, true);
      } else if (e.key === "ArrowLeft") {
        if (fold(r) && !r.classList.contains("sp-shut")) toggle(r);
        else select(parent(r), true);
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const key = e.key === "ArrowUp" ? "previousElementSibling" : "nextElementSibling";
        let target = r[key];
        while (target?.hidden) target = target[key];
        select(target, true);
      } else return;
    } else return;
    e.preventDefault();
  });

  const position = (e, rect) => Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
  const instant = (e) => length * position(e, density.getBoundingClientRect());
  let drag, skipClick = false;
  density.addEventListener("pointerdown", (e) => {
    if (e.button || !e.isPrimary) return;
    density.setPointerCapture(e.pointerId);
    drag = { time: instant(e), x: e.clientX };
    skipClick = false;
  });
  density.addEventListener("pointermove", (e) => {
    if (!drag) return;
    const at = instant(e);
    range(Math.min(at, drag.time), Math.max(at, drag.time));
  });
  density.addEventListener("pointerup", (e) => {
    if (!drag) return;
    skipClick = Math.abs(e.clientX - drag.x) > 4;
    const at = instant(e);
    if (skipClick) {
      windowAt(Math.min(at, drag.time), Math.max(at, drag.time));
      const visible = rows.filter(active);
      const starts = visible.filter((r) => +r.dataset.at >= start);
      if (visible.length) select((starts.length ? starts : visible).reduce(longest));
      else $(".sp-overview b").textContent = "No spans here";
    }
    drag = null;
  });
  density.addEventListener("lostpointercapture", () => {
    drag = null;
    range(start, end);
  });
  density.addEventListener("click", (e) => {
    if (e.detail && skipClick) return;
    const t = e.detail ? instant(e) : length / 2;
    const distance = (r) => Math.abs(+r.dataset.at - t);
    select(rows.reduce((a, b) => distance(a) <= distance(b) ? a : b), true);
  });

  const pane = $(".sp-pane");
  pane.addEventListener("pointermove", (e) => {
    const rect = axis.getBoundingClientRect();
    cursor.hidden = e.pointerType === "touch" || e.clientY < rect.top || e.clientX < rect.left || e.clientX > rect.right;
    if (cursor.hidden) return;
    cursor.style.left = e.clientX - pane.getBoundingClientRect().left + pane.scrollLeft + "px";
    cursor.firstElementChild.textContent = ms(start + Math.round(position(e, rect) * (end - start)));
  });
  pane.addEventListener("pointerleave", () => { cursor.hidden = true; });
  select(onLink || (selectedActors.length ? selectedActors.reduce(longest) : slowest));
  windowAt(0, length);
  button(current).focus({ preventScroll: true });
}
