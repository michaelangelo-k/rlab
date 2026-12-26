import assert from "node:assert/strict";
import test from "node:test";
import {
  cityName,
  roleName,
  serviceName,
  operationName,
  displayMarkup,
  displayText,
  matches,
} from "./display.js";

test("the operation, replica, city and service are distinguishable", () => {
  const name = "New-York-Video-Server-01";
  assert.equal(roleName(name), "Video Server 01");
  assert.equal(cityName(name), "New York");
  assert.equal(serviceName(name), "New York · Video Server 01");
  assert.equal(operationName(name + ".Request-License"), "Request license");
  assert.equal(displayText(name + "-0"), "New York · Video Server 01 · Replica 0");
  assert.equal(
    displayText(name + ".Request-License.Success-Rate"),
    "New York · Video Server 01 · Request license · Success rate",
  );
  assert.equal(
    displayText("Toronto-Seat-Writer-1 → Toronto-Seat-Database"),
    "Toronto · Seat Writer · Replica 1 → Toronto · Seat Database",
  );
  assert.ok(matches(name, "new york video server"));
  assert.ok(matches(name, "Video-Server-01"));
});

test("visible labels change without changing keys, controls, escaped text or unrelated recordings", () => {
  const id = "Toronto-Ticket-Site.Hold-Seats";
  const label = "Toronto · Ticket Site · Hold seats";
  assert.equal(
    displayMarkup("<option value='" + id + "'>" + id + "</option>"),
    "<option value='" + id + "'>" + label + "</option>",
  );
  const attrs = "data-value='699:" + id + "' data-title='" + id + "'";
  assert.equal(
    displayMarkup("<button " + attrs + " title='" + id + "'>Open " + id + "</button>"),
    "<button " + attrs + " title='" + label + "'>Open " + label + "</button>",
  );
  const input = "<input type='search' value='&lt;" + id + "&gt;'/>";
  assert.equal(displayMarkup(input), input);
  for (const raw of [
    "MS_123",
    "Seattle-Widget",
    "my-Toronto-Ticket-Site",
    "Toronto-Ticket-Site-Blue",
    "yyz_catalog.reserve",
  ]) {
    assert.equal(displayText(raw), raw);
    assert.equal(serviceName(raw), raw);
    assert.equal(cityName(raw), "");
  }
});
