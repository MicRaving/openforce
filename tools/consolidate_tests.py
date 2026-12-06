#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Consolidate a package's integration tests into one test binary (round 23, tests23).

Cargo links one test binary per top-level `tests/*.rs` file, and each of those links the
package's whole dependency graph. The workspace had 459 of them; link time dominated every
`cargo test` and every scenario build, and Defender checks every new exe. This tool writes
`<package>/tests/main.rs`, which declares each test file as a module of the package's one
`[[test]] name = "all"` target, and puts `autotests = false` plus the explicit targets in the
package's `Cargo.toml`.

A file keeps its own module, so its tests keep their names with the file stem in front
(`aggro_greyfell::<name>`); nothing inside a test file changes. The few files that own
process-global state or start the game keep a binary of their own (`OWN_BINARY` below); the
reason is in `xtask/src/testtargets.rs`, whose check `cargo xtask ci` runs.

Why `#[path]` and not a plain `mod foo;`: a module declared with `#[path]` keeps its own file's
directory as the child-module directory, so `mod common;` inside `tests/foo.rs` still finds
`tests/common/mod.rs` (a plain `mod foo;` from `tests/main.rs` would look in `tests/foo/`).
Verified against this toolchain.

Run after adding or removing a `tests/*.rs` file: `python tools/consolidate_tests.py`
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

HEADER = """\
// SPDX-License-Identifier: GPL-3.0-or-later
// A test file keeps its own `mod common;` (nothing inside a test file changed), so one helper file
// is compiled once per including module - the work the per-file binaries did before, and clippy's
// `duplicate_mod` names exactly that deliberate shape.
#![allow(clippy::duplicate_mod)]
//! This package's integration tests, as one test binary (round 23, `docs/TESTING.md`).
//!
//! Cargo links one binary per top-level `tests/*.rs` file, and every one of them links the
//! package's whole dependency graph. Each file below is a module of this one target, so its
//! tests are named `<file stem>::<name>` and nothing inside the file changes. `autotests =
//! false` and the `[[test]]` targets are in `Cargo.toml`.
//!
//! Regenerate with `python tools/consolidate_tests.py`; `cargo xtask ci` fails when a
//! `tests/*.rs` file is neither declared here nor its own `[[test]]` target.

"""

# A file that owns process-global state keeps its own binary, so its tests cannot run beside
# another file's in the same process. Keep this list identical to `xtask/src/testtargets.rs`.
OWN_BINARY = [
    "crates/sf-mod/tests/runtime.rs",  # sets OPENFORCE_MODS_ROOT for the process
    "crates/sf-scriptapi/tests/lua55_equivalence.rs",  # sets SFSA_SOURCE_DIR, LUA_FIXED_TIME
    "apps/openforce/tests/save_smoke.rs",  # starts five game processes (GPU) side by side
    "apps/openforce/tests/shell_smoke.rs",  # starts the game, one at a time (ONE_RUN)
    # `sf_render::hd_models::set_hd_models` / `set_gamedata_dir` and `face_head::set_provider`
    # are process-wide switches; a sibling test that flips one changes what this file loads
    # (round 23: object_anim loaded an HD crane, 568 vertices against the engine's 232 bones).
    "crates/sf-render/tests/cloth_collision.rs",  # also cloth::set_fixed_step
    "crates/sf-render/tests/cloth_hd.rs",
    "crates/sf-render/tests/face_head_hair.rs",
    "crates/sf-render/tests/face_head_hd_hair.rs",
    "crates/sf-render/tests/face_head_light.rs",
    "crates/sf-render/tests/face_head_seam.rs",
    "crates/sf-render/tests/object_anim.rs",
    "crates/sf-render/tests/object_hd.rs",
    # reads the process-wide fogveil::stats; a sibling that draws the veil changes its count
    "crates/sf-render/tests/water_reflection.rs",
    # `sf_mod::runtime`'s layer list is process-global: overhaul_variant installs a campaign
    # layer, and sample_nightfall asserts the whole plan list it then sees.
    "apps/openforce/tests/overhaul_variant.rs",
    "apps/openforce/tests/sample_nightfall.rs",
]


