#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = [
#     "brotli>=1.1",
#     "fonttools[woff]>=4.55",
#     "httpx>=0.27",
#     "pydantic>=2.9",
#     "typer>=0.12",
#     "toon-format>=1.1",
# ]
# ///
"""Run the collie_patches self-checks with uv run --script test_collie_patches.py."""

from __future__ import annotations

import io
import os
import stat
import subprocess
import tempfile
from collections.abc import Callable, Iterator
from contextlib import contextmanager, redirect_stdout
from pathlib import Path
from unittest.mock import patch

import collie_patches as cp

REGISTRY = "bridge/mux/registry.ts"
REGISTRY_V1 = 'a\nb\nconst MUX_ADAPTERS = ["tmux", "rex"];\nc\n'
ADAPTER_V1 = 'a\nb\nexport const census = "poll";\nc\n'
ADAPTER_PERF = 'a\nb\nexport const census = "script";\nc\n'
MOVED_ADAPTER = 'a\nB\nexport const census = "stream";\nc\n'
REX_SCRIPT = "bridge/mux/rex/script.ts"
INDEX_CSS = "web/src/index.css"
APP_TS = "web/src/app.ts"
APP_V1 = 'a\nb\nconst mode = "upstream";\nc\n'
APP_PATCHED = 'a\nb\nconst mode = "local";\nc\n'
APP_MOVED = 'a\nb\nconst mode = "moved";\nc\n'
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": os.devnull,
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "t",
    "GIT_AUTHOR_EMAIL": "user@example.com",
    "GIT_COMMITTER_NAME": "t",
    "GIT_COMMITTER_EMAIL": "user@example.com",
}


def sh(cwd: Path, *argv: str) -> str:
    return subprocess.run(
        argv, cwd=cwd, check=True, capture_output=True, text=True
    ).stdout


def commit_release(
    src: Path, version: str, files: dict[str, str | None], annotated: bool = False
) -> None:
    for rel, text in files.items():
        if text is None:
            (src / rel).unlink()
            continue
        (src / rel).parent.mkdir(parents=True, exist_ok=True)
        (src / rel).write_text(text)
    (src / "herdr-plugin.toml").write_text(f'version = "{version}"\n')
    sh(src, "git", "add", "-A")
    sh(src, "git", "commit", "-qm", version)
    if annotated:
        sh(src, "git", "tag", "-a", "-m", version, f"v{version}")
    else:
        sh(src, "git", "tag", f"v{version}")


@contextmanager
def collie(next_release: dict[str, str | None]) -> Iterator[Path]:
    """A checkout on v1.0.0 whose origin also has v1.0.1, with rex-perf.patch recorded against v1.0.0."""
    with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, GIT_ENV):
        root = Path(tmp)
        src = root / "src"
        src.mkdir()
        sh(src, "git", "init", "-q", "-b", "main")
        commit_release(src, "1.0.0", {REGISTRY: REGISTRY_V1, cp.REX_MARKER: ADAPTER_V1})
        (src / cp.REX_MARKER).write_text(ADAPTER_PERF)
        (src / REX_SCRIPT).write_text("export {};\n")
        sh(src, "git", "add", "-A")
        rex_patch = root / "rex-perf.patch"
        rex_patch.write_text(sh(src, "git", "diff", "--cached", "HEAD"))
        sh(src, "git", "reset", "-q", "--hard", "v1.0.0")
        commit_release(src, "1.0.1", next_release)
        sh(root, "git", "clone", "-q", "--bare", str(src), "origin.git")
        checkout = root / "checkout"
        sh(root, "git", "clone", "-q", str(root / "origin.git"), str(checkout))
        sh(checkout, "git", "checkout", "-q", "--detach", "v1.0.0")
        with (
            patch.object(cp, "checkout_dir", lambda: checkout),
            patch.object(cp, "BACKUP_DIR", root / "backup"),
            patch.object(cp, "REX_PATCH", rex_patch),
        ):
            yield checkout


