import datetime
import json
import os
import stat
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import sync

PROGRAMS = {
    "editor": "test.editor",
    "browser": ["test.browser", "test.browser.beta"],
}
PROGRAM_PATHS = {
    "aerospace": "/fixed/bin/aerospace",
    "ghostty-exec": "/fixed/bin/ghostty-exec",
    "killall": "/fixed/bin/killall",
    "open": "/fixed/bin/open",
    "zed": "/fixed/bin/zed",
}
HELD_DOWN_AT_ONCE = {"basic.to_if_held_down_threshold_milliseconds": 0}
CATCH_ALL_KEYS = [
    "rshift-@any key_code",
    "hyper-@any key_code, modified == true",
    "hyper-cmd-@any key_code, modified == true",
    "hyper-alt-@any key_code, modified == true",
    "hyper-shift-@any key_code, modified == true",
    "hyper-ctrl-@any key_code, modified == true",
]
HYPER = ["right_command", "right_control", "right_alt", "right_shift"]
FROM_CMD_A = {"key_code": "a", "modifiers": {"mandatory": ["left_command"]}}
TO_CMD_B = [{"key_code": "b", "modifiers": ["left_command"]}]


def set_variable(name: str, value: bool) -> dict:
    return {"set_variable": {"name": name, "value": value}}


def variable_if(name: str) -> dict:
    return {"type": "variable_if", "name": name, "value": True}


def frontmost(description: str, bundle_identifiers: list[str]) -> dict:
    return {
        "type": "frontmost_application_if",
        "description": description,
        "bundle_identifiers": bundle_identifiers,
    }


def manipulators_by_description(shortcuts: dict) -> dict[str, list[dict]]:
    return {
        rule["description"]: rule["manipulators"]
        for rule in sync.build_rules(shortcuts)
    }


