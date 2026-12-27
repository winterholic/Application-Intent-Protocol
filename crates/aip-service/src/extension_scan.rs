//! FINAL-16: a static look at extension sources for `ctx.data` calls that the definition's `access` does not allow.
//!
//! The server refuses such a call at run time (`ctx.<op>.access_not_declared`), so a definition that passes `check` can still fail on
//! the first request. The pre-flight reads the extension module of every worker implementation and reports the calls it can read
//! **with certainty**: `ctx.data.read({ read: "X", ... })`, `ctx.data.apply("R", "t", ...)`, and `ctx.data.create("R", ...)` whose resource and name are plain string literals, written directly in the body of the exported
//! function the definition names, on the `ctx` parameter of that function. Anything else is not reported: a computed name, a call in a
//! helper function, an alias of `ctx`, another key order. The report therefore never claims a problem that is not in the source,
//! and a clean report does not prove that every call is declared. A call inside a string or a comment is not a call.
//!
//! This is advice (a warning of the pre-flight), never a blocking problem and never a runtime rule.

use super::Language;
use serde_json::{Value, json};
use std::path::Path;

/// One call that the definition's `access` does not allow.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Finding {
    pub extension: String,
    pub file: String,
    pub function: String,
    pub call: String,
    pub needs: String,
}

impl Finding {
    pub(crate) fn warning(&self) -> Value {
        json!({
            "severity": "warning",
            "code": "EXTENSION_ACCESS_UNDECLARED",
            "anchor": format!("extension:{}", self.extension),
            "message": format!(
                "{}의 `{}`가 {}를 부르는데 정의의 `access`에 `{}`가 없음. 실행하면 WIRE.EXTENSION_ERROR(cause: ctx.{}.access_not_declared)로 끝남",
                self.file, self.function, self.call, self.needs, self.call.split('.').nth(2).unwrap_or("call").split('(').next().unwrap_or("call")
            ),
            "fix": format!("정의의 `{}` 확장(또는 operation) `access`에 `{}`를 더하거나 확장의 호출을 지운다", self.extension, self.needs),
        })
    }
}

/// Source text with everything that is not code blanked out (comments and the inside of strings), same length and offsets.
fn blank_non_code(source: &str, lang: &Language) -> String {
    let bytes = source.as_bytes();
    let mut keep = vec![false; bytes.len()];
    match lang {
        Language::Node => {
            let mut i = 0;
            lex_js(bytes, &mut i, &mut keep, false);
        }
        Language::Python => lex_py(bytes, &mut keep),
    }
    // Keep line breaks (and tabs) so that line structure survives.
    bytes
        .iter()
        .zip(&keep)
        .map(|(b, k)| {
            if *k || matches!(b, b'\n' | b'\t') {
                *b as char
            } else if *b >= 0x80 {
                ' '
            } else {
                ' '
            }
        })
        .collect()
}

fn lex_js(b: &[u8], i: &mut usize, keep: &mut [bool], in_expression: bool) {
    let mut depth = 0usize;
    while *i < b.len() {
        let c = b[*i];
        match c {
            b'/' if b.get(*i + 1) == Some(&b'/') => {
                while *i < b.len() && b[*i] != b'\n' {
                    *i += 1;
                }
            }
            b'/' if b.get(*i + 1) == Some(&b'*') => {
                *i += 2;
                while *i < b.len() && !(b[*i] == b'*' && b.get(*i + 1) == Some(&b'/')) {
                    *i += 1;
                }
                *i += 2;
            }
            b'\'' | b'"' => {
                keep[*i] = true;
                *i += 1;
                while *i < b.len() && b[*i] != c && b[*i] != b'\n' {
                    *i += if b[*i] == b'\\' { 2 } else { 1 };
                }
                if *i < b.len() {
                    keep[*i] = true;
                }
                *i += 1;
            }
            b'`' => {
                keep[*i] = true;
                *i += 1;
                while *i < b.len() && b[*i] != b'`' {
                    if b[*i] == b'\\' {
                        *i += 2;
                    } else if b[*i] == b'$' && b.get(*i + 1) == Some(&b'{') {
                        *i += 2;
                        lex_js(b, i, keep, true);
                    } else {
                        *i += 1;
                    }
                }
                if *i < b.len() {
                    keep[*i] = true;
                }
                *i += 1;
            }
            b'{' => {
                depth += 1;
                keep[*i] = true;
                *i += 1;
            }
            b'}' => {
                if in_expression && depth == 0 {
                    *i += 1;
                    return;
                }
                depth = depth.saturating_sub(1);
                keep[*i] = true;
                *i += 1;
            }
            _ => {
                keep[*i] = true;
                *i += 1;
            }
        }
    }
}

