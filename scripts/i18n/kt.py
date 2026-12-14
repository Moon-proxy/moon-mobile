"""Kotlin string literals: find them, and rewrite those with Russian in them as tr(...) calls.

A literal is found with its parts (text as written, and templates as source expressions), the
calls it sits in, and whether it opens an enum entry or a property. Nested literals inside a
template's expression are found too, and rewritten inside it.
"""
import re
import sys

CYR = re.compile(r'[А-Яа-яЁёЇїІіЄєҐґ]')
IDENT = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')


class Lit:
    def __init__(self, start, raw):
        self.start = start
        self.end = None
        self.raw = raw
        self.parts = []  # ('text', src) | ('simple', name) | ('expr', start, end, [inner Lit])
        self.calls = []  # identifiers of the parens it sits in, innermost last
        self.next = None  # a literal joined to this one by +
        self.joined = False  # this one is joined onto the one before
        self.in_enum = False
        self.decl = ''  # the statement's beginning, for properties

    def has_cyr(self):
        return any(p[0] == 'text' and CYR.search(p[1]) for p in self.parts)


class Parser:
    def __init__(self, src):
        self.s = src
        self.lits = []  # top-level literals (with nested ones inside templates)
        self.enum_ranges = []

    def parse(self):
        self.code(0, False, self.lits)
        return self

    def code(self, i, until_brace, out):
        s = self.s
        n = len(s)
        parens = []  # identifier before each open paren
        braces = 0
        last_lit = None
        while i < n:
            c = s[i]
            if s.startswith('//', i):
                j = s.find('\n', i)
                i = n if j < 0 else j
                continue
            if s.startswith('/*', i):
                depth = 0
                while i < n:
                    if s.startswith('/*', i):
                        depth += 1
                        i += 2
                    elif s.startswith('*/', i):
                        depth -= 1
                        i += 2
                        if depth == 0:
                            break
                    else:
                        i += 1
                continue
            if c == "'":
                j = i + 1
                while j < n and s[j] != "'":
                    j += 2 if s[j] == '\\' else 1
                i = j + 1
                continue
            if c == '"':
                raw = s.startswith('"""', i)
                lit = Lit(i, raw)
                lit.calls = list(parens)
                i = self.string(i, raw, lit)
                lit.decl = self.statement_start(lit.start)
                # Joined by +: "a" +\n "b"
                if last_lit is not None and self.joins(last_lit.end, lit.start):
                    last_lit.next = lit
                    lit.joined = True
                out.append(lit)
                last_lit = lit
                continue
            if c == '(':
                m = re.search(r'([A-Za-z_][A-Za-z0-9_.]*)\s*$', s[max(0, i - 80):i])
                parens.append(m.group(1) if m else '')
                i += 1
                continue
            if c == ')':
                if parens:
                    parens.pop()
                i += 1
                continue
            if c == '{':
                braces += 1
                i += 1
                continue
            if c == '}':
                if until_brace and braces == 0:
                    return i
                braces -= 1
                i += 1
                continue
            i += 1
        return i

    def joins(self, a_end, b_start):
        between = self.s[a_end:b_start]
        if not re.fullmatch(r'\s*\+\s*', between):
            return False
        return True

    def string(self, i, raw, lit):
        s = self.s
        q = '"""' if raw else '"'
        i += len(q)
        buf_start = i
        while True:
            if raw and s.startswith('"""', i):
                # A raw string may end with extra quotes: """a"""" — the last three close it.
                while s.startswith('""""', i):
                    i += 1
                lit.parts.append(('text', s[buf_start:i]))
                i += 3
                break
            if not raw and s[i] == '"':
                lit.parts.append(('text', s[buf_start:i]))
                i += 1
                break
            if not raw and s[i] == '\\':
                i += 2
                continue
            if s[i] == '$' and i + 1 < len(s):
                if s[i + 1] == '{':
                    lit.parts.append(('text', s[buf_start:i]))
                    inner = []
                    j = self.code(i + 2, True, inner)
                    lit.parts.append(('expr', i + 2, j, inner))
                    i = j + 1
                    buf_start = i
                    continue
                m = IDENT.match(s, i + 1)
                if m:
                    lit.parts.append(('text', s[buf_start:i]))
                    lit.parts.append(('simple', m.group(0)))
                    i = m.end()
                    buf_start = i
                    continue
            i += 1
        lit.end = i
        lit.parts = [p for p in lit.parts if not (p[0] == 'text' and p[1] == '')]
        return i

    def statement_start(self, pos):
        line_start = self.s.rfind('\n', 0, pos) + 1
        return self.s[line_start:pos]


def enum_ranges(src):
    """Spans of enum entry lists: from the class body's { to its first ; or its }."""
    out = []
    for m in re.finditer(r'\benum\s+class\s+\w+', src):
        i = m.end()
        depth = 0
        # skip the constructor
        while i < len(src) and src[i] != '{':
            if src[i] == '(':
                depth += 1
            elif src[i] == ')':
                depth -= 1
            i += 1
        start = i
        depth = 0
        j = i
        while j < len(src):
            if src[j] == '{':
                depth += 1
            elif src[j] == '}':
                depth -= 1
                if depth == 0:
                    break
            elif src[j] == ';' and depth == 1:
                break
            j += 1
        out.append((start, j))
    return out


def to_normal_text(text, raw):
    """A raw string's text as the text of a normal "…" literal."""
    if not raw:
        return text
    return (text.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n')
            .replace('$', '\\$'))


def runtime(text):
    """The text a normal literal's source part stands for."""
    out = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == '\\' and i + 1 < len(text):
            e = text[i + 1]
            if e == 'u':
                out.append(chr(int(text[i + 2:i + 6], 16)))
                i += 6
                continue
            out.append({'n': '\n', 't': '\t', 'r': '\r', 'b': '\b'}.get(e, e))
            i += 2
            continue
        out.append(c)
        i += 1
    return ''.join(out)