class KarabinerRuleTests(unittest.TestCase):
    def setUp(self):
        for patcher in (
            patch.object(sync, "PROGRAMS", PROGRAM_PATHS),
            patch.object(sync, "load_programs", return_value=PROGRAMS),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_a_plain_shortcut_becomes_one_basic_manipulator(self):
        shortcuts = sync.preprocess_special_shortcuts({"Plain": {"cmd-a": "cmd-b"}})
        self.assertEqual(
            sync.build_rules(shortcuts),
            [
                {
                    "description": "Plain",
                    "manipulators": [
                        {"type": "basic", "from": FROM_CMD_A, "to": TO_CMD_B}
                    ],
                }
            ],
        )

    def test_a_chain_shortcut_adds_a_conditional_key(self):
        shortcuts = sync.preprocess_special_shortcuts(
            {"Chains": {"hyper-a>b": "cmd-c"}}
        )
        self.assertEqual(shortcuts["Chains"], {"'hyper-a' == true, b": "cmd-c"})
        self.assertEqual(
            list(shortcuts["Conditional Keys"]), ["hyper-a", *CATCH_ALL_KEYS]
        )

        manipulators = manipulators_by_description(shortcuts)
        self.assertEqual(
            manipulators["Chains"],
            [
                {
                    "type": "basic",
                    "conditions": [variable_if("hyper-a")],
                    "from": {"key_code": "b"},
                    "to": [{"key_code": "c", "modifiers": ["left_command"]}],
                }
            ],
        )
        reset = [set_variable("hyper-a", False), set_variable("modified", False)]
        self.assertEqual(
            manipulators["Conditional Keys"][0],
            {
                "type": "basic",
                "from": {"key_code": "a", "modifiers": {"mandatory": HYPER}},
                "to_if_held_down": [
                    set_variable("hyper-a", True),
                    set_variable("modified", True),
                ],
                "to_delayed_action": {
                    "to_if_invoked": reset,
                    "to_if_canceled": reset,
                },
                "parameters": HELD_DOWN_AT_ONCE,
            },
        )
        self.assertEqual(
            manipulators["Conditional Keys"][2],
            {
                "type": "basic",
                "conditions": [variable_if("modified")],
                "from": {"any": "key_code", "modifiers": {"mandatory": HYPER}},
                "to": [{"key_code": "vk_none"}],
            },
        )

    def test_a_non_modifier_prefix_becomes_a_held_variable(self):
        manipulators = manipulators_by_description(
            sync.preprocess_special_shortcuts({"Layers": {"caps_lock-h": "left"}})
        )
        self.assertEqual(
            manipulators["Layers"],
            [
                {
                    "type": "basic",
                    "conditions": [variable_if("caps_lock")],
                    "from": {"key_code": "h"},
                    "to": [{"key_code": "left_arrow"}],
                }
            ],
        )
        self.assertEqual(
            manipulators["Conditional Keys"][0],
            {
                "type": "basic",
                "from": {"key_code": "caps_lock"},
                "to_if_alone": [{"key_code": "caps_lock"}],
                "to_if_held_down": [
                    set_variable("caps_lock", True),
                    set_variable("modified", True),
                ],
                "to_after_key_up": [
                    set_variable("caps_lock", False),
                    set_variable("modified", False),
                ],
                "parameters": HELD_DOWN_AT_ONCE,
            },
        )

    def test_a_bare_key_after_a_non_modifier_use_becomes_to_if_alone(self):
        shortcuts = sync.preprocess_special_shortcuts(
            {"Layers": {"caps_lock-h": "left", "caps_lock": "escape"}}
        )
        self.assertEqual(shortcuts["Layers"], {"'caps_lock' == true, h": "left"})
        self.assertEqual(
            shortcuts["Conditional Keys"]["caps_lock"]["to_if_alone"], "escape"
        )

    def test_a_bare_key_before_its_non_modifier_use_stays_a_plain_mapping(self):
        shortcuts = sync.preprocess_special_shortcuts(
            {"Layers": {"caps_lock": "escape", "caps_lock-h": "left"}}
        )
        self.assertEqual(
            shortcuts["Layers"],
            {"caps_lock": "escape", "'caps_lock' == true, h": "left"},
        )
        self.assertEqual(
            shortcuts["Conditional Keys"]["caps_lock"]["to_if_alone"], "caps_lock"
        )

    def test_an_application_name_becomes_a_frontmost_condition(self):
        manipulators = manipulators_by_description(
            sync.preprocess_special_shortcuts(
                {
                    "Tabs, browser, editor": {"cmd-a": "cmd-b"},
                    "Mixed": {"cmd-a, browser": "cmd-b"},
                }
            )
        )
        self.assertEqual(
            manipulators,
            {
                "[browser, editor] Tabs": [
                    {
                        "type": "basic",
                        "conditions": [
                            frontmost(
                                "browser, editor",
                                ["test.browser", "test.browser.beta", "test.editor"],
                            )
                        ],
                        "from": FROM_CMD_A,
                        "to": TO_CMD_B,
                    }
                ],
                "Mixed": [
                    {
                        "type": "basic",
                        "conditions": [
                            frontmost("browser", ["test.browser", "test.browser.beta"])
                        ],
                        "from": FROM_CMD_A,
                        "to": TO_CMD_B,
                    }
                ],
            },
        )

    def test_a_language_condition_becomes_an_input_source_test(self):
        manipulators = manipulators_by_description(
            sync.preprocess_special_shortcuts(
                {
                    "Input": {
                        "cmd-a, @language == en": "cmd-b",
                        "cmd-a, @language != en": "cmd-b",
                    }
                }
            )
        )
        self.assertEqual(
            [manipulator["conditions"] for manipulator in manipulators["Input"]],
            [
                [{"type": "input_source_if", "input_sources": [{"language": "en"}]}],
                [
                    {
                        "type": "input_source_unless",
                        "input_sources": [{"language": "en"}],
                    }
                ],
            ],
        )

    def test_a_program_value_opens_its_bundle(self):
        self.assertEqual(
            sync.build_manipulator_to("editor"),
            {"to": {"shell_command": "open -b test.editor"}},
        )
        self.assertEqual(
            sync._build_manipulator_to_keys("~/Notes##editor"),
            {"shell_command": 'open -b test.editor "$HOME/Notes"'},
        )

    def test_a_url_value_opens_it(self):
        self.assertEqual(
            sync.build_manipulator_to("https://example.org/page"),
            {"to": {"shell_command": 'open "https://example.org/page"'}},
        )

    def test_a_program_command_uses_its_absolute_path(self):
        self.assertEqual(
            sync._build_manipulator_to_keys("aerospace workspace 1"),
            {"shell_command": "/fixed/bin/aerospace workspace 1"},
        )

    def test_an_unknown_top_level_to_key_is_rejected(self):
        with self.assertRaises(ValueError) as raised:
            sync.build_manipulator_to({"to": "cmd-a", "to_if_pressed": "b"})
        self.assertEqual(raised.exception.args, ({"to_if_pressed"},))

    def test_an_unknown_delayed_action_key_is_rejected(self):
        with self.assertRaisesRegex(sync.KeyboardConfigError, "to_if_cancelled"):
            sync.build_manipulator_to({"to_delayed_action": {"to_if_cancelled": "a"}})

    def test_a_program_with_several_bundle_ids_opens_the_first(self):
        self.assertEqual(
            sync.build_manipulator_to("browser"),
            {"to": {"shell_command": "open -b test.browser"}},
        )
        self.assertEqual(
            sync._build_manipulator_to_keys("~/Notes##browser"),
            {"shell_command": 'open -b test.browser "$HOME/Notes"'},
        )

    def test_a_pattern_bundle_id_cannot_be_opened(self):
        programs = {"ide": "com.jetbrains.*", "ides": ["com.jetbrains.*", "test.ide"]}
        with patch.object(sync, "load_programs", return_value=programs):
            for value in ("ide", "~/Notes##ide", "ides", "~/Notes##ides"):
                with (
                    self.subTest(value=value),
                    self.assertRaisesRegex(sync.KeyboardConfigError, "jetbrains"),
                ):
                    sync.build_manipulator_to(value)

    def test_a_program_without_a_bundle_id_cannot_be_opened(self):
        with patch.object(sync, "load_programs", return_value={"nothing": []}):
            for value in ("nothing", "~/Notes##nothing"):
                with (
                    self.subTest(value=value),
                    self.assertRaisesRegex(sync.KeyboardConfigError, "nothing"),
                ):
                    sync.build_manipulator_to(value)

    def test_a_double_quote_in_an_opened_path_is_rejected(self):
        for value in ('~/No"tes##editor', 'https://example.org/"page'):
            with (
                self.subTest(value=value),
                self.assertRaises(sync.KeyboardConfigError),
            ):
                sync.build_manipulator_to(value)

    def test_a_program_name_inside_an_argument_is_left_alone(self):
        with patch.object(sync, "PROGRAMS", {"zed": "/opt/bin/zed"}):
            self.assertEqual(
                sync._build_manipulator_to_keys("zed ~/x/zed/keymap.json5"),
                {"shell_command": "/opt/bin/zed ~/x/zed/keymap.json5"},
            )

    def test_an_unknown_key_names_its_rule_and_shortcut(self):
        with self.assertRaises(sync.KeyboardConfigError) as raised:
            sync.build_rules({"Broken": {"cmd-a": "cmd-b", "cmd-nokey": "cmd-b"}})
        self.assertEqual(
            str(raised.exception),
            "rule 'Broken': shortcut 'cmd-nokey': KeyError('nokey')",
        )

    def test_an_unknown_modifier_names_its_rule_and_shortcut(self):
        with self.assertRaises(sync.KeyboardConfigError) as raised:
            sync.build_rules({"Broken": {"nomod-a": "cmd-b"}})
        self.assertEqual(
            str(raised.exception),
            "rule 'Broken': shortcut 'nomod-a': KeyError('nomod')",
        )

    def test_page_up_down_expands_once(self):
        manipulators = manipulators_by_description(
            sync.preprocess_special_shortcuts(
                {"Paging": {"ctrl-page_up_down": "cmd-page_up_down"}}
            )
        )
        self.assertEqual(
            manipulators["Paging"],
            [
                {
                    "type": "basic",
                    "from": {
                        "key_code": key,
                        "modifiers": {"mandatory": ["left_control"]},
                    },
                    "to": [{"key_code": key, "modifiers": ["left_command"]}],
                }
                for key in ("page_up", "page_down")
            ],
        )

    def test_a_packed_token_in_a_value_expands_the_key_and_value_together(self):
        manipulators = manipulators_by_description(
            sync.preprocess_special_shortcuts(
                {"Workspaces": {"ctrl-numbers": "aerospace workspace numbers"}}
            )
        )
        self.assertEqual(
            manipulators["Workspaces"],
            [
                {
                    "type": "basic",
                    "from": {
                        "key_code": digit,
                        "modifiers": {"mandatory": ["left_control"]},
                    },
                    "to": {"shell_command": f"/fixed/bin/aerospace workspace {digit}"},
                }
                for digit in "0123456789"
            ],
        )


OLD_MTIME_NS = 1_500_000_000_000_000_000
PREVIOUS_RULES = [{"description": "Previous", "manipulators": []}]
NEXT_RULES = [{"description": "Next", "manipulators": []}]
OTHER_SETTINGS = {
    "devices": [{"identifiers": {"vendor_id": 1}, "ignore": True}],
    "simple_modifications": [
        {"from": {"key_code": "caps_lock"}, "to": [{"key_code": "escape"}]}
    ],
}


def config_with(rules: list) -> dict:
    return {
        "global": {"show_in_menu_bar": False},
        "profiles": [
            {
                "name": "Default",
                "complex_modifications": {"rules": rules},
                **OTHER_SETTINGS,
            }
        ],
    }


def age(path: Path) -> os.stat_result:
    os.utime(path, ns=(OLD_MTIME_NS, OLD_MTIME_NS))
    return path.stat()


class SaveRulesTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.local_folder = Path(folder.name) / "local"
        self.git_folder = Path(folder.name) / "git"
        self.local_folder.mkdir()
        self.git_folder.mkdir()
        self.local_path = self.local_folder / "karabiner.json"
        self.git_path = self.git_folder / "karabiner.json"
        self.local_path.write_text(json.dumps(config_with(PREVIOUS_RULES), indent=4))
        for patcher in (
            patch.object(sync, "KARABINER_LOCAL_CONFIG_PATH", self.local_path),
            patch.object(sync, "KARABINER_JSON_GIT_PATH", self.git_path),
        ):
            patcher.start()
            self.addCleanup(patcher.stop)

    def saved_config(self) -> dict:
        return json.loads(self.local_path.read_text())

    def test_unchanged_rules_leave_the_file_untouched(self):
        before = age(self.local_path)
        previous = self.local_path.read_bytes()

        self.assertIs(sync.save_rules(PREVIOUS_RULES), False)

        after = self.local_path.stat()
        self.assertEqual(after.st_mtime_ns, before.st_mtime_ns)
        self.assertEqual(after.st_ino, before.st_ino)
        self.assertEqual(self.local_path.read_bytes(), previous)

    def test_changed_rules_replace_the_file_and_keep_the_other_settings(self):
        before = self.local_path.stat()

        self.assertIs(sync.save_rules(NEXT_RULES), True)

        self.assertNotEqual(self.local_path.stat().st_ino, before.st_ino)
        self.assertEqual(self.saved_config(), config_with(NEXT_RULES))
        profile = self.saved_config()["profiles"][0]
        self.assertEqual(profile["devices"], OTHER_SETTINGS["devices"])
        self.assertEqual(
            profile["simple_modifications"], OTHER_SETTINGS["simple_modifications"]
        )
        self.assertEqual(
            self.local_path.read_text(),
            json.dumps(config_with(NEXT_RULES), indent=2, sort_keys=False),
        )

    def test_a_value_json_cannot_encode_keeps_the_previous_config(self):
        previous = self.local_path.read_bytes()
        rules = [{"description": "Dated", "since": datetime.date(2020, 1, 2)}]

        with self.assertRaises(TypeError):
            sync.save_rules(rules)

        self.assertEqual(self.local_path.read_bytes(), previous)
        self.assertEqual(os.listdir(self.local_folder), ["karabiner.json"])

    def test_a_symlinked_config_keeps_its_link(self):
        target = self.git_folder / "linked-karabiner.json"
        self.local_path.rename(target)
        self.local_path.symlink_to(target)
        before = target.stat()

        self.assertIs(sync.save_rules(NEXT_RULES), True)

        self.assertTrue(self.local_path.is_symlink())
        self.assertEqual(self.local_path.readlink(), target)
        self.assertFalse(target.is_symlink())
        self.assertNotEqual(target.stat().st_ino, before.st_ino)
        self.assertEqual(json.loads(target.read_text()), config_with(NEXT_RULES))
        self.assertEqual(os.listdir(self.local_folder), ["karabiner.json"])
        self.assertEqual(os.listdir(self.git_folder), ["linked-karabiner.json"])

    def test_a_replaced_file_keeps_its_permission_bits(self):
        self.local_path.chmod(0o640)

        sync.save_rules(NEXT_RULES)

        self.assertEqual(stat.S_IMODE(self.local_path.stat().st_mode), 0o640)

    def test_the_git_copy_is_written_with_sorted_keys(self):
        sync.save_rules_to_git()

        self.assertEqual(
            self.git_path.read_text(),
            json.dumps(config_with(PREVIOUS_RULES), indent=2, sort_keys=True),
        )
        self.assertEqual(os.listdir(self.git_folder), ["karabiner.json"])

    def test_the_git_copy_is_not_rewritten_when_identical(self):
        sync.save_rules_to_git()
        before = age(self.git_path)

        sync.save_rules_to_git()

        after = self.git_path.stat()
        self.assertEqual(after.st_mtime_ns, before.st_mtime_ns)
        self.assertEqual(after.st_ino, before.st_ino)

    def test_the_git_copy_is_replaced_when_the_config_differs(self):
        sync.save_rules_to_git()
        before = age(self.git_path)
        sync.save_rules(NEXT_RULES)

        sync.save_rules_to_git()

        self.assertNotEqual(self.git_path.stat().st_ino, before.st_ino)
        self.assertEqual(json.loads(self.git_path.read_text()), config_with(NEXT_RULES))

    def test_no_temp_file_is_left_behind_after_a_failed_write(self):
        previous = self.local_path.read_bytes()

        with (
            patch.object(os, "replace", side_effect=OSError("replace failed")),
            self.assertRaises(OSError),
        ):
            sync.save_rules(NEXT_RULES)

        self.assertEqual(os.listdir(self.local_folder), ["karabiner.json"])
        self.assertEqual(self.local_path.read_bytes(), previous)


if __name__ == "__main__":
    unittest.main()
