import unittest

from .parser import parse_shortcuts
from .types import Assign, Equal, NotEqual, Shortcut


def shortcut(key: str, *mandatory: str, optional: tuple[str, ...] = ()) -> Shortcut:
    return Shortcut(
        optional_modifiers=optional,
        mandatory_modifiers=mandatory,
        key=key,
    )


class ParseShortcutsTests(unittest.TestCase):
    def test_mandatory_and_optional_modifiers_parse(self):
        self.assertEqual(
            parse_shortcuts("cmd-shift-a"),
            [[shortcut("a", "cmd", "shift")]],
        )
        self.assertEqual(
            parse_shortcuts("ctrl*cmd-a"),
            [[shortcut("a", "cmd", optional=("ctrl",))]],
        )

    def test_a_chain_parses_into_two_shortcuts(self):
        self.assertEqual(
            parse_shortcuts("hyper-a>b"),
            [[shortcut("a", "hyper"), shortcut("b")]],
        )

    def test_equal_not_equal_and_assign_parse(self):
        self.assertEqual(parse_shortcuts("x == true"), [Equal("x", "true")])
        self.assertEqual(parse_shortcuts("x != 1"), [NotEqual("x", "1")])
        self.assertEqual(parse_shortcuts("x = true"), [Assign("x", "true")])

    def test_a_quoted_identifier_keeps_its_spaces_and_dashes(self):
        self.assertEqual(
            parse_shortcuts("'left option-key' == true"),
            [Equal("left option-key", "true")],
        )
        self.assertEqual(
            parse_shortcuts('"hyper-a" = false'),
            [Assign("hyper-a", "false")],
        )

    def test_commas_split_operations(self):
        self.assertEqual(
            parse_shortcuts("cmd-a, x == true, y = 1"),
            [[shortcut("a", "cmd")], Equal("x", "true"), Assign("y", "1")],
        )

    def test_a_second_key_is_rejected(self):
        with self.assertRaises(ValueError) as raised:
            parse_shortcuts("cmd-a 'b'")
        self.assertEqual(str(raised.exception), "second key 'b' in one shortcut")

    def test_a_missing_key_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "Key is not set"):
            parse_shortcuts("cmd-")

    def test_an_unlexable_character_names_its_position(self):
        with self.assertRaises(ValueError) as raised:
            parse_shortcuts("cmd-a # b")
        self.assertEqual(str(raised.exception), "no match: 'cmd-a ', '# b'")


if __name__ == "__main__":
    unittest.main()
