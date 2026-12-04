#!/usr/bin/env python3
"""Offline review build of the exact experimental broker/core source pair.

No downloads, installation, privilege, or runtime activation. The output is a
private candidate directory, not an enrollment decision or release artifact.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import subprocess
import tarfile
import tempfile
import tomllib

import stage


REPO = Path(__file__).resolve().parents[3]
PATCHES = REPO / "tests/core_dns_adapter"
MIHOMO = stage.PINNED_MIHOMO
SING_TUN = stage.PINNED_SING_TUN
PATCH_SHA = stage.PINNED_PATCHES
MAX_ARCHIVE = 128 * 1024 * 1024
MAX_TEST_RECEIPT = 1024 * 1024
GO_ARCH = {"x86_64": "amd64", "aarch64": "arm64"}
BUILD_ERRORS = (OSError, ValueError, tarfile.TarError,
                subprocess.CalledProcessError, subprocess.TimeoutExpired)


def qualified_tmpdir(environ=None):
    env = os.environ if environ is None else environ
    home = Path(env.get("HOME", ""))
    target = Path(env.get("TMPDIR", ""))
    # Caller supplies an already-private short HOME child. Never create,
    # remove, chmod or adopt the caller's directory; compiler/test children
    # have ordinary owned-temporary semantics. No long Unix-socket fallback.
    if (not home.is_absolute() or not target.is_absolute() or target.parent != home
            or target.name in ("", ".", "..") or len(os.fsencode(target)) > 32):
        raise stage.Refused("Qualified build needs a short private HOME TMPDIR.")
    hm, tm = home.lstat(), target.lstat()
    if (not stat.S_ISDIR(hm.st_mode) or hm.st_uid != os.getuid() or hm.st_mode & 0o7022
            or not stat.S_ISDIR(tm.st_mode) or tm.st_uid != os.getuid()
            or stat.S_IMODE(tm.st_mode) != 0o700):
        raise stage.Refused("Qualified compiler TMPDIR is unsafe.")
    return str(target)
CONDITIONAL_TESTS = {
    "github.com/metacubex/mihomo/hub/route": {
        "TestConditionalCloseExplicitReadiness", "TestConditionalCloseStrictRequest"},
    "github.com/metacubex/mihomo/tunnel/statistic": {
        "TestConditionalCloseReusedID", "TestConditionalCloseCannotReenroll",
        "TestConditionalCloseDelayedLeave", "TestConditionalCloseConcurrentConfirm",
        "TestConditionalCloseExhaustionAndFailure"},
}
RELEASE_DNS_TESTS = {
    "github.com/metacubex/mihomo/config": {
        "TestSystemDNSOption", "TestSystemDNSBrokerReadyCannotBeConfigured",
        "TestSystemDNSBrokerFixedVirtualResolver", "TestSystemDNSConflictingModeRejectedWhileParsing"},
    "github.com/metacubex/mihomo/listener/config": {
        "TestSystemDNSOwnershipChangeRequiresTunReplacement", "TestSystemDNSModeKeepsPacketPolicySeparate"},
    "github.com/metacubex/mihomo/listener/sing_tun": {
        "TestSystemDNSBrokerRefusesPolicyBeforeDeviceAccess", "TestSystemDNSBrokerRejectsUnsolicitedCompletionAndJoins",
        "TestSystemDNSBrokerAcquireRelease", "TestSystemDNSBrokerRejectsMalformedReplies",
        "TestSystemDNSBrokerRequiresExpectedPeer", "TestSystemDNSBrokerLossInvalidatesReady",
        "TestSystemDNSBrokerRefusesUnexpectedRights"},
}
TRAFFIC_TESTS = {
    "github.com/metacubex/mihomo/hub/route": {
        "TestOmaVLESSTrafficReadyStates", "TestOmaVLESSTrafficReadyStrictRequest",
        "TestOmaVLESSTrafficReadyRouterCORS", "TestSystemDNSControllerRejectsConflictingMode"},
}
DEVICE_TESTS = {
    "github.com/metacubex/mihomo/listener/sing_tun": {
        "TestSystemDNSDeviceFlavorExclusive"},
}
RELEASE_GO_SOURCES = frozenset({
    "config/config.go", "config/system_dns_test.go",
    "hub/route/configs.go", "hub/route/system_dns_test.go", "hub/route/traffic_ready.go",
    "hub/route/traffic_ready_test.go", "listener/config/tun.go", "listener/config/system_dns_test.go",
    "listener/listener.go", "listener/sing_tun/server.go", "listener/sing_tun/system_dns_linux.go",
    "listener/sing_tun/system_dns_linux_test.go",
})
GO_DIAGNOSTIC_LOCATION = re.compile(r"^(?:\./)?([\w/]+\.go):([0-9]{1,6}):([0-9]{1,5}): ", re.M)


def conditional_tests_completed(raw):
    return tests_completed(raw, CONDITIONAL_TESTS)


class TestReceiptRefused(stage.Refused):
    """Fixed diagnostic codes for the checked test-event stream."""


def tests_completed(raw, expected_tests):
    if not raw:
        raise TestReceiptRefused("no-events")
    if len(raw) > MAX_TEST_RECEIPT or not raw.endswith(b"\n"):
        raise TestReceiptRefused("incomplete-receipt")
    runs, passed, packages, started = set(), set(), set(), set()
    for line in raw.splitlines():
        try:
            event = json.loads(line, object_pairs_hook=stage.no_duplicate_keys)
        except stage.Refused as error:
            raise TestReceiptRefused("duplicate-field") from error
        except (ValueError, RecursionError) as error:
            raise TestReceiptRefused("invalid-json") from error
        if not isinstance(event, dict):
            raise TestReceiptRefused("invalid-event")
        action, package, test = event.get("Action"), event.get("Package"), event.get("Test")
        if not isinstance(package, str) or package not in expected_tests:
            raise TestReceiptRefused("unexpected-package")
        if package in packages:
            raise TestReceiptRefused("event-after-package-pass")
        if action in ("fail", "skip"):
            raise TestReceiptRefused("test-failed" if action == "fail" else "test-skipped")
        if action not in ("start", "run", "output", "pass"):
            raise TestReceiptRefused("unexpected-action")
        if test is not None and (not isinstance(test, str)
                                 or test.split("/", 1)[0] not in expected_tests[package]):
            raise TestReceiptRefused("unexpected-test")
        key = (package, test)
        if action == "start":
            if test is not None or package in started:
                raise TestReceiptRefused("invalid-package-start")
            started.add(package)
        elif package not in started:
            raise TestReceiptRefused("missing-package-start")
        elif action == "run":
            if test is None or key in runs:
                raise TestReceiptRefused("invalid-test-run")
            if "/" in test and (package, test.rsplit("/", 1)[0]) not in runs - passed:
                raise TestReceiptRefused("missing-subtest-parent")
            runs.add(key)
        elif action == "pass":
            target, member = (passed, key) if test is not None else (packages, package)
            if member in target or (test is not None and key not in runs):
                raise TestReceiptRefused("invalid-completion")
            if test is None and {name for pkg, name in passed if pkg == package and "/" not in name} != expected_tests[package]:
                raise TestReceiptRefused("missing-package-cases")
            if test is not None and any(pkg == package and name.startswith(test + "/")
                                        for pkg, name in runs - passed):
                raise TestReceiptRefused("unfinished-subtests")
            target.add(member)
    expected = {(package, name) for package, names in expected_tests.items() for name in names}
    if ({(package, name) for package, name in runs if "/" not in name} != expected
            or runs != passed or packages != set(expected_tests)):
        raise TestReceiptRefused("incomplete-tests")


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def source_phase(arguments):
    if "archive" in arguments: return "source-export"
    if "apply" in arguments: return "patch-check" if "--check" in arguments else "patch-apply"
    if "mod" in arguments:
        return "module-verify" if "verify" in arguments else "module-vendor" if "vendor" in arguments else "module-edit"
    if "test" in arguments:
        if "^TestConditionalClose" in arguments: return "conditional-tests"
        return "router-tests" if "./hub/route" in arguments else "dns-tests"
    if "build" in arguments:
        pairs = set(zip(arguments, arguments[1:]))
        broker = (Path(arguments[0]).name == "cargo"
                  or {("-p", "omavless-dns-broker"), ("--bin", "omavless-dns-broker")} <= pairs)
        return "broker-build" if broker else "core-build"
    return "source-step"


def public_failure(phase, reason, returncode=None, *, evidence="", source_output=()):
    exit_value = "unknown" if returncode is None else returncode
    timeout = " timeout" if reason == "timeout" else ""
    summary = f"qualified_build_failed phase={phase}{timeout}"
    if not source_output:
        summary += f" exit={exit_value} reason={reason}{evidence}"
    print(summary, file=sys.stderr)
    # Only the existing closed SOURCE mode supplies raw compiler output.
    budget = 16384
    for label, raw in source_output:
        raw = raw or b""
        part = raw[:budget]
        budget -= len(part)
        message = part.decode("utf-8", errors="replace")
        message = "".join(c if c in "\n\t" or c.isprintable() else "?" for c in message)
        if message:
            print("qualified_source_" + label, file=sys.stderr)
            print(message, end="" if message.endswith("\n") else "\n", file=sys.stderr)
        if len(raw) > len(part):
            print("qualified_source_diagnostic_truncated", file=sys.stderr)


class CommandRefused(stage.Refused):
    def __init__(self, returncode, reason):
        super().__init__("Offline reviewed build step failed.")
        self.returncode = returncode
        self.reason = reason


def go_failure_evidence(receipt, expected_tests):
    """Only print names admitted by the release selector, never Go Output."""
    try:
        with receipt.open("rb") as stream:
            raw = stream.read(MAX_TEST_RECEIPT + 1)
    except OSError:
        return ""
    if len(raw) > MAX_TEST_RECEIPT:
        return ""
    location = ""
    for line in raw.splitlines(keepends=True):
        if not line.endswith(b"\n"):
            break
        try:
            event = json.loads(line, object_pairs_hook=stage.no_duplicate_keys)
        except (ValueError, RecursionError):
            continue
        if not isinstance(event, dict):
            continue
        action, package, test = event.get("Action"), event.get("Package"), event.get("Test")
        if action == "build-fail":
            return " go=compile-failed" + location
        if not location and action == "build-output" and isinstance(event.get("Output"), str):
            for match in GO_DIAGNOSTIC_LOCATION.finditer(event["Output"]):
                path, line_number, column = match.groups()
                if path in RELEASE_GO_SOURCES:
                    location = f" source={path}:{line_number}:{column}"
                    break
        if action not in ("fail", "skip") or not isinstance(package, str) or package not in expected_tests:
            continue
        if test is None:
            return f" go={action} package={package}"
        name = test.split("/", 1)[0] if isinstance(test, str) else None
        if name in expected_tests[package]:
            return f" go={action} package={package} test={name}"
    return ""


@contextlib.contextmanager
def release_step(phase, enabled, *, receipt=None, expected_tests=None, command_completed=False):
    try:
        yield
    except BUILD_ERRORS as error:
        if enabled:
            code = 0 if command_completed else None
            if isinstance(error, CommandRefused):
                code, reason = error.returncode, error.reason
            elif isinstance(error, TestReceiptRefused):
                reason = str(error)
            elif isinstance(error, subprocess.TimeoutExpired):
                reason = "timeout"
            elif isinstance(error, subprocess.CalledProcessError):
                code, reason = error.returncode, "child-nonzero"
            elif isinstance(error, tarfile.TarError):
                reason = "invalid-source-archive"
            elif isinstance(error, OSError):
                reason = "io-error"
            else:
                reason = "refused"
            evidence = (go_failure_evidence(receipt, expected_tests)
                        if receipt is not None and expected_tests is not None else "")
            public_failure(phase, reason, code, evidence=evidence)
        raise


def command(arguments, *, cwd=None, env=None, output=None, public_diagnostics=False):
    sink = output.open("wb") if output else subprocess.PIPE if public_diagnostics else subprocess.DEVNULL
    try:
        result = subprocess.run(arguments, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                stdout=sink, stderr=subprocess.PIPE, timeout=600,
                                check=False)
    except subprocess.TimeoutExpired as error:
        if public_diagnostics:
            public_failure(source_phase(arguments), "timeout",
                           source_output=(("stderr", error.stderr), ("stdout", error.stdout)))
        raise
    finally:
        if output:
            sink.close()
    if result.returncode != 0 or len(result.stderr) > 2 * 1024 * 1024:
        reason = "child-nonzero" if result.returncode else "stderr-limit"
        if public_diagnostics:
            public_failure(source_phase(arguments), reason, result.returncode,
                           source_output=(("stderr", result.stderr),
                                          ("stdout", result.stdout if output is None else b"")))
        raise CommandRefused(result.returncode, reason)
    return result.stderr


def git_value(repository, *arguments):
    result = subprocess.run(["/usr/bin/git", "-C", str(repository), *arguments],
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=20,
                            env={"PATH": "/usr/bin:/bin", "LC_ALL": "C",
                                 "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"},
                            check=False)
    if result.returncode != 0:
        raise CommandRefused(result.returncode, "git-identity")
    if len(result.stdout) > 4096:
        raise stage.Refused("Pinned source identity is unavailable.")
    return result.stdout.decode("ascii").strip()


def export_git(repository, revision, destination, public_diagnostics=False):
    if git_value(repository, "rev-parse", "--verify", f"{revision}^{{commit}}") != revision:
        raise stage.Refused("Pinned upstream commit is absent.")
    archive = destination.parent / (destination.name + ".tar")
    git_env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C",
               "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}
    command(["/usr/bin/git", "-C", str(repository), "archive", "--format=tar",
             revision], env=git_env, output=archive, public_diagnostics=public_diagnostics)
    if archive.stat().st_size > MAX_ARCHIVE:
        raise stage.Refused("Pinned source archive exceeds its bound.")
    destination.mkdir()
    with tarfile.open(archive, "r:") as stream:
        stream.extractall(destination, filter="data")
    archive.unlink()


def reviewed_target(architecture, system, machine):
    if architecture not in GO_ARCH or system != "Linux" or machine != architecture:
        raise stage.Refused("A native Linux build for the selected architecture is required.")
    return GO_ARCH[architecture]


def reviewed_go(go, architecture):
    if architecture not in GO_ARCH:
        raise stage.Refused("A supported architecture is required.")
    path = Path(go)
    if (not path.is_absolute() or not path.is_file() or path.is_symlink()
            or not os.access(path, os.X_OK)):
        raise stage.Refused("An absolute local Go executable is required.")
    result = subprocess.run([str(path), "version"], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=10, check=False)
    if result.returncode != 0 or len(result.stdout) > 256:
        raise stage.Refused("Go toolchain identity is unavailable.")
    version = result.stdout.decode("ascii").strip()
    if (not version.startswith("go version go1.")
            or not version.endswith(" linux/" + GO_ARCH[architecture])):
        raise stage.Refused("The local Go toolchain does not match the selected architecture.")
    return version


def rust_version(path, name, pin, env):
    result = subprocess.run([path, "--version"], cwd=REPO, env=env,
                            stdin=subprocess.DEVNULL, capture_output=True,
                            timeout=10, check=False)
    if (result.returncode != 0 or result.stderr or not result.stdout
            or len(result.stdout) > 256):
        raise stage.Refused("Selected Rust toolchain identity is unavailable.")
    try:
        version = result.stdout.decode("ascii")
    except UnicodeError as error:
        raise stage.Refused("Selected Rust toolchain identity is invalid.") from error
    if not re.fullmatch(re.escape(name + " " + pin) + r"(?: \([ -~]+\))?\n?", version):
        raise stage.Refused("Selected Rust toolchain differs from the committed pin.")
    return version.removesuffix("\n")


def reviewed_rust(cargo=None, rustc=None):
    document = tomllib.loads((REPO / "rust-toolchain.toml").read_text(encoding="utf-8"))
    section = document.get("toolchain")
    pin = section.get("channel") if isinstance(section, dict) else None
    if not isinstance(pin, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", pin):
        raise stage.Refused("An exact committed Rust toolchain pin is required.")
    selected = {}
    for name, explicit in (("cargo", cargo), ("rustc", rustc)):
        value = explicit if explicit is not None else shutil.which(name)
        if value is None:
            raise stage.Refused("Selected Rust toolchain executable is unavailable.")
        path = Path(value)
        if not path.is_absolute() or not path.is_file() or not os.access(path, os.X_OK):
            raise stage.Refused("An absolute executable Rust toolchain path is required.")
        # Retain the selected invocation path: a normal rustup proxy dispatches
        # by argv[0]. Resolving that symlink to 'rustup' would select another CLI.
        selected[name] = str(path)
    env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": os.environ["HOME"],
           "CARGO_NET_OFFLINE": "true", "RUSTUP_TOOLCHAIN": pin,
           "RUSTUP_AUTO_INSTALL": "0", "RUSTC": selected["rustc"]}
    selected.update(pin=pin, env=env)
    for name in ("cargo", "rustc"):
        selected[name + "_version"] = rust_version(selected[name], name, pin, env)
    return selected


def recheck_rust(selected, env):
    for name in ("cargo", "rustc"):
        if rust_version(selected[name], name, selected["pin"], env) != selected[name + "_version"]:
            raise stage.Refused("Selected Rust toolchain changed during the build.")


def pair_patch_plan(flavor):
    _, _, patches = stage.pair_policy(flavor)
    return [(name, "sing-tun" if name == "sing-tun-descriptor.patch" else "mihomo")
            for name in patches]


def build(mihomo_git, sing_tun_git, go, architecture, output, flavor="experimental",
          *, cargo=None, rustc=None):
    _, schema, patches = stage.pair_policy(flavor)
    mihomo, mihomo_tag, sing_tun, sing_tun_tag = stage.pair_upstream(flavor)
    release = flavor == "release"
    close = flavor in ("release-close", "release-close-k1")
    k1 = flavor == "release-close-k1"
    tags = "with_gvisor,omavless_k1_device" if k1 else "with_gvisor"
    # Preserve the caller's HOME-backed compiler scratch also in ordinary
    # release builds. Explicit child environments must not silently fall back
    # to quota-limited /tmp. Closed-feature qualification remains stricter.
    with release_step("preflight", release):
        compiler_tmp = qualified_tmpdir() if close else os.environ.get("TMPDIR")
        output = stage.outside_git_destination(output)
        host = os.uname()
        go_arch = reviewed_target(architecture, host.sysname, host.machine)
        revision = git_value(REPO, "rev-parse", "HEAD")
        if len(revision) != 40 or git_value(REPO, "status", "--porcelain", "--untracked-files=no"):
            raise stage.Refused("The OmaVLESS source checkout must be committed and clean.")
        for filename, expected in patches.items():
            if digest(PATCHES / filename) != expected:
                raise stage.Refused("Reviewed patch identity changed.")
        go_version = reviewed_go(go, architecture)
        # Refuse a mismatched compiler before creating source/build scratch or
        # running Go. The receipt must name the compiler Cargo actually selects.
        rust = reviewed_rust(cargo, rustc)
    # New qualified SOURCE producer retains scratch on every outcome. Its
    # compiler-only files are diagnostic evidence, never uncertain VM state.
    with release_step("build-scratch", release):
        scratch_context = (contextlib.nullcontext(tempfile.mkdtemp(prefix=".omavless-dns-close-build-", dir=output.parent))
                           if close else tempfile.TemporaryDirectory(prefix=".omavless-dns-build-", dir=output.parent))

    def run(arguments, *, expected_tests=None, **options):
        phase = source_phase(arguments)
        receipt = options.get("output") if expected_tests is not None else None
        if receipt is not None:
            phase += "-command"
        with release_step(phase, release, receipt=receipt, expected_tests=expected_tests):
            return command(arguments, public_diagnostics=close, **options)

    with scratch_context as scratch:
        work = Path(scratch)
        if close:print("qualified_build_scratch="+str(work),file=sys.stderr)
        sources = work / "sources"
        with release_step("source-export", release):
            sources.mkdir()
            export_git(mihomo_git, mihomo, sources / "mihomo",close)
            export_git(sing_tun_git, sing_tun, sources / "sing-tun",close)
            export_git(REPO, revision, sources / "omavless",close)
        for name, directory in pair_patch_plan(flavor):
            patch = PATCHES / name
            git_env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C",
                       "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}
            run(["/usr/bin/git", "apply", "--check", str(patch)],
                    cwd=sources / directory, env=git_env)
            run(["/usr/bin/git", "apply", str(patch)],
                    cwd=sources / directory, env=git_env)
        go_env = {"PATH": "/usr/bin:/bin", "HOME": os.environ["HOME"],
                  "GOPROXY": "off", "GOSUMDB": "off", "GOTOOLCHAIN": "local",
                  "GOWORK": "off",
                  "GOOS": "linux", "GOARCH": go_arch, "CGO_ENABLED": "0"}
        if close:
            go_env.update(GOENV="off", GOMAXPROCS="4", TMPDIR=compiler_tmp)
        elif compiler_tmp:
            go_env["TMPDIR"] = compiler_tmp
        run([go, "mod", "edit", "-replace=github.com/metacubex/sing-tun=../sing-tun"],
                cwd=sources / "mihomo", env=go_env)
        if close:
            run([go, "mod", "verify"], cwd=sources / "mihomo", env=go_env)
        run([go, "mod", "vendor"], cwd=sources / "mihomo", env=go_env)
        with release_step("vendor-completion", release, command_completed=True):
            if not (sources / "mihomo/vendor/modules.txt").is_file():
                raise stage.Refused("Offline vendored dependency source is incomplete.")
        if release:
            # The Rust peer interop fixture remains an explicit opt-in.
            dns_tests = work / "release-dns-tests.json"
            names = sorted(set().union(*RELEASE_DNS_TESTS.values()))
            run([go, "test", "-json", "-mod=vendor", "-tags="+tags, "./listener/config",
                 "./config", "./listener/sing_tun", "-run", "^(" + "|".join(names) + ")$", "-count=1"],
                cwd=sources / "mihomo", env=go_env, output=dns_tests, expected_tests=RELEASE_DNS_TESTS)
            with release_step("dns-tests-completion", release, receipt=dns_tests,
                              expected_tests=RELEASE_DNS_TESTS, command_completed=True):
                with dns_tests.open("rb") as result:
                    tests_completed(result.read(MAX_TEST_RECEIPT + 1), RELEASE_DNS_TESTS)
            traffic_receipt = work / "traffic-ready-tests.json"
            run([go, "test", "-json", "-mod=vendor", "-tags="+tags, "./hub/route",
                 "-run", "^Test(OmaVLESSTrafficReady|SystemDNSControllerRejectsConflictingMode$)", "-count=1"],
                cwd=sources / "mihomo", env=go_env, output=traffic_receipt, expected_tests=TRAFFIC_TESTS)
            with release_step("router-tests-completion", release, receipt=traffic_receipt,
                              expected_tests=TRAFFIC_TESTS, command_completed=True):
                with traffic_receipt.open("rb") as result:
                    tests_completed(result.read(MAX_TEST_RECEIPT + 1), TRAFFIC_TESTS)
            print(f"release Go tests passed: DNS {len(names)}, route {sum(map(len, TRAFFIC_TESTS.values()))}",
                  flush=True)
        else:
            run([go, "test", "-mod=vendor", "-tags="+tags, "./listener/config",
                 "./config", "./listener/sing_tun", "-run", "TestSystemDNS", "-count=1"],
                cwd=sources / "mihomo", env=go_env)
        if k1:
            # One explicit original case required, not a successful zero-test
            # command or ABI assertion. Broader DNS tests above remain intact.
            device_receipt = work / "device-tests.json"
            run([go, "test", "-json", "-mod=vendor", "-tags="+tags,
                 "./listener/sing_tun", "-run", "^TestSystemDNSDeviceFlavorExclusive$", "-count=1"],
                cwd=sources / "mihomo", env=go_env, output=device_receipt)
            with device_receipt.open("rb") as result:
                tests_completed(result.read(MAX_TEST_RECEIPT + 1), DEVICE_TESTS)
        if close:
            # Actual existing seven conditional primitives, not zero-test ABI
            # metadata. No race-instrumentation claim with this CGO0 build.
            receipt_path = work / "conditional-tests.json"
            run([go, "test", "-json", "-mod=vendor", "-tags="+tags, "./tunnel/statistic",
                     "./hub/route", "-run", "^TestConditionalClose", "-count=1"],
                    cwd=sources / "mihomo", env=go_env, output=receipt_path)
            with receipt_path.open("rb") as result:
                conditional_tests_completed(result.read(MAX_TEST_RECEIPT + 1))
        package = work / "payload"
        package.mkdir()
        package.chmod(0o700)
        core = package / "mihomo"
        core_command = [go, "build", "-mod=vendor", "-tags="+tags, "-trimpath"]
        if close:
            core_command.append("-buildvcs=false")
        # Exact pinned upstream tag, not this product's version or ambient Git.
        # Preserve previously qualified experimental/closed build recipes.
        core_ldflags = "-s -w"
        if flavor == "release":
            core_ldflags += f" -X github.com/metacubex/mihomo/constant.Version={mihomo_tag}"
        run(core_command + ["-ldflags=" + core_ldflags, "-o", str(core), "."],
                cwd=sources / "mihomo", env=go_env)
        with release_step("core-identity", release):
            info = subprocess.run([go, "version", "-m", str(core)],
                                  stdin=subprocess.DEVNULL, capture_output=True,
                                  check=False, timeout=10)
            if info.returncode != 0:
                raise CommandRefused(info.returncode, "go-build-identity")
            if (len(info.stdout) > 65536
                    or b"path\tgithub.com/metacubex/mihomo" not in info.stdout
                    or ("-tags="+tags).encode() not in info.stdout
                    or b"CGO_ENABLED=0" not in info.stdout):
                raise stage.Refused("Reviewed core build identity is incomplete.")
        cargo_env = {**rust["env"], "CARGO_TARGET_DIR": str(work / "cargo-target")}
        if close:
            cargo_env["CARGO_BUILD_JOBS"] = "4"
            cargo_env["TMPDIR"] = compiler_tmp
        elif compiler_tmp:
            cargo_env["TMPDIR"] = compiler_tmp
        with release_step("broker-identity", release):
            recheck_rust(rust, cargo_env)
        cargo_command = [rust["cargo"], "build", "--release", "--locked", "--offline",
                         "-p", "omavless-dns-broker", "--bin", "omavless-dns-broker"]
        if flavor in ("release", "release-close", "release-close-k1"):
            cargo_command.extend(("--features", "k1-managed-device" if k1 else "release-package"))
        run(cargo_command,
                cwd=sources / "omavless", env=cargo_env)
        with release_step("broker-identity", release):
            recheck_rust(rust, cargo_env)
        with release_step("payload-stage", release):
            shutil.copy2(work / "cargo-target/release/omavless-dns-broker",
                         package / "omavless-dns-broker")
            stage.reviewed_binary(core, digest(core), architecture)
            stage.reviewed_binary(package / "omavless-dns-broker",
                                  digest(package / "omavless-dns-broker"), architecture)
            with tarfile.open(package / "corresponding-source.tar.xz", "w:xz") as stream:
                for name in ("mihomo", "sing-tun", "omavless"):
                    stream.add(sources / name, arcname=name, recursive=True)
            for name in ("mihomo", "sing-tun"):
                shutil.copy2(sources / name / "LICENSE", package / (name + ".LICENSE"))
            shutil.copy2(sources / "omavless/LICENSE", package / "omavless.LICENSE")
            receipt = {
                "schema": schema, "architecture": architecture, "omavless_commit": revision,
                "mihomo_commit": mihomo, "mihomo_tag": mihomo_tag,
                "sing_tun_commit": sing_tun, "sing_tun_tag": sing_tun_tag,
                "patch_sha256": patches, "go_version": go_version,
                "go_build_tags": tags, "go_dependency_mode": "vendor",
                "go_binary_sha256": digest(Path(go)),
                "rustc_version": rust["rustc_version"],
                "cargo_version": rust["cargo_version"],
                "cargo_lock_sha256": digest(sources / "omavless/Cargo.lock"),
                "sha256": {name: digest(package / name) for name in
                           ("mihomo", "omavless-dns-broker", "corresponding-source.tar.xz",
                            "mihomo.LICENSE", "sing-tun.LICENSE", "omavless.LICENSE")},
            }
            if flavor in ("release", "release-close", "release-close-k1"):
                receipt["package_flavor"] = flavor
                receipt["broker_feature"] = "k1-managed-device" if k1 else "release-package"
            if flavor == "release":
                receipt["traffic_ready_abi"] = 1
            if close:
                receipt.update(conditional_close_abi=1, go_cgo=False, go_buildvcs=False)
            if k1:
                receipt.update(managed_device="omavless0", enrollment_policy="omavless0-ipv4-development-v1",
                               managed_device_source=stage.K1_SOURCE)
            (package / "source-receipt.json").write_text(
                json.dumps(receipt, sort_keys=True, indent=2) + "\n", encoding="utf-8")
            if output.exists() or output.is_symlink():
                raise stage.Refused("The output destination already exists.")
            package.rename(output)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("mihomo-git", "sing-tun-git", "go", "output"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--arch", choices=tuple(GO_ARCH), required=True)
    parser.add_argument("--cargo", help="absolute local cargo executable (default: current PATH)")
    parser.add_argument("--rustc", help="absolute local rustc executable (default: current PATH)")
    parser.add_argument("--flavor", choices=("experimental", "release", "release-close", "release-close-k1"), default="experimental")
    args = parser.parse_args()
    try:
        receipt = build(args.mihomo_git, args.sing_tun_git, args.go,
                        args.arch, args.output, args.flavor, cargo=args.cargo, rustc=args.rustc)
    except BUILD_ERRORS:
        parser.exit(1, "Offline DNS pair build refused; no package installed or activated.\n")
    print("Offline DNS pair candidate built for " + receipt["architecture"] +
          " at source " + receipt["omavless_commit"] + ".")


if __name__ == "__main__":
    main()
