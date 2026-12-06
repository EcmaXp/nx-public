"""Run the nx lock skills checks with python -m lock.test_skills."""

from __future__ import annotations

import contextlib
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import httpx
from lock import skills

SKILL = skills.SKILLS["tsk-cli"]
LOCK, TOOL = SKILL.release_of
OTHER_TOOL = "github:example/other"
LOCKED_URL = (
    "https://raw.githubusercontent.com/smarzban/tsk/v0.14.1/skills/tsk-cli/SKILL.md"
)
UPSTREAM = (
    "# Skill\n\nfirst\nsecond\nthird\nupstream line\nfourth\nfifth\nsixth\n\nend\n"
)
PATCHED = UPSTREAM.replace("upstream line", "local line")
RETITLED = UPSTREAM.replace("# Skill", "# Skill, retitled")
REWRITTEN = UPSTREAM.replace("upstream line", "rewritten line")


def lock(tool: str = TOOL, version: str = "0.14.1", tag: str = "v0.14.1") -> str:
    return (
        f'[[tools."{tool}"]]\n'
        f'version = "{version}"\n'
        f'backend = "{tool}"\n'
        "\n"
        f'[tools."{tool}"."platforms.macos-arm64"]\n'
        'checksum = "sha256:0000"\n'
        f'url = "https://github.com/smarzban/tsk/releases/download/{tag}/tsk.tar.gz"\n'
    )


def keep_unformatted(flake: Path, dest: str) -> None:
    return None


def git(repo: Path, *args: str) -> str:
    return subprocess.run(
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
        text=True,
    ).stdout


