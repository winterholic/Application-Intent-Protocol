// AIP notify module (HTTP-10): mail, SMS and push over named HTTP integrations. Provider neutral.
//
// Authorization model. The caller never supplies an address or a device token. The job input names a contact row
// (`contact`) of an app resource (default ContactPoint). The module reads that row with `ctx.data.read` under the job
// principal, so the app's own row policy (`rows read when owner = actor`, or a staff rule) decides whose contact points
// this principal may target. A row that is missing or hidden gives the same refusal. The row must also be verified and
// opted in for the template's channel at the moment the job runs (so a retry after an opt-out sends nothing).
//
// Delivery model. One named integration call per job, keyed by (channel, template, contact row, caller key). A repeat of
// the same job replays the journaled outcome, and the broker sends the provider an Idempotency-Key derived from the run.
// A lost reply is WIRE.EFFECT_UNKNOWN and is never resent: settle it with `aip service jobs effects settle`.
// A 2xx answer means the provider accepted the message, not that it was delivered.
import { createHash } from "node:crypto";

export const MODULE_ABI = "aip-notify/1";
const CHANNELS = ["mail", "sms", "push"];
const MAX_VAR_CHARS = 2000;
const MAX_TEXT_CHARS = 10000;

export class Refusal extends Error {
  constructor(code, message) {
    super(message);
    this.refusalCode = code;
  }
}

const sha = (...parts) => createHash("sha256").update(parts.join("\u0000")).digest("hex");
const hasControl = (text) => /[\u0000-\u001f\u007f\u2028\u2029]/.test(text);

/** Substitutes `{name}` placeholders. Every placeholder needs a declared variable and every variable a value. */
export function render(template, vars) {
  const declared = new Set(Object.keys(template.vars ?? {}));
  const given = vars && typeof vars === "object" && !Array.isArray(vars) ? vars : null;
  if (!given) throw new Refusal("NOTIFY_BAD_INPUT", "vars must be an object");
  for (const name of Object.keys(given)) if (!declared.has(name)) throw new Refusal("NOTIFY_BAD_INPUT", "undeclared template variable");
  const fill = (source, header) =>
    source.replace(/\{([A-Za-z][A-Za-z0-9_]*)\}/g, (_, name) => {
      if (!declared.has(name)) throw new Refusal("NOTIFY_BAD_TEMPLATE", "template names an undeclared variable");
      const value = given[name];
      if (typeof value !== "string" && !Number.isFinite(value)) throw new Refusal("NOTIFY_BAD_INPUT", "template variable has no value");
      const text = String(value);
      if (text.length > MAX_VAR_CHARS || (header && hasControl(text))) throw new Refusal("NOTIFY_BAD_INPUT", "template variable is not acceptable here");
      return text;
    });
  const out = { text: fill(template.text, false) };
  if (template.subject !== undefined) out.subject = fill(template.subject, true);
  if (out.text.length > MAX_TEXT_CHARS || out.text.length === 0) throw new Refusal("NOTIFY_BAD_INPUT", "message text length");
  return out;
}

/** The provider-neutral message handed to an adapter. */
const neutral = (m) => ({ channel: m.channel, to: m.to, from: m.from, subject: m.subject, text: m.text });

/** Request shapes. `mailpit` is the Mailpit/`POST /api/v1/send` shape used for local proof; `generic` is the neutral JSON. */
export const adapters = {
  generic: neutral,
  mailpit: (m) => ({ From: { Email: m.from }, To: [{ Email: m.to }], Subject: m.subject ?? "", Text: m.text }),
};

export function eligibleRecipient(row, fields, template, channel) {
  if (!row || row[fields.channel] !== channel || !template.channels.includes(channel)) throw new Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact is not for this channel");
  if (row[fields.verified] !== true) throw new Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact is not verified");
  if (row[fields.optIn] !== true) throw new Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact has not opted in");
  const to = row[fields.address];
  if (typeof to !== "string" || to.length === 0 || to.length > 512 || hasControl(to)) throw new Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact address");
  return to;
}

export function createNotifier(config) {
  const contact = { resource: "ContactPoint", ...config.contact };
  const fields = { id: "id", channel: "channel", address: "address", verified: "verified", optIn: "optIn", ...contact.fields };
  const templates = config.templates ?? {};
  const channels = config.channels ?? {};
  for (const [name, channel] of Object.entries(channels)) {
    if (!CHANNELS.includes(name) || typeof channel.integration !== "string") throw new Error(`channel ${name} is not configured`);
  }
  for (const [name, template] of Object.entries(templates)) {
    if (!Array.isArray(template.channels) || !template.channels.every((c) => channels[c]) || typeof template.text !== "string") {
      throw new Error(`template ${name} is not valid`);
    }
  }

  async function run(input, ctx) {
    try {
      if (!input || typeof input.key !== "string" || input.key.length === 0 || input.key.length > 120) throw new Refusal("NOTIFY_BAD_INPUT", "key");
      const template = Object.hasOwn(templates, input.template) ? templates[input.template] : null;
      if (!template) throw new Refusal("NOTIFY_UNKNOWN_TEMPLATE", "unknown template");
      const page = await ctx.data.read({
        read: contact.resource,
        select: [fields.id, fields.channel, fields.address, fields.verified, fields.optIn],
        filter: [{ field: fields.id, op: "eq", value: input.contact }],
      });
      // Missing and not-visible are the same answer; the row policy is the ownership check.
      if (page.rows.length !== 1) throw new Refusal("NOTIFY_RECIPIENT_NOT_AUTHORIZED", "recipient is not available to this principal");
      const row = page.rows[0];
      const channel = row[fields.channel];
      const target = channels[channel];
      if (!target) throw new Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "channel is not configured");
      const to = eligibleRecipient(row, fields, template, channel);
      const message = { channel, to, from: target.from, ...render(template, input.vars ?? {}) };
      const adapter = typeof target.adapter === "function" ? target.adapter : adapters[target.adapter ?? "generic"];
      if (!adapter) throw new Error("unknown adapter");
      const key = `notify-${channel}-${sha(input.template, String(row[fields.id]), input.key).slice(0, 40)}`;
      // WIRE.EFFECT_UNKNOWN (lost reply) propagates: the job fails and the operator settles it. It is never resent here.
      const reply = await ctx.http.call(target.integration, adapter(message), key);
      if (!Number.isInteger(reply.status) || reply.status < 200 || reply.status > 299) {
        throw new Refusal("NOTIFY_PROVIDER_REJECTED", `provider answered status ${Number.isInteger(reply.status) ? reply.status : "invalid"}`);
      }
      return { accepted: true, channel, status: reply.status };
    } catch (error) {
      if (error instanceof Refusal) throw ctx.reject(error.refusalCode, error.message);
      throw error;
    }
  }
  return { run, templates, fields };
}
