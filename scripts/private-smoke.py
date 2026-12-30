"""Launch one funded trial, verify a fresh result through Rex, then tear it down."""

import argparse
import json
from pathlib import Path
import secrets
import subprocess
import tempfile


def call(*args):
    return subprocess.check_output(args, text=True)


def verify_result(host, session):
    token = secrets.token_hex(16)
    dest = "rbox-check-" + token
    rex = ["rex", "--timeout", "90s", "-S", "ssh://" + host]
    code = """import os,pathlib,sys
if os.geteuid()==0: raise SystemExit(1)
p=pathlib.Path.home()/sys.argv[1]
with p.open("x") as f: f.write(str(sum(range(101)))+" "+sys.argv[2])
"""
    call(
        *rex,
        "run",
        "-s",
        session,
        "--focus=false",
        "--wait",
        "--shell=none",
        "--",
        "python3",
        "-I",
        "-c",
        code,
        dest,
        token,
    )
    with tempfile.TemporaryDirectory() as folder:
        out = Path(folder) / "answer"
        call(*rex, "cp", "-s", session, ":" + dest, str(out))
        if out.read_text() != "5050 " + token:
            raise RuntimeError("incorrect worker output")


def smoke(proof):
    t = json.loads(proof.read_text())["target"]
    p = t["provider"]
    if p not in ("aws", "gcp"):
        raise ValueError("expected AWS or GCP trial")
    name = t["name"]
    args = [
        "rbox",
        "create",
        name,
        "--headless",
        "--provider",
        p,
        "--account",
        t["account"],
        "--region",
        t["region"],
        "--credit-receipt",
        str(proof),
    ]
    if t["zone"]:
        args.extend(["--zone", t["zone"]])
    state = Path.home() / ".local/share/rbox" / ("rbox-" + name) / "cloud"
    if (
        not name.isascii()
        or not name.replace("-", "").isalnum()
        or state.parent.exists()
    ):
        raise ValueError("choose a fresh workspace")
    resource = None
    try:
        created = json.loads(call(*args))
        resource = created["resource"]
        status = json.loads(call("rbox", "doctor", name))
        opened = json.loads(call("rbox", "open", name))
        if (
            status["resource"] != resource
            or opened["session_id"] != created["session_id"]
            or opened["created"]
        ):
            raise RuntimeError("identity or session mismatch")
        verify_result(created["host"], opened["session_id"])
    finally:
        if resource:
            call("rbox", "destroy", name, "--resource", resource)
        elif state.exists():
            print("Inspect partial launch and cleanup state at", state)
    print(json.dumps({"provider": p, "result": "verified", "cleaned": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    smoke(parser.parse_args().receipt)
