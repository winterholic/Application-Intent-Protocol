// A job that stores a file in a quarantined bucket and one that reads it back. A refusal is reported as data.
export async function ingest(input, ctx) {
  const file = await ctx.files.put("uploads", { name: "upload.txt", mediaType: "text/plain", base64: btoa(input.text) }, "upload-" + input.text.length + "-" + ctx.job.id);
  return { file: file.id, scan: file.scan ?? "" };
}
export async function fetch(input, ctx) {
  try {
    const result = await ctx.files.get("uploads", input.file);
    return { text: atob(result.base64), code: "" };
  } catch (error) {
    return { text: "", code: error.code };
  }
}
