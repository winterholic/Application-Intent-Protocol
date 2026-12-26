import assert from 'node:assert/strict';
import {validateTestDsn} from '../../../product/test-support/postgres-guard.mjs';

const fixtures = new Map([
  ['5433:runner:aip_test_ci', {adminUser: 'runner'}],
  ['5433:runner:postgres', {adminUser: 'runner'}],
  ['55472:aip_flaskbb:aip_test_flaskbb', {adminUser: 'postgres'}],
  ['55472:postgres:postgres', {adminUser: 'postgres'}],
]);

function validateFixtureDsn(raw, {admin = false} = {}) {
  if (/^postgres(?:ql)?:\/\//i.test(raw)) {
    const url = new URL(raw);
    assert.equal([...url.searchParams.keys()].some(key => key.toLowerCase() === 'options'), false,
      'DSN connection options must not override the validated fixture identity');
  } else {
    assert.doesNotMatch(raw, /(?:^|\s)options\s*=/i,
      'DSN connection options must not override the validated fixture identity');
  }
  const target = validateTestDsn(raw, {admin});
  assert.equal(target.host, '127.0.0.1', 'native metadata fixture must use IPv4 loopback');
  const fixture = fixtures.get(`${target.port}:${target.user}:${target.dbname}`);
  assert.ok(fixture, 'native metadata fixture must use an approved port, user, and database');
  if (admin) {
    assert.equal(target.dbname, 'postgres', 'admin DSN must name the fixture maintenance database');
    assert.equal(target.user, fixture.adminUser, 'admin DSN user must match the fixture role');
  }
  return target;
}

export function assertNativeMetadataDsnPair({databaseDsn, flaskbbDsn, adminDsn}) {
  assert.equal(typeof databaseDsn, 'string', 'AIP_TEST_DATABASE_URL must be explicit');
  assert.ok(databaseDsn, 'AIP_TEST_DATABASE_URL must be explicit');
  assert.equal(flaskbbDsn, databaseDsn, 'AIP_FLASKBB_TEST_DATABASE_URL must be identical to AIP_TEST_DATABASE_URL');

  const target = validateFixtureDsn(databaseDsn);
  const fixture = fixtures.get(`${target.port}:${target.user}:${target.dbname}`);
  const adminTarget = validateFixtureDsn(adminDsn, {admin: true});
  assert.equal(adminTarget.host, target.host, 'admin and test DSNs must use the same loopback host');
  assert.equal(adminTarget.port, target.port, 'admin and test DSNs must use the same fixture port');
  assert.equal(adminTarget.user, fixture.adminUser, 'admin DSN must use the fixture-specific safe role');
  return target;
}
