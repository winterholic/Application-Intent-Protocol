from aip.define import define

SPEC = define({
    "enums": {
        "Level": ["LOW", "MID", "HIGH"],
    },
    "actor": "Member",
    "resources": {
        "Member": {
            "fields": {
                "id": "Id",
            },
            "rows": "true",
        },
        "Ticket": {
            "fields": {
                "id": "Uuid",
                "owner": "Member",
                "title": "Text(1..80)",
                "contact": "Email?",
                "homepage": "Url?",
                "due": "Date",
                "opened": "Time",
                "priority": "Int(0..9)",
                "budget": "Decimal(12,2)",
                "ratio": "Decimal(6,4)?",
                "done": "Bool",
                "level": "Level",
                "note": "Text?",
            },
            "rows": "owner = actor",
            "transitions": {
                "reopen": {
                    "from": "done = true",
                    "to": "done = false",
                    "allow": "owner = actor",
                },
                "rename": {
                    "from": "true",
                    "patch": ["title", "note"],
                    "expect": ["level"],
                    "allow": "owner = actor",
                },
                "bump": {
                    "from": "true",
                    "input": {
                        "by": "Int(1..5)",
                    },
                    "to": "priority = priority + input.by",
                    "allow": "owner = actor",
                },
            },
            "exposeCreate": {
                "allow": "owner = actor",
                "fields": ["owner", "title", "contact", "homepage", "due", "opened", "priority", "budget", "ratio", "done", "level", "note"],
            },
            "exposeApply": {
                "reopen": {
                    "target": ["id"],
                    "bulkMaxRows": 1,
                },
                "rename": {
                    "target": ["id", "where"],
                    "bulkMaxRows": 5,
                },
                "bump": {
                    "target": ["id"],
                    "bulkMaxRows": 1,
                },
            },
            "extensions": {
                "summary": {
                    "kind": "read",
                    "input": {
                        "ticket": "Ticket.Id",
                        "limit": "Int(1..50)",
                        "label": "Text?",
                    },
                    "output": {
                        "total": "Int64",
                        "share": "Float",
                        "tags": "List(Text,4)",
                        "flags": "List(Bool,2)?",
                        "counts": "List(Int,8)",
                    },
                    "access": ["read.Ticket"],
                    "effect": "none",
                    "deadline": "2s",
                    "implementation": "ticket.summary",
                },
            },
            "read": {
                "select": ["id", "owner", "title", "contact", "homepage", "due", "opened", "priority", "budget", "ratio", "done", "level", "note"],
                "filter": ["id.eq", "due.gte", "due.lte", "level.eq", "priority.gte", "done.eq"],
                "sort": ["id", "due", "priority"],
                "budget": {
                    "rows": 50,
                    "depth": 1,
                    "deadline": "2s",
                    "cost": 500,
                },
            },
        },
    },
    "operations": {
        "describe": {
            "kind": "read",
            "input": {
                "name": "Text(1..40)",
                "count": "Int(0..100)",
                "amount": "Decimal(10,2)?",
                "on": "Date",
            },
            "output": {
                "text": "Text",
                "big": "Int64",
                "ratio": "Float",
                "items": "List(Int,8)",
                "meta": "Record(active:Bool,name:Text,note?:Text?)",
                "raw": "Json?",
            },
            "allow": "actor != null",
            "effect": "none",
            "deadline": "3s",
            "implementation": "ticket.describe",
        },
    },
})
