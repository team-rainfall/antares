#!/usr/bin/env python3
"""Read and render packaging metadata from packaging/metadata.json.

All installer, package and desktop metadata is generated from the single JSON
source so application IDs, versions, descriptions and authorship stay in sync.
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent.parent
METADATA_PATH = ROOT / "packaging" / "metadata.json"
TEMPLATES = ROOT / "packaging" / "templates"


def load_metadata() -> dict:
    with METADATA_PATH.open(encoding="utf-8") as handle:
        return json.load(handle)


def substitutions(meta: dict, output_dir: Path) -> dict[str, str]:
    rel = os.path.relpath(ROOT, output_dir.resolve()).replace(os.sep, "/")
    keywords = ":".join(meta.get("keywords", []))
    return {
        "APP_ID": meta["id"],
        "APP_NAME": meta["name"],
        "APP_BINARY": meta["binary"],
        "APP_VERSION": meta["version"],
        "APP_CODENAME": meta["codename"],
        "APP_DESCRIPTION": meta["description"],
        "APP_SUMMARY": meta["summary"],
        "APP_SUMMARY_ZH_CN": meta["summaryZhCn"],
        "APP_SUMMARY_ZH_TW": meta["summaryZhTw"],
        "APP_AUTHOR": meta["author"],
        "APP_ORGANIZATION": meta["organization"],
        "APP_LICENSE": meta["license"],
        "APP_LICENSE_NAME": meta["licenseName"],
        "APP_COPYRIGHT": meta["copyright"],
        "APP_CREATORS": meta["creators"],
        "APP_HOMEPAGE": meta["homepage"],
        "APP_BUGTRACKER": meta["bugtracker"],
        "APP_RELEASE_DATE": meta["releaseDate"],
        "APP_KEYWORDS": keywords,
        "PROJECT_DIR": rel,
    }


def render(template: str, values: dict[str, str]) -> str:
    result = template
    for key, value in values.items():
        result = result.replace(f"@{key}@", value)
    return result


def generate(output_dir: Path) -> None:
    meta = load_metadata()
    output_dir.mkdir(parents=True, exist_ok=True)
    values = substitutions(meta, output_dir)
    rendered = {}
    for template in sorted(TEMPLATES.iterdir()):
        if not template.is_file() or not template.name.endswith(".in"):
            continue
        name = template.name[: -len(".in")]
        rendered[name] = render(template.read_text(encoding="utf-8"), values)
    for name, text in rendered.items():
        (output_dir / name).write_text(text, encoding="utf-8")
    print(f"Generated {len(rendered)} packaging metadata files in {output_dir}")


def main(argv: list[str]) -> int:
    meta = load_metadata()
    if len(argv) == 3 and argv[1] == "get":
        key = argv[2]
        if key not in meta:
            print(f"Unknown metadata key: {key}", file=sys.stderr)
            return 1
        value = meta[key]
        if isinstance(value, list):
            print(":".join(str(item) for item in value))
        else:
            print(value)
        return 0
    if len(argv) == 3 and argv[1] == "generate":
        generate(Path(argv[2]))
        return 0
    print(
        "Usage:\n"
        "  scripts/metadata.py get KEY\n"
        "  scripts/metadata.py generate OUTPUT_DIR",
        file=sys.stderr,
    )
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
