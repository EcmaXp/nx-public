import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from . import PATCHES_SCRIPT, collie_binary, sync_collie


class CollieTests(unittest.TestCase):
    def test_missing_install_skips_instead_of_raising(self):
        with (
            tempfile.TemporaryDirectory() as root,
            patch.dict(os.environ, {"COLLIE_DIR": root}),
            patch("subprocess.check_call") as call,
        ):
            self.assertFalse(sync_collie())
        call.assert_not_called()

    def test_current_version_wins_over_the_clone_root(self):
        with (
            tempfile.TemporaryDirectory() as root,
            patch.dict(os.environ, {"COLLIE_DIR": root}),
        ):
            for rel in ("bin/collie", "versions/v1/bin/collie"):
                path = Path(root) / rel
                path.parent.mkdir(parents=True)
                path.write_text("")
            (Path(root) / "current").symlink_to(Path(root) / "versions/v1")
            self.assertEqual(
                collie_binary(), (Path(root) / "versions/v1/bin/collie").resolve()
            )

    def otool_sync(self, otool_stdout: str, codesign_status: int = 0) -> list:
        def fake_run(argv, **_kwargs):
            if argv[0] == "codesign":
                return subprocess.CompletedProcess(argv, codesign_status, "", "")
            return subprocess.CompletedProcess(argv, 0, otool_stdout, "")

        with (
            tempfile.TemporaryDirectory() as root,
            tempfile.TemporaryDirectory() as home,
            patch.dict(os.environ, {"COLLIE_DIR": root}),
            patch("pathlib.Path.home", return_value=Path(home)),
            patch("sys.platform", "darwin"),
            patch("subprocess.run", side_effect=fake_run),
            patch("subprocess.check_call") as call,
        ):
            binary = Path(root) / "bin/collie"
            binary.parent.mkdir()
            binary.write_text("")
            link = Path(home) / ".local/bin/collie"
            link.parent.mkdir(parents=True)
            link.symlink_to(binary.resolve())
            changed = sync_collie()
        return [changed, [c.args[0] for c in call.call_args_list]]

    def test_a_binary_on_the_store_icu_is_resigned(self):
        changed, calls = self.otool_sync(
            "bin/collie:\n\t/nix/store/abc-ICU/lib/libicucore.A.dylib (compatibility version 1.0.0)\n"
        )
        self.assertTrue(changed)
        self.assertEqual(calls, [[str(PATCHES_SCRIPT), "resign"]])

    def test_a_binary_on_the_system_icu_is_left_alone(self):
        changed, calls = self.otool_sync(
            "bin/collie:\n\t/usr/lib/libicucore.A.dylib (compatibility version 1.0.0)\n"
        )
        self.assertFalse(changed)
        self.assertEqual(calls, [])

    def test_a_binary_with_a_broken_signature_is_resigned(self):
        changed, calls = self.otool_sync(
            "bin/collie:\n\t/usr/lib/libicucore.A.dylib (compatibility version 1.0.0)\n",
            codesign_status=1,
        )
        self.assertTrue(changed)
        self.assertEqual(calls, [[str(PATCHES_SCRIPT), "resign"]])


if __name__ == "__main__":
    unittest.main()
