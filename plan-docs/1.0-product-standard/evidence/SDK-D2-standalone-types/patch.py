from typing import Optional, TypedDict, Union
class OptionalHeading(TypedDict, total=False):
    heading: str
class OptionalNote(TypedDict, total=False):
    note: Optional[str]
class HeadingPatch(OptionalNote):
    heading: str
class NotePatch(OptionalHeading):
    note: Optional[str]
Patch = Union[HeadingPatch, NotePatch]
def update(values: Patch) -> None:
    pass
update({"heading": "new"})
update({"note": None})
update({"heading": "new", "note": "n"})
update({"heading": "new", "note": None})
single: HeadingPatch = {"heading": "new"}
update(single)
nullable: NotePatch = {"note": None}
update(nullable)
update()  # type: ignore[call-arg]
update({})  # type: ignore[arg-type]
update({"heading": None})  # type: ignore[typeddict-item]
update({"heading": "new", "extra": 1})  # type: ignore[arg-type]
opt: OptionalHeading = {}
update(opt)  # type: ignore[arg-type]
plain = {"heading": "new"}
update(plain)  # type: ignore[arg-type]
class Extended(HeadingPatch):
    extra: int
mixed: Extended = {"heading": "new", "extra": 1}
update(mixed)
