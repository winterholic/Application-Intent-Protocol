"""Bounded static inventory for explicitly supplied synthetic source text.

This is not a Python framework loader or a general JavaScript parser.
It never imports source, reads a repository, resolves paths, or calls URLs.
Unsupported known transport syntax fails closed rather than shrinking a count.
"""
from dataclasses import dataclass
import ast
import re


@dataclass(frozen=True)
class Entry:
    kind: str
    endpoint: str
    guards: tuple[str, ...] = ()
    calls: tuple[str, ...] = ()
    scope: str = "product"


def dotted(expr):
    if isinstance(expr, ast.Name):
        return expr.id
    if isinstance(expr, ast.Attribute):
        head = dotted(expr.value)
        return head + "." + expr.attr if head else None
    return None


def literal_text(expr, purpose):
    if not isinstance(expr, ast.Constant) or not isinstance(expr.value, str):
        raise ValueError(f"{purpose} must be literal text")
    return expr.value


def join_route(prefix, leaf):
    return prefix.rstrip("/") + "/" + leaf.lstrip("/")


def extract_python_surface(source, *, apps=("app",), sockets=("socket",), jobs=("queue",),
                           development=()):
    tree = ast.parse(source)
    groups = {}
    for statement in tree.body:
        if not isinstance(statement, ast.Assign) or not isinstance(statement.value, ast.Call):
            continue
        call = statement.value
        if dotted(call.func) != "Blueprint":
            continue
        if len(statement.targets) != 1 or not isinstance(statement.targets[0], ast.Name):
            raise ValueError("Blueprint binding must have one literal name")
        prefix = next((k.value for k in call.keywords if k.arg == "url_prefix"), ast.Constant(""))
        groups[statement.targets[0].id] = literal_text(prefix, "route prefix")
    entries = []
    functions = sorted((n for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))),
                       key=lambda node: node.lineno)
    for fn in functions:
        decorators = [(dotted(d.func if isinstance(d, ast.Call) else d), d) for d in fn.decorator_list]
        guards = tuple(name for name, _ in decorators if name and name.rsplit(".", 1)[-1] not in
                       ("route", "on", "task"))
        calls = tuple(dict.fromkeys(name for statement in fn.body for node in ast.walk(statement) if isinstance(node, ast.Call)
                                    if isinstance(node.func, ast.Attribute)
                                    if (name := dotted(node.func))))
        for name, deco in decorators:
            if not isinstance(deco, ast.Call) or not name or "." not in name:
                continue
            owner, method = name.rsplit(".", 1)
            if method == "route":
                if owner not in groups and owner not in apps:
                    raise ValueError("route owner must be a declared literal Blueprint or app")
                if not deco.args:
                    raise ValueError("route must have literal path")
                path = join_route(groups.get(owner, ""), literal_text(deco.args[0], "route path"))
                methods = next((k.value for k in deco.keywords if k.arg == "methods"), None)
                if methods is None:
                    verbs = ("GET",)
                elif isinstance(methods, (ast.Tuple, ast.List)):
                    verbs = tuple(literal_text(v, "HTTP method").upper() for v in methods.elts)
                else:
                    raise ValueError("HTTP methods must be literal")
                for verb in verbs:
                    entries.append(Entry("http", f"{verb} {path}", guards, calls,
                                         "development-only" if owner in development else "product"))
            elif method == "on" and owner in sockets:
                if not deco.args:
                    raise ValueError("event must be literal")
                entries.append(Entry("socket", literal_text(deco.args[0], "event"), guards, calls))
            elif method == "task" and owner in jobs:
                label = next((k.value for k in deco.keywords if k.arg == "name"), ast.Constant(fn.name))
                entries.append(Entry("job", literal_text(label, "job"), guards, calls))
    return entries


@dataclass(frozen=True)
class Token:
    kind: str
    text: str


_IDENTIFIER = re.compile(r"[A-Za-z_$][A-Za-z0-9_$]*")
_INT = re.compile(r"[0-9]+")


def lex_typescript(source):
    pos = 0
    out = []
    while pos < len(source):
        ch = source[pos]
        if ch.isspace():
            pos += 1
        elif source.startswith("//", pos):
            stop = source.find("\n", pos + 2)
            pos = len(source) if stop < 0 else stop + 1
        elif source.startswith("/*", pos):
            stop = source.find("*/", pos + 2)
            if stop < 0:
                raise ValueError("Unparsed block comment")
            pos = stop + 2
        elif ch in ("'", '"', "`"):
            start = pos + 1
            end = start
            while end < len(source) and source[end] != ch:
                if source[end] == "\\":
                    end += 1
                end += 1
            if end >= len(source):
                raise ValueError("Unparsed literal")
            text = source[start:end]
            out.append(Token("template" if ch == "`" else "string", text))
            pos = end + 1
        else:
            match = _IDENTIFIER.match(source, pos)
            if match:
                out.append(Token("id", match.group()))
                pos = match.end()
            elif match := _INT.match(source, pos):
                out.append(Token("number", match.group()))
                pos = match.end()
            else:
                out.append(Token("punct", ch))
                pos += 1
    return out


