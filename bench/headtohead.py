"""BitEverything against Everything on the same files, on one fresh hosted
Windows runner, measured the same way for both.

Run after cargo build --locked --release --example probe. Generates its own
files: nothing personal is read. BIT_FILES sets how many (default 1,000,000).

Each engine indexes one generated folder, then the script measures:
  - launch to a complete index,
  - working set and private memory once indexed,
  - relaunch from its saved database to a complete index, and that file's size,
  - search latency over the same queries through each engine's own
    programmatic interface (the SDK for Everything, a pipe for BitEverything),
    after checking both return the same full result sets.

The two interfaces differ in cost, and Everything also keeps a window and
tray icon. Both are noted in the output; nothing here is a desktop UI test.

BIT_MODE=volumes puts the files on an NTFS volume of their own, made for the
run, and has both engines index every fixed volume of the machine whole, as
Everything does by default: each reads the volumes' file tables. Hidden and
system files are included for both. Result sets are compared for the
generated files; timings cover everything indexed.
"""
import ctypes as c
import os
from pathlib import Path
from statistics import median
import subprocess as sp
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).parent))
import compare  # noqa: E402  the shared download, hash and SDK code

WIN = os.name == "nt"
FILES = int(os.environ.get("BIT_FILES", "1000000"))
PER = 250
QUERIES = ["atlas", "invoice", "04291", ".pdf", "not-present", "regex:^scan-\\d+1\\.png$"]
ROUNDS = 11
VOLUMES = os.environ.get("BIT_MODE") == "volumes"


def volume():
    """An NTFS volume of its own, X:, in a growable virtual disk."""
    script = Path(tempfile.gettempdir()) / "bench-volume.txt"
    script.write_text('create vdisk file="D:\\bench.vhdx" maximum=16384 type=expandable\n'
                      "attach vdisk\ncreate partition primary\n"
                      "format fs=ntfs quick label=bench\nassign letter=X\n")
    sp.run(["diskpart", "/s", str(script)], check=True, stdout=sp.DEVNULL)
    return Path("X:/")


def fixed():
    """Every fixed volume, as Everything would index them."""
    k = c.windll.kernel32
    mask = k.GetLogicalDrives()
    return [f"{chr(65 + i)}:\\" for i in range(26)
            if mask >> i & 1 and k.GetDriveTypeW(f"{chr(65 + i)}:\\") == 3]


