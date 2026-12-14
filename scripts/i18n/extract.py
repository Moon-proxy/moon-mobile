"""Every text the tables must translate, in the order a translator meets them.

usage: extract.py REPO OUT.json
- Kotlin: the first argument of each tr("…"), and the Russian titles in enum entries.
- Rust: Russian literals outside tests and logs; a format string's {…} become {0}, {1}… in the
  order the values come (a named one used twice keeps its number).
Each entry: {"key": text, "at": "file:line", "rust": bool}.
"""
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(__file__))
from kt import CYR, Parser, enum_ranges, runtime, to_normal_text  # noqa: E402

FORMAT_MACROS = {'format', 'write', 'writeln', 'anyhow', 'bail', 'panic', 'format_args', 'ensure'}
LOG_MACROS = {'debug', 'info', 'warn', 'error', 'trace', 'eprintln', 'println', 'log'}


def kotlin(repo):
    out = []
    root = os.path.join(repo, 'android/app/src')
    for base, _, files in sorted(os.walk(root)):
        for f in sorted(files):
            if not f.endswith('.kt'):
                continue
            path = os.path.join(base, f)
            src = open(path, encoding='utf-8').read()
            if not CYR.search(src):
                continue
            rel = os.path.relpath(path, repo)
            enums = enum_ranges(src)

            def walk(lits):
                for lit in lits:
                    text_parts = [p for p in lit.parts if p[0] == 'text']
                    only_text = len(text_parts) == len(lit.parts)
                    before = src[:lit.start].rstrip()
                    first_of_tr = before.endswith('tr(') and not before.endswith('.tr(')
                    if lit.has_cyr() and only_text and (first_of_tr or any(a <= lit.start <= b for a, b in enums)):
                        key = runtime(''.join(to_normal_text(p[1], lit.raw) for p in text_parts))
                        out.append({'key': key, 'at': f'{rel}:{src.count(chr(10), 0, lit.start) + 1}', 'rust': False})
                    for p in lit.parts:
                        if p[0] == 'expr':
                            walk(p[3])
            walk(Parser(src).parse().lits)
    return out


def rust_literals(src):
    """(start, end, text as written, raw) of each string literal outside comments."""
    i, n = 0, len(src)
    while i < n:
        if src.startswith('//', i):
            j = src.find('\n', i)
            i = n if j < 0 else j
            continue
        if src.startswith('/*', i):
            depth = 0
            while i < n:
                if src.startswith('/*', i):
                    depth += 1
                    i += 2
                elif src.startswith('*/', i):
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                else:
                    i += 1
            continue
        if src[i] == "'":
            m = re.match(r"'(\\u\{[0-9a-fA-F]+\}|\\.|[^\\'])'", src[i:])
            i += m.end() if m else 1
            continue
        m = re.match(r'b?r(#*)"', src[i:])
        if m and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == '_')):
            hashes = m.group(1)
            start = i
            j = src.find('"' + hashes, i + m.end())
            yield start, j + 1 + len(hashes), src[i + m.end():j], True
            i = j + 1 + len(hashes)
            continue
        if src[i] == '"':
            start = i
            j = i + 1
            while src[j] != '"':
                j += 2 if src[j] == '\\' else 1
            yield start, j + 1, src[i + 1:j], False
            i = j + 1
            continue
        i += 1


def rust_unescape(text):
    text = re.sub(r'\\\n\s*', '', text)
    out = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == '\\':
            e = text[i + 1]
            if e == 'u':
                j = text.index('}', i)
                out.append(chr(int(text[i + 3:j], 16)))
                i = j + 1
                continue
            out.append({'n': '\n', 't': '\t', 'r': '\r', '0': '\0'}.get(e, e))
            i += 2
            continue
        out.append(c)
        i += 1
    return ''.join(out)


def numbered(template):
    """A format string with its {…} as {0}, {1}…; {{ and }} as braces."""
    names = {}
    count = [0]
    out = []
    i = 0
    while i < len(template):
        if template.startswith('{{', i) or template.startswith('}}', i):
            out.append(template[i])
            i += 2
            continue
        if template[i] == '{':
            j = template.index('}', i)
            spec = template[i + 1:j].split(':')[0].strip()
            if spec.isdigit():
                k = int(spec)
            elif spec:
                if spec not in names:
                    names[spec] = count[0]
                    count[0] += 1
                k = names[spec]
            else:
                k = count[0]
                count[0] += 1
            out.append('{%d}' % k)
            i = j + 1
            continue
        out.append(template[i])
        i += 1
    return ''.join(out)


def rust(repo):
    out = []
    root = os.path.join(repo, 'rust/src')
    for base, _, files in sorted(os.walk(root)):
        for f in sorted(files):
            if not f.endswith('.rs'):
                continue
            path = os.path.join(base, f)
            src = open(path, encoding='utf-8').read()
            cut = src.find('#[cfg(test)]')
            if cut >= 0:
                src = src[:cut]
            rel = os.path.relpath(path, repo)
            for start, end, text, raw in rust_literals(src):
                if not CYR.search(text):
                    continue
                before = src[max(0, start - 60):start]
                m = re.search(r'([A-Za-z_:]+)!\s*\(\s*(?:[A-Za-z_][A-Za-z0-9_.]*\s*,\s*)?$', before)
                macro = m.group(1).split('::')[-1] if m else ''
                if macro in LOG_MACROS:
                    continue
                value = text if raw else rust_unescape(text)
                if macro in FORMAT_MACROS:
                    value = numbered(value)
                out.append({'key': value, 'at': f'{rel}:{src.count(chr(10), 0, start) + 1}', 'rust': True})
    return out


def main():
    repo, dest = sys.argv[1], sys.argv[2]
    seen = {}
    for e in kotlin(repo) + rust(repo):
        if e['key'] not in seen:
            seen[e['key']] = e
    keys = list(seen.values())
    json.dump(keys, open(dest, 'w', encoding='utf-8'), ensure_ascii=False, indent=0)
    print(len(keys), 'keys', sum(len(e['key']) for e in keys), 'chars;',
          sum(1 for e in keys if e['rust']), 'from the bridge')


if __name__ == '__main__':
    main()
