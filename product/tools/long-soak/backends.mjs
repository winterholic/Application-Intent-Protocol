// Database side of the long soak: provisioning of a run-owned deployment for PostgreSQL 17 or MySQL 8.4 through the real `aip service`
// commands, and the administrative queries the harness needs (connection counts, fault injection, queue depth, journal rows). The
// service reaches the database through a toxiproxy listener (`proxyUrl`); the harness itself always talks to the database directly.
import { execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);
const TAB = "\t";
// Sized for the soak's single job principal (see JOB_PRINCIPALS in soak.mjs): 2 jobs/s for at most 270 minutes is 32,400 results held at once.
export const JOBS_RETAINED = 50_000;

export async function cli(bin, args, { env = {}, cwd, allowFail = false } = {}) {
  try {
    const { stdout } = await execFileAsync(bin, args, { env: { ...process.env, ...env }, cwd, maxBuffer: 64 * 1024 * 1024, timeout: 180_000 });
    return stdout.trim();
  } catch (error) {
    if (allowFail) return null;
    throw new Error(`${bin} ${args.join(" ")} failed: ${error.stdout ?? ""}${error.stderr ?? ""}${error.message}`);
  }
}

const loopback = (host) => host === "127.0.0.1" || host === "localhost" || host === "::1";

/** Fields of the `key=value` PostgreSQL connection string used by the test environment. */
function parsePgUrl(raw) {
  const fields = Object.fromEntries(raw.trim().split(/\s+/u).map((part) => part.split("=")));
  if (!loopback(fields.host)) throw new Error("the soak only runs against a loopback database it owns");
  return fields;
}

export class PgBackend {
  name = "postgres-17";
  sharedConnections = true; // one database serves every deployment, so connections are counted once
  constructor({ tag, directUrl, proxyHostPort, bin }) {
    this.fields = parsePgUrl(directUrl);
    this.directUrl = directUrl;
    this.bin = bin;
    const [host, port] = proxyHostPort.split(":");
    this.proxyUrl = directUrl.replace(/host=\S+/u, `host=${host}`).replace(/port=\S+/u, `port=${port}`);
    this.tag = tag;
    this.schema = `aip_soak_${tag}_${randomBytes(5).toString("hex")}`;
    this.runtimeEnv = { AIP_SOAK_DATABASE: this.proxyUrl };
    this.adminEnv = { PGAPPNAME: "soak-admin" };
  }

  async sql(statement) {
    const out = await cli("psql", [this.directUrl, "-X", "-v", "ON_ERROR_STOP=1", "-At", "-F", TAB, "-c", statement], { env: this.adminEnv });
    return out === "" ? [] : out.split("\n").map((line) => line.split(TAB));
  }

  /** Writes the deployment: check, gen, init, bind principals, seed rows. Returns the service.json base. */
  async provision({ dir, appPath, jwksPath, issuer, audience, extensionsDir, poolMax }) {
    await this.sql(`DROP SCHEMA IF EXISTS ${this.schema} CASCADE`);
    const config = {
      schema: this.schema, database_url_env: "AIP_SOAK_DATABASE", listen: "127.0.0.1:0", wire: "safe", rate_limit: null,
      auth: { issuer, audience, jwks: { kind: "file", path: jwksPath } },
      db_pool: { max_size: poolMax, acquire_timeout_ms: 3000, idle_timeout_ms: 60_000 },
      limits: { jobs_retained: JOBS_RETAINED },
    };
    this.configPath = join(dir, `service-provision-${this.tag}.json`);
    writeFileSync(this.configPath, JSON.stringify({ ...config, workers: { directory: extensionsDir, language: "node", enable_writes: true } }));
    const env = { AIP_SOAK_DATABASE: this.directUrl };
    await cli(this.bin, ["service", "init", appPath, "--config", this.configPath], { env });
    await this.sql(`INSERT INTO ${this.schema}.member(id) VALUES (1), (2), (3), (4), (5), (6);
      INSERT INTO ${this.schema}.item(id, owner_id, n) VALUES (1,1,0),(2,1,0),(3,1,0),(4,1,0),(5,1,0),(6,1,0),(7,1,0),(8,1,0),(9,2,0)`);
    return config;
  }

  async bind(subject, actor) {
    await cli(this.bin, ["service", "principal", "--config", this.configPath, "bind", "--subject", subject, "--actor", String(actor)], { env: { AIP_SOAK_DATABASE: this.directUrl } });
  }

