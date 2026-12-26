import importlib.util
import os

_here = os.path.dirname(os.path.abspath(__file__))


def _load(name, relative):
    # The worker runs with -P, so a sibling module is loaded from its file, as the FaceReview extensions do.
    spec = importlib.util.spec_from_file_location(name, os.path.join(_here, relative))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


_math = _load("shared_mathx", os.path.join("pylib", "mathx.py"))


async def tally(input, ctx):
    page = await ctx.data.read({"read": "Item", "select": ["id", "qty"]})
    return {"total": _math.sum_qty(page["rows"]), "rows": len(page["rows"])}
