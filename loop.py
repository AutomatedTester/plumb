import collections, os, subprocess, sys, time, threading
exe = sys.argv[1]; end = time.time() + float(sys.argv[2]); hogs = int(sys.argv[3])
H = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(hogs)]
waits = ["100", "500", "1000", "3000"]
ran, failed, took = (collections.Counter() for _ in range(3)); lock = threading.Lock(); turn = [0]
def go():
    while time.time() < end:
        with lock: w = waits[turn[0] % 4]; turn[0] += 1
        t = time.time()
        r = subprocess.run([exe, "answers_a_world"], env={**os.environ, "TRY_SHORT": w}, capture_output=True, text=True)
        with lock: ran[w] += 1; failed[w] += r.returncode != 0; took[w] += time.time() - t
T = [threading.Thread(target=go) for k in range(3)]
[t.start() for t in T]; [t.join() for t in T]
[h.kill() for h in H]
print("RAN", [(w, "failed", failed[w], "of", ran[w], "mean s %.1f" % (took[w] / max(ran[w], 1))) for w in waits])