fn lex_py(b: &[u8], keep: &mut [bool]) {
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' => {
                keep[i] = true;
                if b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c) {
                    i += 3;
                    while i < b.len() && !(b[i] == c && b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c)) {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    i += 3;
                } else {
                    i += 1;
                    while i < b.len() && b[i] != c && b[i] != b'\n' {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                    if i < b.len() {
                        keep[i] = true;
                    }
                    i += 1;
                }
            }
            _ => {
                keep[i] = true;
                i += 1;
            }
        }
    }
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// Offsets where `word` occurs as a whole identifier.
fn find_words<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let bytes = code.as_bytes();
    code.match_indices(word)
        .map(|(at, _)| at)
        .filter(move |&at| (at == 0 || !is_ident(bytes[at - 1])) && bytes.get(at + word.len()).is_none_or(|c| !is_ident(*c)))
}

fn skip_ws(code: &[u8], mut at: usize) -> usize {
    while code.get(at).is_some_and(|c| c.is_ascii_whitespace()) {
        at += 1;
    }
    at
}

/// The matching close of the bracket at `open` in blanked code.
fn matching(code: &[u8], open: usize) -> Option<usize> {
    let (o, c) = match code.get(open)? {
        b'{' => (b'{', b'}'),
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (at, b) in code.iter().enumerate().skip(open) {
        if *b == o {
            depth += 1;
        } else if *b == c {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
    }
    None
}

/// The text of the second parameter of a parameter list, when it is a plain identifier (`ctx`, `ctx: Ctx`, `ctx = None`).
fn second_param(params: &str) -> Option<String> {
    let mut depth = 0i32;
    let mut parts = vec![String::new()];
    for c in params.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().unwrap().push(c);
    }
    let name: String = parts.get(1)?.trim().chars().take_while(|c| is_ident(*c as u8)).collect();
    (!name.is_empty()).then_some(name)
}

/// `(body_start, body_end, ctx_name)` offsets of the exported function `name` (code and source share offsets).
fn function_body(code: &str, name: &str, lang: &Language) -> Option<(usize, usize, String)> {
    let bytes = code.as_bytes();
    match lang {
        Language::Node => {
            for at in find_words(code, name) {
                let before = code[..at].trim_end();
                let after = skip_ws(bytes, at + name.len());
                // export [async] function NAME(params) {
                let is_function = before.ends_with("function") && {
                    let head = before[..before.len() - "function".len()].trim_end();
                    let head = head.strip_suffix("async").map_or(head, str::trim_end);
                    head.ends_with("export")
                };
                // export const NAME = [async] function (params) { | [async] (params) => {
                let is_const = before.ends_with("export const") || before.ends_with("export let");
                let open = if is_function {
                    (bytes.get(after) == Some(&b'(')).then_some(after)?
                } else if is_const {
                    let mut at = skip_ws(bytes, at_after_eq(code, after)?);
                    if code[at..].starts_with("async") {
                        at = skip_ws(bytes, at + 5);
                    }
                    if code[at..].starts_with("function") {
                        at = skip_ws(bytes, at + 8);
                        at = skip_ws(bytes, at + code[at..].bytes().take_while(|c| is_ident(*c)).count());
                    }
                    if bytes.get(at) != Some(&b'(') {
                        continue;
                    }
                    at
                } else {
                    continue;
                };
                let close = matching(bytes, open)?;
                let ctx = second_param(&code[open + 1..close])?;
                let mut brace = skip_ws(bytes, close + 1);
                if code[brace..].starts_with("=>") {
                    brace = skip_ws(bytes, brace + 2);
                }
                if bytes.get(brace) != Some(&b'{') {
                    return None;
                }
                let end = matching(bytes, brace)?;
                return Some((brace + 1, end, ctx));
            }
            None
        }
        Language::Python => {
            for at in find_words(code, name) {
                let line_start = code[..at].rfind('\n').map_or(0, |n| n + 1);
                let head = &code[line_start..at];
                if !(head == "def " || head == "async def ") {
                    continue;
                }
                let open = skip_ws(bytes, at + name.len());
                if bytes.get(open) != Some(&b'(') {
                    return None;
                }
                let close = matching(bytes, open)?;
                let ctx = second_param(&code[open + 1..close])?;
                let line_end = code[close..].find('\n').map_or(code.len(), |n| close + n);
                let mut end = code.len();
                let mut offset = line_end;
                while offset < code.len() {
                    let line = &code[offset + 1..];
                    let next = line.find('\n').map_or(code.len(), |n| offset + 1 + n);
                    let text = &code[offset + 1..next.min(code.len())];
                    if !text.trim().is_empty() && !text.starts_with([' ', '\t']) {
                        end = offset;
                        break;
                    }
                    if next >= code.len() {
                        break;
                    }
                    offset = next;
                }
                return Some((line_end, end, ctx));
            }
            None
        }
    }
}

fn at_after_eq(code: &str, after: usize) -> Option<usize> {
    (code.as_bytes().get(after) == Some(&b'=') && code.as_bytes().get(after + 1) != Some(&b'=')).then_some(after + 1)
}

/// A plain string literal (`'x'`, `"x"`, or an interpolation-free template) at `at` in the source: `(value, end)`.
fn literal(source: &str, at: usize) -> Option<(String, usize)> {
    let b = source.as_bytes();
    let q = *b.get(at)?;
    if !matches!(q, b'\'' | b'"' | b'`') {
        return None;
    }
    let end = at + 1 + source[at + 1..].find(q as char)?;
    let value = &source[at + 1..end];
    (!value.is_empty() && !value.contains(['\\', '\n']) && !(q == b'`' && value.contains("${"))).then(|| (value.to_owned(), end + 1))
}

/// The calls of `body` that name their target with literals: `(kind, a, b)`.
fn literal_calls(code: &str, source: &str, ctx: &str) -> Vec<(&'static str, String, Option<String>)> {
    let bytes = code.as_bytes();
    let mut calls = Vec::new();
    for (kind, method) in [("read", "read"), ("apply", "apply"), ("create", "create")] {
        let needle = format!("{ctx}.data.{method}");
        for at in code.match_indices(&needle).map(|(at, _)| at) {
            if at > 0 && is_ident(bytes[at - 1]) || bytes.get(at + needle.len()).is_some_and(|c| is_ident(*c)) {
                continue;
            }
            let open = skip_ws(bytes, at + needle.len());
            if bytes.get(open) != Some(&b'(') {
                continue;
            }
            let mut arg = skip_ws(bytes, open + 1);
            if kind == "read" {
                // `{ read: "X"`: the first key of the object literal, quoted or not.
                if bytes.get(arg) != Some(&b'{') {
                    continue;
                }
                arg = skip_ws(bytes, arg + 1);
                let quoted = matches!(bytes.get(arg), Some(b'\'' | b'"'));
                let key_len = if quoted { 6 } else { 4 };
                if source.get(arg..arg + key_len).map(|k| k.trim_matches(['\'', '"'])) != Some("read") {
                    continue;
                }
                arg = skip_ws(bytes, arg + key_len);
                if bytes.get(arg) != Some(&b':') {
                    continue;
                }
                arg = skip_ws(bytes, arg + 1);
                if let Some((value, _)) = literal(source, arg) {
                    calls.push((kind, value, None));
                }
                continue;
            }
            let Some((first, end)) = literal(source, arg) else { continue };
            if kind == "create" {
                calls.push((kind, first, None));
                continue;
            }
            let comma = skip_ws(bytes, end);
            if bytes.get(comma) != Some(&b',') {
                continue;
            }
            if let Some((second, _)) = literal(source, skip_ws(bytes, comma + 1)) {
                calls.push((kind, first, Some(second)));
            }
        }
    }
    calls
}

/// The grants an extension or job declares, in one spelling: `read.R`, `create.R`, `R.transition`.
fn declared(declaration: &Value) -> std::collections::BTreeSet<String> {
    let mut grants: std::collections::BTreeSet<String> =
        declaration["access"].as_object().into_iter().flatten().map(|(grant, _)| grant.strip_prefix("apply.").unwrap_or(grant).to_owned()).collect();
    grants.extend(declaration["reads"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|r| format!("read.{r}")));
    grants
}

/// Calls in the extension sources that the definition does not allow.
pub(crate) fn undeclared_access(facts: &Value, directory: &Path, lang: &Language) -> Vec<Finding> {
    let extension = match lang {
        Language::Node => "mjs",
        Language::Python => "py",
    };
    let mut declarations: Vec<(String, &Value)> = Vec::new();
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        for (name, declaration) in body["extensions"].as_object().into_iter().flatten() {
            declarations.push((format!("{resource}.{name}"), declaration));
        }
    }
    for (name, declaration) in facts["operations"].as_object().into_iter().flatten() {
        if declaration["kind"] == "job" || declaration["kind"] == "stream" {
            declarations.push((name.clone(), declaration));
        }
    }
    let mut findings = Vec::new();
    for (name, declaration) in declarations {
        let Some((module, function)) = declaration["implementation"].as_str().and_then(|i| i.split_once('.')) else { continue };
        let file = format!("{module}.{extension}");
        let Ok(source) = std::fs::read_to_string(directory.join(&file)) else { continue };
        if source.len() > 1 << 20 {
            continue;
        }
        let code = blank_non_code(&source, lang);
        let Some((start, end, ctx)) = function_body(&code, function, lang) else { continue };
        let grants = declared(declaration);
        let kind = declaration["kind"].as_str().unwrap_or("");
        for (call, a, b) in literal_calls(&code[start..end], &source[start..end], &ctx) {
            let (needs, shown) = match (call, b) {
                ("read", _) => (format!("read.{a}"), format!("ctx.data.read({{ read: \"{a}\" }})")),
                ("create", _) => (format!("create.{a}"), format!("ctx.data.create(\"{a}\")")),
                ("apply", Some(t)) => (format!("{a}.{t}"), format!("ctx.data.apply(\"{a}\", \"{t}\")")),
                _ => continue,
            };
            // A read extension that declares no `read.R` may read any resource it can see: nothing to check there.
            let unchecked = call == "read" && kind == "read" && declaration["reads"].as_array().is_none_or(Vec::is_empty);
            // A read extension has no `apply` and `create`; the server answers those with its own refusal.
            if unchecked || (kind == "read" && matches!(call, "apply" | "create")) || grants.contains(&needs) {
                continue;
            }
            let finding = Finding { extension: name.clone(), file: file.clone(), function: function.to_owned(), call: shown, needs };
            if !findings.contains(&finding) {
                findings.push(finding);
            }
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Value {
        json!({
            "resources": {"Event": {"extensions": {
                "gate": {"kind": "write", "implementation": "m.gate", "access": {"Event.mark": "transition", "read.Event": "read"}},
                "stats": {"kind": "read", "implementation": "m.stats", "access": {}},
                "scoped": {"kind": "read", "implementation": "m.scoped", "access": {}, "reads": ["Event"]}
            }}},
            "operations": {"job1": {"kind": "job", "implementation": "m.job1", "access": {"apply.Event.mark": true}}}
        })
    }

    fn scan(files: &[(&str, &str)], lang: Language) -> Vec<Finding> {
        let dir = std::env::temp_dir().join(format!("aip-scan-{}-{}", std::process::id(), files.len() + files[0].1.len()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let found = undeclared_access(&facts(), &dir, &lang);
        std::fs::remove_dir_all(&dir).unwrap();
        found
    }

    #[test]
    fn node_reports_only_literal_calls_in_the_named_function_that_access_does_not_allow() {
        let source = r#"
// ctx.data.read({ read: "InComment" })
const note = "ctx.data.read({ read: 'InString' })";
export async function gate(input, ctx) {
  await ctx.data.read({ read: 'Event', select: ['id'] });
  await ctx.data.read({ read: "Clock", select: ['id'] });
  await ctx.data.apply('Event', 'mark', [input.id]);
  await ctx.data.apply('Event', 'other', [input.id]);
  const dynamic = "Dyn"; await ctx.data.read({ read: dynamic });
  await ctx.data.create(`Audit`, {});
  return { ok: `${await ctx.data.read({ read: 'InTemplate' })}` };
}
export async function stats(input, ctx) { await ctx.data.read({ read: 'Anything' }); return {}; }
export const scoped = async (input, ctx) => { await ctx.data.read({ read: 'Other' }); };
export function job1(input, c) { return c.data.apply('Event', 'mark', []) && c.data.apply('Event', 'late', []) && ctx.data.read({ read: 'NotMine' }); }
"#;
        let found: Vec<(String, String)> = scan(&[("m.mjs", source)], Language::Node).into_iter().map(|f| (f.extension, f.needs)).collect();
        let expect = [
            ("Event.gate", "read.Clock"),
            ("Event.gate", "Event.other"),
            ("Event.gate", "create.Audit"),
            ("Event.gate", "read.InTemplate"),
            ("Event.scoped", "read.Other"),
            ("job1", "Event.late"),
        ];
        let expect: Vec<(String, String)> = expect.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mut found = found;
        let mut expect = expect;
        found.sort();
        expect.sort();
        assert_eq!(found, expect);
    }

    #[test]
    fn python_reports_only_literal_calls_in_the_named_function() {
        let source = "\"\"\"ctx.data.read({'read': 'InDocstring'})\"\"\"\n# ctx.data.read({'read': 'InComment'})\nasync def gate(input, ctx):\n    \"\"\"ctx.data.apply('Event', 'x')\"\"\"\n    await ctx.data.read({'read': 'Event', 'select': ['id']})\n    await ctx.data.read({'read': 'Clock'})\n    await ctx.data.apply('Event', 'mark', [1])\n    name = 'x'\n    await ctx.data.read({'read': name})\n    return {}\n\nasync def stats(input, ctx):\n    await ctx.data.read({'read': 'Anything'})\n    return {}\n\ndef helper(ctx):\n    ctx.data.read({'read': 'Helper'})\n";
        let found: Vec<String> = scan(&[("m.py", source)], Language::Python).into_iter().map(|f| f.needs).collect();
        assert_eq!(found, ["read.Clock"]);
    }

    #[test]
    fn a_missing_file_or_function_is_not_a_finding() {
        assert!(scan(&[("other.mjs", "export function x(a, ctx) {}")], Language::Node).is_empty());
        assert!(scan(&[("m.mjs", "export function gate(input, ctx) { ctx.data.read({ read: 'Clock' }")], Language::Node).is_empty());
    }
}