def token_at(tokens, index):
    return tokens[index].text if 0 <= index < len(tokens) else None


def call_open(tokens, index):
    """Skip a bounded type argument group; never interpret its bindings."""
    if token_at(tokens, index) == "<":
        depth = 0
        while index < len(tokens):
            char = tokens[index].text if tokens[index].kind == "punct" else None
            if char == "<":
                depth += 1
            elif char == ">":
                depth -= 1
                if depth == 0:
                    index += 1
                    break
            index += 1
        if depth:
            raise ValueError("Unparsed type argument list")
    return index if token_at(tokens, index) == "(" else None


def first_path(tokens, opening, scopes):
    at = opening + 1
    if at >= len(tokens) or token_at(tokens, at + 1) not in (",", ")"):
        raise ValueError("Unparsed HTTP path expression")
    value = tokens[at]
    if value.kind == "id":
        resolved = next((scope[value.text] for scope in reversed(scopes) if value.text in scope), None)
        value = resolved
    if value is None or value.kind not in ("string", "template") or not value.text.startswith("/") or "\\" in value.text:
        raise ValueError("Unparsed HTTP path expression")
    if value.kind == "template":
        # Only simple path placeholders are inventoried; arbitrary embedded
        # JavaScript may contain another transport call and cannot be skipped.
        stripped = re.sub(r"\$\{[A-Za-z_$][A-Za-z0-9_$]*(?:\.[A-Za-z_$][A-Za-z0-9_$]*)*\}", "", value.text)
        if "${" in stripped:
            raise ValueError("Unparsed template expression")
    return value.text


def route_path(tokens, at):
    depth = 0
    answer = None
    for i in range(at + 1, len(tokens)):
        token = tokens[i]
        if token.kind == "punct":
            if token.text == "{":
                depth += 1
            elif token.text == "}":
                depth -= 1
            elif token.text == ">" and depth == 0:
                return answer
        if depth == 0 and token.kind == "id" and token.text == "path":
            if token_at(tokens, i + 1) != "=" or i + 2 >= len(tokens):
                raise ValueError("Unparsed JSX path")
            value = tokens[i + 2]
            if value.kind != "string" or not value.text.startswith("/"):
                raise ValueError("Unparsed JSX path")
            answer = value.text
    raise ValueError("Unparsed JSX tag")


def extract_typescript_surface(source, *, http="client", socket="channel", route_tag="Route"):
    tokens = lex_typescript(source)
    scopes = [{}]
    verbs = {"get", "post", "put", "patch", "delete"}
    entries = []
    for i, token in enumerate(tokens):
        if token.kind == "punct" and token.text == "{":
            scopes.append({})
        elif token.kind == "punct" and token.text == "}":
            if len(scopes) == 1:
                raise ValueError("Unparsed block")
            scopes.pop()
        elif token.kind == "id" and token.text in ("const", "let", "var"):
            if i + 1 < len(tokens) and tokens[i + 1].kind == "id":
                key = tokens[i + 1].text
                scopes[-1][key] = None
                if i + 3 < len(tokens) and token_at(tokens, i + 2) == "=":
                    assigned = tokens[i + 3]
                    if (token.text == "const" and assigned.kind in ("string", "template")
                            and token_at(tokens, i + 4) in (";", ",", "}", None)):
                        scopes[-1][key] = assigned
        if token.kind == "id" and token.text == "fetch" and call_open(tokens, i + 1) is not None:
            raise ValueError("Unsupported HTTP transport call")
        if token.kind == "id" and token.text in (http, socket):
            if token_at(tokens, i + 1) != ".":
                raise ValueError("Unsupported configured transport receiver use")
            method = token_at(tokens, i + 2)
            opening = call_open(tokens, i + 3)
            if opening is None:
                raise ValueError("Unsupported configured transport member use")
            if token.text == http:
                if method not in verbs:
                    raise ValueError("Unsupported HTTP transport call")
                entries.append(Entry("http", method.upper() + " " + first_path(tokens, opening, scopes)))
            elif method == "emit":
                event = tokens[opening + 1] if opening + 1 < len(tokens) else None
                if event is None or event.kind != "string":
                    raise ValueError("Unparsed socket event")
                entries.append(Entry("socket", "emit " + event.text))
            else:
                raise ValueError("Unsupported socket transport call")
        if token.kind == "punct" and token.text == "<" and token_at(tokens, i + 1) == route_tag:
            path = route_path(tokens, i + 1)
            if path is not None:
                entries.append(Entry("view", path))
    if len(scopes) != 1:
        raise ValueError("Unparsed block")
    return entries
