# Times small SQLite commits the way Kastalia saves an edit, while a large file is copied beside it.
# Works only inside its own temporary folder and removes it at the end. Takes about a minute.
import os, shutil, sqlite3, sys, tempfile, threading, time

SAVES = 500

def run(root, name, sync, flush, load, gap=.01, quiet=0, floor=False):
    folder = tempfile.mkdtemp(prefix="kastalia-wal-", dir=root)
    path = os.path.join(folder, "g.db")
    db = sqlite3.connect(path, isolation_level=None)
    db.execute("pragma journal_mode=wal")
    db.execute("pragma synchronous=" + sync)
    if flush or floor:
        db.execute("pragma wal_autocheckpoint=0")
    db.execute("create table t(id integer primary key, b text)")
    db.execute("create index i on t(b)")
    db.execute("begin")
    for i in range(50000):
        db.execute("insert into t values(?,?)", (i, f"x{i} " * 20))
    db.execute("commit")
    stop, saved, flushes = threading.Event(), threading.Event(), []

    def copy():
        block = os.urandom(1 << 23)
        while not stop.is_set():
            with open(os.path.join(folder, "big"), "wb") as out:
                for _ in range(88):
                    if stop.is_set():
                        break
                    out.write(block)
                out.flush()
                os.fsync(out.fileno())

    def confirm():
        with open(path + "-wal", "r+b") as wal:
            while not stop.is_set():
                if saved.wait(.1):
                    saved.clear()
                    # A pause in saving starts the flush, so it rarely meets the next save.
                    while quiet and not stop.is_set() and saved.wait(quiet):
                        saved.clear()
                    at = time.perf_counter()
                    os.fsync(wal.fileno())
                    flushes.append((time.perf_counter() - at) * 1e3)

    threads = [threading.Thread(target=f) for f, on in ((copy, load), (confirm, flush)) if on]
    for thread in threads:
        thread.start()
    time.sleep(1)
    times = []
    for i in range(SAVES if gap < .05 else 150):
        at = time.perf_counter()
        db.execute("begin")
        db.execute("update t set b=? where id=?", (f"y{i} " * 40, i * 97 % 50000))
        db.execute("insert into t(b) values(?)", (f"z{i}" * 30,))
        db.execute("commit")
        saved.set()
        times.append((time.perf_counter() - at) * 1e3)
        time.sleep(gap)
    stop.set()
    for thread in threads:
        thread.join()
    db.close()
    shutil.rmtree(folder, ignore_errors=True)
    show = lambda t: f"median {sorted(t)[len(t)//2]:7.2f}  p99 {sorted(t)[int(len(t)*.99)]:8.2f}  max {max(t):8.2f} ms"
    print(f"{name:22} copying={load!s:5} save: {show(times)}" + (f" | flush: {show(flushes)}" if flushes else ""), flush=True)

root = sys.argv[1] if len(sys.argv) > 1 else None
print("sqlite", sqlite3.sqlite_version, sys.platform)
for _ in range(2):
    run(root, "never flush (floor)", "normal", False, True, gap=.1, floor=True)
    run(root, "flush at once", "normal", True, True, gap=.1)
    run(root, "flush after a pause", "normal", True, True, gap=.1, quiet=.05)
