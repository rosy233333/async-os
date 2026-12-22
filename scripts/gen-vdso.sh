#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PINS="$ROOT/scripts/vdso-pins.env"
OUT_DIR="$ROOT/vdso_output"
STAMP="$OUT_DIR/VDSO_STAMP"
WRAPPER_LOCK="$ROOT/scripts/vdso-wrapper.lock"

die() {
    echo "gen-vdso: $*" >&2
    exit 1
}

# shellcheck disable=SC1090
source "$PINS"

VSCHED2_DIR="${VSCHED2_DIR:-$ROOT/../vsched2}"
VDSO_TEMPLATE_DIR="$ROOT/../vdso_crate_template"
VDSO_LOG="${VDSO_LOG:-1}"
FORCE=0

case "${1:-}" in
    --force)
        FORCE=1
        shift
        ;;
    "")
        ;;
    *)
        die "usage: scripts/gen-vdso.sh [--force]"
        ;;
esac
[ "$#" -eq 0 ] || die "usage: scripts/gen-vdso.sh [--force]"

case "$VSCHED2_DIR" in
    /*) ;;
    *) VSCHED2_DIR="$PWD/$VSCHED2_DIR" ;;
esac
[ -d "$VSCHED2_DIR" ] || die "VSCHED2_DIR does not exist: $VSCHED2_DIR"
[ -d "$VDSO_TEMPLATE_DIR" ] || die "VDSO_TEMPLATE_DIR does not exist: $VDSO_TEMPLATE_DIR"

if [ -z "${SMP:-}" ]; then
    die "SMP must be set (for example SMP=4); CPU_NUM defaults to SMP"
fi
CPU_NUM="${CPU_NUM:-$SMP}"
[ "$SMP" = "$CPU_NUM" ] \
    || die "SMP ($SMP) and CPU_NUM ($CPU_NUM) must be equal when both are provided"
[[ "$SMP" =~ ^[1-9][0-9]*$ ]] || die "SMP must be a positive integer"
case "$VDSO_LOG" in
    0 | 1 | false | true | off | on)
        ;;
    *)
        die "VDSO_LOG must be 0/1/true/false"
        ;;
esac
case "$VDSO_LOG" in
    0 | false | off) VDSO_LOG=0 ;;
    *) VDSO_LOG=1 ;;
esac

if [ -n "${AX_ARCH:-}" ] && [ "$AX_ARCH" != "$VDSO_ARCH" ]; then
    die "AX_ARCH=$AX_ARCH is not the pinned vDSO arch $VDSO_ARCH"
fi

git_checkout() {
    local label="$1" dir="$2" expected="$3"
    [ "$(git -C "$dir" rev-parse --is-inside-work-tree 2>/dev/null || true)" = true ] \
        || die "$label is not a git checkout: $dir"
    local actual
    actual="$(git -C "$dir" rev-parse HEAD)"
    [ "$actual" = "$expected" ] \
        || die "$label is at $actual, expected pinned $expected ($dir)"
    [ -z "$(git -C "$dir" status --porcelain --untracked-files=all)" ] \
        || die "$label worktree is not clean: $dir"
}

git_checkout "vsched2" "$VSCHED2_DIR" "$VSCHED2_COMMIT"
git_checkout "vDSO template" "$VDSO_TEMPLATE_DIR" "$VDSO_TEMPLATE_COMMIT"
[ -f "$WRAPPER_LOCK" ] || die "missing wrapper lock seed: $WRAPPER_LOCK"

wrapper_lock_hash="$(python3 - "$WRAPPER_LOCK" <<'PY'
import sys

value = 0xcbf29ce484222325
for byte in open(sys.argv[1], "rb").read():
    value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
print(f"{value:016x}")
PY
)"

os_commit="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
if [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=all 2>/dev/null)" ]; then
    os_worktree=dirty
else
    os_worktree=clean
fi

stamp_core() {
    cat <<EOF
stamp_schema=1
vsched2_commit=$VSCHED2_COMMIT
vsched2_worktree=clean
template_commit=$VDSO_TEMPLATE_COMMIT
template_worktree=clean
helper_wrapper=path:$VDSO_TEMPLATE_DIR/vdso_helper
helper_host=git:$VDSO_TEMPLATE_COMMIT
wrapper_lock_fnv1a64=$wrapper_lock_hash
toolchain=$VDSO_TOOLCHAIN
arch=$VDSO_ARCH
features=$VDSO_FEATURES
smp=$SMP
cpu_num=$CPU_NUM
log=$VDSO_LOG
EOF
}

artifacts_ready() {
    [ -s "$OUT_DIR/libvsched2.so" ] \
        && [ -s "$OUT_DIR/libvsched2/Cargo.toml" ] \
        && [ -s "$OUT_DIR/libvsched2/src/api.rs" ] \
        && [ -s "$OUT_DIR/vdso_version.map" ]
}

if [ "$FORCE" -eq 0 ] && artifacts_ready && [ -f "$STAMP" ] \
    && grep -q '^vvar_size=' "$STAMP" && grep -q '^vvar_pages=' "$STAMP" \
    && [ "$(sed '/^os_commit=/d;/^os_worktree=/d;/^vvar_/d' "$STAMP")" = "$(stamp_core)" ]; then
    echo "gen-vdso: pinned inputs unchanged; keeping $OUT_DIR"
    exit 0
fi

rm -f "$STAMP"
mkdir -p "$OUT_DIR/vdso_wrapper"
cp "$WRAPPER_LOCK" "$OUT_DIR/vdso_wrapper/Cargo.lock"
echo "gen-vdso: generating vsched2=$VSCHED2_COMMIT template=$VDSO_TEMPLATE_COMMIT" \
    "toolchain=$VDSO_TOOLCHAIN SMP=$SMP CPU_NUM=$CPU_NUM log=$VDSO_LOG"

# Make exports the target RUSTFLAGS to recipes; the host generator must not use the RISC-V linker flags.
env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS \
    VSCHED2_DIR="$VSCHED2_DIR" \
    VDSO_OUT_DIR="$OUT_DIR" \
    VDSO_ARCH="$VDSO_ARCH" \
    VDSO_TOOLCHAIN="$VDSO_TOOLCHAIN" \
    VDSO_FEATURES="$VDSO_FEATURES" \
    VDSO_LOG="$VDSO_LOG" \
    CPU_NUM="$CPU_NUM" \
    SMP="$SMP" \
    cargo "+$VDSO_TOOLCHAIN" run --quiet \
    --locked \
    --manifest-path "$ROOT/scripts/vdso-gen/Cargo.toml"

cmp -s "$WRAPPER_LOCK" "$OUT_DIR/vdso_wrapper/Cargo.lock" \
    || die "generated wrapper Cargo.lock differs from $WRAPPER_LOCK; review dependency resolution and update the pinned lock explicitly"

# build_vdso 把调度器和相邻 helper 的绝对路径写进生成项目。生成完成后改写成
# 相对路径；生成的 .so 已经链接完毕，不依赖这次改写。
python3 - "$OUT_DIR" "$VSCHED2_DIR" "$VDSO_TEMPLATE_DIR" <<'PY'
import os
import pathlib
import sys

out_dir, vsched2_dir, template_dir = map(pathlib.Path, sys.argv[1:])
replacements = {
    str(vsched2_dir.resolve()): None,
    str((template_dir / "vdso_helper").resolve()): None,
}

for manifest in (out_dir / "libvsched2" / "Cargo.toml", out_dir / "vdso_wrapper" / "Cargo.toml"):
    text = manifest.read_text()
    for absolute in replacements:
        relative = os.path.relpath(absolute, manifest.parent.resolve())
        text = text.replace(f'"{absolute}"', f'"{relative}"')
    manifest.write_text(text)
PY

verify_output="$(python3 "$ROOT/scripts/verify-vdso.py" \
    --root "$ROOT" \
    --out-dir "$OUT_DIR" \
    --vsched2-dir "$VSCHED2_DIR" \
    --template-dir "$VDSO_TEMPLATE_DIR" \
    --template-commit "$VDSO_TEMPLATE_COMMIT" \
    --toolchain "$VDSO_TOOLCHAIN" \
    --arch "$VDSO_ARCH" \
    --features "$VDSO_FEATURES" \
    --smp "$SMP" \
    --cpu-num "$CPU_NUM" \
    --log "$VDSO_LOG")"
printf '%s\n' "$verify_output"
vvar_size="$(printf '%s\n' "$verify_output" | sed -n 's/^vvar_size=//p')"
vvar_pages="$(printf '%s\n' "$verify_output" | sed -n 's/^vvar_pages=//p')"
[ -n "$vvar_size" ] || die "verifier did not report the actual VvarData size"
[ -n "$vvar_pages" ] || die "verifier did not report the VVAR page count"

{
    stamp_core
    printf 'vvar_size=%s\n' "$vvar_size"
    printf 'vvar_pages=%s\n' "$vvar_pages"
    printf 'os_commit=%s\n' "$os_commit"
    printf 'os_worktree=%s\n' "$os_worktree"
} >"$STAMP"
echo "gen-vdso: wrote $STAMP"
