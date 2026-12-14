"""Check that every text the app shows has its translation, and the changelogs keep in step.

usage: python3 scripts/i18n/check.py
Fails when a Russian text in the app's code (a tr("…") key, an enum title) or a user-facing
literal of the bridge has no line in one of the tables (android/app/src/androidMain/assets/
lang_*.tsv), when a translation loses or gains a {n} or a %-format, or when a translated
changelog does not have the Russian one's versions and lines. A new text gets its line in each
table: the Russian, a tab, the translation.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from extract import kotlin, rust  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
ASSETS = os.path.join(REPO, 'android/app/src/androidMain/assets')
LANGS = ['en', 'es', 'uk']
# Russian in the bridge that is not shown: pieces it looks for in a core's own messages, a sample
# for measuring a caption's width, and the gateway's systemd unit.
NOT_SHOWN = {'лимит запрос', 'лимит api', 'превыш', 'Δ24ч: +00.00%'}


def not_shown(key):
    return key in NOT_SHOWN or key.startswith('# moonmobile-gateway:')


def unesc(t):
    out, i = [], 0
    while i < len(t):
        if t[i] == '\\' and i + 1 < len(t):
            out.append({'n': '\n', 't': '\t'}.get(t[i + 1], t[i + 1]))
            i += 2
        else:
            out.append(t[i])
            i += 1
    return ''.join(out)


def table(lang):
    out = {}
    for line in open(os.path.join(ASSETS, f'lang_{lang}.tsv'), encoding='utf-8').read().split('\n'):
        if not line.strip() or line.startswith('#'):
            continue
        key, _, value = line.partition('\t')
        out[unesc(key)] = unesc(value)
    return out


def marks(t):
    return sorted(re.findall(r'\{\d+\}|%[-+0#]*\d*(?:\.\d+)?[sdf]', t))


def changelog(path):
    out = {}
    for block in re.split(r'\n\s*\n', open(path, encoding='utf-8').read().strip()):
        lines = block.strip().split('\n')
        out[lines[0]] = [line[:2] for line in lines[1:]]
    return out


def main():
    problems = []
    keys = {e['key']: e['at'] for e in kotlin(REPO) + rust(REPO) if not not_shown(e['key'])}
    for lang in LANGS:
        t = table(lang)
        for key, at in keys.items():
            if key not in t:
                problems.append(f'{at}: no {lang} line for {key[:70]!r}')
        for key, value in t.items():
            if not value:
                problems.append(f'lang_{lang}.tsv: empty translation for {key[:70]!r}')
            elif marks(key) != marks(value):
                problems.append(f'lang_{lang}.tsv: {key[:50]!r} has {marks(key)}, its translation {marks(value)}')
    ru = changelog(os.path.join(ASSETS, 'changelog.txt'))
    for lang in LANGS:
        other = changelog(os.path.join(ASSETS, f'changelog_{lang}.txt'))
        if list(ru) != list(other):
            problems.append(f'changelog_{lang}.txt: versions differ from changelog.txt')
            continue
        for version, lines in ru.items():
            if lines != other[version]:
                problems.append(f'changelog_{lang}.txt: {version} has other lines than changelog.txt')
    for p in problems:
        print(p)
    if problems:
        sys.exit(f'{len(problems)} problems')
    print(f'{len(keys)} texts translated into {", ".join(LANGS)}; changelogs in step ({len(ru)} versions)')


if __name__ == '__main__':
    main()
