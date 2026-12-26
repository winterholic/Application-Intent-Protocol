// Row creation is audited as `$create` since 8135c9e1. Tests about a transition's
// audit trail look at transition entries only; creation auditing has its own test.
export const transitionAudit = listed => ({...listed, audit: listed.audit.filter(entry => entry.transition !== '$create')});
