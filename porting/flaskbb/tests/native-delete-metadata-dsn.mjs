// The legacy fixture keeps its exact identities; the independent test-support
// owner supplies the canonical strict pair validation.
import {assertApprovedFixtureDsnPair} from '../../../product/test-support/postgres-guard.mjs';

const fixtures = [
  {port: 5433, user: 'runner', dbname: 'aip_test_ci', adminUser: 'runner'},
  {port: 55472, user: 'aip_flaskbb', dbname: 'aip_test_flaskbb', adminUser: 'postgres'},
];

export function assertNativeMetadataDsnPair({databaseDsn, flaskbbDsn, adminDsn}) {
  return assertApprovedFixtureDsnPair({
    databaseDsn, aliasDsn: flaskbbDsn, adminDsn, fixtures,
    aliasName: 'AIP_FLASKBB_TEST_DATABASE_URL',
    fixtureLabel: 'native metadata fixture',
  });
}
