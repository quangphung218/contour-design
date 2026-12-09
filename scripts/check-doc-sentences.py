#!/usr/bin/env python3
"""Print sentences longer than a word limit in Markdown files (STE check).

Usage: scripts/check-doc-sentences.py FILE... [--max 25]
Rules: docs/writing-style.md. Use --max 20 to list instructions over 20 words.
Skips fenced code, inline code, tables, headings, link targets and HTML.
Exit code: 0 if no long sentence, 1 otherwise.
"""
import re
import sys


def sentences(text):
    text = re.sub(r"```.*?```", " ", text, flags=re.S)
    lines = []
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith(("#", "|", "<", ">")):
            lines.append("")
            continue
        if re.match(r"^([-*+]|\d+\.)\s+", s):
            lines.append("")  # each list item stands alone
        lines.append(re.sub(r"^([-*+]|\d+\.)\s+", "", s))
    text = "\n".join(lines)
    text = re.sub(r"`[^`]*`", "X", text)
    text = re.sub(r"\]\([^)]*\)", "]", text)
    text = re.sub(r"[*_\[\]]", "", text)
    for para in re.split(r"\n\s*\n", text):
        para = " ".join(para.split())
        for s in re.split(r"(?<=[.!?])[\"')]*\s+", para):
            if s:
                yield s


def main(argv):
    limit = 25
    if "--max" in argv:
        i = argv.index("--max")
        limit = int(argv[i + 1])
        del argv[i : i + 2]
    bad = 0
    for path in argv:
        with open(path, encoding="utf-8") as f:
            for s in sentences(f.read()):
                n = len(s.split())
                if n > limit:
                    bad += 1
                    print(f"{path}: {n} words: {s[:140]}")
    print(f"{bad} sentence(s) over {limit} words", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
