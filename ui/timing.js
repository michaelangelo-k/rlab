// Inputs are decimal durations. RLab validates the model, while the draft
// timeline needs an exact coordinate before the next validation request.
const units = { ps: 1n, ns: 1000n, us: 1000000n, µs: 1000000n, ms: 1000000000n };
units.s = units.ms * 1000n;
units.m = units.s * 60n;
units.h = units.m * 60n;

export function durationPs(text) {
  const match = /^(\d+)(?:\.(\d+))?(?:[eE]([+-]?\d+))?(ps|ns|us|µs|ms|s|m|h)$/.exec(text);
  if (!match) return null;
  const [, whole, decimal = "", exponent = "0", unit] = match;
  const raw = (whole + decimal).replace(/^0+/, "");
  if (!raw) return 0n;
  const digits = raw.replace(/0+$/, "");
  const shift = Number(exponent) - decimal.length + raw.length - digits.length;
  if (shift < -18 || shift + digits.length > 20) return null;
  const divisor = 10n ** BigInt(Math.max(0, -shift));
  const value = BigInt(digits) * units[unit] * 10n ** BigInt(Math.max(0, shift));
  return value % divisor === 0n ? value / divisor : null;
}

export function asMs(ps) {
  const whole = ps / units.ms;
  const tail = String(ps % units.ms)
    .padStart(9, "0")
    .replace(/0+$/, "");
  return tail ? whole + "." + tail : String(whole);
}

export const ms = (text) => Number(asMs(durationPs(text) ?? 0n));

// Snap to the closest 1/200th of the visible timeline. Integer arithmetic
// keeps both ends inside the scenario even when it lasts less than 1 ms.
export function dragRange(total, origin, destination) {
  const point = (ratio) =>
    (total * BigInt(Math.max(0, Math.min(200, Math.round(200 * ratio)))) + 100n) / 200n;
  const a = point(origin),
    b = point(destination);
  const start = a < b ? a : b;
  const stop = a < b ? b : a;
  return [start === total ? total - 1n : start, stop > start ? stop - start : 1n];
}

// Keep chart and playback coordinates on the engine's time grid between
// arithmetic operations. Millisecond boundaries remain half-open.
export const onGrid = (t) => Number(t.toFixed(9));
export const beforeEnd = (t, end) =>
  Math.max(0, Math.min(onGrid(t), onGrid(end - Math.max(1e-9, end * Number.EPSILON))));
export const asPs = (t) => Math.round(t * 1e9);
export const binAt = (t, width) => Math.floor(asPs(t) / asPs(width));
export const timeText = (t) => t.toLocaleString("en-US", { maximumFractionDigits: 9 });

// Blood's views use integer time coordinates. Convert only typed timing
// fields. A page's end index, operation ID and chart readings keep their units.
const viewTimes = {
  1: ["tick", "tick_ms"],
  4: ["tick", "end"],
  7: ["tick", "start", "end", "step", "pin"],
  8: ["start_ms", "end_ms", "timeout_ms", "acquire_timeout_ms", "p99_ms"],
  9: ["tick_ms", "first_ms"],
  10: ["duration", "start_ms", "end_ms", "timeout_ms"],
  15: ["duration", "at"],
  16: ["p99_ms"],
  17: ["tick", "tick_ms"],
  26: ["tick", "tick_ms", "p99"],
  27: ["tick", "tick_ms"],
};

export function drawing(view, model) {
  const keys = viewTimes[view];
  if (!keys) return JSON.stringify(model);
  return JSON.stringify(model, (_, value) => {
    if (!value || typeof value !== "object" || Array.isArray(value)) return value;
    let copy;
    for (const key of keys) {
      if (!Object.hasOwn(value, key)) continue;
      const t = value[key];
      copy ??= { ...value };
      delete copy[key];
      copy[key.replace(/_ms$/, "") + "_ps"] = t == null ? null : asPs(t);
    }
    return copy ?? value;
  });
}
