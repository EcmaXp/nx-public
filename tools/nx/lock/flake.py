# /// script
# requires-python = ">=3.14"
# dependencies = [
#   "httpx[socks]>=0.28",
#   "pydantic>=2",
# ]
# ///
"""Update flake.lock behind a cooldown and bump packages/mise to its latest release."""

from __future__ import annotations

import argparse
import base64
import json
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Any

import httpx
from pydantic import BaseModel

type Nodes = dict[str, Any]
type Resolution = tuple[str | None, list[str]]
type Runner = Callable[..., subprocess.CompletedProcess[Any]]

S3 = {"s3": "http://s3.amazonaws.com/doc/2006-03-01/"}
GITHUB_TIME = "%Y-%m-%dT%H:%M:%SZ"
LOCKED_PATHS = ["flake.lock", "packages/mise/default.nix"]
PATCHED_INPUT = "system-manager"
PATCHED_SOURCE = "system-manager-src"
PIBOX = "tools/pibox"


class Target(BaseModel, frozen=True):
    """One flake that nx lock updates: its lock folder, its commit, and the steps around it."""

    label: str
    lock_folder: Path
    commit_paths: list[str]
    subject: str
    bumps_mise: bool
    builds_patched_source: bool
    changed_notice: str | None = None


def target_settings(flake: Path, target: str) -> Target:
    """Return where a lock target keeps its lock and what a run of it does."""
    if target == "pibox":
        return Target(
            label="pibox",
            lock_folder=flake / PIBOX,
            commit_paths=[f"{PIBOX}/flake.lock"],
            subject="feat(pibox): update flake.lock",
            bumps_mise=False,
            builds_patched_source=False,
            changed_notice="pibox: the next pibox launch rebuilds the machine",
        )
    if target == "root":
        return Target(
            label="flake",
            lock_folder=flake,
            commit_paths=LOCKED_PATHS,
            subject="feat(lock): update",
            bumps_mise=True,
            builds_patched_source=True,
        )
    raise SystemExit(f"unknown lock target {target!r}")


def channel_prefix(ref: str | None) -> str | None:
    """Return the nix-releases folder of a nixos-* branch, or None for any other ref."""
    if match := re.fullmatch(r"nixos-(\d+\.\d+|unstable)(-small)?", ref or ""):
        return f"nixos/{match[1]}{match[2] or ''}/"
    return None


def channel_release(
    channels: httpx.Client, prefix: str, cutoff_time: datetime
) -> tuple[str, str] | None:
    """Return (revision, release name) of the newest channel release at or before the cutoff."""
    params = {
        "list-type": "2",
        "prefix": prefix,
        "delimiter": "/",
        "start-after": f"{prefix}nixos-{cutoff_time.year % 100 - 1}",
    }
    releases = []
    while True:
        resp = channels.get("https://nix-releases.s3.amazonaws.com/", params=params)
        resp.raise_for_status()
        listing = ET.fromstring(resp.text)
        for item in listing.iterfind("s3:Contents", S3):
            key = item.findtext("s3:Key", "", S3)
            released = datetime.fromisoformat(item.findtext("s3:LastModified", "", S3))
            if released <= cutoff_time:
                releases.append((released, key))
        token = listing.findtext("s3:NextContinuationToken", namespaces=S3)
        if not token:
            break
        params = {**params, "continuation-token": token}
        params.pop("start-after", None)
    if not releases:
        return None
    _, key = max(releases)
    resp = channels.get(f"https://nix-releases.s3.amazonaws.com/{key}/git-revision")
    resp.raise_for_status()
    rev = resp.text.strip()
    release = key.rsplit("/", 1)[-1]
    short = release.rsplit(".", 1)[-1]
    if not re.fullmatch(r"[0-9a-f]{40}", rev) or not rev.startswith(short):
        raise SystemExit(f"unexpected revision {rev!r} for channel release {key}")
    return rev, release


