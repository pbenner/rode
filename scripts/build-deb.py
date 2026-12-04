#!/usr/bin/env python3
"""Build an upstream Debian binary package without installing into the host."""

import argparse
import datetime
import gzip
import hashlib
import json
import os
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CARGO = os.environ.get("CARGO", "cargo")


def output(*command, cwd=ROOT):
    """Run an explicit build/inspection tool and return stripped UTF-8 stdout."""
    return subprocess.check_output(command, cwd=cwd, text=True).strip()


def build(package, binary, target=None, features=None):
    """Build a selected Cargo binary and resolve its reported artifact instead of assuming a target path."""
    command = [
        CARGO,
        "build",
        "--locked",
        "--release",
        "-p",
        package,
        "--bin",
        binary,
        "--message-format=json-render-diagnostics",
    ]
    if target:
        command += ["--target", target]
    if features:
        command += ["--features", features]
    executable = None
    with subprocess.Popen(command, cwd=ROOT, stdout=subprocess.PIPE, text=True) as process:
        for line in process.stdout:
            try:
                event = json.loads(line)
            except ValueError:
                print(line, end="")
                continue
            if event.get("reason") == "compiler-message":
                print(event["message"].get("rendered", ""), file=sys.stderr, end="")
            if event.get("reason") == "compiler-artifact" and event["target"]["name"] == binary:
                executable = event.get("executable") or executable
        if process.wait():
            raise ValueError(f"Cargo failed while building {binary}")
    if not executable:
        raise ValueError(f"Cargo did not report the {binary} executable")
    return Path(executable)


def check_elf(path, architecture, static=False):
    """Verify the target ELF architecture and, for helpers, absence of a dynamic interpreter."""
    with path.open("rb") as source:
        header = source.read(20)
    machines = {"amd64": 62, "arm64": 183}
    if (
        header[:6] != b"\x7fELF\x02\x01"
        or int.from_bytes(header[18:20], "little") != machines[architecture]
    ):
        raise ValueError(f"{path} does not match Debian architecture {architecture}")
    if static and "INTERP" in output("readelf", "-lW", str(path)):
        raise ValueError("The terminal helper must be static; build the musl rode-sessiond target")


def shared_dependencies(binary, maintainer):
    """Resolve Debian dependencies with dpkg-shlibdeps, limiting fallback to verified host libc/libgcc links."""
    with tempfile.TemporaryDirectory(prefix="rode-shlibdeps-") as directory:
        root = Path(directory)
        (root / "debian").mkdir()
        (root / "debian/control").write_text(
            f"Source: rode\nMaintainer: {maintainer}\n\nPackage: rode\nArchitecture: any\nDescription: native Rust editor\n"
        )
        process = subprocess.run(
            ["dpkg-shlibdeps", "-O", "-e" + str(binary)], cwd=root, text=True, capture_output=True
        )
        if process.returncode:
            if not Path("/var/lib/dpkg/status").is_file():
                # Project sandboxes often hide /var. A native GUI that links
                # only libc/libgcc can conservatively require this host's libc.
                # Never infer package names for any other linked libraries.
                needed = set(
                    re.findall(
                        r"Shared library: \[([^\]]+)\]", output("readelf", "-dW", str(binary))
                    )
                )
                known = {
                    "libc.so.6",
                    "libm.so.6",
                    "libgcc_s.so.1",
                    "ld-linux-x86-64.so.2",
                    "ld-linux-aarch64.so.1",
                }
                if "libc.so.6" in needed and needed <= known:
                    libc = output("getconf", "GNU_LIBC_VERSION")
                    if re.fullmatch(r"glibc [0-9]+(?:\.[0-9]+)+", libc):
                        print(
                            "Debian package database unavailable; using a conservative host-libc dependency.",
                            file=sys.stderr,
                        )
                        return f"libc6 (>= {libc.split()[1]}), libgcc-s1"
            raise ValueError(
                "dpkg-shlibdeps failed. Install dpkg-dev and ensure its package database is available.\n"
                "For an isolated build environment, --shlibs-depends can supply verified dependency constraints.\n"
                + process.stderr.strip()
            )
        for line in process.stdout.splitlines():
            if line.startswith("shlibs:Depends="):
                return line.partition("=")[2]
    raise ValueError("dpkg-shlibdeps did not return shared-library dependencies")


