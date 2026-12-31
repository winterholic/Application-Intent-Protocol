// Shared by cookbook validation and its executable scenarios. Keep the existing
// subset-of-object matching and literal SQL variable substitution semantics.
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const nonempty = value => typeof value === "string" && value.trim().length > 0;

export function templateVariableQueries(template, body) {
  if (body === undefined) throw new Error("step body is required");
  const tokens = new Set();
  const collectString = value => {
    for (const match of value.match(/\$[A-Za-z]+/g) ?? []) tokens.add(match);
  };
  function collect(value) {
    if (typeof value === "string") collectString(value);
    else if (Array.isArray(value)) value.forEach(collect);
    else if (object(value)) for (const [key, item] of Object.entries(value)) {
      collectString(key);
      collect(item);
    }
  }
  collect(body);
  const queries = new Map();
  for (const token of tokens) {
    const name = token.slice(1);
    const vars = template.meta.vars;
    if (!object(vars) || !Object.hasOwn(vars, name)) throw new Error(`step uses ${token} but template.json has no vars.${name}`);
    const query = vars[name];
    if (!nonempty(query)) throw new Error(`step uses ${token} but template.json vars.${name} must be a non-empty SQL string`);
    queries.set(token, query);
  }
  return queries;
}

export function interpolateTemplateBody(template, body, fixture) {
  const queries = templateVariableQueries(template, body);
  const values = new Map([...queries].map(([token, query]) => [token, String(fixture.sql(query))]));
  const substitute = value => value.replace(/\$[A-Za-z]+/g, token => values.get(token));
  function interpolate(value) {
    if (typeof value === "string") return substitute(value);
    if (Array.isArray(value)) return value.map(interpolate);
    if (object(value)) {
      const entries = new Map();
      for (const [key, item] of Object.entries(value)) {
        const next = substitute(key);
        if (entries.has(next)) throw new Error("step variables produce duplicate object keys");
        entries.set(next, interpolate(item));
      }
      return Object.fromEntries(entries);
    }
    return value;
  }
  return interpolate(body);
}

export function validateTemplateStep(template, step) {
  if (!object(step) || !nonempty(step.name) || !object(template.meta.actors) ||
      !nonempty(step.actor) || !Object.hasOwn(template.meta.actors, step.actor) ||
      !["/read", "/apply"].includes(step.post) || !object(step.expect) || typeof step.expect.ok !== "boolean") {
    throw new Error("step needs name, a declared actor, post /read|/apply and expect.ok");
  }
  const want = step.expect;
  if (Object.keys(want).some(key => !["ok", "code", "replayed", "rows"].includes(key)) ||
      (Object.hasOwn(want, "code") && !nonempty(want.code)) ||
      (Object.hasOwn(want, "replayed") && typeof want.replayed !== "boolean") ||
      (Object.hasOwn(want, "rows") && !Array.isArray(want.rows))) throw new Error("invalid step expectation");
  if (step.sql !== undefined && (!object(step.sql) || !nonempty(step.sql.query) || typeof step.sql.equals !== "string")) {
    throw new Error("step SQL needs a query and string equals");
  }
  templateVariableQueries(template, step.body);
}

function matches(actual, wanted) {
  if (Array.isArray(wanted)) return Array.isArray(actual) && actual.length === wanted.length && wanted.every((w, i) => Object.hasOwn(actual, i) && matches(actual[i], w));
  if (object(wanted)) return object(actual) && Object.entries(wanted).every(([key, value]) => Object.hasOwn(actual, key) && matches(actual[key], value));
  return actual === wanted;
}

export function assertTemplateReply(reply, want) {
  if (!object(reply) || reply.ok !== want.ok) throw new Error(`expected ok=${want.ok}, got ${JSON.stringify(reply)?.slice(0, 300)}`);
  if (Object.hasOwn(want, "code") && reply.code !== want.code) throw new Error(`expected ${want.code}, got ${reply.code}`);
  if (Object.hasOwn(want, "replayed") && reply.replayed !== want.replayed) throw new Error(`expected replayed=${want.replayed}`);
  if (Object.hasOwn(want, "rows") && !matches(reply.rows, want.rows)) throw new Error(`rows ${JSON.stringify(reply.rows)} do not match ${JSON.stringify(want.rows)}`);
}