@contextmanager
def web_checkout(upstream_app: str | None = None) -> Iterator[Path]:
    """A checkout with web.patch recorded against v1.0.0, moved to a v1.0.1 that rewrites app.ts when given."""
    with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, GIT_ENV):
        root = Path(tmp)
        checkout = root / "checkout"
        checkout.mkdir()
        sh(checkout, "git", "init", "-q", "-b", "main")
        commit_release(checkout, "1.0.0", {INDEX_CSS: "body {}\n", APP_TS: APP_V1})
        (checkout / INDEX_CSS).write_text(
            "body {}\n" + "".join(f"{marker}\n" for marker in cp.APPLIED_MARKERS)
        )
        (checkout / APP_TS).write_text(APP_PATCHED)
        web_patch = root / "web.patch"
        web_patch.write_text(sh(checkout, "git", "diff", "HEAD"))
        sh(checkout, "git", "reset", "-q", "--hard", "v1.0.0")
        if upstream_app is not None:
            commit_release(checkout, "1.0.1", {APP_TS: upstream_app})
        with (
            patch.object(cp, "checkout_dir", lambda: checkout),
            patch.object(cp, "PATCH", web_patch),
        ):
            yield checkout


@contextmanager
def updater(on_run: Callable[[], None] = lambda: None) -> Iterator[list[list[str]]]:
    """Stand in for `bun run cli/main.ts update`, leaving every other subprocess real."""
    calls: list[list[str]] = []
    real = subprocess.run

    def fake(argv, *args, **kwargs):
        if argv[0] != "bun":
            return real(argv, *args, **kwargs)
        calls.append(list(argv))
        on_run()
        return subprocess.CompletedProcess(argv, 0)

    with patch.object(cp.subprocess, "run", side_effect=fake):
        yield calls


def update_error(
    apply_all: Callable[..., dict[str, str]], major: bool = False
) -> str | None:
    with patch.object(cp, "apply_all", apply_all), redirect_stdout(io.StringIO()):
        try:
            cp.update(major=major, to_tag=None, force=False, test=False)
        except cp.Fail as exc:
            return str(exc)
    return None


def applied(*_args, **_kwargs) -> dict[str, str]:
    return {"patch": "clean"}


def failing_apply(*_args, **_kwargs) -> dict[str, str]:
    raise cp.Fail("Collie's own tests rejected the result")


def update_runs_collies_updater_and_reaches_apply() -> None:
    apply_calls: list[int] = []

    def recording_apply(*_args, **_kwargs) -> dict[str, str]:
        apply_calls.append(1)
        return applied()

    with collie({"README": "1.0.1\n"}), updater() as calls:
        error = update_error(recording_apply)
        assert error is None, error
        assert len(calls) == 1, calls
        assert apply_calls == [1], apply_calls


def a_failure_after_the_updater_moved_names_the_command_back_to_the_previous_release() -> (
    None
):
    with collie({"README": "1.0.1\n"}) as checkout:
        with updater(
            lambda: sh(checkout, "git", "checkout", "-q", "--detach", "v1.0.1")
        ):
            error = update_error(failing_apply)
        assert error is not None, "update reported success"
        assert "update --to-tag v1.0.0 --downgrade" in error, error
        assert "collie_patches.py apply" in error, error
        assert "best effort" in error, error
        assert str(cp.BACKUP_DIR) in error, error


def a_failure_after_a_major_crossing_offers_no_downgrade() -> None:
    with collie({"README": "1.0.1\n"}) as checkout:
        with updater(
            lambda: sh(checkout, "git", "checkout", "-q", "--detach", "v1.0.1")
        ):
            error = update_error(failing_apply, major=True)
        assert error is not None, "update reported success"
        assert "--downgrade" not in error, error