def resolve(
    client: httpx.Client,
    channels: httpx.Client,
    nodes: Nodes,
    cutoff_time: datetime,
    name: str,
    node: str | list[str],
) -> Resolution:
    """Return the report line and the --override-input arguments for one root input."""
    node_id = node[0] if isinstance(node, list) else node
    original = nodes[node_id].get("original", {})
    if (kind := original.get("type")) != "github":
        return f"  {name} -> {kind}, no cooldown", []
    if pinned := original.get("rev"):
        return f"  {name} -> pinned @ {pinned[:12]}, skipped", []
    if (tag := original.get("ref")) and re.fullmatch(r"v?\d[\d.]*", tag):
        return f"  {name} -> pinned @ {tag}, skipped", []
    owner, repo = original["owner"], original["repo"]
    branch = original.get("ref")
    if (owner, repo) == ("NixOS", "nixpkgs") and (prefix := channel_prefix(branch)):
        if found := channel_release(channels, prefix, cutoff_time):
            sha, release = found
            return (
                f"  {name} -> {owner}/{repo} @ {sha[:12]} ({branch} release {release})",
                ["--override-input", name, f"github:{owner}/{repo}/{sha}"],
            )
        print(
            f"  warn: no {branch} release <= cutoff for {name}; using the newest commit",
            file=sys.stderr,
        )
    params = {"until": cutoff_time.strftime(GITHUB_TIME), "per_page": 1}
    if branch:
        params["sha"] = branch
    url = f"https://api.github.com/repos/{owner}/{repo}/commits"
    resp = client.get(url, params=params)
    resp.raise_for_status()
    commits = resp.json()
    if not commits:
        locked_rev = nodes[node_id]["locked"]["rev"]
        return (
            f"  {name} -> kept @ {locked_rev[:12]} (nothing older than the cutoff)",
            ["--override-input", name, f"github:{owner}/{repo}/{locked_rev}"],
        )
    sha = commits[0]["sha"]
    return (
        f"  {name} -> {owner}/{repo} @ {sha[:12]} ({branch or 'default'})",
        ["--override-input", name, f"github:{owner}/{repo}/{sha}"],
    )


def collect_overrides(
    nodes: Nodes, cutoff_time: datetime, headers: dict[str, str]
) -> list[str]:
    """Resolve every root input in parallel, print each report line, and return the overrides."""
    print(
        "cooldown: pinning github inputs to newest commit <="
        f" {cutoff_time.strftime(GITHUB_TIME)}"
        " (nixpkgs channels: newest channel release)"
    )
    overrides = []
    inputs = nodes["root"]["inputs"].items()
    with (
        httpx.Client(headers=headers, timeout=30, follow_redirects=True) as client,
        httpx.Client(timeout=30, follow_redirects=True) as channels,
        ThreadPoolExecutor(max_workers=8) as pool,
    ):
        for line, override in pool.map(
            lambda item: resolve(client, channels, nodes, cutoff_time, *item), inputs
        ):
            if line:
                print(line)
            overrides += override
    return overrides


def version(tag: str) -> tuple[int, ...]:
    """Return the numeric parts of a release tag, for ordering."""
    return tuple(int(part) for part in re.findall(r"\d+", tag))


def bump_mise(flake: Path, headers: dict[str, str]) -> None:
    """Rewrite packages/mise/default.nix to the latest mise release and its asset hashes."""
    mise_nix = flake / "packages/mise/default.nix"
    mise_text = mise_nix.read_text()
    declared = re.search(r'version = "([^"]+)"', mise_text)
    if declared is None:
        raise SystemExit(f"no version in {mise_nix}")
    current = "v" + declared.group(1)
    resp = httpx.get(
        "https://api.github.com/repos/jdx/mise/releases",
        headers=headers,
        params={"per_page": 10},
        timeout=30,
        follow_redirects=True,
    )
    resp.raise_for_status()
    tags = [r["tag_name"] for r in resp.json() if not (r["draft"] or r["prerelease"])]
    newest = max(tags, key=version, default=None)
    if not newest or version(newest) <= version(current):
        print(f"  mise -> {current}, kept")
        return
    sums = httpx.get(
        f"https://github.com/jdx/mise/releases/download/{newest}/SHASUMS256.txt",
        timeout=30,
        follow_redirects=True,
    )
    sums.raise_for_status()
    digests = {
        name.removeprefix("./"): digest
        for digest, name in (
            line.split() for line in sums.text.splitlines() if line.strip()
        )
    }
    for asset, old in re.findall(
        r'name = "([^"]+)";\s*\n\s*hash = "([^"]+)";', mise_text
    ):
        digest = bytes.fromhex(digests[f"mise-{newest}-{asset}.tar.gz"])
        mise_text = mise_text.replace(
            old, "sha256-" + base64.b64encode(digest).decode()
        )
    mise_text = mise_text.replace(
        f'version = "{current.removeprefix("v")}"',
        f'version = "{newest.removeprefix("v")}"',
    )
    mise_nix.write_text(mise_text)
    print(f"  mise -> jdx/mise @ {newest} (was {current})")


