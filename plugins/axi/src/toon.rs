//! A TOON encoder for JSON values: a Rust port of the encoder in `@toon-format/toon` 2.3
//! (<https://github.com/toon-format/toon>) with its defaults - two-space indentation, comma
//! delimiter, no key folding. [`encode`] returns the text without a trailing newline.
//!
//! The port is checked against vectors the reference encoder produced
//! (`plugins/axi/tests/toon-vectors.json`). The original carries this notice:
//!
//! MIT License
//!
//! Copyright (c) 2025-PRESENT Johann Schopplich
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use std::fmt::Write as _;

use crate::node::Node;

const DELIMITER: char = ',';
const INDENT: &str = "  ";

/// Encodes a JSON value (objects in their key order).
#[must_use]
pub fn encode(value: &Node) -> String {
    let mut out = Vec::new();
    match value {
        Node::List(items) => array(None, items, 0, &mut out),
        Node::Map(entries) => object(entries, 0, &mut out),
        primitive => {
            let text = primitive_text(primitive);
            if !text.is_empty() {
                out.push(text);
            }
        }
    }
    out.join("\n")
}

fn is_primitive(value: &Node) -> bool {
    !matches!(value, Node::List(_) | Node::Map(_))
}

fn is_control(c: char) -> bool {
    c <= '\u{1f}'
}

/// JavaScript's `String.prototype.trim` whitespace.
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if is_control(c) => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `^-?\d+(?:\.\d+)?(?:e[+-]?\d+)?$` (case-insensitive) or `^0\d+$`.
fn numeric_like(value: &str) -> bool {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(i) => (&unsigned[..i], Some(&unsigned[i + 1..])),
        None => (unsigned, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((int, frac)) => digits(int) && digits(frac),
        None => digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    let leading_zero = value.len() > 1 && value.starts_with('0') && digits(&value[1..]);
    (mantissa_ok && exponent_ok) || leading_zero
}

fn safe_unquoted(value: &str) -> bool {
    !value.is_empty()
        && value.trim_matches(is_js_space) == value
        && !matches!(value, "true" | "false" | "null")
        && !numeric_like(value)
        && !value.contains([':', '"', '\\', '[', ']', '{', '}', DELIMITER])
        && !value.contains(is_control)
        && !value.starts_with('-')
}

/// JavaScript's `Number.prototype.toString` for a finite number (`-0` becomes `0`).
fn number(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let shortest = format!("{:e}", value.abs());
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let n = exponent.parse::<i64>().unwrap_or(0) + 1;
    let at = |i: i64| usize::try_from(i).unwrap_or(0);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat(at(n - k)))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..at(n)], &digits[at(n)..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(at(-n)))
    } else {
        let e = n - 1;
        let sign = if e >= 0 { '+' } else { '-' };
        let m = if k == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        format!("{m}e{sign}{}", e.abs())
    };
    if value < 0.0 {
        format!("-{body}")
    } else {
        body
    }
}

fn primitive_text(value: &Node) -> String {
    match value {
        Node::Null => "null".to_owned(),
        Node::Bool(b) => b.to_string(),
        Node::Int(n) => n.to_string(),
        Node::Float(f) => number(*f),
        Node::Str(s) if safe_unquoted(s) => s.clone(),
        Node::Str(s) => format!("\"{}\"", escape(s)),
        Node::List(_) | Node::Map(_) => String::new(),
    }
}

/// `^[A-Za-z_][A-Za-z0-9_.]*$`.
fn key(key: &str) -> String {
    let mut chars = key.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if valid {
        key.to_owned()
    } else {
        format!("\"{}\"", escape(key))
    }
}

fn header(length: usize, name: Option<&str>, fields: Option<&[&str]>) -> String {
    let mut out = name.map(key).unwrap_or_default();
    let _ = write!(out, "[{length}]");
    if let Some(fields) = fields {
        let names: Vec<String> = fields.iter().map(|f| key(f)).collect();
        let _ = write!(out, "{{{}}}", names.join(","));
    }
    out.push(':');
    out
}

fn join<'a>(values: impl Iterator<Item = &'a Node>) -> String {
    values.map(primitive_text).collect::<Vec<_>>().join(",")
}

fn inline(values: &[Node], name: Option<&str>) -> String {
    let head = header(values.len(), name, None);
    if values.is_empty() {
        head
    } else {
        format!("{head} {}", join(values.iter()))
    }
}

fn line(depth: usize, content: &str) -> String {
    format!("{}{content}", INDENT.repeat(depth))
}

fn item(depth: usize, content: &str) -> String {
    line(depth, &format!("- {content}"))
}

/// The shared keys of an array of objects whose values are all primitive, in the first row's
/// order; `None` when the rows differ or hold nested values.
fn tabular_header(rows: &[Node]) -> Option<Vec<&str>> {
    let first: Vec<&str> = match rows.first()? {
        Node::Map(entries) if !entries.is_empty() => {
            entries.iter().map(|(k, _)| k.as_str()).collect()
        }
        _ => return None,
    };
    for row in rows {
        let Node::Map(entries) = row else { return None };
        if entries.len() != first.len() {
            return None;
        }
        for name in &first {
            match entries.iter().find(|(k, _)| k == name) {
                Some((_, v)) if is_primitive(v) => {}
                _ => return None,
            }
        }
    }
    Some(first)
}

