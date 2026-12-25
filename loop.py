import subprocess, sys, time, threading
exe = sys.argv[1]; end = time.time() + float(sys.argv[2]); hogs = int(sys.argv[3])
H = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(hogs)]
n = f = 0; lock = threading.Lock()
def go():
    global n, f
    while time.time() < end:
        r = subprocess.run([exe, "answers_a_world"], capture_output=True, text=True)
        with lock:
            n += 1
            if r.returncode: f += 1; print("FAILED", (r.stdout + r.stderr)[-900:], flush=True)
T = [threading.Thread(target=go) for k in range(3)]
[t.start() for t in T]; [t.join() for t in T]
[h.kill() for h in H]
print("RAN", n, "FAILED", f)
