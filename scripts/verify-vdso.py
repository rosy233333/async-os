#!/usr/bin/env python3
"""Verify generated vDSO artifacts against the pinned vsched2 source tree."""

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path


def fail(message: str) -> None:
    print(f"verify-vdso: {message}", file=sys.stderr)
    raise SystemExit(1)


def run(command: list[str], **kwargs) -> str:
    result = subprocess.run(
        command,
        check=False,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        **kwargs,
    )
    if result.returncode != 0:
        fail(
            f"command failed ({result.returncode}): {' '.join(command)}\n"
            f"{result.stderr}"
        )
    return result.stdout


def run_combined(command: list[str], **kwargs) -> str:
    result = subprocess.run(
        command,
        check=False,
        text=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        **kwargs,
    )
    output = result.stdout + result.stderr
    if result.returncode != 0:
        fail(
            f"command failed ({result.returncode}): {' '.join(command)}\n{output}"
        )
    return output


def strip_line_comments(source: str) -> str:
    return "\n".join(
        line for line in source.splitlines() if not line.lstrip().startswith("//")
    )


def trait_methods(source: str) -> dict[str, list[str]]:
    """Return {trait_name: [method, ...]} from pub trait declarations."""
    traits: dict[str, list[str]] = {}
    for match in re.finditer(r"\bpub\s+trait\s+([A-Za-z0-9_]+)\s*\{", source):
        name = match.group(1)
        depth = 1
        index = match.end()
        while index < len(source) and depth:
            if source[index] == "{":
                depth += 1
            elif source[index] == "}":
                depth -= 1
            index += 1
        if depth:
            fail(f"unbalanced braces in trait {name}")
        body = source[match.end() : index - 1]
        traits[name] = re.findall(r"\bfn\s+([A-Za-z0-9_]+)\s*\(", body)
    return traits


def api_functions(source: str) -> list[str]:
    pattern = re.compile(
        r'(?s)#\[(?:unsafe\(no_mangle\)|no_mangle)\]\s*pub\s+'
        r'(unsafe\s+)?extern\s+"C"\s+fn\s+([A-Za-z0-9_]+)\s*'
        r"\([^{}]*\)[^{}]*\{"
    )
    return [match.group(2) for match in pattern.finditer(source)]


def unsafe_api_functions(source: str) -> set[str]:
    pattern = re.compile(
        r'(?s)#\[(?:unsafe\(no_mangle\)|no_mangle)\]\s*pub\s+'
        r'(unsafe\s+)?extern\s+"C"\s+fn\s+([A-Za-z0-9_]+)\s*'
        r"\([^{}]*\)[^{}]*\{"
    )
    return {
        match.group(2) for match in pattern.finditer(source) if match.group(1)
    }


def raw_functions(source: str) -> list[str]:
    names: list[str] = []
    for extern_body in re.findall(r'extern\s+"C"\s*\{([^{}]+)\}', source):
        names.extend(
            re.findall(r"\bfn\s+([A-Za-z0-9_]+)\s*\(\)\s*->\s*!\s*;", extern_body)
        )
    return names


def brace_body(source: str, declaration: str, name: str) -> str:
    match = re.search(declaration + re.escape(name) + r"\s*\{", source)
    if not match:
        fail(f"cannot find declaration for {name}")
    depth = 1
    index = match.end()
    while index < len(source) and depth:
        if source[index] == "{":
            depth += 1
        elif source[index] == "}":
            depth -= 1
        index += 1
    if depth:
        fail(f"unbalanced braces in {name}")
    return source[match.end() : index - 1]


def resolve_dep(manifest: Path, dependency: str) -> Path:
    text = manifest.read_text()
    pattern = (
        rf'(?m)^\s*{re.escape(dependency)}\s*=\s*\{{[^}}]*'
        r'\bpath\s*=\s*"([^"]+)"'
    )
    match = re.search(pattern, text)
    if not match:
        fail(f"{manifest}: no path dependency named {dependency}")
    path = Path(match.group(1))
    if path.is_absolute():
        fail(f"{manifest}: {dependency} still uses absolute path {path}")
    return (manifest.parent / path).resolve()


