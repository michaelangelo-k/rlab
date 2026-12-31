import assert from "node:assert/strict";
import test from "node:test";
import { operationName, matches } from "./display.js";
import { serviceSearch } from "./system.js";

test("search accepts raw names, case variants and independent terms", () => {
  const name = "New-York-Video-Server-01";
  assert.equal(operationName(name + ".Request-License"), "Request-License");
  assert.ok(matches(name, "Video-Server-01"));
  assert.equal(serviceSearch("York Server")(name),1);
  assert.equal(serviceSearch(name)(name),4);
  assert.equal(serviceSearch(name)("New-York-Video-Server-02"),0);
});
