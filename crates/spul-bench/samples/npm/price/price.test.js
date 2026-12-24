import { test } from "node:test";
import assert from "node:assert/strict";
import { price } from "./price.js";

test("a few cost their full price", () => assert.equal(price(2, 1440), 2880));
test("ten or more are a tenth off", () => assert.equal(price(10, 1440), 12960));
