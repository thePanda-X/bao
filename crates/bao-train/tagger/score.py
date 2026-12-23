"""Scores corrected texts. python score.py <answers file> [show]. One answer per line: first messages.txt, then correct.txt."""
import difflib, re, sys
from pathlib import Path

DATA = Path(__file__).parent.parent / "tests-data"
lines = lambda name: [l for l in (DATA / name).read_text("utf-8").split("\n") if l and not l.startswith("#")]
MESSAGES = [tuple(p.strip() for p in l.split("||")) for l in lines("messages.txt")]
CORRECT = lines("correct.txt")
tokens = lambda s: re.findall(r"[\w'’]+|[^\w\s]", s)


def edits(a, b):
    a, b = tokens(a), tokens(b)
    ops = difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes()
    return {(i, j, " ".join(b[k:l])) for op, i, j, k, l in ops if op != "equal"}


def is_word(edit):
    return any(c.isalpha() for c in edit[2]) or not edit[2]


def score(answers, show=False):
    hit = made = wanted = words_hit = words_wanted = 0
    for (typed, meant), got in zip(MESSAGES, answers):
        # The app never adds the last full stop.
        meant = meant.removesuffix(".") if not typed.endswith(".") else meant
        a, b = edits(typed, got), edits(typed, meant)
        hit, made, wanted = hit + len(a & b), made + len(a), wanted + len(b)
        words_hit, words_wanted = words_hit + sum(map(is_word, a & b)), words_wanted + sum(map(is_word, b))
        if show and got != meant:
            print(f"  typed {typed}\n  got   {got}\n  want  {meant}\n")
    changed = [(t, a) for t, a in zip(CORRECT, answers[len(MESSAGES):]) if t != a]
    for typed, got in changed if show else []:
        print(f"  CHANGED {typed}\n       to {got}\n")
    return f"fixed {hit}/{wanted} ({hit / wanted:.0%}), words {words_hit}/{words_wanted}, precision {hit / max(made, 1):.0%}, correct texts changed {len(changed)}/{len(CORRECT)}"


if __name__ == "__main__":
    print(score(Path(sys.argv[1]).read_text("utf-8").split("\n"), len(sys.argv) > 2))
