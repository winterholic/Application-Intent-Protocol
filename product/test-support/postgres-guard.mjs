import {isIP} from "node:net";

function parseKeywords(raw) {
  // JavaScript recognizes Unicode whitespace that libpq's keyword parser may
  // treat as part of a value. Refuse ambiguous separators before interpreting identity.
  if (/[^\S \t\r\n\f\v]/u.test(raw)) throw new Error("keyword DSN contains ambiguous whitespace");
  const fields = new Map();
  let i = 0;
  while (i < raw.length) {
    while (/\s/.test(raw[i] ?? "")) i++;
    if (i >= raw.length) break;
    const start = i;
    while (i < raw.length && raw[i] !== "=" && !/\s/.test(raw[i])) i++;
    if (i === start || raw[i] !== "=") throw new Error("keyword DSN is malformed");
    const key = raw.slice(start, i).toLowerCase();
    if (!/^[a-z_][a-z0-9_]*$/u.test(key)) throw new Error("keyword DSN is malformed");
    i++;
    let value = "";
    if (raw[i] === "'") {
      i++;
      let closed = false;
      while (i < raw.length) {
        if (raw[i] === "\\" && i + 1 < raw.length) { i++; value += raw[i++]; }
        else if (raw[i] === "'") { i++; closed = true; break; }
        else value += raw[i++];
      }
      if (!closed || (i < raw.length && !/\s/.test(raw[i]))) throw new Error("keyword DSN quoting is malformed");
    } else {
      while (i < raw.length && !/\s/.test(raw[i])) {
        if (raw[i] === "\\") {
          if (i + 1 >= raw.length) throw new Error("keyword DSN escaping is malformed");
          i++;
        }
        value += raw[i++];
      }
    }
    if (fields.has(key)) throw new Error("duplicate DSN keys are not allowed");
    fields.set(key, value);
  }
  if (fields.has("service") || fields.has("servicefile")) throw new Error("libpq service-file fallback is not allowed");
  return fields;
}

function decodeUriPart(value) {
  try {
    const decoded = decodeURIComponent(value);
    if (decoded.includes("\0")) throw new Error();
    return decoded;
  } catch { throw new Error("URI DSN encoding is malformed"); }
}

function parseDsn(raw) {
  if (typeof raw !== "string" || !raw.trim() || raw.includes("\0")) throw new Error("DSN is required and must not contain NUL");
  if (/^postgres(?:ql)?:\/\//i.test(raw)) {
    // libpq parses its own URI grammar. Avoid WHATWG path normalization and
    // opaque-host percent encoding when deciding the real connection identity.
    if (/[\s\\#]/u.test(raw)) throw new Error("URI DSN is malformed");
    const uri = /^postgres(?:ql)?:\/\/([^/?#]+)\/([^/?#]+)(?:\?([^#]*))?$/iu.exec(raw);
    const authority = uri && /^([^@]+)@(\[[^\]]+\]|[^:@]+):([0-9]+)$/u.exec(uri[1]);
    if (!uri || !authority) throw new Error("URI DSN must have explicit user, host, port and database");
    const identity = new Set(["host", "hostaddr", "port", "user", "dbname", "service", "servicefile"]);
    const seen = new Set();
    if (uri[3]) for (const pair of uri[3].split("&")) {
      const eq = pair.indexOf("=");
      if (eq <= 0) throw new Error("URI DSN query is malformed");
      const key = decodeUriPart(pair.slice(0, eq)).toLowerCase();
      decodeUriPart(pair.slice(eq + 1));
      if (identity.has(key)) throw new Error("connection identity parameters must appear only once in the URI authority/path");
      if (!/^[a-z_][a-z0-9_]*$/u.test(key) || seen.has(key)) throw new Error("URI DSN query is malformed or duplicated");
      seen.add(key);
    }
    const userInfo = authority[1].split(":");
    const user = decodeUriPart(userInfo.shift());
    decodeUriPart(userInfo.join(":"));
    return new Map([
      ["host", decodeUriPart(authority[2])],
      ["port", authority[3]],
      ["user", user],
      ["dbname", decodeUriPart(uri[2])],
    ]);
  }
  return parseKeywords(raw);
}

function isLoopback(host) {
  return ["localhost", "127.0.0.1", "::1", "[::1]"].includes(host.toLowerCase());
}

export function validateTestDsn(raw, {admin = false} = {}) {
  const fields = parseDsn(raw);
  const host = fields.get("host");
  if (!host) throw new Error("host must be explicit");
  if (host.includes(",") || fields.has("hostaddr")) throw new Error("multiple or indirect hosts are not allowed");
  const ipHost = host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : host;
  if (!isIP(ipHost) && !/^[A-Za-z0-9_][A-Za-z0-9_.-]*$/u.test(host)) throw new Error("host must be a single TCP hostname or IP address");
  if (/[\x00-\x20\x7f]/u.test(host)) throw new Error("host must be a single TCP hostname or IP address");
  const portStr = fields.get("port");
  if (!portStr) throw new Error("port must be explicit");
  const port = Number(portStr);
  if (!/^[0-9]+$/u.test(portStr) || /[^0-9]/u.test(portStr) || !Number.isInteger(port) || port <= 1024 || port > 65535 || port === 5432) {
    throw new Error("port must be a dedicated non-default high port");
  }
  const user = fields.get("user");
  if (!user || !user.trim() || /[\x00-\x1f\x7f]/u.test(user)) throw new Error("user must be explicit");
  const dbname = fields.get("dbname");
  if (!dbname || !dbname.trim() || /[\x00-\x1f\x7f/\\]/u.test(dbname)) throw new Error("database name must be explicit and unambiguous");
  if (admin) {
    if (!isLoopback(host)) throw new Error("admin host must be loopback for an isolated worker database");
  } else {
    if (!dbname.startsWith("aip_test_")) throw new Error("database name must start with aip_test_");
    if (isLoopback(host) && port === 5432) throw new Error("shared PostgreSQL default endpoint is forbidden");
  }
  return {
    host,
    port,
    user,
    dbname,
    raw,
  };
}

export function requireTestDatabase({admin = false} = {}) {
  for (const key of Object.keys(process.env).filter((name) => name.startsWith("PG"))) {
    throw new Error(`${key} must be unset for isolated DB tests`);
  }
  const key = admin ? "AIP_TEST_ADMIN_URL" : "AIP_TEST_DATABASE_URL";
  const value = process.env[key];
  if (!value) throw new Error(`${key} is required; refusing PostgreSQL defaults`);
  const target = validateTestDsn(value, {admin});
  return target;
}

export function withDatabase(raw, dbname) {
  if (/^postgres(?:ql)?:\/\//i.test(raw)) {
    const url = new URL(raw);
    url.pathname = `/${encodeURIComponent(dbname)}`;
    return url.toString();
  }
  const fields = parseKeywords(raw);
  fields.set("dbname", dbname);
  return [...fields].map(([key, value]) => `${key}='${value.replaceAll("\\", "\\\\").replaceAll("'", "\\'")}'`).join(" ");
}

export function withUser(raw, user) {
  if (/^postgres(?:ql)?:\/\//i.test(raw)) {
    const url = new URL(raw);
    url.username = user;
    return url.toString();
  }
  const fields = parseKeywords(raw);
  fields.set("user", user);
  return [...fields].map(([key, value]) => `${key}='${value.replaceAll("\\", "\\\\").replaceAll("'", "\\'")}'`).join(" ");
}