def epoch():
    """Choose SOURCE_DATE_EPOCH, the latest commit time or current time for package metadata."""
    if "SOURCE_DATE_EPOCH" in os.environ:
        value = int(os.environ["SOURCE_DATE_EPOCH"])
        if value < 0:
            raise ValueError("SOURCE_DATE_EPOCH must be nonnegative")
        return value
    if shutil.which("git"):
        result = subprocess.run(
            ["git", "log", "-1", "--format=%ct"], cwd=ROOT, text=True, capture_output=True
        )
        if result.returncode == 0:
            return int(result.stdout.strip())
    return int(time.time())


def compressed(path, data, timestamp):
    """Write gzip bytes with an explicit reproducible timestamp and no source filename."""
    with (
        path.open("wb") as destination,
        gzip.GzipFile(fileobj=destination, filename="", mode="wb", mtime=timestamp) as archive,
    ):
        archive.write(data)


def notices(binary):
    # The built dependency graph supplies exact source directories. Only notice
    # files are included; no repository tree or private development files.
    """Collect notices from the exact offline Cargo dependency graph and embedded syntax/theme acknowledgements."""
    rustc = os.environ.get("RUSTC", "rustc")
    host = next(
        line.removeprefix("host: ")
        for line in output(rustc, "-vV").splitlines()
        if line.startswith("host: ")
    )
    metadata = json.loads(
        output(
            CARGO,
            "metadata",
            "--locked",
            "--offline",
            "--format-version=1",
            "--filter-platform",
            host,
        )
    )
    # metadata also lists unused optional/dev dependencies. Match the normal and
    # build graph of the workspace binaries instead of attributing unused code.
    tree = output(
        CARGO,
        "tree",
        "--locked",
        "--offline",
        "--workspace",
        "--target",
        host,
        "--edges",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
    )
    active = set()
    for line in tree.splitlines():
        if not line.strip():
            continue
        match = re.match(r"^(\S+) v(\S+)(?: |$)", line)
        if not match:
            raise ValueError("Cannot identify a dependency in cargo tree output")
        active.add(match.groups())
    license_root = ROOT / "packaging/licenses"
    supplements = {
        package: group["files"]
        for group in json.loads((license_root / "manifest.json").read_text())
        for package in group["packages"]
    }
    sections = ["RODE third-party notices\n========================\n"]
    workspace = set(metadata["workspace_members"])
    for package in sorted(
        metadata["packages"], key=lambda value: (value["name"], value["version"])
    ):
        # A vendored/path dependency has no registry source either. Skip only
        # our own workspace crates, keeping their third-party dependencies.
        if (package["id"] in workspace and package["name"] != "rode-bwrap") or (
            package["name"],
            package["version"],
        ) not in active:
            continue
        source = Path(package["manifest_path"]).parent
        candidates = [
            path
            for path in source.iterdir()
            if path.is_file()
            and re.match(r"^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE)(?:[.\-]|$)", path.name, re.I)
        ]
        for directory in [source / "LICENSES", source / "licenses"]:
            if directory.is_dir():
                candidates.extend(path for path in directory.rglob("*") if path.is_file())
        if package.get("license_file"):
            candidates.append(source / package["license_file"])
        crate_has_license = bool(candidates)
        if package["name"] == "eotrs":
            # The README credits the libeot/Monotype port alongside the MPL text.
            candidates.append(source / "README.md")
        if package["name"] == "epaint_default_fonts":
            # The fonts have their own terms, separate from egui's Rust code.
            # Keep the complete upstream texts, including embedded copyrights.
            for name in [
                "Hack-Regular.txt",
                "OFL.txt",
                "UFL.txt",
                "emoji-icon-font-mit-license.txt",
            ]:
                path = source / "fonts" / name
                if not path.is_file():
                    raise ValueError(f"Missing bundled font license: {path}")
                candidates.append(path)
        pdf_assets = {
            "hayro-font": "assets/LICENSE_FOXIT",
            "hayro-cmap": "assets/LICENSE.txt",
            "hayro-interpret": "assets/CGATS_LICENSE.txt",
        }
        if package["name"] in pdf_assets:
            # Embedded PDF fonts, CMaps and color profiles have separate notices.
            path = source / pdf_assets[package["name"]]
            if not path.is_file():
                raise ValueError(f"Missing bundled PDF asset notice: {path}")
            candidates.append(path)
        if package["name"] == "oxml-layout":
            # Native Word layout embeds substitute fonts, whose terms and
            # subset notices are separate from the Rust engine's license.
            fonts = source / "fonts"
            font_notices = [
                path
                for path in fonts.iterdir()
                if path.is_file()
                and re.match(r"^(LICENSE|NOTICE|SUBSET)(?:[.\-]|$)", path.name, re.I)
            ]
            if not font_notices:
                raise ValueError("Missing bundled Word font notices")
            candidates.extend(font_notices)
        if package["name"] == "latex-rust":
            for name in ["fonts/stix-two-math/OFL.txt", "data/dvipsnames.tsv"]:
                path = source / name
                if not path.is_file():
                    raise ValueError(f"Missing bundled math asset notice: {path}")
                candidates.append(path)
        sections.append(
            f"\n{package['name']} {package['version']} — {package.get('license') or 'see upstream license'}\n"
        )
        for path in sorted(set(candidates)):
            name = path.relative_to(source) if path.is_relative_to(source) else path.name
            sections.append(f"\n--- {name} ---\n" + path.read_text(errors="replace") + "\n")
        extra = supplements.get(f"{package['name']}@{package['version']}", [])
        for entry in extra:
            path = license_root / entry["file"]
            data = path.read_bytes()
            if hashlib.sha256(data).hexdigest() != entry["sha256"]:
                raise ValueError(f"Upstream license snapshot checksum mismatch: {path.name}")
            sections.append(f"\n--- {entry['source']} ---\n" + data.decode() + "\n")
        if not crate_has_license and not extra:
            raise ValueError(
                f"Missing full license text for {package['name']} {package['version']}; "
                "review its upstream notices before packaging"
            )
        # Generic license texts need the concrete source-header attributions too.
        copyright_sources = {source / "src/lib.rs", source / "lib.rs"}
        if (source / "LICENSES").is_dir():
            copyright_sources.update(source.rglob("*.rs"))
        copyrights = sorted(
            {
                line.strip().removeprefix("//").strip()
                for path in copyright_sources
                if path.is_file()
                for line in path.read_text(errors="replace").splitlines()
                if re.match(r"^//\s*(?:Copyright\b|SPDX-FileCopyrightText:)", line)
            }
        )
        sections.extend(line + "\n" for line in copyrights)
    sysroot = Path(output(os.environ.get("RUSTC", "rustc"), "--print", "sysroot"))
    rust_docs = sysroot / "share/doc/rust"
    for path in sorted((rust_docs / "licenses").glob("*")) + [rust_docs / "COPYRIGHT-library.html"]:
        if path.is_file():
            sections.append(
                f"\nRust standard library — {path.name}\n" + path.read_text(errors="replace") + "\n"
            )
    for flag in ["--theme-licenses", "--syntax-licenses"]:
        sections.append(f"\nEmbedded definitions ({flag})\n" + output(str(binary), flag) + "\n")
    return "".join(sections).encode()


