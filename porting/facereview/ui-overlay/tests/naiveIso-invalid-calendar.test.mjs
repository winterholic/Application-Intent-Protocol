import test from 'node:test';
import assert from 'node:assert/strict';
import { naiveIso } from '../src/api/adminReadAdapter.ts';

test('naiveIso rejects a timestamp with an impossible UTC calendar date', () => {
  assert.throws(
    () => naiveIso('2026-02-31T09:00:00Z'),
    (error) => error?.code === 'CLIENT.PROTOCOL_ERROR',
  );
});

test('naiveIso rejects an impossible local calendar date with an offset', () => {
  assert.throws(
    () => naiveIso('2026-02-31T09:00:00+02:00'),
    (error) => error?.code === 'CLIENT.PROTOCOL_ERROR',
  );
});

test('naiveIso retains valid UTC and offset timestamp conversions', () => {
  assert.equal(naiveIso('2026-02-28T09:00:00Z'), '2026-02-28T09:00:00');
  assert.equal(naiveIso('2026-02-28T09:00:00+02:00'), '2026-02-28T07:00:00');
});