def fixture(root):
    """FILES empty files in FILES/PER folders, two levels deep."""
    names = ["Atlas", "invoice", "logo", "budget", "notes", "audio", "scan"]
    exts = ["pdf", "png", "csv", "mp3", "txt"]
    started = time.perf_counter()
    for i in range(FILES // PER):
        folder = root / f"group-{i // 100:03}" / f"project-{i:05}"
        folder.mkdir(parents=True)
        for j in range(PER):
            n = i * PER + j
            # Opening and closing is the cheapest way to make a file.
            os.close(os.open(folder / f"{names[n % 7]}-{n:07}.{exts[n % 5]}",
                             os.O_CREAT | os.O_WRONLY))
    print(f"{FILES} files in {FILES // PER} folders made in "
          f"{time.perf_counter() - started:.1f} s")


def memory(proc):
    """Working set and private bytes in MiB, as Task Manager counts them."""
    if not WIN:
        status = Path(f"/proc/{proc.pid}/status").read_text()
        rss = int(status.split("VmRSS:")[1].split()[0]) / 1024
        return rss, rss
    # PROCESS_MEMORY_COUNTERS_EX: cb and page faults, then nine SIZE_Ts, the
    # working set third and private usage last.
    buf = (c.c_size_t * 10)()
    c.cast(buf, c.POINTER(c.c_uint32))[0] = c.sizeof(buf)
    if not c.windll.kernel32.K32GetProcessMemoryInfo(
            c.c_void_p(int(proc._handle)), c.byref(buf), c.sizeof(buf)):
        raise OSError("GetProcessMemoryInfo failed")
    return buf[2] / 2**20, buf[9] / 2**20


class Bit:
    name = "BitEverything (probe)"

    def __init__(self, folder, db):
        # BIT_SAVE: the probe waits for its index file before it leaves.
        env = dict(os.environ, BIT_SAVE="1")
        roots = [str(folder)]
        if VOLUMES:
            roots = fixed()
            env["BIT_HIDDEN"] = "1"
        self.proc = sp.Popen([compare.PROBE, db, *roots], stdin=sp.PIPE, stdout=sp.PIPE,
                             stderr=sp.PIPE, text=True, encoding="utf8", env=env)
        # The count comes once the index is complete and checked against the
        # disk. A relaunch can search its saved index before that: the probe
        # says when, and that is read once it has gone.
        self.count = int(self.proc.stdout.readline())
        self.loaded = None

    def search(self, q, limit):
        self.proc.stdin.write(f"{limit} {q}\n")
        self.proc.stdin.flush()
        total = int(self.proc.stdout.readline())
        return total, [self.proc.stdout.readline().rstrip() for _ in range(min(total, limit))]

    def close(self):
        self.proc.stdin.close()
        _, err = self.proc.communicate(timeout=120)
        for line in err.splitlines():
            if line.startswith(("[", "settled")) and os.environ.get("BIT_TRACE"):
                print("   ", line)
            if line.startswith("saved index shown after"):
                self.loaded = float(line.split()[4]) / 1000


class Everything(compare.Everything):
    name = "Everything 1.4.1.1032 (SDK)"

    def __init__(self, folder, db):
        ini = folder.parent / "Everything.ini"
        where = ("auto_include_fixed_volumes=1\n" if VOLUMES else
                 "auto_include_fixed_volumes=0\nauto_include_removable_volumes=0\n"
                 f"auto_include_fixed_refs_volumes=0\nfolders={folder}\nfolder_monitor_changes=1\n")
        ini.write_text("[Everything]\napp_data=0\nrun_as_admin=0\n" + where +
                       "index_file_size=1\nindex_date_modified=1\n", encoding="utf8")
        self.proc = sp.Popen([self.exe, "-startup", "-config", ini, "-db", db],
                             cwd=folder.parent)
        self.loaded = None
        deadline = time.monotonic() + 1800
        while time.monotonic() < deadline:
            if self.sdk.Everything_IsDBLoaded():
                total, _ = self.search(f'"{folder}\\" file:' if VOLUMES else "file:", 1)
                if total >= FILES:
                    # Files and folders, as BitEverything counts entries.
                    self.count, _ = self.search("", 1)
                    return
            time.sleep(.005)
        self.close()
        raise TimeoutError("Everything index not ready")

    def search(self, q, limit):
        sdk = self.sdk
        sdk.Everything_SetSearchW(c.c_wchar_p(q))
        sdk.Everything_SetRegex(0)
        sdk.Everything_SetMax(limit)
        if not sdk.Everything_QueryW(1):
            raise RuntimeError(sdk.Everything_GetLastError())
        buf = c.create_unicode_buffer(1024)
        paths = []
        for i in range(sdk.Everything_GetNumResults()):
            sdk.Everything_GetResultFullPathNameW(i, buf, len(buf))
            paths.append(buf.value)
        return sdk.Everything_GetTotResults(), paths

    def close(self):
        self.sdk.Everything_Reset()
        # Asked to exit, Everything writes its database. One that does not
        # leave would not have written it: the comparison is void.
        sp.run([self.exe, "-exit"], check=False)
        self.proc.wait(timeout=300)


def launch(engine, folder, db, label):
    started = time.perf_counter()
    client = engine(folder, db)
    elapsed = time.perf_counter() - started
    time.sleep(2)
    working, private = memory(client.proc)
    print(f"{engine.name}: {label} {elapsed:.2f} s, {client.count} files and folders, "
          f"working set {working:.1f} MiB, private {private:.1f} MiB")
    return client


def results(engine, folder, db):
    """Every full result set, then timings, then a relaunch from disk."""
    client = launch(engine, folder, db, "launch to a complete index")
    full, times = {}, {q: {1: [], 2000: []} for q in QUERIES}
    try:
        for q in QUERIES:
            full[q] = client.search(q, 10**9)
        for _ in range(ROUNDS):
            for q in QUERIES:
                for limit in (1, 2000):
                    before = time.perf_counter_ns()
                    client.search(q, limit)
                    times[q][limit].append((time.perf_counter_ns() - before) / 1e6)
    finally:
        client.close()
    for q in QUERIES:
        # The first round warms up; the rest count.
        one, page = times[q][1][1:], times[q][2000][1:]
        print(f"  {q:28} {full[q][0]:8} hits  first {median(one):8.2f} ms  "
              f"2000 paths {median(page):8.2f} ms")
    if not Path(db).exists() or Path(db).stat().st_size == 0:
        raise AssertionError(f"{engine.name} left no saved database; a relaunch would rescan")
    print(f"  saved database {Path(db).stat().st_size / 2**20:.1f} MiB")
    client = launch(engine, folder, db, "relaunch to a complete index")
    client.close()
    if client.loaded is not None:
        print(f"  searchable from its database after {client.loaded:.2f} s")
    return full


if __name__ == "__main__":
    if WIN:
        print(f"Windows {sys.getwindowsversion().build}, {os.cpu_count()} logical CPUs")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        base = Path(tmp).resolve()
        folder = (volume() if VOLUMES else base) / "fixture"
        if WIN:
            compare.Everything.prepare(base)
            Everything.exe, Everything.sdk = compare.Everything.exe, compare.Everything.sdk
        fixture(folder)
        if VOLUMES:
            # A cloud machine's disk is fetched from storage the first time
            # each part is read, so whoever reads the file tables first pays
            # for both. One uncounted read leaves them alike for each.
            started = time.perf_counter()
            Bit(folder, "-").close()
            print(f"Every volume's file table read once, uncounted: {time.perf_counter() - started:.2f} s")
        bit = results(Bit, folder, base / "bit.index")
        if WIN:
            other = results(Everything, folder, base / "Everything.db")
            # Both must agree on what they find before their timings mean anything.
            # Over whole volumes, each may count system files the other does
            # not: the generated files are what both must agree on.
            mine = str(folder).lower()
            ours = lambda paths: {p for p in paths if p.lower().startswith(mine)}
            for q in QUERIES:
                a, b = ours(bit[q][1]), ours(other[q][1])
                if a != b or (not VOLUMES and bit[q][0] != other[q][0]):
                    raise AssertionError(f"{q}: BitEverything {len(a)}, Everything {len(b)}")
            print("Both engines returned the same full result set for every query"
                  + (" within the generated files." if VOLUMES else "."))
