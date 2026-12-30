"""AIP notify module (HTTP-10): mail, SMS and push over named HTTP integrations. Provider neutral.

Same contract as aip-notify.mjs: the job names a contact row, never an address; the row is read under the job principal
so the app's row policy is the ownership check; the row must be verified and opted in when the job runs; one keyed
integration call per job; a lost reply is WIRE.EFFECT_UNKNOWN and is settled by an operator, never resent.

Load it from a sibling file with importlib (the worker runs with -P, so `import aip_notify` does not resolve):

    spec = importlib.util.spec_from_file_location("aip_notify", os.path.join(_here, "lib", "aip_notify.py"))
"""

import hashlib
import re

MODULE_ABI = "aip-notify/1"
_CHANNELS = ("mail", "sms", "push")
_MAX_VAR_CHARS = 2000
_MAX_TEXT_CHARS = 10000
_CONTROL = re.compile("[\u0000-\u001f\u007f\u2028\u2029]")
_PLACEHOLDER = re.compile(r"\{([A-Za-z][A-Za-z0-9_]*)\}")


class Refusal(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.refusal_code = code


def _sha(*parts):
    return hashlib.sha256("\u0000".join(parts).encode()).hexdigest()


def render(template, variables):
    declared = set((template.get("vars") or {}).keys())
    if not isinstance(variables, dict):
        raise Refusal("NOTIFY_BAD_INPUT", "vars must be an object")
    for name in variables:
        if name not in declared:
            raise Refusal("NOTIFY_BAD_INPUT", "undeclared template variable")

    def fill(source, header):
        def one(match):
            name = match.group(1)
            if name not in declared:
                raise Refusal("NOTIFY_BAD_TEMPLATE", "template names an undeclared variable")
            value = variables.get(name)
            if isinstance(value, bool) or not isinstance(value, (str, int, float)):
                raise Refusal("NOTIFY_BAD_INPUT", "template variable has no value")
            text = str(value)
            if len(text) > _MAX_VAR_CHARS or (header and _CONTROL.search(text)):
                raise Refusal("NOTIFY_BAD_INPUT", "template variable is not acceptable here")
            return text

        return _PLACEHOLDER.sub(one, source)

    out = {"text": fill(template["text"], False)}
    if template.get("subject") is not None:
        out["subject"] = fill(template["subject"], True)
    if not out["text"] or len(out["text"]) > _MAX_TEXT_CHARS:
        raise Refusal("NOTIFY_BAD_INPUT", "message text length")
    return out


def _generic(m):
    return {"channel": m["channel"], "to": m["to"], "from": m.get("from"), "subject": m.get("subject"), "text": m["text"]}


def _mailpit(m):
    return {"From": {"Email": m.get("from")}, "To": [{"Email": m["to"]}], "Subject": m.get("subject") or "", "Text": m["text"]}


ADAPTERS = {"generic": _generic, "mailpit": _mailpit}


def eligible_recipient(row, fields, template, channel):
    if not row or row.get(fields["channel"]) != channel or channel not in template["channels"]:
        raise Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact is not for this channel")
    if row.get(fields["verified"]) is not True:
        raise Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact is not verified")
    if row.get(fields["optIn"]) is not True:
        raise Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact has not opted in")
    to = row.get(fields["address"])
    if not isinstance(to, str) or not to or len(to) > 512 or _CONTROL.search(to):
        raise Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "contact address")
    return to


class Notifier:
    def __init__(self, config):
        contact = {"resource": "ContactPoint", **config.get("contact", {})}
        self.resource = contact["resource"]
        self.fields = {"id": "id", "channel": "channel", "address": "address", "verified": "verified", "optIn": "optIn", **contact.get("fields", {})}
        self.templates = config.get("templates", {})
        self.channels = config.get("channels", {})
        for name, channel in self.channels.items():
            if name not in _CHANNELS or not isinstance(channel.get("integration"), str):
                raise ValueError(f"channel {name} is not configured")
        for name, template in self.templates.items():
            if not isinstance(template.get("channels"), list) or not all(c in self.channels for c in template["channels"]) or not isinstance(template.get("text"), str):
                raise ValueError(f"template {name} is not valid")

    async def run(self, input, ctx):
        try:
            return await self._run(input, ctx)
        except Refusal as refusal:
            raise ctx.reject(refusal.refusal_code, str(refusal))

    async def _run(self, input, ctx):
        key_input = input.get("key") if isinstance(input, dict) else None
        if not isinstance(key_input, str) or not key_input or len(key_input) > 120:
            raise Refusal("NOTIFY_BAD_INPUT", "key")
        template = self.templates.get(input.get("template")) if isinstance(input.get("template"), str) else None
        if template is None:
            raise Refusal("NOTIFY_UNKNOWN_TEMPLATE", "unknown template")
        f = self.fields
        page = await ctx.data.read({
            "read": self.resource,
            "select": [f["id"], f["channel"], f["address"], f["verified"], f["optIn"]],
            "filter": [{"field": f["id"], "op": "eq", "value": input.get("contact")}],
        })
        # Missing and not-visible are the same answer; the row policy is the ownership check.
        if len(page["rows"]) != 1:
            raise Refusal("NOTIFY_RECIPIENT_NOT_AUTHORIZED", "recipient is not available to this principal")
        row = page["rows"][0]
        channel = row.get(f["channel"])
        target = self.channels.get(channel)
        if target is None:
            raise Refusal("NOTIFY_RECIPIENT_NOT_ELIGIBLE", "channel is not configured")
        to = eligible_recipient(row, f, template, channel)
        message = {"channel": channel, "to": to, "from": target.get("from"), **render(template, input.get("vars") or {})}
        adapter = target.get("adapter", "generic")
        adapter = adapter if callable(adapter) else ADAPTERS[adapter]
        key = "notify-%s-%s" % (channel, _sha(input["template"], str(row[f["id"]]), key_input)[:40])
        # WIRE.EFFECT_UNKNOWN (lost reply) propagates: the job fails and the operator settles it. It is never resent here.
        reply = await ctx.http.call(target["integration"], adapter(message), key)
        status = reply["status"]
        if not isinstance(status, int) or isinstance(status, bool) or not 200 <= status <= 299:
            raise Refusal("NOTIFY_PROVIDER_REJECTED", "provider answered status %s" % (status if isinstance(status, int) else "invalid"))
        return {"accepted": True, "channel": channel, "status": status}


def create_notifier(config):
    return Notifier(config)