def members() -> list[Path]:
    """Every workspace member directory that has a Cargo.toml."""
    out = [ROOT / "xtask"]
    for parent in ("crates", "apps"):
        directory = ROOT / parent
        if directory.is_dir():
            out += sorted(d for d in directory.iterdir() if (d / "Cargo.toml").is_file())
    return out


def test_files(pkg: Path) -> list[str]:
    """The top-level `tests/*.rs` test file stems, sorted (without `main`, the target)."""
    tests = pkg / "tests"
    if not tests.is_dir():
        return []
    return sorted(p.stem for p in tests.glob("*.rs") if p.is_file() and p.stem != "main")


def test_targets(manifest: str) -> list[tuple[str, str]]:
    """The `[[test]]` `(name, path)` pairs of a manifest."""
    out = []
    for block in re.findall(r"^\[\[test\]\](.*?)(?=^\[|\Z)", manifest, re.M | re.S):
        name = re.search(r'^name\s*=\s*"([^"]+)"', block, re.M)
        path = re.search(r'^path\s*=\s*"([^"]+)"', block, re.M)
        if name and path:
            out.append((name.group(1), path.group(1)))
    return out


def package_section_end(lines: list[str]) -> int:
    """The index just past the `[package]` table's last line."""
    start = next((i for i, l in enumerate(lines) if l.strip() == "[package]"), None)
    if start is None:
        return 0
    end = start + 1
    while end < len(lines) and not lines[end].startswith("["):
        end += 1
    return end


def main() -> int:
    written = []
    for pkg in members():
        stems = test_files(pkg)
        if not stems:
            continue
        rel = pkg.relative_to(ROOT).as_posix()
        manifest_path = pkg / "Cargo.toml"
        manifest = manifest_path.read_text(encoding="utf-8")
        declared = dict(test_targets(manifest))
        # A file keeps its own binary because of a stated reason, not because an earlier run got
        # as far as declaring it.
        own = {
            Path(f).stem
            for f in OWN_BINARY
            if Path(f).parent == Path(rel) / "tests"
        }
        merged = [s for s in stems if s not in own]

        for stem in sorted(own):
            if f"{rel}/tests/{stem}.rs" not in OWN_BINARY:
                print(f"[tests] WARN {rel}/tests/{stem}.rs: own binary without a reason")
        for stem in merged:
            if f"{rel}/tests/{stem}.rs" in OWN_BINARY:
                print(f"[tests] WARN {rel}/tests/{stem}.rs: keeps a reason but is merged")

        if merged:
            body = "".join(f'#[path = "{s}.rs"]\nmod {s};\n' for s in merged)
            path = pkg / "tests" / "main.rs"
            have = path.read_text(encoding="utf-8") if path.is_file() else None
            if have != HEADER + body:
                path.write_text(HEADER + body, encoding="utf-8", newline="\n")
                written.append(f"{rel}/tests/main.rs")

        want_targets = ([("all", "tests/main.rs")] if merged else []) + [
            (s, f"tests/{s}.rs") for s in sorted(own)
        ]
        missing = [t for t in want_targets if declared.get(t[0]) != t[1]]
        autotests = "autotests = false" in manifest
        if not missing and autotests:
            continue
        lines = manifest.splitlines(keepends=True)
        if not autotests:
            lines.insert(
                package_section_end(lines),
                "autotests = false  # one test binary per package: tests/main.rs (round 23)\n\n",
            )
        text = "".join(lines).rstrip("\n")
        for name, path in missing:
            text += f'\n\n[[test]]\nname = "{name}"\npath = "{path}"'
        manifest_path.write_text(text + "\n", encoding="utf-8", newline="\n")
        written.append(f"{rel}/Cargo.toml")

    for w in written:
        print(f"[tests] wrote {w}")
    print(f"[tests] {len(written)} file(s) written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
