"""How long until results can be searched: a first index, a relaunch from the
saved index, and a relaunch after changes made while nothing was running.

Run after cargo build --locked --release --no-default-features --example probe.
No personal files are read. The fixture is made of empty files in a temporary
folder, BIT_FILES of them. On Linux that folder alone is indexed and plocate's
updatedb is the comparison. On Windows every fixed NTFS volume is indexed, as
Everything does by default, and only names from the fixture are looked up.
"""
import ctypes as c
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import tempfile
import time

from compare import get, rss

WIN = os.name == "nt"
PROBE = Path("target/release/examples/probe" + (".exe" if WIN else "")).resolve()
FILES = int(os.environ.get("BIT_FILES", 20_000 if WIN else 200_000))
PER_FOLDER = 16
# No other name on a volume holds this, so counts of matches are exact.
TOKEN = f"bx{os.getpid()}x"
KINDS = ["record", "added", "renamed"]
READS = ["openat", "getdents64", "statx", "fstat", "inotify_add_watch"]


def fixture(root):
    # Three levels deep, 16 files to a folder, like a home folder of projects.
    for i in range(0, FILES, PER_FOLDER):
        n = i // PER_FOLDER
        folder = root / f"area-{n % 40:02}" / f"project-{n // 40 % 50:02}" / f"part-{n // 2000:04}"
        folder.mkdir(parents=True, exist_ok=True)
        for j in range(i, min(i + PER_FOLDER, FILES)):
            (folder / f"{TOKEN}record-{j:07}.dat").touch()


