#!/usr/bin/env python3
"""Change the app's identity everywhere before the first release.

    python3 scripts/set_app_id.py com.yourname

turns the current organisation (originally the placeholder `dev.hearth`) into `com.yourname`, so the app becomes
`com.yourname.hearth` (Android application id, iOS/macOS bundle id), with the iOS App Group
`group.com.yourname.hearth`. Use a reverse domain you control (or your GitHub name:
`io.github.yourname`). Once an app is published under an id, it can never change, so do this
first.

Run it before `scripts/bootstrap_app.sh`. If you already bootstrapped, delete the generated
`app/android`, `app/ios`, `app/macos`, `app/linux` and `app/windows` folders and bootstrap again.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def current_org() -> str:
    """The organisation part of the id in use now (from platform_setup.py's PACKAGE)."""
    text = (ROOT / "scripts/platform_setup.py").read_text()
    m = re.search(r'^PACKAGE = "([a-z0-9_.]+)\.hearth"$', text, re.M)
    if not m:
        raise SystemExit("error: couldn't find PACKAGE in scripts/platform_setup.py")
    return m.group(1)

FILES = [
    "scripts/bootstrap_app.sh",
    "scripts/platform_setup.py",
    "app/lib/main.dart",
    "app/lib/src/floating_lyrics.dart",
    "app/lib/src/widget_publisher.dart",
    "app/native/android/kotlin/NowPlayingWidget.kt",
    "app/native/android/kotlin/FloatingLyrics.kt",
    "app/native/ios/NowPlayingWidget/NowPlayingWidget.swift",
    "docs/WIDGETS.md",
]


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    new = sys.argv[1].strip().lower()
    # Android package segments: letters, digits, underscores; each starting with a letter.
    if not re.fullmatch(r"[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+", new):
        print(f"error: {new!r} isn't a valid reverse-domain name like com.yourname or io.github.yourname")
        return 2
    old = current_org()
    if new == old:
        print("Nothing to do.")
        return 0
    generated = [d for d in ("android", "ios", "macos", "linux", "windows") if (ROOT / "app" / d).exists()]
    changed = 0
    for rel in FILES:
        path = ROOT / rel
        if not path.exists():
            print(f"  missing: {rel}")
            continue
        text = path.read_text()
        updated = text.replace(old, new)
        if updated != text:
            path.write_text(updated)
            changed += 1
            print(f"  updated: {rel}")
    print(f"\nApp id is now {new}.hearth ({changed} files changed).")
    if generated:
        print("The platform folders were generated with the old id. Delete them and run "
              "scripts/bootstrap_app.sh again:\n  rm -rf " + " ".join(f"app/{d}" for d in generated))
    return 0


if __name__ == "__main__":
    sys.exit(main())
