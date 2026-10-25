"""A TOON encoder for JSON values (standard library only).

A port of the encoder in ``@toon-format/toon`` 2.3 with its defaults: two-space indentation,
comma delimiter, no key folding. ``encode(value)`` returns the text without a trailing newline.
"""

import re

__all__ = ["encode"]

_NUMERIC_LIKE = re.compile(r"^-?\d+(?:\.\d+)?(?:e[+-]?\d+)?$", re.IGNORECASE)
_LEADING_ZERO = re.compile(r"^0\d+$")
_UNQUOTED_KEY = re.compile(r"^[A-Za-z_][\w.]*$", re.ASCII)
_STRUCTURAL = re.compile(r"[\[\]{}]")
_CONTROL = re.compile(r"[\x00-\x1f]")
_DELIMITER = ","
_INDENT = "  "


def _is_primitive(value):
    return value is None or isinstance(value, (str, bool, int, float))


def _escape(value):
    value = (
        value.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )
    return _CONTROL.sub(lambda m: "\\u%04x" % ord(m.group(0)), value)


def _safe_unquoted(value):
    if not value or value != value.strip():
        return False
    if value in ("true", "false", "null"):
        return False
    if _NUMERIC_LIKE.match(value) or _LEADING_ZERO.match(value):
        return False
    if ":" in value or '"' in value or "\\" in value:
        return False
    if _STRUCTURAL.search(value) or _CONTROL.search(value):
        return False
    return _DELIMITER not in value and not value.startswith("-")


def _number(value):
    if isinstance(value, float):
        if value != value or value in (float("inf"), float("-inf")):
            return "null"
        if value == int(value) and abs(value) < 1e21:
            return str(int(value))
        return repr(value)
    return str(value)


def _primitive(value):
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return _number(value)
    if _safe_unquoted(value):
        return value
    return '"%s"' % _escape(value)


def _key(key):
    if _UNQUOTED_KEY.match(key):
        return key
    return '"%s"' % _escape(key)


def _header(length, key=None, fields=None):
    out = _key(key) if key is not None else ""
    out += "[%d]" % length
    if fields:
        out += "{%s}" % _DELIMITER.join(_key(f) for f in fields)
    return out + ":"


def _join(values):
    return _DELIMITER.join(_primitive(v) for v in values)


def _inline(values, key=None):
    header = _header(len(values), key)
    if not values:
        return header
    return "%s %s" % (header, _join(values))


def _line(depth, content):
    return _INDENT * depth + content


def _item(depth, content):
    return _line(depth, "- " + content)


def _tabular_header(rows):
    if not rows or not all(isinstance(r, dict) for r in rows):
        return None
    first = list(rows[0].keys())
    if not first:
        return None
    for row in rows:
        if len(row) != len(first):
            return None
        for key in first:
            if key not in row or not _is_primitive(row[key]):
                return None
    return first


def _object(value, depth, out):
    for key, val in value.items():
        _pair(key, val, depth, out)


def _pair(key, value, depth, out):
    if _is_primitive(value):
        out.append(_line(depth, "%s: %s" % (_key(key), _primitive(value))))
    elif isinstance(value, list):
        _array(key, value, depth, out)
    elif isinstance(value, dict):
        out.append(_line(depth, "%s:" % _key(key)))
        if value:
            _object(value, depth + 1, out)


def _array(key, value, depth, out):
    if not value:
        out.append(_line(depth, "%s: []" % _key(key) if key is not None else "[]"))
        return
    if all(_is_primitive(v) for v in value):
        out.append(_line(depth, _inline(value, key)))
        return
    if all(isinstance(v, list) for v in value) and all(
        all(_is_primitive(x) for x in v) for v in value
    ):
        out.append(_line(depth, _header(len(value), key)))
        for arr in value:
            out.append(_item(depth + 1, _inline(arr)))
        return
    header = _tabular_header(value)
    if header:
        out.append(_line(depth, _header(len(value), key, header)))
        for row in value:
            out.append(_line(depth + 1, _join(row[k] for k in header)))
        return
    out.append(_line(depth, _header(len(value), key)))
    for item in value:
        _list_item(item, depth + 1, out)


def _list_item(value, depth, out):
    if _is_primitive(value):
        out.append(_item(depth, _primitive(value)))
    elif isinstance(value, list):
        if all(_is_primitive(v) for v in value):
            out.append(_item(depth, _inline(value)))
        else:
            out.append(_item(depth, _header(len(value))))
            for item in value:
                _list_item(item, depth + 1, out)
    elif isinstance(value, dict):
        _object_item(value, depth, out)


def _object_item(value, depth, out):
    if not value:
        out.append(_line(depth, "-"))
        return
    entries = list(value.items())
    first_key, first = entries[0]
    rest = dict(entries[1:])
    if isinstance(first, list) and first and all(isinstance(v, dict) for v in first):
        header = _tabular_header(first)
        if header:
            out.append(_item(depth, _header(len(first), first_key, header)))
            for row in first:
                out.append(_line(depth + 2, _join(row[k] for k in header)))
            if rest:
                _object(rest, depth + 1, out)
            return
    key = _key(first_key)
    if _is_primitive(first):
        out.append(_item(depth, "%s: %s" % (key, _primitive(first))))
    elif isinstance(first, list):
        if not first:
            out.append(_item(depth, "%s: []" % key))
        elif all(_is_primitive(v) for v in first):
            out.append(_item(depth, key + _inline(first)))
        else:
            out.append(_item(depth, key + _header(len(first))))
            for item in first:
                _list_item(item, depth + 2, out)
    elif isinstance(first, dict):
        out.append(_item(depth, "%s:" % key))
        if first:
            _object(first, depth + 2, out)
    if rest:
        _object(rest, depth + 1, out)


def encode(value):
    """Encodes a JSON value (dicts keep their insertion order)."""
    out = []
    if _is_primitive(value):
        text = _primitive(value)
        if text != "":
            out.append(text)
    elif isinstance(value, list):
        _array(None, value, 0, out)
    elif isinstance(value, dict):
        _object(value, 0, out)
    return "\n".join(out)
