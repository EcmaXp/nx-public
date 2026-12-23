import dbm
import os
import sys
import traceback
from datetime import datetime
from pathlib import Path

import click
from watchdog.events import PatternMatchingEventHandler

from .config import CONFIG_ALL_FOLDERS, SYNCERS_USER_CACHE_FOLDER, SYNCERS_USER_DB_PATH
from .types import Syncer
from .utils import now


def load_syncers() -> dict[str, Syncer]:
    from .programs.aerospace import aerospace_syncer
    from .programs.collie import collie_syncer
    from .programs.karabiner import karabiner_syncer

    return {
        syncer.name: syncer
        for syncer in [
            aerospace_syncer,
            collie_syncer,
            karabiner_syncer,
        ]
    }


class SyncFailed(click.ClickException):
    def __init__(self, names: list[str]):
        super().__init__(f"{', '.join(names)} failed to sync")


def modified_at_key(file: Path) -> str:
    return f"last_modified_at:{file.as_posix()}"


def sync(
    db,
    syncers: dict[str, Syncer],
    force: bool = False,
    files: list[Path] | None = None,
):
    owners: dict[Path, list[str]] = {}
    owned_by: dict[str, list[Path]] = {name: [] for name in syncers}
    for name, syncer in syncers.items():
        for path in dict.fromkeys(syncer.resolve_config_files()):
            owners.setdefault(path, []).append(name)
    selected = (
        owners if files is None else dict.fromkeys(file.resolve() for file in files)
    )
    for path in selected:
        for name in owners.get(path, ()):
            owned_by[name].append(path)
    modified: dict[Path, bytes] = {}
    unsynced: set[Path] = set()
    failed: list[str] = []
    for name, syncer in syncers.items():
        sync_required = syncer.is_always_sync_required or force
        owned = owned_by[name]
        try:
            for file in owned:
                info = file.stat()
                value = f"{info.st_mtime_ns}:{info.st_ctime_ns}:{info.st_size}".encode()
                if db.get(modified_at_key(file)) != value:
                    sync_required = True
                    if file not in modified:
                        modified_at = datetime.fromtimestamp(info.st_mtime)
                        print(f"[{now(modified_at)}] {file.name} modified")
                    modified[file] = value

            if not sync_required:
                continue
            synced = syncer.sync()
        except Exception:
            traceback.print_exc()
            print(f"[{now()}] {syncer.name} sync failed", file=sys.stderr)
            failed.append(syncer.name)
            unsynced.update(owned)
            continue
        if synced:
            print(f"[{now()}] {syncer.name} synced")

    for file, value in modified.items():
        if file not in unsynced:
            db[modified_at_key(file)] = value
    if failed:
        raise SyncFailed(failed)


class SyncHandler(PatternMatchingEventHandler):
    def __init__(
        self,
        db_path: Path,
        syncers: dict[str, Syncer],
        force: bool = False,
    ):
        super().__init__(patterns=["*.yaml"])
        self.db_path = db_path
        self.syncers = syncers
        self.force = force

    def on_modified(self, event):
        path = Path(os.fsdecode(event.src_path))
        try:
            with dbm.open(self.db_path, "c") as db:
                sync(db=db, syncers=self.syncers, force=self.force, files=[path])
        except SyncFailed:
            print(f"[{now()}] sync failed, still watching", file=sys.stderr)
        except Exception:
            traceback.print_exc()
            print(f"[{now()}] sync failed, still watching", file=sys.stderr)


def sync_forever(
    db,
    syncers: dict[str, Syncer],
    force: bool = False,
    db_path: Path = SYNCERS_USER_DB_PATH,
):
    sync(db=db, syncers=syncers, force=force)
    print(f"[{now()}] watching for changes...")

    event_handler = SyncHandler(db_path=db_path, syncers=syncers, force=force)

    from watchdog.observers import Observer

    observer = Observer()
    for folder in {
        file.resolve().parent
        for folder in CONFIG_ALL_FOLDERS
        for file in folder.glob("*.yaml")
    } | set(CONFIG_ALL_FOLDERS):
        observer.schedule(event_handler, folder)

    observer.start()

    try:
        while observer.is_alive():
            observer.join(1)
    except KeyboardInterrupt:
        pass
    finally:
        observer.stop()
        observer.join()


@click.command()
@click.argument("programs", nargs=-1)
@click.option("--forever", is_flag=True)
@click.option("--force", is_flag=True)
def main(
    programs: tuple[str, ...] = (),
    forever: bool = False,
    force: bool = False,
):
    syncers = load_syncers()
    if programs:
        try:
            syncers = {program: syncers[program] for program in programs}
        except KeyError as e:
            sys.exit(f"unknown program: {e}")

    SYNCERS_USER_CACHE_FOLDER.mkdir(parents=True, exist_ok=True)
    with dbm.open(SYNCERS_USER_DB_PATH, "c") as db:
        if forever:
            sync_forever(db=db, syncers=syncers, force=force)
        else:
            sync(db=db, syncers=syncers, force=force)


if __name__ == "__main__":
    main()
