"""Run the nx lock flake checks with python -m lock.test_flake."""

from __future__ import annotations

import contextlib
import io
import json
import os
import subprocess
import tempfile
import unittest
from collections.abc import Callable
from datetime import UTC, datetime
from pathlib import Path
from typing import Any
from unittest import mock

import httpx
from lock import flake

type Responder = Callable[[httpx.Request], httpx.Response]
type Runner = Callable[..., subprocess.CompletedProcess[Any]]

CUTOFF = datetime(2026, 11, 20, 12, 0, tzinfo=UTC)
PREFIX = "nixos/26.05/"
OLDER = "nixos-26.05.1000.aaaaaaaaaaaa"
AT_CUTOFF = "nixos-26.05.1200.bbbbbbbbbbbb"
NEWER = "nixos-26.05.1300.cccccccccccc"
AT_CUTOFF_REV = "bbbbbbbbbbbb" + "1" * 28
COMMIT = "0123456789abcdef0123456789abcdef01234567"
LOCKED = "fedcba9876543210fedcba9876543210fedcba98"
ROOT_LOCK = "flake.lock"
PIBOX_LOCK = "tools/pibox/flake.lock"
GH_TOKEN = ["gh", "auth", "token"]


def refuse(request: httpx.Request) -> httpx.Response:
    raise AssertionError(f"unexpected request: {request.url}")


def listing(releases: dict[str, str], continuation: str | None = None) -> str:
    contents = "".join(
        f"<Contents><Key>{PREFIX}{release}</Key>"
        f"<LastModified>{modified}</LastModified></Contents>"
        for release, modified in releases.items()
    )
    token = (
        f"<NextContinuationToken>{continuation}</NextContinuationToken>"
        if continuation
        else ""
    )
    return (
        '<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">'
        f"{contents}{token}</ListBucketResult>"
    )


def bucket(pages: dict[str | None, str], revisions: dict[str, str]) -> Responder:
    def respond(request: httpx.Request) -> httpx.Response:
        if request.url.path == "/":
            page = request.url.params.get("continuation-token")
            return httpx.Response(200, text=pages[page])
        release = request.url.path.removeprefix(f"/{PREFIX}")
        return httpx.Response(200, text=revisions[release])

    return respond


def github(owner: str, repo: str, **pin: str) -> dict[str, dict[str, str]]:
    return {"original": {"type": "github", "owner": owner, "repo": repo, **pin}}


def locked(rev: str) -> flake.Nodes:
    return {"system-manager": {"locked": {"rev": rev}}}


def lock_bytes(rev: str) -> bytes:
    return json.dumps({"nodes": locked(rev)}).encode()


def nix_exiting(returncode: int) -> tuple[Runner, list[list[str]]]:
    commands: list[list[str]] = []

    def run(command: list[str], **_: Any) -> subprocess.CompletedProcess[Any]:
        commands.append(command)
        return subprocess.CompletedProcess(command, returncode)

    return run, commands


def nix_relocking(lock: Path) -> tuple[Runner, list[list[str]]]:
    commands: list[list[str]] = []

    def run(command: list[str], **_: Any) -> subprocess.CompletedProcess[Any]:
        commands.append(command)
        if command[:3] == ["nix", "flake", "update"]:
            lock.write_bytes(lock_bytes(COMMIT))
        return subprocess.CompletedProcess(command, 0, stdout="")

    return run, commands


def git(repo: Path, *args: str) -> None:
    subprocess.run(
        [
            "git",
            "-C",
            str(repo),
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            *args,
        ],
        check=True,
        capture_output=True,
    )