def main():
    """Validate build/package options and create a rootless archive without installing into the host."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--component",
        choices=["editor", "codex"],
        default="editor",
        help="build the editor (default) or the optional, independently versioned Codex runtime",
    )
    parser.add_argument(
        "--skip-build", action="store_true", help="package existing release binaries"
    )
    parser.add_argument(
        "--stocks", type=Path, help="existing Stocks extension executable (with --skip-build)"
    )
    parser.add_argument("--binary", type=Path, help="existing GUI executable (with --skip-build)")
    parser.add_argument(
        "--helper", type=Path, help="existing static terminal helper (with --skip-build)"
    )
    parser.add_argument(
        "--output", type=Path, help="output directory (default: Cargo target directory/debian)"
    )
    parser.add_argument(
        "--version", help="Debian version override, including optional revision/epoch"
    )
    parser.add_argument(
        "--maintainer",
        default="RODE contributors <maintainer@example.invalid>",
        help="package maintainer Name <email>; set before redistribution",
    )
    parser.add_argument(
        "--shlibs-depends", help="override dpkg-shlibdeps output for a verified build environment"
    )
    args = parser.parse_args()
    codex_component = args.component == "codex"
    if codex_component and (
        args.binary or args.helper or args.stocks or args.skip_build or args.shlibs_depends
    ):
        parser.error("--binary/--helper/--skip-build/--shlibs-depends apply only to the editor")
    if (args.binary or args.helper or args.stocks) and not args.skip_build:
        parser.error("--binary/--helper/--stocks require --skip-build")
    tools = ["dpkg", "dpkg-deb", "readelf"]
    if not codex_component:
        tools.extend([CARGO, "rustc"])
    for program in tools:
        if not shutil.which(program):
            raise ValueError(f"Missing build tool: {program}")
    if not codex_component and not args.shlibs_depends and not shutil.which("dpkg-shlibdeps"):
        raise ValueError("Install dpkg-dev to provide dpkg-shlibdeps")
    if not re.fullmatch(r"[^\r\n<>]+ <[^\s<>]+@[^\s<>]+>", args.maintainer):
        raise ValueError("Maintainer must be one line: Name <email>")
    if args.shlibs_depends and ("\n" in args.shlibs_depends or "\r" in args.shlibs_depends):
        raise ValueError("Dependencies must be a single control-field value")
    if codex_component:
        package_codex(args)
        return
    metadata = json.loads(output(CARGO, "metadata", "--locked", "--no-deps", "--format-version=1"))
    package = next(value for value in metadata["packages"] if value["name"] == "rode")
    target = Path(metadata["target_directory"])
    architecture = output("dpkg", "--print-architecture")
    if architecture not in ["amd64", "arm64"]:
        raise ValueError("Native Debian packaging supports amd64 and arm64")
    helper_target = {"amd64": "x86_64", "arm64": "aarch64"}[architecture] + "-unknown-linux-musl"
    if args.skip_build:
        binary = (args.binary or target / "release/rode").resolve()
        stocks = (args.stocks or target / "release/rode-stocks").resolve()
        helper = (
            args.helper or target / helper_target / "release/rode-sessiond-standalone"
        ).resolve()
        if not helper.is_file():
            raise ValueError(
                f"Missing static native helper: {helper}. "
                "Run cargo xtask build-helper, or select a built helper with --helper PATH."
            )
    else:
        binary = build("rode", "rode")
        stocks = build("rode-stocks", "rode-stocks")
        helper = Path(
            output(
                CARGO,
                "xtask",
                "build-helper",
                {"amd64": "x86_64", "arm64": "aarch64"}[architecture],
            )
        )
    check_elf(stocks, architecture)
    check_elf(binary, architecture)
    check_elf(helper, architecture, static=True)
    version = args.version or package["version"].replace("-", "~", 1) + "-1"
    shlibs = args.shlibs_depends or ", ".join(
        dict.fromkeys(
            part.strip()
            for executable in (binary, stocks)
            for part in shared_dependencies(executable, args.maintainer).split(",")
        )
    )
    if not shlibs.strip():
        raise ValueError("Shared-library dependency list must not be empty")
    files = {
        "usr/bin/rode": binary,
        "usr/bin/rode-stocks": stocks,
        "usr/bin/rode-sessiond": helper,
        "usr/share/applications/RODE.desktop": ROOT / "packaging/debian/RODE.desktop",
        "usr/share/icons/hicolor/scalable/apps/rode.svg": ROOT / "assets/rode.svg",
        "usr/share/doc/rode/copyright": ROOT / "LICENSE",
        "usr/share/doc/rode/README.Debian": ROOT / "packaging/debian/README.Debian",
        "usr/share/doc/rode/ARTWORK-LICENSING.md": ROOT / "docs/licensing.md",
    }
    print(
        write_package(
            args,
            "rode",
            version,
            architecture,
            args.output or target / "debian",
            files,
            {"usr/bin/rode", "usr/bin/rode-sessiond", "usr/bin/rode-stocks"},
            {
                "README.md.gz": (ROOT / "README.md").read_bytes(),
                "THIRD-PARTY-NOTICES.gz": notices(binary),
            },
            shlibs=shlibs,
        )
    )


def package_codex(args):
    """Build only the optional runtime; no Cargo tools, GUI build or core-package dependency."""
    manifest_path = ROOT / "packaging/codex.json"
    manifest = json.loads(manifest_path.read_text())
    architecture = output("dpkg", "--print-architecture")
    codex_arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(architecture)
    if codex_arch not in manifest["targets"]:
        raise ValueError(
            f"No pinned Codex runtime for {architecture}; build the editor without --component codex"
        )
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    if not target.is_absolute():
        target = ROOT / target
    suffix = Path(manifest["version"]) / codex_arch
    bundle = runpy.run_path(str(ROOT / "scripts/bundle-codex.py"))["prepare"](
        codex_arch, target / "codex" / suffix
    )
    executables = {"codex"} | set(manifest["targets"][codex_arch].get("helpers", {}))
    for name in executables:
        check_elf(bundle / name, architecture, static=True)
    files = {str(Path("usr/lib/rode/codex") / suffix / p.name): p for p in bundle.iterdir()}
    # A small selector lets the optional package choose its own pinned version;
    # the launcher verifies both this manifest and the versioned payload.
    files["usr/lib/rode/codex/manifest.json"] = manifest_path
    files["usr/share/doc/rode-codex/copyright"] = bundle / "LICENSE"
    files["usr/share/doc/rode-codex/README.Debian"] = ROOT / "packaging/debian/README.codex"
    notices = [f"OpenAI Codex {manifest['version']}\nSource: {manifest['release']}\n"]
    for notice in manifest["notices"]:
        notices.extend([f"\n{notice['source']}\n", (bundle / notice["file"]).read_text()])
    print(
        write_package(
            args,
            "rode-codex",
            args.version or manifest["version"] + "-1",
            architecture,
            args.output or target / "debian",
            files,
            {str(Path("usr/lib/rode/codex") / suffix / name) for name in executables},
            {"CODEX-NOTICES.gz": "".join(notices).encode()},
        )
    )


def write_package(
    args, name, version, architecture, destination, files, executables, documents, **fields
):
    """Assemble one allowlisted component with normalized metadata and atomic publication."""
    subprocess.run(["dpkg", "--validate-version", version], check=True)
    if "/" in version or any(character.isspace() for character in version):
        raise ValueError("Invalid package version")
    destination = destination.resolve()
    destination.mkdir(parents=True, exist_ok=True)
    timestamp = epoch()
    environment = dict(os.environ, SOURCE_DATE_EPOCH=str(timestamp))
    artifact = destination / f"{name}_{version.split(':', 1)[-1]}_{architecture}.deb"
    with tempfile.TemporaryDirectory(prefix=".rode-deb-", dir=destination) as directory:
        work = Path(directory)
        stage = work / "root"
        for payload_name, source in files.items():
            path = stage / payload_name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, path)
        documentation = stage / "usr/share/doc" / name
        for filename, data in documents.items():
            compressed(documentation / filename, data, timestamp)
        date = datetime.datetime.fromtimestamp(timestamp, datetime.timezone.utc).strftime(
            "%a, %d %b %Y %H:%M:%S +0000"
        )
        changelog = f"{name} ({version}) unstable; urgency=medium\n\n  * Package the {name} component.\n\n -- {args.maintainer}  {date}\n"
        compressed(documentation / "changelog.Debian.gz", changelog.encode(), timestamp)
        control = stage / "DEBIAN"
        control.mkdir()
        installed_size = sum(path.stat().st_size for path in stage.rglob("*") if path.is_file())
        template = (
            ROOT / "packaging/debian" / ("control.in" if name == "rode" else "control.codex.in")
        ).read_text()
        (control / "control").write_text(
            template.format(
                version=version,
                architecture=architecture,
                maintainer=args.maintainer,
                installed_size=(installed_size + 1023) // 1024,
                **fields,
            )
        )
        sums = [
            f"{hash_file(path, 'md5')}  {path.relative_to(stage)}\n"
            for path in sorted(stage.rglob("*"))
            if path.is_file() and control not in path.parents
        ]
        (control / "md5sums").write_text("".join(sums))
        for path in stage.rglob("*"):
            executable = str(path.relative_to(stage)) in executables
            path.chmod(0o755 if path.is_dir() or executable else 0o644)
            os.utime(path, (timestamp, timestamp))
        stage.chmod(0o755)
        os.utime(stage, (timestamp, timestamp))
        temporary = work / "package.deb"
        subprocess.run(
            [
                "dpkg-deb",
                "--root-owner-group",
                "-Zxz",
                "-z6",
                "--build",
                str(stage),
                str(temporary),
            ],
            env=environment,
            check=True,
            stdout=sys.stderr,
        )
        os.replace(temporary, artifact)
    return artifact


def hash_file(path, algorithm):
    """Stream checksums so optional large runtimes never require a whole-file buffer."""
    result = hashlib.new(algorithm)
    with path.open("rb") as source:
        while block := source.read(1024 * 1024):
            result.update(block)
    return result.hexdigest()


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Debian package build failed: {error}")