def change(root, round):
    """Everything a closed app can miss: new, deleted and renamed names, a new
    tree and a removed one."""
    folders = sorted(p for p in root.glob("*/*/part-*") if p.is_dir())
    folders = folders[round:: max(1, len(folders) // 41)][:41]
    shutil.rmtree(folders.pop())
    for n, folder in enumerate(folders):
        for i in range(4):
            (folder / f"{TOKEN}added-{round}-{n:03}-{i}.new").touch()
        first, second = sorted(folder.glob(f"{TOKEN}record-*"))[:2]
        first.unlink()
        second.rename(folder / f"{TOKEN}renamed-{round}-{n:03}.dat")
    fresh = root / "area-00" / f"arrived-{round}"
    for i in range(3):
        (fresh / f"deep-{i}").mkdir(parents=True)
        for j in range(20):
            (fresh / f"deep-{i}" / f"{TOKEN}added-{round}-tree-{i}-{j}.new").touch()


def truth(root):
    """What a search for each kind of name has to count, from the disk itself."""
    names = [p.name for p in root.rglob(f"{TOKEN}*")]
    return {kind: sum(TOKEN + kind in name for name in names) for kind in KINDS}


def calls(log):
    counts = dict.fromkeys(READS, 0)
    for line in log.read().splitlines():
        fields = line.split()
        if fields and fields[-1] in counts:
            counts[fields[-1]] = int(fields[3])
    return ", ".join(f"{counts[name]} {name}" for name in READS)


def strace(log):
    return ["strace", "-f", "-c", "-o", log.name, "-e", "trace=" + ",".join(READS)]


def bit(roots, home, label, expect, trace=False, saved=True, name="index.bin", detail=False):
    cache = home / name
    before = cache.stat().st_mtime_ns if cache.exists() else None
    command = [str(PROBE), str(cache)] + [str(root) for root in roots]
    log = tempfile.NamedTemporaryFile("r", suffix=".strace") if trace else None
    start = time.perf_counter()
    proc = sp.Popen((strace(log) if trace else []) + command, stdin=sp.PIPE, stdout=sp.PIPE,
                    stderr=sp.PIPE, text=True, encoding="utf8",
                    env=dict(os.environ, BIT_HIDDEN="1", BIT_TRACE="1") if WIN else None)
    count = int(proc.stdout.readline())
    settled = (time.perf_counter() - start) * 1000
    found = {}
    for kind in KINDS:
        proc.stdin.write(f"0 {TOKEN}{kind}\n")
        proc.stdin.flush()
        found[kind] = int(proc.stdout.readline())
    memory = "" if trace else f", {rss(proc):.0f} MiB in use"
    # The index is written just after a scan settles, when it has changed.
    deadline = time.monotonic() + 120
    while saved and time.monotonic() < deadline:
        if cache.exists() and cache.stat().st_mtime_ns != before:
            break
        time.sleep(.02)
    proc.stdin.close()
    proc.wait(timeout=60)
    notes = proc.stderr.read()
    shown = re.search(r"saved index shown after ([\d.]+) ms", notes)
    first = f"saved results after {float(shown[1]):.0f} ms, " if shown else ""
    print(f"{label:36} {first}exact after {settled:.0f} ms, {count} entries{memory}")
    if trace:
        print(" " * 37 + calls(log))
    if detail:
        print("".join("    " + line + "\n" for line in notes.splitlines()), end="")
    if found != expect:
        raise AssertionError(f"{label}: found {found}, the disk holds {expect}")


def plocate(root, home, label, trace=False):
    db = home / "plocate.db"
    command = [shutil.which("updatedb.plocate") or "updatedb", "-U", str(root), "-l", "0",
               "--prunepaths", "", "-o", str(db)]
    log = tempfile.NamedTemporaryFile("r", suffix=".strace") if trace else None
    start = time.perf_counter()
    sp.run((strace(log) if trace else []) + command, check=True)
    elapsed = (time.perf_counter() - start) * 1000
    print(f"{label:36} {elapsed:.0f} ms, database {db.stat().st_size / 2**20:.2f} MiB")
    if trace:
        print(" " * 37 + calls(log))


def flush():
    """Forget cached folders and files, as after a restart. Needs root."""
    drop = "sync; echo 3 > /proc/sys/vm/drop_caches"
    return any(sp.run(prefix + ["sh", "-c", drop], stderr=sp.DEVNULL).returncode == 0
               for prefix in ([], ["sudo", "-n"]))


def volumes():
    """The fixed NTFS volumes, which Everything indexes unless told otherwise."""
    kernel = c.windll.kernel32
    found = []
    for letter in "ABCDEFGHIJKLMNOPQRSTUVWXYZ":
        root = letter + ":\\"
        kind = c.create_unicode_buffer(32)
        if (kernel.GetLogicalDrives() >> (ord(letter) - 65) & 1
                and kernel.GetDriveTypeW(root) == 3
                and kernel.GetVolumeInformationW(root, None, 0, None, None, None, kind, 32)
                and kind.value == "NTFS"):
            found.append(root)
    return found


class Everything:
    @classmethod
    def prepare(cls, home):
        if os.environ.get("RUNNER_ENVIRONMENT") != "github-hosted":
            raise RuntimeError("Use a fresh hosted Windows runner without an existing Everything instance")
        cls.exe = get(home, "Everything-1.4.1.1032.x64.en-US.zip",
                      "705e0b46c6cbf74bd6082a6ebf77afac526868db9d7578f5dc1447f459484611",
                      "everything.exe")
        cls.sdk = c.WinDLL(get(home, "Everything-SDK.zip",
                               "f5716d9513cce6b462b5170a0a2e7e081e191d9bcac6774f5decc061497df443",
                               "dll/Everything64.dll"))
        if cls.sdk.Everything_IsDBLoaded():
            raise RuntimeError("Existing instance detected")
        (home / "Everything.ini").write_text(
            "[Everything]\napp_data=0\nrun_as_admin=0\nindex_file_size=1\nindex_date_modified=1\n",
            encoding="utf8")

    @classmethod
    def count(cls, text):
        cls.sdk.Everything_SetSearchW(c.c_wchar_p(text))
        cls.sdk.Everything_SetMax(1)
        return cls.sdk.Everything_GetTotResults() if cls.sdk.Everything_QueryW(1) else -1

    @classmethod
    def run(cls, home, label, expect):
        start = time.perf_counter()
        proc = sp.Popen([cls.exe, "-startup", "-config", home / "Everything.ini",
                         "-db", home / "Everything.db"], cwd=home)
        try:
            loaded = found = None
            while time.perf_counter() - start < 600:
                if cls.sdk.Everything_IsDBLoaded():
                    loaded = loaded or (time.perf_counter() - start) * 1000
                    found = {kind: cls.count(TOKEN + kind) for kind in KINDS}
                    if found == expect:
                        break
                time.sleep(.01)
            exact = (time.perf_counter() - start) * 1000
            if found != expect:
                raise AssertionError(f"{label}: Everything found {found}, the disk holds {expect}")
            print(f"{label:36} database ready after {loaded:.0f} ms, exact after {exact:.0f} ms, "
                  f"{cls.count('')} entries, {rss(proc):.0f} MiB in use")
        finally:
            # Leaving by request is what writes its database.
            cls.sdk.Everything_Exit()
            try:
                proc.wait(timeout=120)
            except sp.TimeoutExpired:
                proc.terminate()
            cls.sdk.Everything_Reset()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        tmp = Path(tmp).resolve()
        root, home = tmp / "fixture", tmp / "home"
        home.mkdir()
        start = time.perf_counter()
        fixture(root)
        print(f"{FILES} files in {FILES // PER_FOLDER} folders, made in {time.perf_counter() - start:.0f} s")
        roots = volumes() if WIN else [root]
        # Folder times this recent are deliberately not trusted on a relaunch.
        time.sleep(3)
        trace = not WIN and shutil.which("strace") is not None
        cold = not WIN and flush()
        print(f"\nIndexing {', '.join(map(str, roots))}"
              f"{', disk cache emptied before each launch' if cold else ''}")
        if WIN:
            # Whoever reads a volume's file table first leaves it in the
            # machine's cache for the other, so each goes first once.
            Everything.prepare(home)
            for turn in ["first index", "first index, repeated"]:
                for saved in ["index.bin", "Everything.db"]:
                    (home / saved).unlink(missing_ok=True)
                bit(roots, home, "BitEverything " + turn, truth(root))
                Everything.run(home, "Everything " + turn, truth(root))
            bit(roots, home, "BitEverything relaunch", truth(root), saved=False, detail=True)
            Everything.run(home, "Everything relaunch", truth(root))
            change(root, 0)
            bit(roots, home, "BitEverything after changes", truth(root))
            Everything.run(home, "Everything after changes", truth(root))
            for name, saved in [("BitEverything", "index.bin"), ("Everything", "Everything.db")]:
                print(f"{name} keeps {(home / saved).stat().st_size / 2**20:.2f} MiB on disk")
            # Each volume by itself shows which one the time goes to.
            for volume in roots:
                expect = truth(root) if root.drive == volume[:2] else dict.fromkeys(KINDS, 0)
                for turn in ["first index", "relaunch"]:
                    bit([volume], home, f"{volume} alone, {turn}", expect, name=volume[0] + ".bin",
                        saved=turn == "first index", detail=turn == "relaunch")
        else:
            bit(roots, home, "first index", truth(root))
            cold and flush()
            bit(roots, home, "relaunch, nothing changed", truth(root), saved=False)
            if trace:
                (home / "index.bin").unlink()
                bit(roots, home, "first index, traced", truth(root), trace=True)
                bit(roots, home, "relaunch, traced", truth(root), trace=True, saved=False)
            change(root, 0)
            cold and flush()
            bit(roots, home, "relaunch after changes", truth(root))
            print(f"saved index {(home / 'index.bin').stat().st_size / 2**20:.2f} MiB")
            if shutil.which("plocate"):
                print("\nplocate updatedb, the same folder")
                cold and flush()
                plocate(root, home, "first database")
                cold and flush()
                plocate(root, home, "update, nothing changed")
                if trace:
                    plocate(root, home, "update, traced", trace=True)
