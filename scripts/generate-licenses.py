#!/usr/bin/env python3
"""Generate the complete license bundle shown in the About dialog and shipped in packages.

Inputs:
  * packaging/metadata.json and LICENSE (application metadata / GPLv3)
  * Cargo.lock and the local Cargo registry (all Rust crate notices)
  * vendor/ (bundled pigzpp, Zopfli, rar-rs and arcmax notices)
  * licenses/system/ and licenses/spdx/ (system components and fallback SPDX texts)

Outputs:
  * licenses/third-party.json
  * licenses/THIRD_PARTY_LICENSES.txt
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import re
import sys
import tarfile
import tomllib
from dataclasses import dataclass

ROOT = pathlib.Path(__file__).resolve().parent.parent
LICENSES = ROOT / "licenses"
SYSTEM = LICENSES / "system"
SPDX = LICENSES / "spdx"
LICENSE_FILE_RE = re.compile(
    r"^(licen[cs]e|copying|unlicense|notice)([._-].*)?$", re.IGNORECASE
)


def normalize_text(text: str) -> str:
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    return text.strip() + "\n"


class Texts:
    def __init__(self) -> None:
        self.items: dict[str, dict[str, str]] = {}
        self.order: list[str] = []

    def add(self, name: str, text: str) -> str:
        clean = normalize_text(text)
        digest = hashlib.sha256(clean.encode("utf-8")).hexdigest()[:16]
        key = f"t-{digest}"
        if key not in self.items:
            self.items[key] = {"name": name, "text": clean}
            self.order.append(key)
        return key


@dataclass
class CrateFiles:
    metadata: dict
    files: list[tuple[str, str]]


def cargo_registry() -> tuple[dict[str, pathlib.Path], dict[str, pathlib.Path]]:
    cargo = pathlib.Path.home() / ".cargo" / "registry"
    directories: dict[str, pathlib.Path] = {}
    archives: dict[str, pathlib.Path] = {}
    src = cargo / "src"
    if src.is_dir():
        for registry in src.iterdir():
            if not registry.is_dir():
                continue
            for entry in registry.iterdir():
                if entry.is_dir():
                    directories[entry.name] = entry
    cache = cargo / "cache"
    if cache.is_dir():
        for registry in cache.iterdir():
            if not registry.is_dir():
                continue
            for entry in registry.iterdir():
                if entry.is_file() and entry.suffix == ".crate":
                    archives[entry.stem] = entry
    return directories, archives


def read_crate(
    name: str,
    version: str,
    directories: dict[str, pathlib.Path],
    archives: dict[str, pathlib.Path],
) -> CrateFiles | None:
    key = f"{name}-{version}"
    directory = directories.get(key)
    if directory:
        metadata = tomllib.loads((directory / "Cargo.toml").read_text(encoding="utf-8"))
        files = []
        for path in sorted(directory.rglob("*")):
            if not path.is_file():
                continue
            relative = path.relative_to(directory)
            if len(relative.parts) > 2 or not LICENSE_FILE_RE.match(path.name):
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            if text.strip():
                files.append((str(relative).replace("\\", "/"), text))
        return CrateFiles(metadata, files)
    archive = archives.get(key)
    if archive:
        with tarfile.open(archive, "r:gz") as bundle:
            prefix = key + "/"
            metadata = None
            files = []
            for member in bundle.getmembers():
                if not member.isfile() or not member.name.startswith(prefix):
                    continue
                relative = member.name[len(prefix) :]
                if relative == "Cargo.toml":
                    handle = bundle.extractfile(member)
                    if handle is not None:
                        metadata = tomllib.loads(handle.read().decode("utf-8"))
                    continue
                parts = relative.split("/")
                basename = parts[-1]
                if len(parts) > 2 or not LICENSE_FILE_RE.match(basename):
                    continue
                handle = bundle.extractfile(member)
                if handle is None:
                    continue
                try:
                    text = handle.read().decode("utf-8")
                except UnicodeDecodeError:
                    continue
                if text.strip():
                    files.append((relative, text))
            if metadata is not None:
                return CrateFiles(metadata, files)
    return None


def spdx_tokens(expression: str) -> list[str]:
    tokens = []
    for token in re.split(r"\b(?:AND|OR|WITH)\b|[()/]", expression):
        token = token.strip()
        if token and token not in tokens:
            tokens.append(token)
    return tokens


def fallback_license_texts(expression: str) -> list[tuple[str, str]]:
    result = []
    for token in spdx_tokens(expression):
        candidate = SPDX / f"{token}.txt"
        if candidate.is_file():
            result.append((f"SPDX:{token}", candidate.read_text(encoding="utf-8")))
    return result


def system_files(directory: str) -> list[tuple[str, str]]:
    base = SYSTEM / directory
    if not base.is_dir():
        return []
    files = []
    for path in sorted(base.rglob("*")):
        if path.is_file():
            files.append(
                (str(path.relative_to(base)).replace("\\", "/"), path.read_text(encoding="utf-8"))
            )
    return files


def main() -> int:
    metadata = json.loads((ROOT / "packaging" / "metadata.json").read_text(encoding="utf-8"))
    texts = Texts()

    def component(
        name: str,
        version: str,
        license_expression: str,
        files: list[tuple[str, str]],
        *,
        copyright: str = "",
        homepage: str = "",
        notice: str = "",
        category: str = "",
    ) -> dict:
        ids = [texts.add(filename, content) for filename, content in files]
        if not ids:
            raise RuntimeError(f"No license text for {name}")
        return {
            "name": name,
            "version": version,
            "license": license_expression,
            "copyright": copyright,
            "homepage": homepage,
            "notice": notice,
            "category": category,
            "licenseTextIds": ids,
        }

    application_text_id = texts.add("GPL-3.0-only", (ROOT / "LICENSE").read_text(encoding="utf-8"))
    application = {
        "name": metadata["name"],
        "version": metadata["version"],
        "codename": metadata["codename"],
        "description": metadata["description"],
        "license": metadata["license"],
        "copyright": metadata["copyright"],
        "creators": metadata["creators"],
        "homepage": metadata["homepage"],
        "licenseTextIds": [application_text_id],
    }

    components: list[dict] = []

    # Bundled C/C++ sources.
    vc = ROOT / "vendor"
    components.append(
        component(
            "pigzpp",
            "1.1.2",
            "Zlib",
            [("LICENSE", (vc / "pigzpp" / "LICENSE").read_text(encoding="utf-8"))],
            copyright="Copyright (C) 2026 Thamme Gowda; Copyright (C) 2007-2023 Mark Adler",
            homepage="https://github.com/thammegowda/pigzpp",
            category="Bundled",
        )
    )
    components.append(
        component(
            "Zopfli",
            "1.0.3",
            "Apache-2.0",
            [("COPYING", (vc / "zopfli" / "COPYING").read_text(encoding="utf-8"))],
            copyright="Copyright 2011 Google Inc.",
            homepage="https://github.com/google/zopfli",
            category="Bundled",
        )
    )

    # Rust crates, including bundled rar-rs and arcmax notices.
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    directories, archives = cargo_registry()
    crate_packages = [
        package
        for package in lock["package"]
        if package.get("source", "").startswith("registry+")
    ]
    crate_packages.sort(key=lambda item: (item["name"].lower(), item["version"]))
    missing: list[str] = []
    for package in crate_packages:
        name = package["name"]
        version = package["version"]
        source = read_crate(name, version, directories, archives)
        if source is None:
            missing.append(f"{name}-{version}")
            continue
        info = source.metadata.get("package", {})
        expression = info.get("license") or "Unspecified"
        if name == "rar-rs":
            files = [("BSD-2-Clause", (vc / "rar-rs.txt").read_text(encoding="utf-8"))]
        elif name == "arcmax":
            files = [("MIT", (vc / "arcmax.txt").read_text(encoding="utf-8"))]
        else:
            files = list(source.files)
            if not files:
                files = fallback_license_texts(expression)
            elif info.get("license-file"):
                # Some crates carry the license only in a custom file.
                pass
        if not files:
            missing.append(f"{name}-{version} ({expression})")
            continue
        authors = info.get("authors") or []
        homepage = (
            info.get("homepage")
            or info.get("repository")
            or f"https://crates.io/crates/{name}"
        )
        components.append(
            component(
                name,
                version,
                expression,
                files,
                copyright="; ".join(authors),
                homepage=homepage,
                category="Rust crate",
            )
        )

    # Runtime libraries and toolchains that are linked or bundled in packages.
    components.extend(
        [
            component(
                "Qt",
                "6",
                "LGPL-3.0-only OR GPL-3.0-only",
                system_files("qt6"),
                copyright="Copyright (C) The Qt Company Ltd. and other contributors",
                homepage="https://www.qt.io/",
                category="System",
            ),
            component(
                "libarchive",
                "3.5+",
                "BSD-2-Clause AND BSD-4-Clause-UC",
                system_files("libarchive"),
                copyright="Copyright (c) 2003-2010 Tim Kientzle and contributors",
                homepage="https://libarchive.org/",
                category="System",
            ),
            component(
                "7-Zip",
                "26.06",
                "LGPL-2.1-or-later with unRAR restriction / BSD-3-Clause",
                system_files("7zip"),
                copyright="Copyright (C) 1999-2026 Igor Pavlov",
                homepage="https://www.7-zip.org/",
                category="System",
            ),
            component(
                "zlib / zlib-ng",
                "",
                "Zlib",
                system_files("zlib"),
                copyright="Copyright (C) 1995-2024 Jean-loup Gailly and Mark Adler",
                homepage="https://zlib.net/",
                category="System",
            ),
            component(
                "bzip2",
                "1.0.8",
                "bzip2 license (BSD-style)",
                system_files("bzip2"),
                copyright="Copyright (C) 1996-2019 Julian R Seward",
                homepage="https://sourceware.org/bzip2/",
                category="System",
            ),
            component(
                "XZ Utils / liblzma",
                "",
                "0BSD (liblzma)",
                system_files("xz"),
                copyright="Copyright (c) The XZ Utils authors and contributors",
                homepage="https://tukaani.org/xz/",
                category="System",
            ),
            component(
                "Zstandard",
                "",
                "BSD-3-Clause",
                system_files("zstd"),
                copyright="Copyright (c) Meta Platforms, Inc. and affiliates",
                homepage="https://facebook.github.io/zstd/",
                category="System",
            ),
            component(
                "GCC runtime libraries",
                "",
                "GPL-3.0-only WITH GCC Runtime Library Exception 3.1",
                system_files("gcc"),
                copyright="Copyright (C) Free Software Foundation, Inc.",
                homepage="https://gcc.gnu.org/",
                category="System",
            ),
            component(
                "MinGW-w64 runtime",
                "",
                "MinGW-w64 runtime licenses",
                system_files("mingw-w64"),
                copyright="Copyright (c) MinGW-w64 project contributors",
                homepage="https://www.mingw-w64.org/",
                category="System",
            ),
        ]
    )

    if missing:
        print("Warning: missing license inputs:", file=sys.stderr)
        for item in missing:
            print("  " + item, file=sys.stderr)

    bundle = {
        "application": application,
        "components": components,
        "texts": texts.items,
    }
    output_json = LICENSES / "third-party.json"
    output_json.write_text(
        json.dumps(bundle, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )

    def component_text(entry: dict) -> str:
        lines = ["=" * 80]
        title = entry["name"] + (f" {entry['version']}" if entry.get("version") else "")
        lines.append(title)
        lines.append("=" * 80)
        lines.append(f"License: {entry.get('license', '')}")
        for key, label in (("copyright", "Copyright"), ("creators", "Created by"), ("homepage", "Homepage"), ("description", "Description")):
            value = entry.get(key)
            if value:
                lines.append(f"{label}: {value}")
        if entry.get("notice"):
            lines.append(entry["notice"])
        lines.append("")
        for text_id in entry["licenseTextIds"]:
            item = texts.items[text_id]
            lines.append(f"--- {item['name']} ---")
            lines.append(item["text"].rstrip())
            lines.append("")
        return "\n".join(lines).rstrip() + "\n\n"

    output_txt = LICENSES / "THIRD_PARTY_LICENSES.txt"
    with output_txt.open("w", encoding="utf-8") as handle:
        handle.write(component_text(application))
        handle.write("THIRD-PARTY COMPONENTS\n\n")
        for entry in components:
            handle.write(component_text(entry))

    print(
        f"Wrote {len(components)} components, {len(texts.items)} license texts to "
        f"{output_json.relative_to(ROOT)} and {output_txt.relative_to(ROOT)}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
