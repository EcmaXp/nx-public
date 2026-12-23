import os
import subprocess
import sys
from pathlib import Path

from ...config import NIX_REPO
from ...types import Syncer

PATCHES_SCRIPT = NIX_REPO / "modules/home/programs/collie/collie_patches.py"


def collie_root() -> Path:
    return Path(os.environ.get("COLLIE_DIR") or Path.home() / ".local/share/collie")


def collie_binary() -> Path | None:
    root = collie_root()
    for candidate in (root / "current/bin/collie", root / "bin/collie"):
        if candidate.is_file():
            return candidate.resolve()
    return None


def links_store_icu(binary: Path) -> bool:
    if sys.platform != "darwin":
        return False
    proc = subprocess.run(
        ["otool", "-L", str(binary)], capture_output=True, text=True, check=False
    )
    names = [line.strip().split(" (")[0] for line in proc.stdout.splitlines()[1:]]
    return any(
        name.startswith("/nix/store/") and name.endswith("/libicucore.A.dylib")
        for name in names
    )


def signature_broken(binary: Path) -> bool:
    if sys.platform != "darwin":
        return False
    proc = subprocess.run(
        ["codesign", "-v", str(binary)], capture_output=True, text=True, check=False
    )
    return proc.returncode != 0


def sync_collie() -> bool:
    """Keep the standalone Collie off the store's ICU and publish its CLI through its native link command."""
    binary = collie_binary()
    if binary is None:
        return False
    resigned = links_store_icu(binary) or signature_broken(binary)
    if resigned:
        subprocess.check_call([str(PATCHES_SCRIPT), "resign"])
    link = Path.home() / ".local/bin/collie"
    if link.is_symlink() and link.resolve() == binary:
        return resigned
    subprocess.check_call([str(binary), "link"])
    return True


collie_syncer = Syncer(
    name="collie",
    sync=sync_collie,
    config_files=[],
    is_always_sync_required=True,
)