def update_stops_before_collies_updater_when_rex_perf_misses_the_target_release() -> (
    None
):
    with collie({cp.REX_MARKER: MOVED_ADAPTER}) as checkout, updater() as calls:
        head = sh(checkout, "git", "rev-parse", "HEAD")
        error = update_error(applied)
        assert error is not None and "does not apply to v1.0.1" in error, error
        assert "capture-rex --base v1.0.1" in error, error
        assert calls == [], f"Collie's updater ran: {calls}"
        assert sh(checkout, "git", "rev-parse", "HEAD") == head


def update_refuses_a_target_release_without_upstreams_rex_adapter() -> None:
    with collie({cp.REX_MARKER: None}), updater() as calls:
        error = update_error(applied)
        assert error is not None and f"does not track {cp.REX_MARKER}" in error, error
        assert calls == [], f"Collie's updater ran: {calls}"


def update_on_the_newest_release_still_checks_and_reaches_apply() -> None:
    apply_calls: list[int] = []

    def recording_apply(*_args, **_kwargs) -> dict[str, str]:
        apply_calls.append(1)
        return applied()

    with collie({"README": "1.0.1\n"}) as checkout, updater() as calls:
        sh(checkout, "git", "checkout", "-q", "--detach", "v1.0.1")
        assert cp.update_target(checkout, False, None) == "v1.0.1"
        error = update_error(recording_apply)
        assert error is None, error
        assert len(calls) == 1, calls
        assert apply_calls == [1], apply_calls


def the_update_target_is_the_newest_release_of_the_installed_major_or_the_next_with_major() -> (
    None
):
    with collie({"README": "1.0.1\n"}) as checkout:
        src = checkout.parent / "src"
        commit_release(src, "1.2.0", {}, annotated=True)
        commit_release(src, "1.3.0-beta.1", {})
        commit_release(src, "2.0.0", {})
        commit_release(src, "2.1.0", {}, annotated=True)
        commit_release(src, "3.0.0", {})
        sh(src, "git", "push", "-q", "--tags", str(checkout.parent / "origin.git"))
        assert cp.update_target(checkout, False, None) == "v1.2.0"
        assert cp.update_target(checkout, True, None) == "v2.1.0"
        assert cp.update_target(checkout, False, "v1.0.1") == "v1.0.1"
        assert cp.update_target(checkout, False, "1.0.1") == "v1.0.1"


def a_github_origin_reads_tags_over_anonymous_https() -> None:
    anonymous = "https::https://github.com/AltanS/collie.git"
    for url in (
        "git@github.com:AltanS/collie.git",
        "https://github.com/AltanS/collie",
        "ssh://git@github.com/AltanS/collie.git/",
        "https://www.GitHub.com/AltanS/collie.git\n",
    ):
        assert cp.anonymous_tag_url(url) == anonymous, url
    for url in (
        "/srv/origin.git",
        "https://gitlab.com/AltanS/collie.git",
        "https://github.com/AltanS",
        "",
    ):
        assert cp.anonymous_tag_url(url) is None, url


def an_outside_update_that_kept_the_created_files_does_not_block_update() -> None:
    with collie({"README": "1.0.1\n"}) as checkout, updater() as calls:
        sh(checkout, "git", "apply", str(cp.REX_PATCH))
        sh(checkout, "git", "checkout", "--", ".")
        assert (checkout / REX_SCRIPT).is_file()
        error = update_error(applied)
        assert error is None, error
        assert len(calls) == 1, calls


def apply_rex_sets_aside_a_stale_created_file_and_applies_once() -> None:
    with collie({"README": "1.0.1\n"}) as checkout:
        (checkout / REX_SCRIPT).write_text("stale\n")
        assert cp.apply_rex(checkout) == "applied (set aside 1 stale files)"
        assert (checkout / cp.REX_MARKER).read_text() == ADAPTER_PERF
        assert (checkout / REX_SCRIPT).read_text() == "export {};\n"
        assert list(cp.BACKUP_DIR.glob(f"rex-perf-untracked-*/{REX_SCRIPT}"))
        assert cp.apply_rex(checkout) == "already-applied"


