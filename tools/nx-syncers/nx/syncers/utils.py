import os
import stat
import tempfile
from datetime import datetime
from pathlib import Path


def now(dt: datetime | None = None):
    if not dt:
        dt = datetime.now()

    return dt.isoformat(" ", "seconds")


def atomic_write_text(path: Path, text: str) -> None:
    """Replace the file path resolves to with text by renaming a temp file onto it."""
    target = path.resolve()
    fd, tmp_name = tempfile.mkstemp(dir=target.parent, prefix=f".{target.name}.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            if target.exists():
                os.fchmod(fd, stat.S_IMODE(target.stat().st_mode))
            f.write(text)
            f.flush()
            os.fsync(fd)
        os.replace(tmp_name, target)
    except BaseException:
        Path(tmp_name).unlink(missing_ok=True)
        raise