fn row_values<'a>(row: &'a Node, header: &[&str]) -> impl Iterator<Item = &'a Node> {
    let entries: &'a [(String, Node)] = match row {
        Node::Map(entries) => entries,
        _ => &[],
    };
    header
        .iter()
        .map(move |name| {
            entries
                .iter()
                .find(|(k, _)| k == name)
                .map_or(&Node::Null, |(_, v)| v)
        })
        .collect::<Vec<_>>()
        .into_iter()
}

fn object(entries: &[(String, Node)], depth: usize, out: &mut Vec<String>) {
    for (k, v) in entries {
        pair(k, v, depth, out);
    }
}

fn pair(name: &str, value: &Node, depth: usize, out: &mut Vec<String>) {
    match value {
        Node::List(items) => array(Some(name), items, depth, out),
        Node::Map(entries) => {
            out.push(line(depth, &format!("{}:", key(name))));
            object(entries, depth + 1, out);
        }
        primitive => out.push(line(
            depth,
            &format!("{}: {}", key(name), primitive_text(primitive)),
        )),
    }
}

fn all_primitive(items: &[Node]) -> bool {
    items.iter().all(is_primitive)
}

fn array(name: Option<&str>, items: &[Node], depth: usize, out: &mut Vec<String>) {
    if items.is_empty() {
        out.push(line(
            depth,
            &name.map_or_else(|| "[]".to_owned(), |n| format!("{}: []", key(n))),
        ));
        return;
    }
    if all_primitive(items) {
        out.push(line(depth, &inline(items, name)));
        return;
    }
    if items
        .iter()
        .all(|v| matches!(v, Node::List(inner) if all_primitive(inner)))
    {
        out.push(line(depth, &header(items.len(), name, None)));
        for inner in items {
            if let Node::List(inner) = inner {
                out.push(item(depth + 1, &inline(inner, None)));
            }
        }
        return;
    }
    if items.iter().all(|v| matches!(v, Node::Map(_)))
        && let Some(fields) = tabular_header(items)
    {
        out.push(line(depth, &header(items.len(), name, Some(&fields))));
        for row in items {
            out.push(line(depth + 1, &join(row_values(row, &fields))));
        }
        return;
    }
    out.push(line(depth, &header(items.len(), name, None)));
    for value in items {
        list_item(value, depth + 1, out);
    }
}

fn list_item(value: &Node, depth: usize, out: &mut Vec<String>) {
    match value {
        Node::List(items) if all_primitive(items) => out.push(item(depth, &inline(items, None))),
        Node::List(items) => {
            out.push(item(depth, &header(items.len(), None, None)));
            for inner in items {
                list_item(inner, depth + 1, out);
            }
        }
        Node::Map(entries) => object_item(entries, depth, out),
        primitive => out.push(item(depth, &primitive_text(primitive))),
    }
}

fn object_item(entries: &[(String, Node)], depth: usize, out: &mut Vec<String>) {
    let Some(((first_key, first), rest)) = entries.split_first() else {
        out.push(line(depth, "-"));
        return;
    };
    if let Node::List(rows) = first
        && !rows.is_empty()
        && rows.iter().all(|v| matches!(v, Node::Map(_)))
        && let Some(fields) = tabular_header(rows)
    {
        out.push(item(
            depth,
            &header(rows.len(), Some(first_key), Some(&fields)),
        ));
        for row in rows {
            out.push(line(depth + 2, &join(row_values(row, &fields))));
        }
        object(rest, depth + 1, out);
        return;
    }
    let name = key(first_key);
    match first {
        Node::List(items) if items.is_empty() => out.push(item(depth, &format!("{name}: []"))),
        Node::List(items) if all_primitive(items) => {
            out.push(item(depth, &format!("{name}{}", inline(items, None))));
        }
        Node::List(items) => {
            out.push(item(
                depth,
                &format!("{name}{}", header(items.len(), None, None)),
            ));
            for inner in items {
                list_item(inner, depth + 2, out);
            }
        }
        Node::Map(inner) => {
            out.push(item(depth, &format!("{name}:")));
            object(inner, depth + 2, out);
        }
        primitive => out.push(item(
            depth,
            &format!("{name}: {}", primitive_text(primitive)),
        )),
    }
    object(rest, depth + 1, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_as_javascript_does() {
        for (value, text) in [
            (1.5, "1.5"),
            (1e-7, "1e-7"),
            (1e21, "1e+21"),
            (-0.0, "0"),
            (0.000_001, "0.000001"),
            (-2.5e-10, "-2.5e-10"),
            (3e20, "300000000000000000000"),
            (1e300, "1e+300"),
            (-12.75, "-12.75"),
            (123.0, "123"),
            (f64::NAN, "null"),
        ] {
            assert_eq!(number(value), text, "{value}");
        }
    }

    #[test]
    fn numeric_like_strings_are_quoted() {
        for s in ["12", "-3.14", "1e5", "1E-6", "05", "0.5"] {
            assert!(numeric_like(s), "{s}");
        }
        for s in ["1.", ".5", "1e", "-", "x1", "1-2"] {
            assert!(!numeric_like(s), "{s}");
        }
    }
}