class FlakeLockTest(unittest.TestCase):
    def client(self, respond: Responder) -> tuple[httpx.Client, list[httpx.Request]]:
        requests: list[httpx.Request] = []

        def handler(request: httpx.Request) -> httpx.Response:
            requests.append(request)
            return respond(request)

        client = httpx.Client(transport=httpx.MockTransport(handler))
        self.addCleanup(client.close)
        return client, requests

    def offline(self) -> httpx.Client:
        client, _ = self.client(refuse)
        return client

    def repo_with_committed_lock(self) -> Path:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        repo = Path(folder.name)
        git(repo, "init", "--quiet")
        (repo / "flake.lock").write_text("locked\n")
        git(repo, "add", "flake.lock")
        git(repo, "commit", "--quiet", "--no-verify", "-m", "lock")
        return repo

    def checkout_with_both_locks(self) -> Path:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        repo = Path(folder.name)
        git(repo, "init", "--quiet")
        for lock in (ROOT_LOCK, PIBOX_LOCK):
            (repo / lock).parent.mkdir(parents=True, exist_ok=True)
            (repo / lock).write_bytes(lock_bytes(LOCKED))
        git(repo, "add", ROOT_LOCK, PIBOX_LOCK)
        git(repo, "commit", "--quiet", "--no-verify", "-m", "locks")
        return repo

    def run_lock(
        self, repo: Path, relocked: str, *argv: str
    ) -> tuple[list[list[str]], str, mock.Mock]:
        run, commands = nix_relocking(repo / relocked)
        printed = io.StringIO()
        with (
            mock.patch.dict(os.environ, {"NH_FLAKE": str(repo)}),
            mock.patch.object(flake, "bump_mise") as bump_mise,
            contextlib.redirect_stdout(printed),
        ):
            flake.main([*argv, "--cooldown", "0"], run)
        return commands, printed.getvalue(), bump_mise

    def test_channel_prefix_maps_nixos_branches_and_rejects_others(self) -> None:
        self.assertEqual(flake.channel_prefix("nixos-26.05"), "nixos/26.05/")
        self.assertEqual(flake.channel_prefix("nixos-unstable"), "nixos/unstable/")
        self.assertEqual(
            flake.channel_prefix("nixos-26.05-small"), "nixos/26.05-small/"
        )
        self.assertEqual(
            flake.channel_prefix("nixos-unstable-small"), "nixos/unstable-small/"
        )
        for ref in (
            None,
            "",
            "nixpkgs-unstable",
            "release-26.05",
            "nixos-26.05-darwin",
            "nixos-26",
        ):
            with self.subTest(ref=ref):
                self.assertIsNone(flake.channel_prefix(ref))

    def test_channel_release_picks_the_newest_release_at_or_before_the_cutoff(
        self,
    ) -> None:
        channels, requests = self.client(
            bucket(
                {
                    None: listing({OLDER: "2026-11-10T08:00:00.000Z"}, "page-two"),
                    "page-two": listing(
                        {
                            AT_CUTOFF: "2026-11-20T12:00:00.000Z",
                            NEWER: "2026-11-20T12:00:01.000Z",
                        }
                    ),
                },
                {f"{AT_CUTOFF}/git-revision": AT_CUTOFF_REV},
            )
        )

        found = flake.channel_release(channels, PREFIX, CUTOFF)

        self.assertEqual(found, (AT_CUTOFF_REV, AT_CUTOFF))
        first_page, second_page, revision = requests
        self.assertEqual(
            dict(first_page.url.params),
            {
                "list-type": "2",
                "prefix": PREFIX,
                "delimiter": "/",
                "start-after": f"{PREFIX}nixos-25",
            },
        )
        self.assertEqual(
            dict(second_page.url.params),
            {
                "list-type": "2",
                "prefix": PREFIX,
                "delimiter": "/",
                "continuation-token": "page-two",
            },
        )
        self.assertEqual(
            str(revision.url),
            f"https://nix-releases.s3.amazonaws.com/{PREFIX}{AT_CUTOFF}/git-revision",
        )

    def test_channel_release_returns_nothing_when_every_release_is_newer(self) -> None:
        channels, requests = self.client(
            bucket({None: listing({NEWER: "2026-11-20T12:00:01.000Z"})}, {})
        )

        self.assertIsNone(flake.channel_release(channels, PREFIX, CUTOFF))
        self.assertEqual(len(requests), 1)

    def test_channel_release_rejects_a_revision_that_does_not_match_the_release_name(
        self,
    ) -> None:
        channels, _ = self.client(
            bucket(
                {None: listing({AT_CUTOFF: "2026-11-20T12:00:00.000Z"})},
                {f"{AT_CUTOFF}/git-revision": COMMIT},
            )
        )

        with self.assertRaises(SystemExit) as raised:
            flake.channel_release(channels, PREFIX, CUTOFF)

        self.assertEqual(
            str(raised.exception),
            f"unexpected revision {COMMIT!r} for channel release {PREFIX}{AT_CUTOFF}",
        )

    def test_resolve_skips_an_input_pinned_to_a_rev(self) -> None:
        nodes = {"utils": github("numtide", "flake-utils", rev=COMMIT)}

        resolved = flake.resolve(
            self.offline(), self.offline(), nodes, CUTOFF, "utils", "utils"
        )

        self.assertEqual(resolved, ("  utils -> pinned @ 0123456789ab, skipped", []))

    def test_resolve_skips_an_input_pinned_to_a_version_tag(self) -> None:
        nodes = {"utils": github("numtide", "flake-utils", ref="v1.2.3")}

        resolved = flake.resolve(
            self.offline(), self.offline(), nodes, CUTOFF, "utils", "utils"
        )

        self.assertEqual(resolved, ("  utils -> pinned @ v1.2.3, skipped", []))

    def test_resolve_pins_a_github_input_to_the_newest_commit_at_or_before_the_cutoff(
        self,
    ) -> None:
        client, requests = self.client(
            lambda request: httpx.Response(200, json=[{"sha": COMMIT}])
        )
        nodes = {
            "home-manager": github("nix-community", "home-manager", ref="release-26.05")
        }

        resolved = flake.resolve(
            client, self.offline(), nodes, CUTOFF, "home-manager", "home-manager"
        )

        self.assertEqual(
            resolved,
            (
                "  home-manager -> nix-community/home-manager @ 0123456789ab"
                " (release-26.05)",
                [
                    "--override-input",
                    "home-manager",
                    f"github:nix-community/home-manager/{COMMIT}",
                ],
            ),
        )
        (request,) = requests
        self.assertEqual(
            str(request.url.copy_with(query=None)),
            "https://api.github.com/repos/nix-community/home-manager/commits",
        )
        self.assertEqual(
            dict(request.url.params),
            {"until": "2026-11-20T12:00:00Z", "per_page": "1", "sha": "release-26.05"},
        )

    def test_resolve_pins_a_nixpkgs_channel_to_its_release(self) -> None:
        channels, _ = self.client(
            bucket(
                {None: listing({AT_CUTOFF: "2026-11-20T12:00:00.000Z"})},
                {f"{AT_CUTOFF}/git-revision": AT_CUTOFF_REV},
            )
        )
        nodes = {"nixpkgs": github("NixOS", "nixpkgs", ref="nixos-26.05")}

        resolved = flake.resolve(
            self.offline(), channels, nodes, CUTOFF, "nixpkgs", "nixpkgs"
        )

        self.assertEqual(
            resolved,
            (
                "  nixpkgs -> NixOS/nixpkgs @ bbbbbbbbbbbb"
                f" (nixos-26.05 release {AT_CUTOFF})",
                [
                    "--override-input",
                    "nixpkgs",
                    f"github:NixOS/nixpkgs/{AT_CUTOFF_REV}",
                ],
            ),
        )

    def test_resolve_keeps_the_locked_revision_when_no_commit_is_old_enough(
        self,
    ) -> None:
        client, _ = self.client(lambda request: httpx.Response(200, json=[]))
        nodes = {
            "home-manager": {
                **github("nix-community", "home-manager", ref="release-26.05"),
                "locked": {"rev": LOCKED},
            }
        }

        resolved = flake.resolve(
            client, self.offline(), nodes, CUTOFF, "home-manager", "home-manager"
        )

        self.assertEqual(
            resolved,
            (
                "  home-manager -> kept @ fedcba987654 (nothing older than the cutoff)",
                [
                    "--override-input",
                    "home-manager",
                    f"github:nix-community/home-manager/{LOCKED}",
                ],
            ),
        )

    def test_resolve_reports_a_tarball_input_as_exempt(self) -> None:
        nodes = {
            "bundle": {
                "original": {
                    "type": "tarball",
                    "url": "https://example.invalid/bundle.tar.gz",
                }
            }
        }

        resolved = flake.resolve(
            self.offline(), self.offline(), nodes, CUTOFF, "bundle", "bundle"
        )

        self.assertEqual(resolved, ("  bundle -> tarball, no cooldown", []))

    def test_changed_sees_a_lock_that_is_already_staged(self) -> None:
        repo = self.repo_with_committed_lock()
        (repo / "flake.lock").write_text("relocked\n")
        git(repo, "add", "flake.lock")

        self.assertTrue(flake.changed(repo, ["flake.lock"]))

    def test_changed_is_false_for_a_clean_lock(self) -> None:
        repo = self.repo_with_committed_lock()

        self.assertFalse(flake.changed(repo, ["flake.lock"]))

    def test_a_bump_of_system_manager_builds_the_patched_source(self) -> None:
        run, commands = nix_exiting(0)

        builds = flake.patched_source_builds(
            Path("/checkout"), locked(LOCKED), locked(COMMIT), run
        )

        self.assertTrue(builds)
        self.assertEqual(
            commands,
            [["nix", "build", "/checkout#system-manager-src", "--no-link"]],
        )

    def test_an_unchanged_system_manager_skips_the_build(self) -> None:
        run, commands = nix_exiting(1)

        builds = flake.patched_source_builds(
            Path("/checkout"), locked(LOCKED), locked(LOCKED), run
        )

        self.assertTrue(builds)
        self.assertEqual(commands, [])

    def test_a_patch_that_no_longer_applies_restores_flake_lock_and_stops(
        self,
    ) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        checkout = Path(folder.name)
        lock_before = lock_bytes(LOCKED)
        (checkout / "flake.lock").write_bytes(lock_bytes(COMMIT))
        run, commands = nix_exiting(1)

        with self.assertRaises(SystemExit) as raised:
            flake.require_patched_source(checkout, lock_before, run)

        self.assertEqual(
            str(raised.exception),
            f"flake: system-manager.patch no longer applies to {COMMIT};"
            " flake.lock restored,"
            " rebase modules/system-manager/system-manager.patch",
        )
        self.assertEqual((checkout / "flake.lock").read_bytes(), lock_before)
        self.assertEqual(
            commands,
            [["nix", "build", f"{checkout}#system-manager-src", "--no-link"]],
        )

    def test_a_bump_that_still_takes_the_patch_keeps_the_updated_lock(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        checkout = Path(folder.name)
        updated = lock_bytes(COMMIT)
        (checkout / "flake.lock").write_bytes(updated)
        run, _ = nix_exiting(0)

        flake.require_patched_source(checkout, lock_bytes(LOCKED), run)

        self.assertEqual((checkout / "flake.lock").read_bytes(), updated)

    def test_the_pibox_target_commits_only_its_own_lock(self) -> None:
        repo = self.checkout_with_both_locks()

        commands, _, _ = self.run_lock(
            repo, PIBOX_LOCK, "--target", "pibox", "--commit", "true"
        )

        token, update, (*commit, subject, committed) = commands
        self.assertEqual(token, GH_TOKEN)
        self.assertEqual(
            update, ["nix", "flake", "update", "--flake", str(repo / "tools/pibox")]
        )
        self.assertEqual(commit, ["nx", "git", "commit"])
        self.assertRegex(
            subject, r"^feat\(pibox\): update flake\.lock @ \d{4}-\d{2}-\d{2}$"
        )
        self.assertEqual(committed, PIBOX_LOCK)

    def test_the_pibox_target_skips_the_mise_bump_and_the_system_manager_build(
        self,
    ) -> None:
        repo = self.checkout_with_both_locks()

        commands, _, bump_mise = self.run_lock(
            repo, PIBOX_LOCK, "--target", "pibox", "--commit", "false"
        )

        bump_mise.assert_not_called()
        self.assertEqual(
            commands,
            [
                GH_TOKEN,
                ["nix", "flake", "update", "--flake", str(repo / "tools/pibox")],
            ],
        )

    def test_a_changed_pibox_lock_announces_the_machine_rebuild(self) -> None:
        repo = self.checkout_with_both_locks()

        _, printed, _ = self.run_lock(
            repo, PIBOX_LOCK, "--target", "pibox", "--commit", "false"
        )

        self.assertEqual(printed, "pibox: the next pibox launch rebuilds the machine\n")

    def test_the_root_target_is_the_default(self) -> None:
        repo = self.checkout_with_both_locks()

        commands, printed, bump_mise = self.run_lock(
            repo, ROOT_LOCK, "--commit", "true"
        )

        token, update, build, (*commit, subject, lock, mise) = commands
        bump_mise.assert_called_once()
        self.assertEqual(token, GH_TOKEN)
        self.assertEqual(update, ["nix", "flake", "update", "--flake", str(repo)])
        self.assertEqual(
            build, ["nix", "build", f"{repo}#system-manager-src", "--no-link"]
        )
        self.assertEqual(commit, ["nx", "git", "commit"])
        self.assertRegex(subject, r"^feat\(lock\): update @ \d{4}-\d{2}-\d{2}$")
        self.assertEqual([lock, mise], ["flake.lock", "packages/mise/default.nix"])
        self.assertEqual(printed, "")


if __name__ == "__main__":
    unittest.main()