def apply_rex_refuses_a_release_without_upstreams_rex_adapter() -> None:
    with collie({cp.REX_MARKER: None}) as checkout:
        sh(checkout, "git", "checkout", "-q", "--detach", "v1.0.1")
        try:
            cp.apply_rex(checkout)
        except cp.Fail as exc:
            assert f"does not track {cp.REX_MARKER}" in str(exc), exc
        else:
            raise AssertionError("apply_rex applied over a release without the adapter")
        assert not (checkout / REX_SCRIPT).exists()


def capture_rex_records_against_the_given_base() -> None:
    with collie({cp.REX_MARKER: MOVED_ADAPTER}) as checkout:
        src = checkout.parent / "src"
        sh(src, "git", "checkout", "-q", "-b", cp.REX_BRANCH, "v1.0.1")
        (src / cp.REX_MARKER).write_text(MOVED_ADAPTER.replace('"stream"', '"script"'))
        (src / REX_SCRIPT).write_text("export {};\n")
        (src / "bridge/mux/rex/script.test.ts").write_text("test();\n")
        (src / "README").write_text("local\n")
        sh(src, "git", "add", "-A")
        sh(src, "git", "commit", "-qm", "rex-perf")
        with patch.object(cp, "REX_SOURCE", src), redirect_stdout(io.StringIO()):
            cp.capture_rex(base="v1.0.1")
        recorded = cp.REX_PATCH.read_text()
        assert "b/bridge/mux/rex/script.test.ts" in recorded, recorded
        assert "b/README" not in recorded, recorded
        cp.check_rex_patch(checkout, "v1.0.1")


def capture_rex_refuses_an_empty_diff() -> None:
    with collie({"README": "1.0.1\n"}) as checkout:
        src = checkout.parent / "src"
        sh(src, "git", "checkout", "-q", "-b", cp.REX_BRANCH, "v1.0.1")
        (src / "README").write_text("local\n")
        sh(src, "git", "commit", "-qam", "outside bridge")
        before = cp.REX_PATCH.read_text()
        with patch.object(cp, "REX_SOURCE", src), redirect_stdout(io.StringIO()):
            try:
                cp.capture_rex(base="v1.0.1")
            except cp.Fail as exc:
                assert "nothing to record" in str(exc), exc
            else:
                raise AssertionError("capture-rex recorded an empty patch")
        assert cp.REX_PATCH.read_text() == before


def rex_tests_run_one_file_per_call_in_a_fresh_private_tmpdir() -> None:
    seen: list[tuple[list[str], Path, int, int, Path | None, float | None]] = []

    def fake_run(argv, cwd=None, env=None, timeout=None):
        tmp = Path(env["TMPDIR"])
        info = tmp.stat()
        seen.append(
            (list(argv), tmp, stat.S_IMODE(info.st_mode), info.st_uid, cwd, timeout)
        )
        return subprocess.CompletedProcess(argv, 0, "", "")

    with (
        tempfile.TemporaryDirectory() as parent,
        patch.object(cp, "SHORT_TMP_PARENT", parent),
        patch.object(cp, "run", fake_run),
    ):
        cp.run_rex_tests(Path(parent))
    assert [argv for argv, *_ in seen] == [
        ["bun", "test", f"./{rel}"] for rel in cp.REX_TESTS
    ], seen
    assert all(rel.endswith(".test.ts") for rel in cp.REX_TESTS), cp.REX_TESTS
    assert not any(
        rel.endswith(("exec.test.ts", "conformance.test.ts")) for rel in cp.REX_TESTS
    ), cp.REX_TESTS
    dirs = [tmp for _, tmp, *_ in seen]
    assert len(set(dirs)) == len(dirs), "two test files shared a TMPDIR"
    assert all(tmp.parent == Path(parent) for tmp in dirs), dirs
    assert all(mode == 0o700 for _, _, mode, *_ in seen), seen
    assert all(uid == os.getuid() for _, _, _, uid, *_ in seen), seen
    assert all(cwd == Path(parent) for *_, cwd, _ in seen), seen
    assert all(timeout == cp.REX_TEST_TIMEOUT for *_, timeout in seen), seen
    assert not any(tmp.exists() for tmp in dirs), "a test TMPDIR outlived its run"


