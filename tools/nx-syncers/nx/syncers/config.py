import os
from functools import cache
from pathlib import Path

import yaml

USER = os.environ["USER"]
NIX_REPO = next(
    parent for parent in Path(__file__).parents if (parent / ".git").exists()
)
CONFIG_FOLDER = NIX_REPO / "config"
SYNCERS_USER_CACHE_FOLDER = CONFIG_FOLDER / USER / ".cache"
SYNCERS_USER_DB_PATH = SYNCERS_USER_CACHE_FOLDER / f"syncers-{USER}"
CONFIG_USER_FOLDER = CONFIG_FOLDER / USER / f"nx-{USER}"
CONFIG_ALL_FOLDERS = (CONFIG_FOLDER, CONFIG_USER_FOLDER)

PROGRAMS_CONFIG_PATH = CONFIG_FOLDER / "programs.yaml"
KEYBOARD_CONFIG_PATH = CONFIG_FOLDER / "keyboard.yaml"
KEYBOARD_USER_CONFIG_PATH = CONFIG_USER_FOLDER / f"keyboard-{USER}.yaml"
KARABINER_JSON_GIT_PATH = CONFIG_USER_FOLDER / "karabiner.json"

AEROSPACE_FOLDER = NIX_REPO / "modules/home/programs/aerospace"
AEROSPACE_CONFIG_PATH = AEROSPACE_FOLDER / "aerospace.toml"


@(lambda func: yaml.add_representer(str, func, Dumper=yaml.SafeDumper) or func)
def represent_long_str(
    dumper,
    data,
    *,
    represent_str=yaml.SafeDumper.represent_str,
):
    if "\n" in data:
        return dumper.represent_scalar("tag:yaml.org,2002:str", data, style="|")

    return represent_str(dumper, data)


def load_config(file: Path) -> dict:
    with file.open(encoding="utf-8") as f:
        return yaml.safe_load(f)


@cache
def load_programs():
    return load_config(PROGRAMS_CONFIG_PATH)["programs"]


@cache
def load_keyboard_shortcuts():
    global_shortcuts = load_config(KEYBOARD_CONFIG_PATH)["keyboard"]["shortcuts"]
    user_shortcuts = load_config(KEYBOARD_USER_CONFIG_PATH)["keyboard"]["shortcuts"]
    return global_shortcuts | {f"{USER}, {k}": v for k, v in user_shortcuts.items()}
