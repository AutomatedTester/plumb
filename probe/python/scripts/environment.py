"""Makes the environment the probe's tests run in, and runs them.

    python3 scripts/environment.py        makes dist/venv with what
                                          test/requirements.txt lists
    python3 scripts/environment.py test   then runs the unit tests in it

The environment is made with the interpreter that runs this script, and
made again only when the requirements or that interpreter change. It lives
in dist/, which the build graph does not hash. The probe needs only the
standard library: the environment holds the libraries it instruments
(aiohttp), so the tests and the conformance suite can serve with them.
"""

import hashlib
import os
import shutil
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
VENV = os.path.join(ROOT, "dist", "venv")
REQUIREMENTS = os.path.join(ROOT, "test", "requirements.txt")
PYTHON = os.path.join(VENV, "Scripts", "python.exe") if os.name == "nt" else os.path.join(VENV, "bin", "python")


def ensure():
    """Makes the environment unless it already matches the requirements."""
    with open(REQUIREMENTS, "rb") as f:
        requirements = f.read()
    stamp = os.path.join(VENV, "plumb-requirements.sha256")
    digest = hashlib.sha256(requirements + ("\n%s\n%s" % (sys.executable, sys.version)).encode()).hexdigest()
    try:
        with open(stamp) as f:
            if f.read() == digest and os.path.exists(PYTHON):
                return
    except OSError:
        pass
    # Made beside the old one and swapped in, so a test still running on
    # the old one is not left without it half way.
    fresh = VENV + ".new"
    shutil.rmtree(fresh, ignore_errors=True)
    made = subprocess.run([sys.executable, "-m", "venv", fresh])
    if made.returncode != 0:
        sys.exit("cannot make a virtual environment with %s: install its venv module (python3-venv on Debian and Ubuntu)" % sys.executable)
    python = os.path.join(fresh, os.path.relpath(PYTHON, VENV))
    subprocess.run(
        [python, "-m", "pip", "install", "--quiet", "--disable-pip-version-check", "-r", REQUIREMENTS],
        check=True,
    )
    with open(os.path.join(fresh, os.path.basename(stamp)), "w") as f:
        f.write(digest)
    old = VENV + ".old"
    shutil.rmtree(old, ignore_errors=True)
    if os.path.exists(VENV):
        os.rename(VENV, old)
    os.rename(fresh, VENV)
    shutil.rmtree(old, ignore_errors=True)


if __name__ == "__main__":
    ensure()
    if sys.argv[1:] == ["test"]:
        tests = subprocess.run([PYTHON, "-m", "unittest", "discover", "-s", "test", "-t", "."], cwd=ROOT)
        sys.exit(tests.returncode)
