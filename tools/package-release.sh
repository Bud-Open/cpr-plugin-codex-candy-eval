#!/usr/bin/env bash
# Build and package through CPR's official CLI; never overwrite an existing release.
set -euo pipefail
umask 077
# 从工程外调用脚本时同样选用 SDK 所需工具链，显式环境覆盖仍由调用方决定。
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.99.1}"
root="$(cd "$(dirname "$0")/.." && pwd)"
cargo="${CARGO:-${HOME}/.cargo/bin/cargo}"
cli="${CPR_PLUGIN_CLI:-${HOME}/.cargo/bin/cpr-plugin}"
[[ -x "$cargo" ]] || cargo="$(command -v cargo)"
[[ -x "$cli" ]] || cli="$(command -v cpr-plugin)"
version="$(python3 - "$root/plugin.json" <<'PY'
import json,re,sys
value=json.load(open(sys.argv[1]))['version']
assert re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?',value)
print(value)
PY
)"
output="$root/dist/native-$version"
# Keep earlier candidates intact. A version can be packaged only into a new directory.
[[ ! -e "$output" ]] || { printf '%s\n' 'Release output already exists; refusing to overwrite.' >&2; exit 1; }
"$cargo" fmt --manifest-path "$root/Cargo.toml" -- --check
"$cargo" test --offline --locked --manifest-path "$root/Cargo.toml"
python3 -m unittest discover -s "$root/tests" -p 'test_*.py'
node "$root/tests/check-page.mjs" "$root"
node "$root/tools/build-page.mjs" "$root"
"$cargo" build --offline --locked --release --manifest-path "$root/Cargo.toml"
# 旧版 CLI 也能读取作者清单，但会写入错误的 RPC 版本。先验证再发布，避免占用正式版本目录。
mkdir -p "$root/dist"
stage="$(mktemp -d "$root/dist/.package-$version.XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
"$cli" package \
  --manifest "$root/plugin.json" \
  --binary "${CARGO_TARGET_DIR:-$root/target}/release/codex-proxy-plugin-candy-eval" \
  --target x86_64-unknown-linux-gnu \
  --resource-map "web=build/resources-$version/web" \
  --output-dir "$stage"
# Independently verify the official per-file digests and forbid external script resources.
python3 - "$stage" "$version" "$root/plugin.json" <<'PY'
import hashlib,json,sys,tarfile
from pathlib import Path
folder=Path(sys.argv[1]); version=sys.argv[2]
package=folder/f'nmbb.codex-candy-eval-{version}-x86_64-unknown-linux-gnu.tar.gz'
with tarfile.open(package) as archive:
    manifest=json.load(archive.extractfile('plugin.json'))
    assert manifest['version']==version
    source=json.loads(Path(sys.argv[3]).read_text())
    assert manifest['engines']==source['engines']
    if manifest['package']['protocolVersion'] != 9:
        raise SystemExit('打包器协议不匹配：请用 CPR 3.70.0 的 cpr-plugin（RPC v9）设置 CPR_PLUGIN_CLI。')
    assert set(archive.getnames())=={'plugin.json',*manifest['package']['files']}
    assert not any(name.endswith('.js') for name in manifest['resources'])
    for name,digest in manifest['package']['files'].items():
        assert hashlib.sha256(archive.extractfile(name).read()).hexdigest()==digest
actual=hashlib.sha256(package.read_bytes()).hexdigest()
assert package.with_name(package.name+'.sha256').read_text().split()[0]==actual
print(json.dumps({'version':version,'official_package':True,'file_digests_verified':True,'sha256':actual}))
PY
mv -Tn -- "$stage" "$output"
[[ ! -e "$stage" ]] || { printf '%s\n' 'Release output already exists; refusing to overwrite.' >&2; exit 1; }
trap - EXIT
