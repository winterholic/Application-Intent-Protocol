import { createNotifier } from "./lib/aip-notify.mjs";
import { createPayments } from "./lib/aip-payment.mjs";

const notifier = createNotifier({
  channels: {
    mail: { integration: "mail", adapter: "mailpit", from: "noreply@example.test" },
    sms: { integration: "sms", adapter: "generic", from: "AIP" },
    push: { integration: "push", adapter: "generic" },
  },
  templates: {
    welcome: { channels: ["mail", "sms", "push"], subject: "Welcome {name}", text: "Hello {name}, your code is {code}", vars: { name: "string", code: "string" } },
  },
});
const payments = createPayments({});

export const notify = notifier.run;
export const checkout = payments.checkout;
export const callback = payments.callback;
export const reconcile = payments.reconcile;
export const refund = payments.refund;
