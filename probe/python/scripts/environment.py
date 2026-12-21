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
    shutil.rmtree(VENV, ignore_errors=True)
    subprocess.run([sys.executable, "-m", "venv", VENV], check=True)
    subprocess.run(
        [PYTHON, "-m", "pip", "install", "--quiet", "--disable-pip-version-check", "-r", REQUIREMENTS],
        check=True,
    )
    with open(stamp, "w") as f:
        f.write(digest)


if __name__ == "__main__":
    ensure()
    if sys.argv[1:] == ["test"]:
        tests = subprocess.run([PYTHON, "-m", "unittest", "discover", "-s", "test", "-t", "."], cwd=ROOT)
        sys.exit(tests.returncode)
