#!/usr/bin/env python3
"""Checks a filled set of winget manifests before it is submitted.

    python3 packaging/winget/check.py dist/winget/manifests/m/mystiqpilot/show-me/<version> \
        [--installer dist/show-me-<version>-windows-x86_64-winget.zip]

Validates every file against winget's own JSON schemas (fetched once from the
microsoft/winget-cli repository at a pinned tag into target/winget-schema/),
then checks what the schemas cannot: one version, installer and default
locale file, the same identifier and version in all of them, the folder
layout of the community repository, no placeholders left, and, with
--installer, the hash of the file the manifest points to.

`winget validate --manifest <folder>` on Windows checks the same and more;
this is for the Linux machine that builds the release. Needs PyYAML and
jsonschema.
"""
import argparse
import hashlib
import json
import pathlib
import sys
import urllib.request

import jsonschema
import yaml

WINGET_CLI_TAG = "v1.30.320"
SCHEMA_VERSION = "1.28.0"
SCHEMA_URL = ("https://raw.githubusercontent.com/microsoft/winget-cli/{tag}"
              "/schemas/JSON/manifests/v{ver}/manifest.{kind}.{ver}.json")
KINDS = ("version", "installer", "defaultLocale", "locale")


def schemas(folder: pathlib.Path) -> dict:
    folder.mkdir(parents=True, exist_ok=True)
    found = {}
    for kind in KINDS:
        path = folder / f"manifest.{kind}.{SCHEMA_VERSION}.json"
        if not path.exists():
            url = SCHEMA_URL.format(tag=WINGET_CLI_TAG, ver=SCHEMA_VERSION, kind=kind)
            with urllib.request.urlopen(url, timeout=30) as response:
                path.write_bytes(response.read())
        found[kind] = json.loads(path.read_text(encoding="utf-8"))
    return found


def main() -> int:
    root = pathlib.Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description="Checks a filled set of winget manifests.")
    parser.add_argument("folder", type=pathlib.Path)
    parser.add_argument("--installer", type=pathlib.Path)
    parser.add_argument("--schemas", type=pathlib.Path,
                        default=root / "target" / "winget-schema" / WINGET_CLI_TAG)
    args = parser.parse_args()

    known = schemas(args.schemas)
    errors = []
    manifests = {}
    for path in sorted(args.folder.glob("*.yaml")):
        text = path.read_text(encoding="utf-8")
        if "{{" in text:
            errors.append(f"{path.name}: placeholder left")
        data = yaml.safe_load(text)
        kind = data.get("ManifestType")
        if kind not in known:
            errors.append(f"{path.name}: unknown ManifestType {kind!r}")
            continue
        if data.get("ManifestVersion") != SCHEMA_VERSION:
            errors.append(f"{path.name}: ManifestVersion {data.get('ManifestVersion')} (expected {SCHEMA_VERSION})")
        validator = jsonschema.Draft7Validator(known[kind])
        for error in sorted(validator.iter_errors(data), key=lambda e: list(e.path)):
            where = "/".join(str(p) for p in error.path) or "(top)"
            errors.append(f"{path.name}: {where}: {error.message}")
        manifests.setdefault(kind, []).append((path, data))

    for kind in ("version", "installer", "defaultLocale"):
        if len(manifests.get(kind, [])) != 1:
            errors.append(f"needs exactly one {kind} manifest, found {len(manifests.get(kind, []))}")
    every = [item for items in manifests.values() for item in items]
    ids = {data.get("PackageIdentifier") for _, data in every}
    versions = {str(data.get("PackageVersion")) for _, data in every}
    if len(ids) != 1 or len(versions) != 1:
        errors.append(f"identifiers {sorted(ids)} and versions {sorted(versions)} differ between files")
    if ids and versions and len(ids) == 1 and len(versions) == 1:
        package_id, version = ids.pop(), versions.pop()
        for path, data in every:
            kind = data.get("ManifestType")
            expected = {"version": f"{package_id}.yaml",
                        "installer": f"{package_id}.installer.yaml"}.get(
                kind, f"{package_id}.locale.{data.get('PackageLocale')}.yaml")
            if path.name != expected:
                errors.append(f"{path.name}: should be named {expected}")
        parts = args.folder.resolve().parts
        layout = ["manifests", package_id[0].lower(), *package_id.split("."), version]
        if list(parts[-len(layout):]) != layout:
            errors.append(f"folder should end with {'/'.join(layout)}")
        if manifests.get("version") and manifests.get("defaultLocale"):
            default = manifests["version"][0][1].get("DefaultLocale")
            if default != manifests["defaultLocale"][0][1].get("PackageLocale"):
                errors.append(f"DefaultLocale {default} is not the defaultLocale file's PackageLocale")

    if args.installer and manifests.get("installer"):
        digest = hashlib.sha256(args.installer.read_bytes()).hexdigest().upper()
        for entry in manifests["installer"][0][1].get("Installers", []):
            if str(entry.get("InstallerSha256", "")).upper() != digest:
                errors.append(f"InstallerSha256 is not the hash of {args.installer.name} ({digest})")
            if not str(entry.get("InstallerUrl", "")).endswith("/" + args.installer.name):
                errors.append(f"InstallerUrl does not end with {args.installer.name}")

    for error in errors:
        print(f"winget check: {error}", file=sys.stderr)
    if not errors:
        print(f"winget check: {args.folder} passes the {SCHEMA_VERSION} schemas and the layout checks")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
