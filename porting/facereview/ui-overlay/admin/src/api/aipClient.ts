// The one SDK client of the admin console. Like the member player's `aipClient.ts` it is NOT executed by the unit tests: it needs the admin UI
// tree (`store/authStore`), the generated binding of `facereview.aip` and the `@aip/sdk` tarball. The pure adapters (`adminReadAdapter.ts`,
// `adminAdapter.ts`) are what the tests cover; the admin build and the browser journey cover this file.
//
// The generated binding is produced from the definition, never written by hand:
//   aip service gen --lang ts --out src/aip/facereview.ts --sdk-import @aip/sdk <the exact definition used by the AIP service>
import { connect } from '@aip/sdk';
import { contract } from '../aip/facereview';
import { useAuthStore } from 'store/authStore';
import { createAuthTransport } from './authAdapter';
import { createAdminApprovalApi, createAdminWriteApi, type AdminApplyClient, type AdminJobClient } from './adminAdapter';
import { createAdminReadApi, type AdminReadClient } from './adminReadAdapter';
import { createSessionClientProvider } from './sessionClient';

// The AIP service's address. It is the AIP server, not a path of the original REST API.
const BASE_URL: string = import.meta.env.VITE_AIP_URL ?? '/aip';

type SdkClient = AdminReadClient & AdminApplyClient & { jobs: AdminJobClient; replaceSession(token: string): Promise<unknown>; pending(): readonly string[] };

export const authTransport = createAuthTransport({
  baseUrl: BASE_URL,
  state: {
    getAccessToken: () => useAuthStore.getState().access_token,
    setAccessToken: (token) => useAuthStore.getState().setToken(token),
  },
  onUnauthorized: () => window.dispatchEvent(new Event('auth:unauthorized')),
});

/** One SDK client per signed-in administrator: a refreshed token keeps it, another administrator signing in gets a new one. */
const sessions = createSessionClientProvider<SdkClient>({
  getToken: () => useAuthStore.getState().access_token,
  getScope: authTransport.sessionScope,
  connectWith: (token) => connect(BASE_URL, token, contract, authTransport.fetch) as unknown as SdkClient,
});
const client = sessions.client;

const aipClient: AdminReadClient & AdminApplyClient = {
  read: async (query) => (await client()).read(query),
  aggregate: async (request) => (await client()).aggregate(request),
  extension: async (name, input) => (await client()).extension(name, input),
  apply: async (request, options) => (await client()).apply(request, options),
};

const aipJobs: AdminJobClient = {
  enqueue: async (operation, input, options) => (await client()).jobs.enqueue(operation, input, options),
  status: async (id) => (await client()).jobs.status(id),
  result: async (id, operation) => (await client()).jobs.result(id, operation),
};

export const adminReads = createAdminReadApi(aipClient);
export const adminWrites = createAdminWriteApi(aipClient);
export const adminApproval = createAdminApprovalApi(aipJobs);
