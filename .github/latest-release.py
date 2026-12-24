"""Turns what GitHub says about the latest release into the website's release.js.

gh api repos/OWNER/NAME/releases/latest | python3 latest-release.py https://github.com/OWNER/NAME > site/release.js

With no release yet, or without one of the files, the website says that it is coming soon.
"""

import json
import sys
from datetime import date

FILES = {"windows": "Chvox.exe", "mac": "Chvox.dmg", "linux": "Chvox-linux-x64"}


def describe(release, repo):
    assets = {asset["name"]: asset for asset in release.get("assets", [])}

    def build(name):
        asset = assets.get(name)
        if not asset:
            return {"file": "", "size": "", "hash": ""}
        return {
            "file": asset["browser_download_url"],
            "size": f"{asset['size'] / 1e6:.0f} MB",
            "hash": (asset.get("digest") or "").removeprefix("sha256:"),
        }

    published = release.get("published_at")
    day = date.fromisoformat(published[:10]) if published else None
    return {
        "version": release.get("tag_name", "").removeprefix("v"),
        "date": f"{day.day} {day:%B %Y}" if day else "",
        "notes": release.get("html_url", ""),
        "repo": repo,
        **{system: build(name) for system, name in FILES.items()},
    }


if __name__ == "__main__":
    text = sys.stdin.read().strip()
    print(f"const RELEASE={json.dumps(describe(json.loads(text or '{}'), sys.argv[1]))};")
