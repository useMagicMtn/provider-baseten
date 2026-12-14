#!/bin/sh
set -eu
cd "$(dirname "$0")"
test -f LICENSE || { echo "Missing LICENSE" >&2; exit 1; }
cargo build --release --locked
python3 - <<'PACKAGE'
import gzip
import hashlib
import io
import json
import platform
import tarfile
import tomllib
from pathlib import Path

crate = tomllib.loads(Path("Cargo.toml").read_text())["package"]
name = crate["name"].removeprefix("magicmtn-provider-")
binary = (Path("target/release") / crate["name"]).read_bytes()
os_name = {"Darwin": "macos", "Linux": "linux"}[platform.system()]
arch = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64"}[platform.machine()]
manifest = {
    "name": name,
    "version": crate["version"],
    "protocol_version": crate["metadata"]["magicmtn"]["protocol-version"],
    "os": os_name,
    "arch": arch,
    "sha256": hashlib.sha256(binary).hexdigest(),
}

output = Path("dist") / f"{name}-{crate['version']}-{os_name}-{arch}.tar.gz"
output.parent.mkdir(exist_ok=True)
# Match the Registry builder without embedding local timestamps or file owners.
entries = [
    ("package.json", json.dumps(manifest).encode(), 0o644),
    ("provider", binary, 0o755),
    ("LICENSE", Path("LICENSE").read_bytes(), 0o644),
]
with (
    output.open("wb") as raw,
    gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed,
    tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as archive,
):
    for filename, data, mode in entries:
        info = tarfile.TarInfo(filename)
        info.size, info.mode = len(data), mode
        archive.addfile(info, io.BytesIO(data))
print(output)
PACKAGE
