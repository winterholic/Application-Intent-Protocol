# The canary strings below must never reach a trace collector: keys, values, filters and effect keys are request data, not span labels.
DATE = {"$date": "2026-10-22T00:00:00Z"}


async def tally(input, ctx):
    tag = input["tag"]
    key = "spans:KEY_CANARY:" + tag
    await ctx.redis.set_ex(key, "VALUE_CANARY", 60, effect_key="EFFECT_KEY_CANARY")
    cached = await ctx.redis.get(key)
    await ctx.mongo.find_one_and_update(
        "youtube_watching_data", {"video_view_log_id": "FILTER_CANARY"},
        {"$set": {"updated_at": DATE}, "$setOnInsert": {"video_id": "v", "created_at": DATE}, "$inc": {"frame_count": 1}},
        upsert=True, key="MONGO_KEY_CANARY")
    found = await ctx.mongo.find_one("video_distribution", {"video_id": "FILTER_CANARY"})
    if input["mode"] == "deny":
        # Not declared: refused by the server before any store is reached.
        await ctx.redis.get("other:UNDECLARED_CANARY")
    return {"cached": cached is not None, "found": found is not None}
