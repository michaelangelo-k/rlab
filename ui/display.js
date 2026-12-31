export function operationName(route) {
  return route.slice(route.indexOf(".") + 1);
}
export function matches(text, query) {
  return text.toLowerCase().includes(query.trim().toLowerCase());
}