def a_hanging_rex_test_file_fails_with_its_name() -> None:
    hung = cp.REX_TESTS[1]

    def fake_run(argv, cwd=None, env=None, timeout=None):
        if argv[-1] == f"./{hung}":
            raise subprocess.TimeoutExpired(argv, timeout)
        return subprocess.CompletedProcess(argv, 0, "", "")

    with (
        tempfile.TemporaryDirectory() as parent,
        patch.object(cp, "SHORT_TMP_PARENT", parent),
        patch.object(cp, "run", fake_run),
    ):
        try:
            cp.run_rex_tests(Path(parent))
        except cp.Fail as exc:
            assert hung in str(exc) and "did not finish" in str(exc), exc
        else:
            raise AssertionError("a hanging test file passed")


def a_conflicting_web_patch_is_not_reported_as_applied_on_the_next_run() -> None:
    with web_checkout(upstream_app=APP_MOVED) as checkout:
        try:
            first = cp.apply_patch(checkout)
        except cp.Fail:
            pass
        else:
            raise AssertionError(f"a conflicting patch applied as {first}")
        try:
            second = cp.apply_patch(checkout)
        except cp.Fail as exc:
            assert APP_TS in str(exc), exc
            assert f"reset -q -- {' '.join(cp.PATCHED_PATHS)}" in str(exc), exc
        else:
            raise AssertionError(f"the conflicted checkout was reported as {second}")
        assert "<<<<<<<" in (checkout / APP_TS).read_text()


def a_cleanly_applied_web_patch_is_reported_as_applied() -> None:
    with web_checkout() as checkout:
        assert cp.apply_patch(checkout) == "3way"
        assert (checkout / APP_TS).read_text() == APP_PATCHED
        assert cp.apply_patch(checkout) == "already-applied"


INSTALLED_BINARY = b"collie as installed"
STORE_ICU_LINKAGE = (
    "bin/collie:\n"
    "\t/nix/store/abc-ICU-76142.3.1.1/lib/libicucore.A.dylib (compatibility version 1.0.0)\n"
)


@contextmanager
def signing_checkout(
    otool_stdout: str, signed: bool, failing: tuple[str, ...] = ()
) -> Iterator[tuple[Path, list[list[str]]]]:
    calls: list[list[str]] = []

    def fake_run(argv, cwd=None, env=None, timeout=None):
        calls.append(list(argv))
        if failing and tuple(argv[: len(failing)]) == failing:
            return subprocess.CompletedProcess(argv, 1, "", "refused")
        if argv[0] == "otool":
            return subprocess.CompletedProcess(argv, 0, otool_stdout, "")
        if argv[:2] == ["codesign", "-v"]:
            return subprocess.CompletedProcess(argv, 0 if signed else 1, "", "")
        if argv[0] in ("install_name_tool", "codesign"):
            with Path(argv[-1]).open("ab") as rewritten:
                rewritten.write(f" + {argv[0]}".encode())
        return subprocess.CompletedProcess(argv, 0, "", "")

    with (
        tempfile.TemporaryDirectory() as checkout,
        patch.object(cp, "run", fake_run),
        patch.object(cp.sys, "platform", "darwin"),
    ):
        binary = Path(checkout) / "bin/collie"
        binary.parent.mkdir()
        binary.write_bytes(INSTALLED_BINARY)
        yield Path(checkout), calls


def names_the_binary(arg: str) -> bool:
    path = Path(arg)
    return path.parent.name == "bin" and path.name in ("collie", ".collie.resign")


def signing_calls(otool_stdout: str, signed: bool) -> tuple[str, list[list[str]]]:
    with signing_checkout(otool_stdout, signed) as (checkout, calls):
        result = cp.resign_binary(checkout)
    return result, [
        ["collie" if names_the_binary(a) else a for a in argv] for argv in calls
    ]


