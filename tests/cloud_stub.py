#!/usr/bin/env python3
"""Process fixtures for private VM CLI tests. No provider or network calls."""

import json
from pathlib import Path
import sys

home = Path.home()
cmd = Path(sys.argv[0]).name
args = sys.argv[1:]
session = home / "session"
host = home / "host"
serial = "RBOXHOST ssh-ed25519 " + "A" * 68
with (home / "calls").open("a") as log:
    print(cmd, *args, file=log)


def emit(v):
    print(json.dumps(v))
    sys.exit(0)


if cmd == "curl":
    import io
    import zipfile
    import hashlib

    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr(zipfile.ZipInfo("rex"), b"stub")
    data = buf.getvalue()
    if "-o" in args:
        Path(args[args.index("-o") + 1]).write_bytes(
            data[::-1] if (home / "corrupt").exists() else data
        )
        sys.exit(0)
    emit(
        {
            "product": "rex",
            "channel": "stable",
            "commit": "a" * 40,
            "artifacts": [
                {
                    "filename": "rex-linux-amd64.zip",
                    "os": "linux",
                    "arch": "amd64",
                    "size": len(data),
                    "sha256": hashlib.sha256(data).hexdigest(),
                    "downloadUrl": "https://blob.superlogical.com/download/rex/stable/"
                    + "a" * 40
                    + "/rex-linux-amd64.zip",
                }
            ],
        }
    )
if cmd == "rex":
    if "hosts.put" in args:
        assert json.loads(args[-1])["host"] == {
            "label": "rbox-lab",
            "endpoints": ["ssh://rbox-lab"],
            "host_id": "id",
        }
        host.touch()
        emit({})
    if "remove" in args:
        host.unlink()
        emit({})
    if "hosts" in args:
        emit(
            {
                "hosts": [
                    {
                        "host": {
                            "label": "rbox-lab",
                            "host_id": "id",
                            "endpoints": ["ssh://rbox-lab"],
                        },
                        "held": False,
                    }
                ]
                if host.exists()
                else []
            }
        )

    if "server.status" in args:
        emit({"host_id": "id" if "-S" in args else "local"})
    if "new" in args and "demo" in args:
        emit({"session_id": "session:demo", "initial_windows": [{"window_id": "window:1", "block_ids": ["block:1"]}]})
    if "rename" in args:
        emit({})
    if "ls" in args:
        emit(
            {
                "sessions": [{"session_id": "session:lab", "label": "rbox-lab"}]
                if session.exists()
                else []
            }
        )
    if "new" in args:
        if (home / "fail-new").exists():
            sys.exit(1)
        session.touch()
        emit({"session_id": "session:lab"})
    if "run" in args:
        emit({"block_ids": ["block:1"]})
if cmd == "ssh":
    if "server install" in args[-1]:
        assert "--yes" not in args[-1]
        assert (home / "transferred").exists()
    elif "sha256sum" in args[-1]:
        import hashlib

        assert (
            hashlib.sha256(sys.stdin.buffer.read()).hexdigest() == args[-1].split()[-1]
        )
        (home / "transferred").touch()
    print("worker")
    sys.exit(0)
if cmd == "aws":
    if "get-caller-identity" in args:
        if "--query" in args:
            print("123456789012")
            sys.exit(0)
        emit({"Account": "123456789012"})
    if "describe-images" in args:
        emit({"Images": [{"ImageId": "ami-test", "CreationDate": "2026"}]})
    if "describe-instance-connect-endpoints" in args:
        emit({"InstanceConnectEndpoints": []})
    if "create-stack" in args:
        n = args[args.index("--stack-name") + 1]
        emit(
            {
                "StackId": f"arn:aws:cloudformation:us-east-1:123456789012:stack/{n}/unique"
            }
        )
    if "describe-stacks" in args:
        emit(
            {
                "Stacks": [
                    {
                        "Outputs": [
                            {"OutputKey": "Instance", "OutputValue": "i-test"},
                            {"OutputKey": "Endpoint", "OutputValue": "eice-test"},
                        ]
                    }
                ]
            }
        )
    if "describe-instances" in args:
        emit(
            {
                "Reservations": [
                    {
                        "Instances": [
                            {"InstanceId": "i-test", "State": {"Name": "running"}}
                        ]
                    }
                ]
            }
        )
    if "get-console-output" in args:
        emit({"Output": serial})
    if any(k in args for k in ("wait", "validate-template", "delete-stack")):
        emit({})
if cmd == "gcloud":
    if "billing" in args:
        emit(
            {
                "projectId": "box-test",
                "billingEnabled": True,
                "billingAccountName": "billingAccounts/test",
            }
        )
    if "projects" in args:
        print("box-test")
        sys.exit(0)
    if "services" in args:
        emit([{"config": {"name": p + ".googleapis.com"}} for p in ["compute", "iap"]])
    if "project-info" in args:
        emit({})
    if "zones" in args:
        emit({"status": "UP", "region": "regions/us-east1"})
    if "images" in args:
        emit({"selfLink": "image"})
    if "machine-types" in args:
        emit({})
    if "get-serial-port-output" in args:
        print(serial)
        sys.exit(0)
    if "create" in args or "list" in args:
        emit([{"id": "100"}])
    if "delete" in args:
        emit({})
    if "instances" in args:
        emit({"id": "100", "status": "RUNNING", "networkInterfaces": [{}]})
sys.exit(2)
