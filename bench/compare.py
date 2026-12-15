"""Run after cargo build --locked --release --example probe. No personal files."""
import ctypes as c
import hashlib
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess as sp
import tempfile
import time
import urllib.request
import zipfile

WIN = os.name == "nt"
PROBE = Path("target/release/examples/probe" + (".exe" if WIN else "")).resolve()
QUERIES = ["atlas", "invoice", "04291", ".pdf", "not-present"]
CAP = 2000


def fixture(root):
    expected = {q: set() for q in QUERIES}
    for i in range(200):
        folder = root / f"project-{i:03}"
        folder.mkdir(parents=True)
        for j in range(250):
            n = i * 250 + j
            prefix = ["Atlas", "invoice", "logo", "budget", "notes", "audio", "scan"][n % 7]
            ext = ["pdf", "png", "csv", "mp3", "txt"][n % 5]
            path = folder / f"{prefix}-{n:05}.{ext}"
            path.touch()
            for q in QUERIES:
                if q in path.name.lower():
                    expected[q].add(str(path))
    return expected


def rss(proc):
    if WIN:
        # PROCESS_MEMORY_COUNTERS: two DWORDs followed by eight SIZE_Ts
        buf = (c.c_size_t * 9)()
        if not c.windll.kernel32.K32GetProcessMemoryInfo(
                c.c_void_p(int(proc._handle)), c.byref(buf), c.sizeof(buf)):
            raise OSError("GetProcessMemoryInfo failed")
        return buf[2] / 2**20
    fields = Path(f"/proc/{proc.pid}/status").read_text().split("VmRSS:")[1]
    return int(fields.split()[0]) / 1024


class Bit:
    name = "BitEverything (headless)"
    def __init__(self, folder):
        self.proc = sp.Popen([PROBE, "-", folder], stdin=sp.PIPE, stdout=sp.PIPE,
                             text=True, encoding="utf8")
        assert int(self.proc.stdout.readline()) == 50200

    def search(self, q, limit):
        self.proc.stdin.write(f"{limit or 0xffffffff} {q}" + "\n")
        self.proc.stdin.flush()
        count = int(self.proc.stdout.readline())
        n = min(count, limit or count)
        return [self.proc.stdout.readline().rstrip() for _ in range(n)]

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=10)


class Plocate:
    name = "plocate (CLI)"
    def __init__(self, folder):
        self.db = folder.parent / "search.db"
        sp.run([shutil.which("updatedb.plocate") or "updatedb", "-U", folder,
                "-l", "0", "--prunepaths", "", "-o", self.db], check=True)

    def search(self, q, limit):
        cmd = ["plocate", "-b", "-i", "-d", self.db]
        result = sp.run(cmd + ([] if limit is None else ["-l", str(limit)]) + [q],
                        text=True, stdout=sp.PIPE)
        if result.returncode not in (0, 1):
            result.check_returncode()
        return result.stdout.splitlines()

    def close(self):
        print(f"plocate on-disk index {self.db.stat().st_size / 2**20:.2f} MiB")


def get(folder, archive, digest, member):
    path = folder / archive
    urllib.request.urlretrieve("https://www.voidtools.com/" + archive, path)
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f"Verify updated vendor download before changing hash for {archive}")
    with zipfile.ZipFile(path) as z:
        return z.extract(member, folder)


class Everything:
    name = "Everything 1.4.1.1032 (SDK)"
    @classmethod
    def prepare(cls, folder):
        if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
            raise RuntimeError("Use a fresh hosted Windows runner without an existing Everything instance")
        cls.exe = get(folder, "Everything-1.4.1.1032.x64.en-US.zip",
                      "705e0b46c6cbf74bd6082a6ebf77afac526868db9d7578f5dc1447f459484611",
                      "everything.exe")
        cls.sdk = c.WinDLL(get(folder, "Everything-SDK.zip",
                               "f5716d9513cce6b462b5170a0a2e7e081e191d9bcac6774f5decc061497df443",
                               "dll/Everything64.dll"))
        if cls.sdk.Everything_IsDBLoaded():
            raise RuntimeError("Existing instance detected")

    def __init__(self, folder):
        ini = folder.parent / "Everything.ini"
        ini.write_text("[Everything]\napp_data=0\nrun_as_admin=0\n"
                       "auto_include_fixed_volumes=0\nauto_include_removable_volumes=0\n"
                       "auto_include_fixed_refs_volumes=0\n"
                       f"folders={folder}\nfolder_monitor_changes=1\n"
                       "index_file_size=1\nindex_date_modified=1\n", encoding="utf8")
        self.proc = sp.Popen([self.exe, "-startup", "-config", ini,
                              "-db", folder.parent / "Everything.db"], cwd=folder.parent)
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            if self.sdk.Everything_IsDBLoaded():
                self.search("project-", CAP)
                if self.sdk.Everything_GetTotResults() >= 200:
                    return
            time.sleep(.01)
        self.close()
        raise TimeoutError("Everything index not ready")

    def search(self, q, limit):
        sdk = self.sdk
        sdk.Everything_SetSearchW(c.c_wchar_p(q))
        sdk.Everything_SetMax(limit or 0xffffffff)
        if not sdk.Everything_QueryW(1):
            raise RuntimeError(sdk.Everything_GetLastError())
        buf = c.create_unicode_buffer(1024)
        paths = []
        for i in range(sdk.Everything_GetNumResults()):
            sdk.Everything_GetResultFullPathNameW(i, buf, len(buf))
            paths.append(buf.value)
        return paths

    def close(self):
        self.sdk.Everything_Reset()
        self.proc.terminate()
        self.proc.wait(timeout=10)


def run(folder, expected, engine):
    start = time.perf_counter()
    client = engine(folder)
    print(f"{engine.name} launch + index {(time.perf_counter()-start)*1000:.1f} ms")
    try:
        if hasattr(client, "proc"):
            print(f"Working set after launch {rss(client.proc):.2f} MiB")
        for q, paths in expected.items():
            actual = client.search(q, None)
            if len(actual) != len(paths) or set(actual) != paths:
                raise AssertionError(f"{q}: {len(actual)} returned, {len(paths)} expected, "
                                     f"{len(set(actual) ^ paths)} different paths")
        print("All five full result sets verified.")
        for limit in [1, CAP]:
            print(f"Return up to {limit} paths")
            timings = {q: [] for q in QUERIES}
            for i in range(21):
                for q in QUERIES[i % 5:] + QUERIES[:i % 5]:
                    before = time.perf_counter_ns()
                    actual = client.search(q, limit)
                    elapsed = (time.perf_counter_ns() - before) / 1e6
                    assert len(set(actual)) == min(limit, len(expected[q]))
                    assert set(actual) <= expected[q]
                    if i:
                        timings[q].append(elapsed)
            for q, times in timings.items():
                print(f"{q:12} {len(expected[q]):5} hits, median {median(times):.3f} ms, "
                      f"p95 {sorted(times)[18]:.3f} ms")
    finally:
        client.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        folder = Path(tmp).resolve() / "fixture"
        if WIN:
            Everything.prepare(folder.parent)
        expected = fixture(folder)
        run(folder, expected, Bit)
        run(folder, expected, Everything if WIN else Plocate)