def bin_after_a_failed_resign(
    signed: bool, failing: tuple[str, ...] = ()
) -> dict[str, bytes]:
    with signing_checkout(STORE_ICU_LINKAGE, signed, failing) as (checkout, _calls):
        try:
            cp.resign_binary(checkout)
        except cp.Fail:
            return {p.name: p.read_bytes() for p in (checkout / "bin").iterdir()}
    raise AssertionError("resign_binary did not fail")


def a_binary_linked_to_the_store_icu_is_relinked_to_the_system_icu_and_re_signed() -> (
    None
):
    store_icu = "/nix/store/abc-ICU-76142.3.1.1/lib/libicucore.A.dylib"
    result, calls = signing_calls(
        f"bin/collie:\n\t{store_icu} (compatibility version 1.0.0, current version 74.2.0)\n"
        "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n",
        signed=True,
    )
    assert result == "relinked ICU + re-signed", result
    assert [
        "install_name_tool",
        "-change",
        store_icu,
        cp.SYSTEM_ICU,
        "collie",
    ] in calls, calls
    assert ["codesign", "--force", "--sign", "-", "collie"] in calls, calls


def a_signed_binary_on_the_system_icu_is_left_alone() -> None:
    result, calls = signing_calls(
        f"bin/collie:\n\t{cp.SYSTEM_ICU} (compatibility version 1.0.0)\n", signed=True
    )
    assert result == "valid", result
    assert not any(argv[0] == "install_name_tool" for argv in calls), calls
    assert ["codesign", "--force", "--sign", "-", "collie"] not in calls, calls


def a_failed_codesign_leaves_the_original_binary_in_place() -> None:
    left = bin_after_a_failed_resign(signed=True, failing=("codesign", "--force"))
    assert left == {"collie": INSTALLED_BINARY}, left


def a_staged_binary_that_fails_verification_is_not_installed() -> None:
    left = bin_after_a_failed_resign(signed=False)
    assert left == {"collie": INSTALLED_BINARY}, left


def main() -> None:
    checks = [
        update_runs_collies_updater_and_reaches_apply,
        a_failure_after_the_updater_moved_names_the_command_back_to_the_previous_release,
        a_failure_after_a_major_crossing_offers_no_downgrade,
        update_stops_before_collies_updater_when_rex_perf_misses_the_target_release,
        update_refuses_a_target_release_without_upstreams_rex_adapter,
        update_on_the_newest_release_still_checks_and_reaches_apply,
        the_update_target_is_the_newest_release_of_the_installed_major_or_the_next_with_major,
        a_github_origin_reads_tags_over_anonymous_https,
        an_outside_update_that_kept_the_created_files_does_not_block_update,
        apply_rex_sets_aside_a_stale_created_file_and_applies_once,
        apply_rex_refuses_a_release_without_upstreams_rex_adapter,
        capture_rex_records_against_the_given_base,
        capture_rex_refuses_an_empty_diff,
        rex_tests_run_one_file_per_call_in_a_fresh_private_tmpdir,
        a_hanging_rex_test_file_fails_with_its_name,
        a_conflicting_web_patch_is_not_reported_as_applied_on_the_next_run,
        a_cleanly_applied_web_patch_is_reported_as_applied,
        a_binary_linked_to_the_store_icu_is_relinked_to_the_system_icu_and_re_signed,
        a_signed_binary_on_the_system_icu_is_left_alone,
        a_failed_codesign_leaves_the_original_binary_in_place,
        a_staged_binary_that_fails_verification_is_not_installed,
    ]
    failed = 0
    for check in checks:
        try:
            check()
        except Exception as e:
            failed += 1
            print(f"FAIL {check.__name__}: {type(e).__name__}: {e}")
    if failed:
        raise SystemExit(f"{failed}/{len(checks)} checks failed")
    print(f"ok ({len(checks)} checks)")


if __name__ == "__main__":
    main()