def helper_patch(manifest: Path) -> Path | None:
    text = manifest.read_text()
    match = re.search(
        r'\[patch\."https://github\.com/rosy233333/vdso_crate_template\.git"\]\s*'
        r'vdso_helper\s*=\s*\{\s*path\s*=\s*"([^"]+)"\s*\}',
        text,
    )
    if not match:
        return None
    path = Path(match.group(1))
    if path.is_absolute():
        fail(f"{manifest}: vdso_helper patch still uses absolute path {path}")
    return (manifest.parent / path).resolve()


def metadata(
    toolchain: str, manifest: Path, target: str, env_vars: dict[str, str]
) -> dict:
    env = os.environ.copy()
    env.update(env_vars)
    output = run(
        [
            "cargo",
            f"+{toolchain}",
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            target,
            "--manifest-path",
            str(manifest),
        ],
        env=env,
    )
    return json.loads(output)


def single_package(meta: dict, name: str, label: str) -> dict:
    matches = [package for package in meta["packages"] if package["name"] == name]
    if len(matches) != 1:
        fail(f"{label}: expected exactly one {name} package, found {len(matches)}")
    return matches[0]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--vsched2-dir", required=True, type=Path)
    parser.add_argument("--template-dir", required=True, type=Path)
    parser.add_argument("--template-commit", required=True)
    parser.add_argument("--toolchain", required=True)
    parser.add_argument("--arch", required=True)
    parser.add_argument("--features", required=True)
    parser.add_argument("--smp", required=True)
    parser.add_argument("--cpu-num", required=True)
    parser.add_argument("--log", required=True)
    args = parser.parse_args()

    out_dir = args.out_dir.resolve()
    vsched2_dir = args.vsched2_dir.resolve()
    template_dir = args.template_dir.resolve()
    target = {
        "riscv64": "riscv64gc-unknown-none-elf",
        "x86_64": "x86_64-unknown-none",
        "aarch64": "aarch64-unknown-none",
    }.get(args.arch)
    if target is None:
        fail(f"unsupported vDSO arch {args.arch}")
    if args.smp != args.cpu_num:
        fail("SMP and CPU_NUM differ")

    api_source = strip_line_comments((vsched2_dir / "src" / "api.rs").read_text())
    interface_source = strip_line_comments(
        (vsched2_dir / "src" / "interface.rs").read_text()
    )
    traits = trait_methods(interface_source)
    functions = api_functions(api_source)
    unsafe_functions = unsafe_api_functions(api_source)
    raws = raw_functions(api_source)
    vtable_functions = set(functions) | set(raws)
    if args.log == "1":
        vtable_functions.add("init_log")

    expected_symbols = {
        "panic_loop",
        *vtable_functions,
        *(f"init_vtable_{name}" for name in traits),
    }
    if "Task" not in traits:
        fail("pinned vsched2 has no Task trait")
    required_task_methods = {
        "state",
        "set_state",
        "set_action",
        "state_lock_acquire",
        "state_lock_release",
        "priority",
        "context_type",
        "restore_thread_context",
        "restore_trap_context",
        "poll",
        "set_wake_data",
        "set_irq_state",
        "get_irq_state",
    }
    missing_task_methods = required_task_methods - set(traits["Task"])
    if missing_task_methods:
        fail(f"pinned Task trait is missing expected methods: {sorted(missing_task_methods)}")
    forbidden_old_task_methods = {"match_set_state", "is_coroutine", "restore_context"}
    if forbidden_old_task_methods & set(traits["Task"]):
        fail("pinned Task trait still contains obsolete methods")

    map_text = (out_dir / "vdso_version.map").read_text()
    map_symbols = set(
        re.findall(
            r"[A-Za-z0-9_]+", map_text.split("global:", 1)[1].split("local:", 1)[0]
        )
    )
    if map_symbols != expected_symbols:
        fail(
            "vdso_version.map does not match the pinned source\n"
            f"  missing: {sorted(expected_symbols - map_symbols)}\n"
            f"  extra:   {sorted(map_symbols - expected_symbols)}"
        )

    nm_output = run(["nm", "-D", "--defined-only", str(out_dir / "libvsched2.so")])
    dyn_symbols: dict[str, int] = {}
    for line in nm_output.splitlines():
        parts = line.split()
        if len(parts) < 3:
            continue
        dyn_symbols[parts[2].split("@", 1)[0]] = int(parts[0], 16)
    dyn_names = set(dyn_symbols) - {"vdso"}
    if dyn_names != map_symbols:
        fail(
            "exported ELF symbols do not match vdso_version.map\n"
            f"  missing: {sorted(map_symbols - dyn_names)}\n"
            f"  extra:   {sorted(dyn_names - map_symbols)}"
        )

    generated_api = (out_dir / "libvsched2" / "src" / "api.rs").read_text()
    vtable_body = brace_body(generated_api, r"pub struct\s+", "VdsoVTable")
    fields = set(re.findall(r"pub\s+([A-Za-z0-9_]+)\s*:\s*Option<", vtable_body))
    missing_fields = (vtable_functions | {f"init_vtable_{name}" for name in traits}) - fields
    if missing_fields:
        fail(f"generated VdsoVTable is missing fields: {sorted(missing_fields)}")
    generated_signatures = {
        match.group(2): bool(match.group(1))
        for match in re.finditer(
            r"pub\s+(unsafe\s+)?fn\s+([A-Za-z0-9_]+)\s*\(", generated_api
        )
    }
    for name in functions:
        if generated_signatures.get(name) is not (name in unsafe_functions):
            fail(
                f"generated wrapper changed the safety of {name}: "
                f"expected unsafe={name in unsafe_functions}"
            )
        field = re.search(rf"pub\s+{re.escape(name)}\s*:\s*Option<([^\n]+)>", vtable_body)
        if not field:
            fail(f"generated VdsoVTable has no field for {name}")
        expected = "unsafe extern" if name in unsafe_functions else "extern"
        if expected not in field.group(1):
            fail(f"generated VdsoVTable field for {name} lost its safety qualifier")

    for trait_name, methods in traits.items():
        pattern = (
            rf'pub\s+init_vtable_{re.escape(trait_name)}\s*:\s*'
            r'Option<extern\s+"C"\s+fn\(([^)]*)\)>'
        )
        match = re.search(pattern, generated_api)
        if not match:
            fail(f"generated API has no init_vtable_{trait_name}")
        count = len([arg for arg in match.group(1).split(",") if arg.strip()])
        if count != len(methods):
            fail(
                f"init_vtable_{trait_name} has {count} arguments, "
                f"but the pinned trait has {len(methods)} methods"
            )

    offsets = {
        name: int(value, 16)
        for name, value in re.findall(
            r"//\s*([A-Za-z0-9_]+):\s*\n\s*let fn_ptr = base \+ 0x([0-9a-fA-F]+);",
            generated_api,
        )
    }
    expected_offsets = vtable_functions | {f"init_vtable_{name}" for name in traits}
    if set(offsets) != expected_offsets:
        fail(
            "generated wrapper offsets do not match the pinned API\n"
            f"  missing: {sorted(expected_offsets - set(offsets))}\n"
            f"  extra:   {sorted(set(offsets) - expected_offsets)}"
        )
    for name, offset in sorted(offsets.items()):
        if name not in dyn_symbols:
            fail(f"offset target not exported: {name}")
        if dyn_symbols[name] != offset:
            fail(
                f"offset mismatch for {name}: wrapper says 0x{offset:x}, "
                f"ELF has 0x{dyn_symbols[name]:x}"
            )

    host_manifest = out_dir / "libvsched2" / "Cargo.toml"
    wrapper_manifest = out_dir / "vdso_wrapper" / "Cargo.toml"
    for manifest in (host_manifest, wrapper_manifest):
        text = manifest.read_text()
        for path in re.findall(r'\bpath\s*=\s*"([^"]+)"', text):
            if os.path.isabs(path):
                fail(f"{manifest}: absolute dependency path remains: {path}")
    for manifest in (host_manifest, wrapper_manifest):
        if resolve_dep(manifest, "vsched2") != vsched2_dir:
            fail(f"{manifest}: vsched2 path does not resolve to {vsched2_dir}")
    wrapper_helper = helper_patch(wrapper_manifest)
    if wrapper_helper != (template_dir / "vdso_helper").resolve():
        fail("generated wrapper is not patched to the pinned template helper")

    env_vars = {"CPU_NUM": args.cpu_num, "SMP": args.smp, "VDSO_LOG": args.log}
    host_meta = metadata(args.toolchain, host_manifest, target, env_vars)
    host_vsched2 = single_package(host_meta, "vsched2", "host libvsched2")
    if Path(host_vsched2["manifest_path"]).resolve() != (
        vsched2_dir / "Cargo.toml"
    ).resolve():
        fail("host libvsched2 resolved vsched2 to an unexpected checkout")
    host_helper = single_package(host_meta, "vdso_helper", "host libvsched2")
    expected_git = (
        "git+https://github.com/rosy233333/vdso_crate_template.git"
        f"?rev={args.template_commit}#{args.template_commit}"
    )
    if host_helper.get("source") != expected_git:
        fail(
            "host libvsched2 resolved vdso_helper to an unexpected source: "
            f"{host_helper.get('source')}"
        )

    wrapper_meta = metadata(args.toolchain, wrapper_manifest, target, env_vars)
    wrapper_vsched2 = single_package(wrapper_meta, "vsched2", "generated wrapper")
    if Path(wrapper_vsched2["manifest_path"]).resolve() != (
        vsched2_dir / "Cargo.toml"
    ).resolve():
        fail("generated wrapper resolved vsched2 to an unexpected checkout")
    wrapper_helper_pkg = single_package(
        wrapper_meta, "vdso_helper", "generated wrapper"
    )
    if Path(wrapper_helper_pkg["manifest_path"]).resolve() != (
        template_dir / "vdso_helper" / "Cargo.toml"
    ).resolve():
        fail("generated wrapper did not resolve the adjacent pinned vdso_helper")
    if wrapper_helper_pkg.get("source") is not None:
        fail("generated wrapper helper is not the local patched path dependency")

    probe_env = os.environ.copy()
    probe_env.update(env_vars)
    probe_env["CARGO_TARGET_DIR"] = str(out_dir / "target")
    probe_output = run_combined(
        [
            "cargo",
            f"+{args.toolchain}",
            "rustc",
            "--manifest-path",
            str(vsched2_dir / "Cargo.toml"),
            "--lib",
            "--target",
            target,
            "--release",
            "--features",
            args.features,
            "--",
            "-Zprint-type-sizes",
        ],
        env=probe_env,
    )
    vvar_match = re.search(
        r"print-type-size type: `(?:[A-Za-z0-9_]+::)*VvarData`: (\d+) bytes",
        probe_output,
    )
    if not vvar_match:
        fail("cannot determine VvarData size from rustc -Zprint-type-sizes output")
    vvar_size = int(vvar_match.group(1))
    vvar_pages = (vvar_size + 4095) // 4096

    print(
        "verify-vdso: "
        f"{len(expected_symbols)} exports, {len(traits)} vtables, "
        f"{len(functions) + len(raws)} functions, helper sources verified "
        f"(template {args.template_commit[:8]})"
    )
    print(f"vvar_size={vvar_size}")
    print(f"vvar_pages={vvar_pages}")


if __name__ == "__main__":
    main()
