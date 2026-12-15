#!/usr/bin/env python3
"""Build provenance for the files CI builds (see build.yml): which source, which workflow run, which
toolchain made exactly these bytes.

    python3 tools/provenance.py DIST_DIR OUT.json

Writes an in-toto Statement (v1) with a SLSA Provenance v1 predicate whose subjects are the SHA-256 of
every file in DIST_DIR (apart from SHA256SUMS, its signature and OUT itself), sorted by name. It names
the repository, commit and ref, the workflow file and run, the runner, the Rust toolchain
(`RUSTC_VERSION`, or `rustc -V`) and the SHA-256 of Cargo.lock, so anyone can see what a download was
built from. This file is plain metadata; the signed statement is the GitHub artifact attestation the
release job makes over the same files (`gh attestation verify FILE --repo OWNER/REPO`), and SHA256SUMS
(signed with Sigstore) lists this file too.

Fails (exit 1, an ::error:: line) when there is nothing to describe.
"""

import hashlib
import json
import os
import subprocess
import sys

STATEMENT = "https://in-toto.io/Statement/v1"
PREDICATE = "https://slsa.dev/provenance/v1"
BUILD_TYPE = "https://github.com/NilsBriggen/leaf-notes/.github/workflows/build.yml@v1"
# never subjects: the checksum list and its signature describe the files, they aren't build output
SKIP = ("SHA256SUMS", "SHA256SUMS.sigstore.json")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def subjects(dist, out_name):
    """`{name, digest}` for every regular file in `dist`, sorted by name."""
    names = sorted(n for n in os.listdir(dist) if os.path.isfile(os.path.join(dist, n)) and n not in SKIP and n != out_name)
    return [{"name": n, "digest": {"sha256": sha256(os.path.join(dist, n))}} for n in names]


def rustc_version(env):
    v = env.get("RUSTC_VERSION", "").strip()
    if v:
        return v
    try:
        return subprocess.run(["rustc", "-V"], capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def statement(dist, out_name, env, lock_path="Cargo.lock"):
    subs = subjects(dist, out_name)
    if not subs:
        raise ValueError(f"no files in {dist} to describe")
    server = env.get("GITHUB_SERVER_URL", "https://github.com")
    repo = env.get("GITHUB_REPOSITORY", "local/leaf-notes")
    sha = env.get("GITHUB_SHA", "")
    ref = env.get("GITHUB_REF", "")
    workflow = env.get("GITHUB_WORKFLOW_REF", f"{repo}/.github/workflows/build.yml@{ref}")
    run_id, attempt = env.get("GITHUB_RUN_ID", "0"), env.get("GITHUB_RUN_ATTEMPT", "1")
    deps = [{"uri": f"git+{server}/{repo}@{ref}", "digest": {"gitCommit": sha}}]
    if os.path.isfile(lock_path):
        deps.append({"uri": "Cargo.lock", "digest": {"sha256": sha256(lock_path)}})
    return {
        "_type": STATEMENT,
        "subject": subs,
        "predicateType": PREDICATE,
        "predicate": {
            "buildDefinition": {
                "buildType": BUILD_TYPE,
                "externalParameters": {"workflow": {"ref": ref, "repository": f"{server}/{repo}", "path": ".github/workflows/build.yml"}, "workflowRef": workflow},
                "internalParameters": {"github": {"event_name": env.get("GITHUB_EVENT_NAME", ""), "runner_os": env.get("RUNNER_OS", ""), "runner_arch": env.get("RUNNER_ARCH", "")}, "rustc": rustc_version(env)},
                "resolvedDependencies": deps,
            },
            "runDetails": {
                "builder": {"id": f"{server}/{repo}/.github/workflows/build.yml"},
                "metadata": {"invocationId": f"{server}/{repo}/actions/runs/{run_id}/attempts/{attempt}"},
            },
        },
    }


def main(argv, env):
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    dist, out = argv[1], argv[2]
    try:
        st = statement(dist, os.path.basename(out), env)
    except (OSError, ValueError) as e:
        print(f"::error::provenance: {e}")
        return 1
    with open(out, "w", encoding="utf-8") as f:
        json.dump(st, f, indent=2, sort_keys=True)
        f.write("\n")
    print(f"provenance for {len(st['subject'])} files: {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv, os.environ))
