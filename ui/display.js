// Grandstand uses City-Service.Operation identifiers. Only translate its
// known service families. Raw keys still drive selection, RPCs and edits.
const cities =
  "Atlanta|Boston|Chicago|Dallas|Denver|Frankfurt|Washington|Los-Angeles|London|Miami|New-York|Phoenix|Seattle|San-Francisco|Salt-Lake-City|Toronto";
const roles =
  "Ticket-Site|Ticket-App|Arena-Kiosk|Member-Portal|Box-Office|Checkout|Pass-Delivery|Fan-Accounts|Ticket-Offers|Shopping-Cart|Pass-Issuer|Identity-Checks|Seat-Inventory|Ticket-Pricing|Delivery-Options|Fan-Rewards|Hold-Manager|Price-Calculator|Pass-Dispatch|Membership|Seat-Writer|Quote-Manager|Pass-Writer|Points-Tracker|Seat-Database|Fan-Database|Video-Server-\\d\\d|Web-Licensing|Television-Licensing|Rights-Database";
const actor = "(" + cities + ")-(" + roles + ")";
const containsLabel = new RegExp("(?:Grandstand|" + cities + ")-");
const service = new RegExp("^" + actor + "$");
const token = new RegExp(
  "(?<![\\w-])" + actor + "(?:-(\\d+))?(?:\\.([A-Z][a-z]+(?:-[A-Z][a-z]+)*))?(\\.Success-Rate)?(?![\\w-])",
  "g",
);
const words = (s) => s.replaceAll("-", " ");
const verb = (s) => s[0] + words(s.slice(1)).toLowerCase();

export function cityName(id) {
  return words(service.exec(id)?.[1] ?? "");
}
export function roleName(id) {
  const match = service.exec(id);
  return match ? words(match[2]) : id;
}
export function serviceName(id) {
  const city = cityName(id);
  return city ? city + " · " + roleName(id) : id;
}
export function operationName(route) {
  const op = route.slice(route.indexOf(".") + 1);
  return cityName(route.split(".")[0]) && op ? verb(op) : op;
}
export function routeName(route) {
  return displayText(route);
}
export function displayText(text) {
  if (typeof text !== "string" || !text.includes("-")) return text;
  return text
    .replace(token, (_, city, role, replica, op, check) =>
      [words(city), words(role), replica && "Replica " + replica, op && verb(op), check && "Success rate"]
        .filter(Boolean)
        .join(" · "),
    )
    .replace(/\bGrandstand-(Tickets|Streaming)\b/g, "Grandstand · $1");
}

export function matches(text, query) {
  const q = query.trim().toLowerCase();
  if (!q || text.toLowerCase().includes(q)) return true;
  return displayText(text).toLowerCase().replaceAll(" · ", " ").includes(q.replaceAll(" · ", " "));
}

// Blood escapes text and quotes in its fragments. Change visible copy and
// accessible descriptions only. Never translate option values, form inputs,
// data attributes, search terms or the source editor.
export function displayMarkup(html) {
  if (!containsLabel.test(html)) return html;
  return html.replace(
    /(>|\s(?:title|aria-label)=')([^<']*)(?=<|')/g,
    (_, prefix, text) => prefix + displayText(text),
  );
}
