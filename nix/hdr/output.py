"""Switch the kiosk's active HDMI output through its own KWin session.

Only the fixed hdr/sdr operations are accepted. No elevated privileges or
desktop services are required. A per-session lock serializes app and launcher
cleanup; failed HDR requests attempt SDR before reporting failure.
"""

import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time

DOCTOR = "@kscreen-doctor@"


def config():
    result = subprocess.run([DOCTOR, "-j"], check=True, capture_output=True,
                            text=True, timeout=8)
    return json.loads(result.stdout)["outputs"]


def switch(hdr):
    outputs = config()
    connected = [output for output in outputs
                 if output["connected"] and output["enabled"]
                 and output["name"].startswith("HDMI")]
    if len(connected) != 1:
        raise RuntimeError("Expected exactly one active HDMI output")
    output = connected[0]
    setting = "enable" if hdr else "disable"
    subprocess.run([DOCTOR, f"output.{output['name']}.hdr.{setting}",
                    f"output.{output['name']}.wcg.{setting}"],
                   check=True, timeout=8, capture_output=True, text=True)
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        current = next((item for item in config() if item["name"] == output["name"]), None)
        if current and current.get("hdr") == hdr and current.get("wcg") == hdr:
            print(f"HTPC_OUTPUT {'HDR' if hdr else 'SDR'} {output['name']}", flush=True)
            return
        time.sleep(0.1)
    raise RuntimeError("KWin did not confirm the requested output mode")


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in ("hdr", "sdr"):
        raise SystemExit("Usage: htpc-hdr-output hdr|sdr")
    os.environ["QT_QPA_PLATFORM"] = "wayland"
    owner = os.getppid()
    hdr = sys.argv[1] == "hdr"
    if not os.environ.get("XDG_RUNTIME_DIR"):
        print("HTPC_OUTPUT requires the kiosk's Wayland session", file=sys.stderr)
        return 1
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    with (runtime / "htpc-hdr-output.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            # A helper orphaned while waiting for the lock must not re-enable
            # HDR after the launcher's crash cleanup has already restored SDR.
            if hdr and (owner == 1 or os.getppid() != owner):
                return 1
            switch(hdr)
            if hdr and os.getppid() != owner:
                switch(False)
                return 1
        except (RuntimeError, subprocess.SubprocessError, ValueError) as error:
            if sys.argv[1] == "hdr":
                try:
                    switch(False)
                except (RuntimeError, subprocess.SubprocessError, ValueError):
                    pass
            print(f"HTPC_OUTPUT failed: {error}", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
