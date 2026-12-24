#!/usr/bin/env python3
"""Which mutants to run again when some were missed (scripts/mutants-diff.sh).

A miss on a changed line can be an old one. To tell, the functions with a miss
are mutated whole, now and on the base. A "unit" is one function of one file,
written `file<TAB>function`, or `file<TAB>*` for a whole file: that is the
fallback for a mutant that the list of mutants gives no function for.
Functions of the same name in one file are one unit, on both sides.

    units   LIST MISSED               the units with a miss
    patterns LIST UNITS               a `--re` pattern for each of their mutants
    covered LIST UNITS MUTANTS        exit 0 when a run has tested all of them
    keep    LIST UNITS MISSED         the misses that are in the units
    todo    UNITS CACHE               the units with no base result yet
    split   LIST MISSED UNITS CACHE   keeps the base result of each unit
    cached  UNITS CACHE               what the base missed in the units

LIST is `cargo mutants --list --json`, MUTANTS the `mutants.json` of a run,
MISSED a `missed.txt`.
"""

import hashlib
import json
import os
import re
import sys

WHOLE = "*"


def load(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def lines(path):
    with open(path, encoding="utf-8") as handle:
        return [line for line in handle.read().split("\n") if line]


def function_of(mutant):
    return (mutant.get("function") or {}).get("function_name") or WHOLE


def read_units(path):
    return [tuple(line.split("\t", 1)) for line in lines(path)]


def in_units(mutant, units):
    file = mutant["file"]
    return (file, WHOLE) in units or (file, function_of(mutant)) in units


def cache_file(cache, unit):
    return os.path.join(cache, hashlib.sha256("\t".join(unit).encode()).hexdigest())


def units(listed, missed):
    by_name = {m["name"]: m for m in load(listed)}
    found = set()
    for name in lines(missed):
        mutant = by_name.get(name)
        file = mutant["file"] if mutant else name.split(":", 1)[0]
        function = function_of(mutant) if mutant else WHOLE
        if function == WHOLE:
            print(f"No function known for `{name}`: taking the whole of {file}.",
                  file=sys.stderr)
        found.add((file, function))
    whole = {file for file, function in found if function == WHOLE}
    for file, function in sorted(found):
        if function == WHOLE or file not in whole:
            print(f"{file}\t{function}")


def patterns(listed, units_path):
    wanted = set(read_units(units_path))
    for mutant in load(listed):
        if in_units(mutant, wanted):
            # Only what Rust's regex treats as special; it rejects other escapes.
            print("^" + re.sub(r"([\\.+*?()|\[\]{}^$])", r"\\\1", mutant["name"]) + "$")


def covered(listed, units_path, tested):
    wanted = set(read_units(units_path))
    names = {m["name"] for m in load(listed) if in_units(m, wanted)}
    sys.exit(0 if names <= {m["name"] for m in load(tested)} else 1)


def keep(listed, units_path, missed):
    wanted = set(read_units(units_path))
    names = {m["name"] for m in load(listed) if in_units(m, wanted)}
    for name in lines(missed):
        if name in names:
            print(name)


def todo(units_path, cache):
    for unit in read_units(units_path):
        if not os.path.exists(cache_file(cache, unit)):
            print("\t".join(unit))


def split(listed, missed, units_path, cache):
    by_name = {m["name"]: m for m in load(listed)}
    missed_names = lines(missed)
    for unit in read_units(units_path):
        own = [n for n in missed_names
               if n in by_name and in_units(by_name[n], {unit})]
        with open(cache_file(cache, unit), "w", encoding="utf-8") as handle:
            handle.write("".join(f"{n}\n" for n in own))


def cached(units_path, cache):
    for unit in read_units(units_path):
        if os.path.exists(cache_file(cache, unit)):
            sys.stdout.write("".join(f"{n}\n" for n in lines(cache_file(cache, unit))))


if __name__ == "__main__":
    commands = {f.__name__: f for f in (units, patterns, covered, keep, todo, split, cached)}
    if len(sys.argv) < 2 or sys.argv[1] not in commands:
        sys.exit(__doc__)
    commands[sys.argv[1]](*sys.argv[2:])
