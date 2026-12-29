// The server requires an existing worker implementation for the declared stream.
// The restart test publishes through the actual PostgreSQL event store and does
// not invoke this job; real managed worker execution is a separate gate.
export async function record(input, ctx) {
  const event = await ctx.events.publish("calibration_updates", "calibration-" + input.revision,
    {instrument: "spectrometer", revision: input.revision, marker: input.marker});
  return {cursor: event.cursor};
}
