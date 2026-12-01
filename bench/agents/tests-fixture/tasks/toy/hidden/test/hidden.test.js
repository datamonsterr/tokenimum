const { test } = require('node:test');
const assert = require('node:assert/strict');
const { sum } = require('../src/sum.js');

test('sums all elements including index 0', () => {
  assert.equal(sum([10, 20, 30]), 60);
  assert.equal(sum([42]), 42);
});
