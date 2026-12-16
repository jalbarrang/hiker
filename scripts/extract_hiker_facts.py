#!/usr/bin/env python3
"""Extract hiker's own architecture facts for `hiker verify .hiker/hiker.tent`.

hiker never reads source code; extractors live in the consuming repo (see
crates/hiker/skills/hiker/reference/verify.md). This one is hiker's own, so it is the
worked example of what an extractor looks like:

  * `Module` instances: one per module under crates/hiker/src (the backends/
    directory counts as one module), with the `layer`/`front` intent below.
  * `imports` tuples: non-test `crate::x` / `hiker::x` references.
  * `pipeline` transitions: the stages each CLI command walks through, in call
    order, with helper calls (`load_checked`, `run_verify`) expanded inline.

Usage: python3 scripts/extract_hiker_facts.py > .hiker-cache/hiker-facts.json
Stdlib only. Output is deterministic so diffs stay readable.
"""

import json
import re
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parent.parent / "crates" / "hiker" / "src"

# Intent, not extracted: where each module sits in the pipeline. A module that
# appears here but not on disk (or the other way round) fails loudly below.
LAYERS = {
    "ast": (0, 1),
    "lexer": (1, 1),
    "parser": (2, 1),
    "checker": (3, 1),
    "eval": (3, 0),
    "facts": (3, 0),
    "verify": (4, 0),
    "backends": (4, 0),
    "skill": (4, 0),
    "init": (4, 0),
    "main": (5, 0),
}

# CLI entry points, and the call that moves the pipeline into each stage.
COMMANDS = ["cmd_check", "cmd_gen", "cmd_verify"]
STAGE_CALLS = [
    (re.compile(r"\bparser::parse\("), "ast"),
    (re.compile(r"\bchecker::check\("), "checked"),
    (re.compile(r"\.generate\("), "tests"),
    (re.compile(r"\bverify::verify\("), "verdict"),
]

MODULE_REF = re.compile(r"\b(?:crate|hiker)::(\w+)")
GROUPED_USE = re.compile(r"\buse (?:crate|hiker)::\{([^}]*)\}")


def non_test(text: str) -> str:
    """The file up to its `#[cfg(test)]` block (tests may import anything)."""
    return text.split("#[cfg(test)]", 1)[0]


def strip_comments(text: str) -> str:
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


def module_sources() -> dict[str, list[Path]]:
    """Module name -> its source files. lib.rs only declares modules."""
    mods: dict[str, list[Path]] = {}
    for path in sorted(SRC.glob("*.rs")):
        if path.stem != "lib":
            mods[path.stem] = [path]
    mods["backends"] = sorted((SRC / "backends").glob("*.rs"))
    return mods


def imports_of(name: str, files: list[Path], known: set[str]) -> set[str]:
    found: set[str] = set()
    for path in files:
        code = strip_comments(non_test(path.read_text(encoding="utf-8")))
        found.update(MODULE_REF.findall(code))
        for group in GROUPED_USE.findall(code):
            found.update(part.strip().split("::")[0] for part in group.split(","))
    return {m for m in found if m in known and m != name}


def fn_bodies(code: str) -> dict[str, tuple[int, list[str]]]:
    """Top-level `fn name(` -> (first line number, body lines), by brace depth."""
    lines = code.splitlines()
    bodies: dict[str, tuple[int, list[str]]] = {}
    i = 0
    while i < len(lines):
        match = re.match(r"\s*(?:pub\s+)?fn (\w+)\(", lines[i])
        if not match:
            i += 1
            continue
        start, depth, opened = i, 0, False
        while i < len(lines):
            depth += lines[i].count("{") - lines[i].count("}")
            opened = opened or "{" in lines[i]
            i += 1
            if opened and depth <= 0:
                break
        bodies[match.group(1)] = (start + 1, lines[start:i])
    return bodies


def stage_events(fn: str, bodies, seen=()) -> list[tuple[str, int]]:
    """Stages `fn` enters, in source order, following calls to other fns."""
    if fn not in bodies or fn in seen:
        return []
    first_line, body = bodies[fn]
    events: list[tuple[str, int]] = []
    for offset, line in enumerate(body[1:], start=1):
        hits = [(m.start(), stage) for rx, stage in STAGE_CALLS for m in rx.finditer(line)]
        hits += [
            (m.start(), m.group(1))
            for m in re.finditer(r"\b(\w+)\(", line)
            if m.group(1) in bodies and m.group(1) != fn
        ]
        for _, what in sorted(hits):
            if what in bodies:
                events += stage_events(what, bodies, seen + (fn,))
            else:
                events.append((what, first_line + offset))
    return events


def main() -> int:
    mods = module_sources()
    if set(mods) != set(LAYERS):
        print(
            f"error: modules on disk {sorted(mods)} != LAYERS {sorted(LAYERS)}; "
            "update LAYERS in this script",
            file=sys.stderr,
        )
        return 1

    known = set(mods)
    instances = [
        {"id": m, "fields": {"layer": LAYERS[m][0], "front": LAYERS[m][1]}}
        for m in sorted(mods)
    ]
    imports = sorted([a, b] for a in sorted(mods) for b in imports_of(a, mods[a], known))

    main_code = strip_comments(non_test((SRC / "main.rs").read_text(encoding="utf-8")))
    bodies = fn_bodies(main_code)
    transitions = []
    for cmd in COMMANDS:
        state = "source"
        for stage, line in stage_events(cmd, bodies):
            transitions.append(
                {"from": state, "to": stage, "at": f"crates/hiker/src/main.rs:{line} ({cmd})"}
            )
            state = stage

    facts = {
        "instances": {"Module": instances},
        "tuples": {"imports": imports},
        "transitions": {"pipeline": transitions},
    }
    json.dump(facts, sys.stdout, indent=2)
    print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
