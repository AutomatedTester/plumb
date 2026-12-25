import os, subprocess, sys, time, glob, threading
exe = sys.argv[1]; end = time.time() + float(sys.argv[2]); hogs = int(sys.argv[3])
H = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(hogs)]
n = f = 0; lock = threading.Lock()
def go(k):
    global n, f
    while time.time() < end:
        log = os.path.abspath("try-%d.log" % k)
        if os.path.exists(log): os.remove(log)
        r = subprocess.run([exe, "answers_a_world"], env={**os.environ, "TRY_LOG": log}, capture_output=True, text=True)
        with lock:
            n += 1
            if r.returncode:
                f += 1; print("FAILED", [l for l in r.stdout.splitlines() if "left:" in l or "right:" in l or "failed" in l or "settle" in l]); print(open(log).read(), flush=True)
            elif n == 1: print("FIRST GOOD"); print(open(log).read(), flush=True)
T = [threading.Thread(target=go, args=[k]) for k in range(3)]
[t.start() for t in T]; [t.join() for t in T]
[h.kill() for h in H]
print("RAN", n, "FAILED", f)