  async terminateConnections() {
    const rows = await this.sql(`SELECT count(*) FROM (SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND application_name <> 'soak-admin') t`);
    return Number(rows[0][0]);
  }
  async connectionCount() {
    return Number((await this.sql(`SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND application_name <> 'soak-admin'`))[0][0]);
  }
  async queueCounts() {
    return Object.fromEntries((await this.sql(`SELECT state, count(*) FROM ${this.schema}.aip_jobs GROUP BY state`)).map(([s, n]) => [s, Number(n)]));
  }
  async stampRows() { return Number((await this.sql(`SELECT count(*) FROM ${this.schema}.stamp`))[0][0]); }
  async jobRows() {
    return (await this.sql(`SELECT idempotency_key, state, attempt, coalesce(reject_code, ''), left(regexp_replace(coalesce(error, ''), '[\\t\\r\\n]+', ' ', 'g'), 200) FROM ${this.schema}.aip_jobs WHERE idempotency_key LIKE 'soak-%'`))
      .map(([key, state, attempt, rejectCode, error]) => ({ key, state, attempt: Number(attempt), rejectCode, error }));
  }
  async stampTags() { return new Map((await this.sql(`SELECT tag, count(*) FROM ${this.schema}.stamp GROUP BY tag`)).map(([t, n]) => [t, Number(n)])); }
  async effectStates() { return Object.fromEntries((await this.sql(`SELECT state, count(*) FROM ${this.schema}.aip_effects GROUP BY state`)).map(([s, n]) => [s, Number(n)])); }
  async cleanup() { await this.sql(`DROP SCHEMA IF EXISTS ${this.schema} CASCADE`).catch(() => {}); }
}

export class MysqlBackend {
  name = "mysql-8.4";
  sharedConnections = false;
  constructor({ tag, adminUrl, proxyHostPort, bin, poolMax }) {
    const url = new URL(adminUrl);
    if (!loopback(url.hostname) || !url.port || Number(url.port) <= 1024 || Number(url.port) === 3306) throw new Error("the soak only runs against a run-owned loopback MySQL on a dedicated port");
    this.admin = { host: url.hostname, port: url.port, user: decodeURIComponent(url.username), password: decodeURIComponent(url.password) };
    this.adminUrl = adminUrl;
    this.bin = bin;
    this.proxyHostPort = proxyHostPort;
    const id = randomBytes(5).toString("hex");
    this.tag = tag;
    this.meta = `aip_soakm_${tag}${id}`;
    this.source = `aip_soaks_${tag}${id}`;
    this.user = `aip_soaku_${tag}${id}`;
    this.password = `soak_${randomBytes(8).toString("hex")}`;
    this.poolMax = poolMax;
    this.runtimeEnv = { AIP_SOAK_RUNTIME_URL: `mysql://${this.user}:${this.password}@${proxyHostPort}/${this.source}?pool_max=${poolMax}` };
  }

  async exec(statement) {
    const args = ["--protocol=TCP", `-h${this.admin.host}`, `-P${this.admin.port}`, `-u${this.admin.user}`, "-N", "-B", "-e", statement];
    const out = await cli("mysql", args, { env: { MYSQL_PWD: this.admin.password } });
    return out === "" ? [] : out.split("\n").map((line) => line.split(TAB));
  }
  sql(statement) { return this.exec(statement); }

