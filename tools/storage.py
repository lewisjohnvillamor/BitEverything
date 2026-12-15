"""Measure the real search engine on one or more user-selected test volumes.

Run after cargo build --release --locked --no-default-features --example probe.
Writes only inside a temporary subdirectory on each specified volume.
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

PROBE = (Path(__file__).resolve().parents[1] / "target" / "release" /
         "examples" / ("probe.exe" if os.name == "nt" else "probe"))


def elapsed(start):
    return round((time.perf_counter() - start) * 1000, 3)


def query(proc, text):
    proc.stdin.write(f"0 {text}\n")
    proc.stdin.flush()
    value = proc.stdout.readline()
    if not value:
        raise RuntimeError("Probe terminated during measurement")
    return int(value)


def measure(base, files, repeats):
    with tempfile.TemporaryDirectory(dir=base.resolve(), prefix="bit-storage-") as tmp:
        root = Path(tmp)
        folders = 1 + (files - 1) // 250
        for i in range(folders):
            d = root / f"project-{i:06}"
            d.mkdir()
            for j in range(i * 250, min(files, (i + 1) * 250)):
                (d / f"item-{j:09}.txt").touch()
        scan, updates, searches = [], [], []
        for _ in range(repeats):
            start = time.perf_counter()
            with subprocess.Popen([PROBE, root], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True) as proc:
                try:
                    count = int(proc.stdout.readline())
                    scan.append(elapsed(start))
                    if count != files + folders:
                        raise ValueError(f"Unexpected indexed count {count}")
                    for i in range(20):
                        start = time.perf_counter()
                        hits = query(proc, f"item-{(i * 257) % files:09}.txt")
                        searches.append(elapsed(start))
                        if hits != 1:
                            raise ValueError(f"Wrong query count {hits}")
                    path = root / "project-000000" / "watch-check.txt"
                    for expected in [1, 0, 1, 0]:
                        start = time.perf_counter()
                        if expected:
                            path.write_text("changed")
                        else:
                            path.unlink()
                        while query(proc, path.name) != expected:
                            if time.perf_counter() - start > 10:
                                raise TimeoutError("Index failed to converge")
                            time.sleep(0.005)
                        updates.append(elapsed(start))
                finally:
                    proc.stdin.close()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
        return {"files": files, "folders": folders, "launch_and_scan_ms": scan,
                "update_ms": updates, "median_scan_ms": statistics.median(scan),
                "median_update_ms": statistics.median(updates),
                "median_count_query_ms": statistics.median(searches)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("volumes", nargs="+", type=Path)
    parser.add_argument("--files", default=50000, type=int)
    parser.add_argument("--repeats", default=3, type=int)
    args = parser.parse_args()
    if min(args.files, args.repeats) <= 0:
        parser.error("Positive file and repeat counts required")
    for index, volume in enumerate(args.volumes):
        print(json.dumps({"volume": index + 1, **measure(volume, args.files, args.repeats)}))
