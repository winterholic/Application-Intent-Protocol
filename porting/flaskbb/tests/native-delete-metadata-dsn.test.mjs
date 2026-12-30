import assert from 'node:assert/strict';
import {test} from 'node:test';
import {assertNativeMetadataDsnPair} from './native-delete-metadata-dsn.mjs';

const dsn = (port, dbname, user) => `host=127.0.0.1 port=${port} dbname=${dbname} user=${user}`;

test('accepts the CI fixture and the dedicated native metadata fixture', () => {
  assert.deepEqual(assertNativeMetadataDsnPair({
    databaseDsn: dsn(5433, 'aip_test_ci', 'runner'),
    flaskbbDsn: dsn(5433, 'aip_test_ci', 'runner'),
    adminDsn: dsn(5433, 'postgres', 'runner'),
  }), {host: '127.0.0.1', port: 5433, user: 'runner', dbname: 'aip_test_ci', raw: dsn(5433, 'aip_test_ci', 'runner')});
  assert.deepEqual(assertNativeMetadataDsnPair({
    databaseDsn: 'postgresql://aip_flaskbb:test@127.0.0.1:55472/aip_test_flaskbb',
    flaskbbDsn: 'postgresql://aip_flaskbb:test@127.0.0.1:55472/aip_test_flaskbb',
    adminDsn: 'postgresql://postgres:test@127.0.0.1:55472/postgres',
  }), {host: '127.0.0.1', port: 55472, user: 'aip_flaskbb', dbname: 'aip_test_flaskbb', raw: 'postgresql://aip_flaskbb:test@127.0.0.1:55472/aip_test_flaskbb'});
});

test('rejects shared, alternate, external, mismatched, and implicit DSNs', () => {
  for (const databaseDsn of [
    dsn(5432, 'aip_test_flaskbb', 'aip_flaskbb'),
    dsn(55432, 'aip_test_flaskbb', 'aip_flaskbb'),
    'host=db.example.test port=55472 dbname=aip_test_flaskbb user=aip_flaskbb',
    dsn(55472, 'aip_test_other', 'aip_flaskbb'),
    dsn(55472, 'aip_test_flaskbb', 'other_user'),
    `${dsn(5433, 'aip_test_ci', 'runner')} options='-c role=postgres'`,
    'postgresql://aip_flaskbb:test@127.0.0.1:55472/aip_test_flaskbb?options=-c%20role%3Dpostgres',
    undefined,
  ]) {
    assert.throws(() => assertNativeMetadataDsnPair({
      databaseDsn,
      flaskbbDsn: databaseDsn,
      adminDsn: dsn(55472, 'postgres', 'postgres'),
    }));
  }
  assert.throws(() => assertNativeMetadataDsnPair({
    databaseDsn: dsn(5433, 'aip_test_ci', 'runner'),
    flaskbbDsn: dsn(55472, 'aip_test_flaskbb', 'aip_flaskbb'),
    adminDsn: dsn(5433, 'postgres', 'runner'),
  }), /identical/);
  assert.throws(() => assertNativeMetadataDsnPair({
    databaseDsn: dsn(5433, 'aip_test_ci', 'runner'),
    flaskbbDsn: dsn(5433, 'aip_test_ci', 'runner'),
    adminDsn: dsn(55472, 'postgres', 'postgres'),
  }), /same fixture port/);
});
