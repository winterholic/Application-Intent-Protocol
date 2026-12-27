"""A consumer of the generated binding. It must pass `mypy --strict` and pyright strict against the installed `aip_sdk` package."""
from typing import Optional

from aip_sdk import Client, JobRun, WriteFailure, extension_rejection
from binding import (
    AccountId, AccountQuery, AccountRow, MemberId, NoteRow, OrderId,
    apply_account_deposit, apply_account_rename, apply_order_confirm, create_account, create_order, read_account, read_note,
    write_account_adjust,
)

MEMBER = MemberId(__MEMBER__)


def reads(client: Client) -> None:
    query: AccountQuery = {
        "read": "Account",
        "select": ["id", "label", "balance"],
        "filter": [{"field": "label", "op": "eq", "value": "mine"}, {"field": "id", "op": "eq", "value": AccountId("a")}],
        "sort": [{"field": "id", "dir": "desc"}],
        "limit": 5,
    }
    rows: list[AccountRow] = read_account(client, query)
    for row in rows:
        label: str = row.get("label", "")
        memo: Optional[str] = row.get("memo")
        balance = row.get("balance")  # a Decimal is its exact string
        print(label, memo, balance)
    notes: list[NoteRow] = read_note(client, {"read": "Note", "select": ["id", {"account": {"select": ["id", "label"]}}]})
    related = notes[0].get("account")
    if isinstance(related, dict):
        print(related.get("label"))


def writes(client: Client) -> None:
    deposited = apply_account_deposit(client, {"ids": [AccountId("a")]}, input={"amount": "10.50"}, key="k")
    if deposited["ok"] is True:
        changed: list[AccountId] = deposited["changed"]
        print(changed, deposited["tags"], deposited.get("replayed"))
    else:
        code: str = deposited["code"]
        print(code, deposited.get("retry"), deposited.get("requestId"))
    renamed = apply_account_rename(client, {"ids": [AccountId("a")]}, {"label": "x", "memo": None})
    if renamed["ok"] is False and renamed["code"] == "WIRE.EXTENSION_REJECTED":
        print(extension_rejection(renamed))
    confirmed = apply_order_confirm(client, {"ids": [OrderId(__ID__)]})
    print(confirmed["ok"])

    created = create_account(client, {"owner": MEMBER, "label": "a", "balance": "1.00"})
    if created["ok"] is True:
        new_id: AccountId = created["created"][0]["id"]
        print(new_id)
    placed = create_order(client, {"owner": MEMBER, "status": "open", "total": "0.00"}, key="order-1")
    print(placed["ok"])
    adjusted = write_account_adjust(client, {"a": AccountId("a"), "amount": "1.00", "fail": False})
    if adjusted["ok"] is True:
        moved: str = adjusted["output"]["moved"]
        note: Optional[str] = adjusted["output"]["note"]
        print(moved, note)


def shared_types() -> None:
    failure: WriteFailure = {"ok": False, "code": "WIRE.FORBIDDEN", "retry": "never"}
    run: JobRun = {"id": "1", "state": "QUEUED"}
    print(failure, run)
