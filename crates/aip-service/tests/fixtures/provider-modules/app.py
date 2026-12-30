import importlib.util
import os

_here = os.path.dirname(os.path.abspath(__file__))


def _load(name, relative):
    # The worker runs with -P, so a sibling module is loaded from its file.
    spec = importlib.util.spec_from_file_location(name, os.path.join(_here, relative))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_notify = _load("aip_notify", os.path.join("lib", "aip_notify.py"))
_payment = _load("aip_payment", os.path.join("lib", "aip_payment.py"))

_notifier = _notify.create_notifier({
    "channels": {
        "mail": {"integration": "mail", "adapter": "mailpit", "from": "noreply@example.test"},
        "sms": {"integration": "sms", "adapter": "generic", "from": "AIP"},
        "push": {"integration": "push", "adapter": "generic"},
    },
    "templates": {
        "welcome": {"channels": ["mail", "sms", "push"], "subject": "Welcome {name}", "text": "Hello {name}, your code is {code}", "vars": {"name": "string", "code": "string"}},
    },
})
_payments = _payment.create_payments({})

notify = _notifier.run
checkout = _payments.checkout()
callback = _payments.callback()
reconcile = _payments.reconcile()
refund = _payments.refund()