class SkillsLockTest(unittest.TestCase):
    def upstream(self, text: str) -> tuple[httpx.Client, list[httpx.Request]]:
        requests: list[httpx.Request] = []

        def handler(request: httpx.Request) -> httpx.Response:
            requests.append(request)
            return httpx.Response(200, text=text)

        client = httpx.Client(transport=httpx.MockTransport(handler))
        self.addCleanup(client.close)
        return client, requests

    def flake_with_vendored_skill(self, locked: str | None = None) -> Path:
        assert SKILL.patch is not None
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        repo = Path(folder.name)
        git(repo, "init", "--quiet")
        for path in (LOCK, SKILL.dest, SKILL.patch):
            (repo / path).parent.mkdir(parents=True, exist_ok=True)
        (repo / LOCK).write_text(lock() if locked is None else locked)
        (repo / SKILL.dest).write_text(UPSTREAM)
        git(repo, "add", SKILL.dest)
        (repo / SKILL.dest).write_text(PATCHED)
        (repo / SKILL.patch).write_text(
            git(repo, "diff", "--src-prefix=a/", "--dst-prefix=b/", "--", SKILL.dest)
        )
        git(repo, "add", "--all")
        git(repo, "commit", "--quiet", "--no-verify", "-m", "vendor")
        return repo

    def refresh(
        self,
        repo: Path,
        client: httpx.Client,
        commit: bool = False,
        check: bool = False,
    ) -> str:
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            skills.refresh(repo, client, commit, check, format=keep_unformatted)
        return printed.getvalue()

    def assert_untouched(self, repo: Path) -> None:
        self.assertEqual((repo / SKILL.dest).read_text(), PATCHED)
        self.assertEqual(git(repo, "status", "--porcelain"), "")

    def test_the_skill_is_fetched_at_the_locked_tsk_release(self) -> None:
        repo = self.flake_with_vendored_skill()
        client, requests = self.upstream(UPSTREAM)

        vendored = skills.vendor(
            client, repo, "tsk-cli", SKILL, format=keep_unformatted
        )

        (request,) = requests
        self.assertEqual(str(request.url), LOCKED_URL)
        self.assertIn("/v0.14.1/", str(request.url))
        self.assertNotIn("/main/", str(request.url))
        self.assertEqual(vendored, PATCHED)

    def test_a_tool_locked_at_latest_stops_the_run(self) -> None:
        repo = self.flake_with_vendored_skill(lock(version="latest"))
        client, requests = self.upstream(UPSTREAM)

        with self.assertRaises(SystemExit) as raised:
            self.refresh(repo, client)

        self.assertEqual(
            str(raised.exception), f"{LOCK} locks {TOOL} at no fixed version: 'latest'"
        )
        self.assertEqual(requests, [])
        self.assert_untouched(repo)

    def test_a_lock_without_the_tool_stops_the_run(self) -> None:
        repo = self.flake_with_vendored_skill(lock(tool=OTHER_TOOL))
        client, requests = self.upstream(UPSTREAM)

        with self.assertRaises(SystemExit) as raised:
            self.refresh(repo, client)

        self.assertEqual(str(raised.exception), f"{LOCK} locks no {TOOL}")
        self.assertEqual(requests, [])
        self.assert_untouched(repo)

    def test_a_tool_locked_at_two_versions_stops_the_run(self) -> None:
        repo = self.flake_with_vendored_skill(
            lock() + "\n" + lock(version="0.14.0", tag="v0.14.0")
        )
        client, requests = self.upstream(UPSTREAM)

        with self.assertRaises(SystemExit) as raised:
            self.refresh(repo, client)

        self.assertEqual(
            str(raised.exception), f"{LOCK} locks more than one version of {TOOL}"
        )
        self.assertEqual(requests, [])
        self.assert_untouched(repo)

    def test_a_lock_whose_download_urls_name_another_tag_stops_the_run(self) -> None:
        repo = self.flake_with_vendored_skill(lock(tag="0.14.1"))
        client, requests = self.upstream(UPSTREAM)

        with self.assertRaises(SystemExit) as raised:
            self.refresh(repo, client)

        self.assertEqual(
            str(raised.exception),
            f"{LOCK}: no {TOOL} download url names the tag v0.14.1",
        )
        self.assertEqual(requests, [])
        self.assert_untouched(repo)

    def test_a_patch_that_no_longer_applies_restores_the_file(self) -> None:
        repo = self.flake_with_vendored_skill()
        client, _ = self.upstream(REWRITTEN)

        with self.assertRaises(SystemExit) as raised:
            self.refresh(repo, client)

        self.assertIn(
            f"tsk-cli: {SKILL.patch} no longer applies to upstream",
            str(raised.exception),
        )
        self.assert_untouched(repo)

    def test_check_reports_drift_without_writing(self) -> None:
        repo = self.flake_with_vendored_skill()
        client, _ = self.upstream(RETITLED)
        printed = io.StringIO()

        with (
            contextlib.redirect_stdout(printed),
            self.assertRaises(SystemExit) as raised,
        ):
            skills.refresh(repo, client, False, True, format=keep_unformatted)

        self.assertEqual(printed.getvalue(), "  tsk-cli: drift\n")
        self.assertIn("skills: drift in tsk-cli", str(raised.exception))
        self.assert_untouched(repo)

    def test_an_unchanged_skill_reports_no_changes(self) -> None:
        repo = self.flake_with_vendored_skill()
        client, _ = self.upstream(UPSTREAM)

        with mock.patch.object(skills, "commit_updated") as commit_updated:
            printed = self.refresh(repo, client, commit=True)

        self.assertEqual(printed, "  tsk-cli: no changes\nskills: no changes\n")
        commit_updated.assert_not_called()
        self.assert_untouched(repo)

    def test_an_earlier_refresh_left_uncommitted_is_still_committed(self) -> None:
        repo = self.flake_with_vendored_skill()
        (repo / SKILL.dest).write_text(PATCHED.replace("# Skill", "# Skill, retitled"))
        client, _ = self.upstream(RETITLED)

        with mock.patch.object(skills, "commit_updated") as commit_updated:
            printed = self.refresh(repo, client, commit=True)

        self.assertEqual(printed, "  tsk-cli: no changes (uncommitted)\n")
        commit_updated.assert_called_once_with(repo, ["tsk-cli"])


if __name__ == "__main__":
    unittest.main()
