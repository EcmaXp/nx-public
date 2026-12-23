# /// script
# requires-python = ">=3.14"
# dependencies = [
#   "httpx>=0.28",
#   "pydantic>=2",
# ]
# ///
"""Re-vendor upstream agent skills at the release their tool is locked to."""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tomllib
from collections.abc import Callable
from datetime import datetime
from pathlib import Path

import httpx
from pydantic import BaseModel

type Formatter = Callable[[Path, str], None]

PLUGIN = "modules/home/programs/claude/code/plugins/nx/skills"


class Skill(BaseModel, frozen=True):
    """One vendored skill: its upstream file, its copy here, and the lock that pins its release."""

    repo: str
    path: str
    dest: str
    patch: str | None = None
    release_of: tuple[str, str]


SKILLS = {
    "tsk-cli": Skill(
        repo="smarzban/tsk",
        path="skills/tsk-cli/SKILL.md",
        dest=f"{PLUGIN}/tsk-cli/SKILL.md",
        patch="modules/home/programs/tsk/tsk-cli-skill.patch",
        release_of=("modules/home/packages/desktop/tools.lock", "github:smarzban/tsk"),
    ),
}


def locked_ref(flake: Path, skill: Skill) -> str:
    """Return the release tag of the one tool version that the skill's lock pins."""
    lock, tool = skill.release_of
    entries = tomllib.loads((flake / lock).read_text()).get("tools", {}).get(tool, [])
    if not entries:
        raise SystemExit(f"{lock} locks no {tool}")
    versions = {entry.get("version") for entry in entries}
    if len(versions) != 1:
        raise SystemExit(f"{lock} locks more than one version of {tool}")
    version = versions.pop()
    if not isinstance(version, str) or not version or version == "latest":
        raise SystemExit(f"{lock} locks {tool} at no fixed version: {version!r}")
    tag = f"v{version}"
    urls = [
        platform["url"]
        for entry in entries
        for platform in entry.values()
        if isinstance(platform, dict) and isinstance(platform.get("url"), str)
    ]
    if not any(f"/download/{tag}/" in url for url in urls):
        raise SystemExit(f"{lock}: no {tool} download url names the tag {tag}")
    return tag


def source_url(skill: Skill, ref: str) -> str:
    """Return the raw upstream URL of the skill file at a ref."""
    return f"https://raw.githubusercontent.com/{skill.repo}/{ref}/{skill.path}"


def run_treefmt(flake: Path, dest: str) -> None:
    """Format one vendored file with the flake's treefmt."""
    subprocess.run(["treefmt", "--quiet", dest], cwd=flake, check=True)


def vendor(
    client: httpx.Client,
    flake: Path,
    name: str,
    skill: Skill,
    format: Formatter = run_treefmt,
) -> str:
    """Write the skill at its locked release, format it, apply its patch, and return the text."""
    dest = flake / skill.dest
    resp = client.get(source_url(skill, locked_ref(flake, skill)))
    resp.raise_for_status()
    dest.write_text(resp.text)
    format(flake, skill.dest)
    if patch := skill.patch:
        applies = subprocess.run(
            ["git", "apply", "--check", patch],
            cwd=flake,
            capture_output=True,
            text=True,
        )
        if applies.returncode:
            sys.exit(
                f"  {name}: {patch} no longer applies to upstream; regenerate it\n"
                f"{applies.stderr.strip()}"
            )
        subprocess.run(["git", "apply", patch], cwd=flake, check=True)
    return dest.read_text()


def restore(dest: Path, text: str | None) -> None:
    """Put the file back to the text it held, or remove it when it did not exist."""
    if text is None:
        dest.unlink(missing_ok=True)
    else:
        dest.write_text(text)


def commit_updated(flake: Path, names: list[str]) -> None:
    """Print the diff of the updated skills, then commit them."""
    dests = [SKILLS[name].dest for name in names]
    sys.stdout.flush()
    subprocess.run(["git", "--no-pager", "diff", "--", *dests], cwd=flake, check=True)
    date = datetime.now().strftime("%Y-%m-%d")
    subject = f"{names[0]} skill" if len(names) == 1 else "agent skills"
    subprocess.run(
        ["nx", "git", "commit", f"feat(claude): update {subject} @ {date}", *dests],
        check=True,
    )


def refresh(
    flake: Path,
    client: httpx.Client,
    commit: bool,
    check: bool,
    format: Formatter = run_treefmt,
) -> None:
    """Re-vendor every skill; check only reports drift and leaves each file as it was."""
    updated = []
    drifted = []
    for name, skill in SKILLS.items():
        dest = flake / skill.dest
        dest.parent.mkdir(parents=True, exist_ok=True)
        before = dest.read_text() if dest.exists() else None

        try:
            after = vendor(client, flake, name, skill, format)
        except BaseException:
            restore(dest, before)
            raise
        if check:
            restore(dest, before)
            print(f"  {name}: " + ("ok" if after == before else "drift"))
            if after != before:
                drifted.append(name)
            continue

        differs_from_head = subprocess.run(
            ["git", "-C", str(flake), "status", "--porcelain", "--", skill.dest],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
        if after != before:
            print(f"  {name}: updated")
        else:
            print(
                f"  {name}: no changes"
                + (" (uncommitted)" if differs_from_head else "")
            )
        if differs_from_head:
            updated.append(name)

    if check:
        if drifted:
            sys.exit(
                f"skills: drift in {', '.join(drifted)}; run `nx lock skills`,"
                " or regenerate the patch if the vendored copy was edited on purpose"
            )
        print("skills: ok")
    elif not updated:
        print("skills: no changes")
    elif commit:
        commit_updated(flake, updated)


def main(argv: list[str] | None = None) -> None:
    """Run nx lock skills."""
    parser = argparse.ArgumentParser(prog="nx lock skills", description=__doc__)
    parser.add_argument("--commit", choices=["true", "false"], required=True)
    parser.add_argument("--check", choices=["true", "false"], required=True)
    args = parser.parse_args(argv)

    flake = Path(os.environ["NH_FLAKE"])
    with httpx.Client(timeout=30, follow_redirects=True) as client:
        refresh(flake, client, args.commit == "true", args.check == "true")


if __name__ == "__main__":
    main()
