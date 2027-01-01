// Shared admission for local smoke and upgrade verification; no DB or filesystem I/O.
export function verificationArgs(argv, fields) {
  const help = argv.length === 1 && ["--help", "-h"].includes(argv[0]);
  if (help) return {help:true, values:Object.create(null)};
  const values = Object.create(null);
  for (let i=0; i<argv.length; i+=2) {
    const name=argv[i], value=argv[i+1];
    if (!Object.hasOwn(fields,name) || Object.hasOwn(values,name) ||
        typeof value!=="string" || !value.trim() || value.startsWith("-") ||
        (Array.isArray(fields[name]) && !fields[name].includes(value))) {
      throw new Error("invalid verification arguments");
    }
    values[name]=value;
  }
  return {help:false,values};
}
