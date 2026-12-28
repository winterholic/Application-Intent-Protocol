import { connect } from "@aip/sdk";
import { contract } from "./binding.js";

const field = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const input = (id: string) => field<HTMLInputElement>(id);
const status = field("status");
const sessionClient = (token: string) => connect(location.origin, token, contract);
let client: ReturnType<typeof sessionClient> | undefined;
let actorId = "";
let selected = "";
let offset = 0;

function active() {
  if (!client) throw new Error("Signed out");
  return client;
}

async function render() {
  const sdk = active();
  const category = input("filter").value;
  const list = await sdk.read({
    read: "Equipment", select: ["id", "label", "category", "quantity"],
    sort: [{ field: "quantity", dir: "desc" }, { field: "id", dir: "asc" }],
    ...(category ? { filter: [{ field: "category", op: "eq", value: category }] } : {}),
    limit: 2, offset,
  });
  field("rows").replaceChildren();
  for (const row of list.rows) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    const select = document.createElement("button");
    select.textContent = row.label;
    select.addEventListener("click", () => {
      selected = row.id;
      input("label").value = row.label;
      input("quantity").value = String(row.quantity);
      field("selected").textContent = row.label;
    });
    td.append(select);
    tr.append(td);
    for (const value of [row.category, row.quantity]) {
      const cell = document.createElement("td");
      cell.textContent = String(value);
      tr.append(cell);
    }
    field("rows").append(tr);
  }
  const report = await sdk.report("Equipment", { order: "sumDesc" });
  field("summary").replaceChildren();
  for (const group of report.rows) {
    const li = document.createElement("li");
    li.textContent = [group.group0, group.count, group.sum].join("|");
    field("summary").append(li);
  }
}

async function refresh() {
  const sdk = active();
  const session = await sdk.session();
  if (session.actorId !== actorId) throw new Error("Unexpected session");
  const profile = await sdk.read({ read: "Steward", select: ["id", "name"] });
  if (profile.rows.length !== 1) throw new Error("Unexpected profile");
  input("profile").value = profile.rows[0].name;
  await render();
}

function command(id: string, action: () => Promise<void>) {
  field(id).addEventListener("click", async () => {
    status.textContent = "Working";
    try {
      await action();
      status.textContent = "Ready";
    } catch (error) {
      status.textContent = String(error);
    }
  });
}
function receipt(result: { ok: boolean }) {
  if (!result.ok) throw new Error("Write rejected");
}
command("login", async () => {
  // The fixture supplies a valid local test credential; this is not a password provider.
  const token = input("credential").value;
  input("credential").value = "";
  client = sessionClient(token);
  const session = await client.session();
  if (!session.actorId) throw new Error("No actor");
  actorId = session.actorId;
  offset = 0;
  await refresh();
  field("session").textContent = "Steward " + actorId;
  field("workspace").hidden = false;
});
command("refresh", refresh);
command("logout", async () => {
  client = undefined;
  actorId = selected = "";
  field("rows").replaceChildren();
  field("summary").replaceChildren();
  field("workspace").hidden = true;
  field("session").textContent = "Signed out";
});
input("filter").addEventListener("change", () => { field("first").click(); });
command("first", async () => { offset = 0; await render(); });
command("next", async () => { offset += 2; await render(); });
command("save-profile", async () => {
  receipt(await active().apply({ apply: "Steward.editProfile", target: { ids: [actorId] }, values: { name: input("profile").value } }, { key: crypto.randomUUID() }));
  await refresh();
});
command("create", async () => {
  receipt(await active().bundle({ atomic: [{ create: "Equipment", values: {
    steward: actorId, label: input("label").value, category: input("category").value,
    quantity: Number(input("quantity").value), archived: false,
  }}] }, { key: crypto.randomUUID() }));
  offset = 0;
  await render();
});
command("update", async () => {
  if (!selected) throw new Error("Select equipment");
  receipt(await active().apply({ apply: "Equipment.revise", target: { ids: [selected] },
    values: { label: input("label").value, quantity: Number(input("quantity").value) } }, { key: crypto.randomUUID() }));
  await render();
});
command("retire", async () => {
  if (!selected) throw new Error("Select equipment");
  receipt(await active().apply({ apply: "Equipment.retire", target: { ids: [selected] } }, { key: crypto.randomUUID() }));
  selected = "";
  field("selected").textContent = "No selection";
  await render();
});