  async provision({ dir, appPath, jwksPath, issuer, audience, extensionsDir }) {
    const { source, meta, user, password } = this;
    await this.exec(`DROP DATABASE IF EXISTS \`${source}\`; DROP DATABASE IF EXISTS \`${meta}\`; CREATE DATABASE \`${source}\``);
    await this.exec(`USE \`${source}\`;
      CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;
      CREATE TABLE item (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, n BIGINT NOT NULL DEFAULT 0,
        CONSTRAINT fk_item_owner FOREIGN KEY (owner_id) REFERENCES member (id)) ENGINE=InnoDB;
      CREATE TABLE stamp (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, owner_id BIGINT NOT NULL, tag VARCHAR(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL,
        CONSTRAINT fk_stamp_owner FOREIGN KEY (owner_id) REFERENCES member (id)) ENGINE=InnoDB;
      INSERT INTO member (id) VALUES (1), (2), (3), (4), (5), (6);
      INSERT INTO item (id, owner_id, n) VALUES (1,1,0),(2,1,0),(3,1,0),(4,1,0),(5,1,0),(6,1,0),(7,1,0),(8,1,0),(9,2,0)`);
    await this.exec(`DROP USER IF EXISTS '${user}'@'%'; CREATE USER '${user}'@'%' IDENTIFIED BY '${password}';
      GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON \`${source}\`.* TO '${user}'@'%';
      GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON \`${meta}\`.* TO '${user}'@'%'`);
    writeFileSync(join(dir, `mapping-${this.tag}.json`), JSON.stringify({ schema: source, tables: {
      Member: { table: "member", columns: { id: "id" } },
      Item: { table: "item", columns: { id: "id", owner: "owner_id", n: "n" } },
      Stamp: { table: "stamp", columns: { id: "id", owner: "owner_id", tag: "tag" } },
    } }));
    const config = {
      schema: meta, external_mapping: join(dir, `mapping-${this.tag}.json`), database_adapter: "mysql", database_url_env: "AIP_SOAK_RUNTIME_URL",
      migrate_database_url_env: "AIP_SOAK_ADOPT_URL", listen: "127.0.0.1:0", wire: "safe", rate_limit: null,
      auth: { issuer, audience, jwks: { kind: "file", path: jwksPath } },
      limits: { jobs_retained: JOBS_RETAINED },
    };
    this.configPath = join(dir, `service-provision-${this.tag}.json`);
    writeFileSync(this.configPath, JSON.stringify({ ...config, workers: { directory: extensionsDir, language: "node", enable_writes: true } }));
    this.adoptEnv = { AIP_SOAK_ADOPT_URL: this.adminUrl, AIP_SOAK_RUNTIME_URL: `mysql://${user}:${password}@${this.admin.host}:${this.admin.port}/${source}` };
    const plan = JSON.parse(await cli(this.bin, ["service", "adopt-external", appPath, "--config", this.configPath], { env: this.adoptEnv }));
    await cli(this.bin, ["service", "adopt-external", appPath, "--apply", plan.digest, "--config", this.configPath], { env: this.adoptEnv });
    return config;
  }

  async bind(subject, actor) {
    await cli(this.bin, ["service", "principal", "--config", this.configPath, "bind", "--subject", subject, "--actor", String(actor)], { env: this.adoptEnv });
  }

  async terminateConnections() {
    const ids = (await this.exec(`SELECT id FROM information_schema.PROCESSLIST WHERE USER = '${this.user}'`)).map((r) => r[0]);
    // One statement per connection: the service closes idle connections on its own, so a thread can be gone by the time it is killed.
    const killed = await Promise.all(ids.map((id) => this.exec(`KILL CONNECTION ${id}`).then(() => 1, () => 0)));
    return killed.reduce((a, n) => a + n, 0);
  }
  async connectionCount() { return Number((await this.exec(`SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE USER = '${this.user}'`))[0][0]); }
  async queueCounts() {
    return Object.fromEntries((await this.exec(`SELECT state, COUNT(*) FROM \`${this.meta}\`.aip_jobs GROUP BY state`)).map(([s, n]) => [s, Number(n)]));
  }
  async stampRows() { return Number((await this.exec(`SELECT COUNT(*) FROM \`${this.source}\`.stamp`))[0][0]); }
  async jobRows() {
    return (await this.exec(`SELECT idempotency_key, state, attempt, COALESCE(reject_code, ''), LEFT(COALESCE(error, ''), 200) FROM \`${this.meta}\`.aip_jobs WHERE idempotency_key LIKE 'soak-%'`))
      .map(([key, state, attempt, rejectCode, error]) => ({ key, state, attempt: Number(attempt), rejectCode, error }));
  }
  async stampTags() { return new Map((await this.exec(`SELECT tag, COUNT(*) FROM \`${this.source}\`.stamp GROUP BY tag`)).map(([t, n]) => [t, Number(n)])); }
  async effectStates() { return Object.fromEntries((await this.exec(`SELECT state, COUNT(*) FROM \`${this.meta}\`.aip_effects GROUP BY state`)).map(([s, n]) => [s, Number(n)])); }
  async cleanup() {
    await this.exec(`DROP DATABASE IF EXISTS \`${this.meta}\`; DROP DATABASE IF EXISTS \`${this.source}\`; DROP USER IF EXISTS '${this.user}'@'%'`).catch(() => {});
  }
}
