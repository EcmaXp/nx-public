MODIFIERS = (
    "any",
    "hyper",
    *("cmd", "ctrl", "alt", "shift"),
    *("lcmd", "lctrl", "lalt", "lshift"),
    *("rcmd", "rctrl", "ralt", "rshift"),
    "fn",
    "caps_lock",
)

MODIFIERS_HYPER_MAP = {
    "hyper": "rcmd-rctrl-ralt-rshift",
    "hyper-cmd": "rctrl-ralt-rshift",
    "hyper-ctrl": "rcmd-ralt-rshift",
    "hyper-alt": "rcmd-rctrl-rshift",
    "hyper-shift": "rcmd-rctrl-ralt",
}