def changed(flake: Path, paths: list[str]) -> bool:
    """Report whether any of the paths differs from HEAD, staged or not."""
    status = subprocess.run(
        ["git", "-C", str(flake), "status", "--porcelain", "--", *paths],
        capture_output=True,
        text=True,
        check=True,
    )
    return bool(status.stdout.strip())


def locked_rev(nodes: Nodes, name: str) -> str | None:
    """Return the locked revision of a lock node, or None when the node has none."""
    return nodes.get(name, {}).get("locked", {}).get("rev")


def patched_source_builds(
    flake: Path, old_nodes: Nodes, new_nodes: Nodes, run: Runner = subprocess.run
) -> bool:
    """Build the patched system-manager source when that input moved; False when it fails."""
    rev = locked_rev(new_nodes, PATCHED_INPUT)
    if rev is None or rev == locked_rev(old_nodes, PATCHED_INPUT):
        return True
    built = run(["nix", "build", f"{flake}#{PATCHED_SOURCE}", "--no-link"])
    return built.returncode == 0


def require_patched_source(
    flake: Path, lock_before: bytes, run: Runner = subprocess.run
) -> None:
    """Restore flake.lock and stop when the updated system-manager rejects the patch."""
    lock = flake / "flake.lock"
    old_nodes = json.loads(lock_before)["nodes"]
    new_nodes = json.loads(lock.read_bytes())["nodes"]
    if patched_source_builds(flake, old_nodes, new_nodes, run):
        return
    lock.write_bytes(lock_before)
    raise SystemExit(
        "flake: system-manager.patch no longer applies to"
        f" {locked_rev(new_nodes, PATCHED_INPUT)}; flake.lock restored,"
        " rebase modules/system-manager/system-manager.patch"
    )


def main(argv: list[str] | None = None, run: Runner = subprocess.run) -> None:
    """Run nx lock flake, or nx lock pibox with --target pibox."""
    parser = argparse.ArgumentParser(prog="nx lock flake", description=__doc__)
    parser.add_argument("--target", choices=["root", "pibox"], default="root")
    parser.add_argument("--commit", choices=["true", "false"], required=True)
    parser.add_argument("--cooldown", type=int, required=True, metavar="N")
    args = parser.parse_args(argv)

    flake = Path(os.environ["NH_FLAKE"])
    settings = target_settings(flake, args.target)
    should_commit = args.commit == "true"
    cooldown_days = args.cooldown

    token = run(["gh", "auth", "token"], capture_output=True, text=True).stdout.strip()

    cutoff_time = datetime.now(UTC) - timedelta(days=cooldown_days)
    lock_before = (settings.lock_folder / "flake.lock").read_bytes()
    nodes = json.loads(lock_before)["nodes"]
    headers = {"Accept": "application/vnd.github+json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"

    overrides = []
    if cooldown_days > 0:
        overrides = collect_overrides(nodes, cutoff_time, headers)

    if settings.bumps_mise:
        bump_mise(flake, headers)

    env = dict(os.environ)
    if token:
        env["NIX_CONFIG"] = f"access-tokens = github.com={token}"
    run(
        ["nix", "flake", "update", *overrides, "--flake", str(settings.lock_folder)],
        env=env,
        check=True,
    )
    if settings.builds_patched_source:
        require_patched_source(flake, lock_before, run)

    is_changed = changed(flake, settings.commit_paths)
    if is_changed and settings.changed_notice:
        print(settings.changed_notice)
    if should_commit:
        if not is_changed:
            print(f"{settings.label}: no changes")
        else:
            date = datetime.now().strftime("%Y-%m-%d")
            run(
                [
                    "nx",
                    "git",
                    "commit",
                    f"{settings.subject} @ {date}",
                    *settings.commit_paths,
                ],
                check=True,
            )


if __name__ == "__main__":
    main()
