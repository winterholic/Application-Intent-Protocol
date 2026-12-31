// Parse the documented author-loop CLI once before any workspace I/O.
const commands = new Map([
  ["init", {min:2,max:2,values:["agent"],switches:[]}],
  ["evaluate", {min:1,max:1,values:[],switches:[]}],
  ["record-usage", {min:1,max:1,values:["input","output","total","source"],switches:[]}],
  ["report", {min:1,max:Infinity,values:[],switches:["markdown"]}],
]);

export function parseAuthorArgs(argv) {
  const [command,...rest] = argv;
  const spec = commands.get(command);
  const invalid = () => { throw new Error("invalid author-loop arguments; usage: init <task> <workspace> [--agent NAME] | evaluate <workspace> | record-usage <workspace> [--total N] [--input N --output N] --source TEXT | report <workspace>... [--markdown]"); };
  if (!spec) invalid();
  const positionals = [], flags = Object.create(null);
  for (let i=0; i<rest.length; i++) {
    const arg = rest[i];
    if (typeof arg !== "string" || !arg.trim()) invalid();
    if (!arg.startsWith("-")) { positionals.push(arg); continue; }
    if (!arg.startsWith("--")) invalid();
    const name = arg.slice(2);
    if (Object.hasOwn(flags,name)) invalid();
    if (spec.switches.includes(name)) { flags[name] = true; continue; }
    if (!spec.values.includes(name)) invalid();
    const value = rest[++i];
    if (typeof value !== "string" || !value.trim() || value.startsWith("--")) invalid();
    flags[name] = value;
  }
  if (positionals.length < spec.min || positionals.length > spec.max) invalid();
  return {command,positionals,flags};
}

export function validateUsage({ input, output, total, source }) {
  const integer = (value, name) => {
    if (value === undefined) return null;
    if (typeof value !== "string" && typeof value !== "number") throw new Error(`${name} must be a non-negative integer`);
    const text = String(value);
    if (/^\d{1,12}$/u.exec(text)?.[0] !== text) throw new Error(`${name} must be a non-negative integer`);
    return Number(text);
  };
  const usage = { inputTokens: integer(input, "input"), outputTokens: integer(output, "output"), totalTokens: integer(total, "total") };
  if (usage.totalTokens === null && usage.inputTokens !== null && usage.outputTokens !== null) usage.totalTokens = usage.inputTokens + usage.outputTokens;
  if (usage.totalTokens === null) throw new Error("give --total, or both --input and --output");
  if (typeof source !== "string" || source.trim().length < 3 || source.length > 200) throw new Error("--source must name where the number came from");
  return { ...usage, source: source.trim(), measured: true };
}

// All cells are text, including user-provided agent names and usage sources.
export function markdownCell(value) {
  return String(value).replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;")
    .replace(/([\\|`*_\[\]])/gu,"\\$1").replace(/[\r\n]+/gu," ");
}
