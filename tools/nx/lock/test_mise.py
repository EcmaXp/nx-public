"""Run the nx lock mise checks with python -m lock.test_mise."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from lock import mise

STORE = Path("/nix/store/00000000000000000000000000000000-source")
TOOLS = '[tools]\n"npm:ccusage" = "latest"\n'
MORE_TOOLS = '[tools]\nterraform = "latest"\n'
SETTINGS = "[settings]\nlockfile = true\n"
SIDECAR = "locks/npm-ccusage/current"
OLD_DIGESTS = {"path": SIDECAR, "digest": "sha256:old"}
NEW_DIGESTS = {"path": SIDECAR, "digest": "sha256:new", "integrity": "sha512:new"}


def locked(version: str, digests: dict[str, str]) -> dict[str, object]:
    return {"tools": {"npm:ccusage": [{"version": version, "aube": dict(digests)}]}}


class MiseLockTest(unittest.TestCase):
    def folder(self, files: dict[str, str]) -> Path:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name).resolve()
        for name, text in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        return root

    def test_tool_name_drops_the_option_suffix(self) -> None:
        self.assertEqual(
            mise.tool_name("github:example/tool[bin=tool]"), "github:example/tool"
        )
        self.assertEqual(mise.tool_name("terraform"), "terraform")

    def test_short_name_drops_backend_owner_and_scope(self) -> None:
        self.assertEqual(mise.short_name("npm:ccusage"), "ccusage")
        self.assertEqual(mise.short_name("github:example/tool"), "tool")
        self.assertEqual(mise.short_name("npm:@example/cli"), "cli")
        self.assertEqual(mise.short_name("terraform"), "terraform")

    def test_select_matches_a_full_key_or_a_short_name(self) -> None:
        declared = {"npm:ccusage", "github:example/tool", "terraform"}

        selected = mise.select(["npm:ccusage", "tool"], declared)

        self.assertEqual(selected, {"npm:ccusage", "github:example/tool"})

    def test_select_rejects_an_unknown_tool(self) -> None:
        with self.assertRaises(SystemExit) as raised:
            mise.select(["missing"], {"npm:ccusage"})

        self.assertEqual(raised.exception.code, "no mise tool matches missing")

    def test_select_rejects_an_ambiguous_short_name(self) -> None:
        with self.assertRaises(SystemExit) as raised:
            mise.select(["cli"], {"npm:@example/cli", "github:example/cli"})

        self.assertEqual(
            raised.exception.code,
            "cli is ambiguous: github:example/cli, npm:@example/cli",
        )

    def test_collect_pairs_each_tool_file_with_the_settings_files(self) -> None:
        flake = self.folder(
            {
                "home/tools.toml": TOOLS,
                "home/more.toml": MORE_TOOLS,
                "home/settings.toml": SETTINGS,
            }
        )
        config = mise.NixConfig(
            root=STORE,
            configurations={
                "homeConfigurations.one": [
                    STORE / "home/tools.toml",
                    STORE / "home/more.toml",
                    STORE / "home/settings.toml",
                ]
            },
        )

        sources, jobs = mise.collect(flake, config)

        self.assertEqual(
            {
                target: {name: source.path for name, source in files.items()}
                for target, files in jobs.items()
            },
            {
                flake / "home/more.lock": {
                    "more.toml": flake / "home/more.toml",
                    "settings.toml": flake / "home/settings.toml",
                },
                flake / "home/tools.lock": {
                    "settings.toml": flake / "home/settings.toml",
                    "tools.toml": flake / "home/tools.toml",
                },
            },
        )
        self.assertEqual(sources[flake / "home/tools.toml"].tools, ["npm:ccusage"])
        self.assertEqual(sources[flake / "home/settings.toml"].tools, [])

    def test_collect_rejects_a_config_outside_the_flake(self) -> None:
        flake = self.folder({"home/tools.toml": TOOLS})
        outside = self.folder({"tools.toml": TOOLS})
        (flake / "home/linked.toml").symlink_to(outside / "tools.toml")
        elsewhere = Path("/nix/store/11111111111111111111111111111111-source")

        with self.assertRaises(SystemExit) as foreign:
            mise.collect(
                flake,
                mise.NixConfig(
                    root=STORE,
                    configurations={"one": [elsewhere / "home/tools.toml"]},
                ),
            )
        with self.assertRaises(SystemExit) as linked:
            mise.collect(
                flake,
                mise.NixConfig(
                    root=STORE, configurations={"one": [STORE / "home/linked.toml"]}
                ),
            )

        self.assertEqual(
            foreign.exception.code,
            f"config must be a TOML file in this flake: {elsewhere}/home/tools.toml",
        )
        self.assertEqual(
            linked.exception.code,
            f"config escapes the flake: {STORE}/home/linked.toml",
        )

    def test_collect_rejects_conflicting_settings_for_one_lock(self) -> None:
        flake = self.folder(
            {
                "shared/tools.toml": TOOLS,
                "one/settings.toml": SETTINGS,
                "two/settings.toml": SETTINGS,
            }
        )
        config = mise.NixConfig(
            root=STORE,
            configurations={
                "one": [STORE / "shared/tools.toml", STORE / "one/settings.toml"],
                "two": [STORE / "shared/tools.toml", STORE / "two/settings.toml"],
            },
        )

        with self.assertRaises(SystemExit) as raised:
            mise.collect(flake, config)

        self.assertEqual(
            raised.exception.code,
            f"conflicting settings for {flake}/shared/tools.lock in two",
        )

    def test_referenced_sidecars_rejects_a_path_outside_locks(self) -> None:
        inside = locked("1.0.0", OLD_DIGESTS)
        outside = locked("1.0.0", {"path": "elsewhere/npm-ccusage/current"})

        self.assertEqual(
            list(mise.referenced_sidecars(inside)), ["npm-ccusage/current"]
        )
        with self.assertRaises(SystemExit) as raised:
            list(mise.referenced_sidecars(outside))
        self.assertEqual(
            raised.exception.code,
            "unexpected sidecar path: elsewhere/npm-ccusage/current",
        )

    def test_keep_sidecars_reuses_the_old_digests_while_the_version_is_unchanged(
        self,
    ) -> None:
        document = locked("1.0.0", NEW_DIGESTS)

        kept = mise.keep_sidecars(
            document,
            locked("1.0.0", OLD_DIGESTS),
            ["npm-ccusage/current/aube-lock.yaml"],
        )

        self.assertEqual(kept, {"npm-ccusage/current"})
        self.assertEqual(document, locked("1.0.0", OLD_DIGESTS))

    def test_keep_sidecars_takes_new_digests_when_the_version_changed(self) -> None:
        document = locked("1.1.0", NEW_DIGESTS)

        kept = mise.keep_sidecars(
            document,
            locked("1.0.0", OLD_DIGESTS),
            ["npm-ccusage/current/aube-lock.yaml"],
        )

        self.assertEqual(kept, set())
        self.assertEqual(document, locked("1.1.0", NEW_DIGESTS))

    def test_restore_unselected_puts_back_the_entries_of_other_tools(self) -> None:
        tools = {
            "npm:ccusage": ["relocked"],
            "npm:next": ["relocked"],
            "npm:added": ["relocked"],
        }
        previous = {
            "npm:ccusage": ["previous"],
            "npm:next": ["previous"],
            "terraform": ["previous"],
            "npm:undeclared": ["previous"],
        }
        owners = {"npm:ccusage", "npm:next", "npm:added", "terraform"}

        mise.restore_unselected(tools, previous, {"npm:ccusage"}, owners)

        self.assertEqual(
            tools,
            {
                "npm:ccusage": ["relocked"],
                "npm:next": ["previous"],
                "terraform": ["previous"],
            },
        )

    def test_write_tree_replaces_the_sidecar_folder_and_removes_an_empty_one(
        self,
    ) -> None:
        root = self.folder(
            {
                "tools.lock.d/npm-ccusage/1.0.0/package.json": "old",
                "tools.lock.d/npm-next/1.0.0/package.json": "old",
            }
        )
        sidecars = root / "tools.lock.d"

        mise.write_tree(sidecars, {"npm-ccusage/1.1.0/package.json": b"new"})
        replaced = mise.read_tree(sidecars)
        mise.write_tree(sidecars, {})

        self.assertEqual(replaced, {"npm-ccusage/1.1.0/package.json": b"new"})
        self.assertEqual(list(root.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
