"""A service started through a launcher that puts its own directory first on
``PYTHONPATH`` and execs the program, as ``opentelemetry-instrument`` does:
the probe still loads in the program, and the launcher's ``sitecustomize``
still runs after it."""

import os
import subprocess
import sys
import textwrap

import pytest

SRC = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))

LAUNCHER = """
import os, sys
here = os.path.dirname(os.path.abspath(__file__))
path = [p for p in os.environ.get("PYTHONPATH", "").split(os.pathsep) if p and p != here]
os.environ["PYTHONPATH"] = os.pathsep.join([here] + path)
os.execl(sys.executable, sys.executable, *sys.argv[1:])
"""

THEIRS = """
import os
os.environ["LAUNCHER_SITE"] = "ran"
"""

APP = """
import os, sys
print(os.environ.get("LAUNCHER_SITE"), "spul_probe._service" in sys.modules)
print(os.environ["PYTHONPATH"].split(os.pathsep)[:2] == [%r, %r])
"""


# os.execve ends in an access violation, with or without the probe:
# https://bugs.python.org/issue23462
no_execve = pytest.mark.skipif(sys.platform == "win32", reason="Python's os.execve crashes on Windows")


def test_a_launcher_that_puts_its_sitecustomize_first_and_execs_keeps_the_probe_first(tmp_path):
    launcher = tmp_path / "launcher"
    launcher.mkdir()
    (launcher / "launch.py").write_text(textwrap.dedent(LAUNCHER))
    (launcher / "sitecustomize.py").write_text(textwrap.dedent(THEIRS))
    app = tmp_path / "app.py"
    app.write_text(textwrap.dedent(APP % (SRC, str(launcher))))
    env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
    env["PYTHONPATH"] = SRC
    out = subprocess.run(
        [sys.executable, str(launcher / "launch.py"), str(app)],
        capture_output=True,
        text=True,
        timeout=20,
        env=env,
    )
    assert out.returncode == 0, out.stderr
    assert out.stdout.split("\n")[:2] == ["ran True", "True"]


@no_execve
def test_an_exec_with_its_own_environment_keeps_the_probe_first_too(tmp_path):
    app = tmp_path / "app.py"
    app.write_text('import os; print(os.environ["PYTHONPATH"])\n')
    code = textwrap.dedent(
        """
        import os, sys
        env = dict(os.environ, PYTHONPATH=os.pathsep.join(["/elsewhere", os.environ["PYTHONPATH"]]))
        os.execve(sys.executable, [sys.executable, %r], env)
        """
        % str(app)
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
    env["PYTHONPATH"] = SRC
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, timeout=20, env=env)
    assert out.returncode == 0, out.stderr
    assert out.stdout.strip() == os.pathsep.join([SRC, "/elsewhere"])


@no_execve
def test_an_exec_that_drops_pythonpath_is_left_alone(tmp_path):
    code = textwrap.dedent(
        """
        import os, sys
        env = {k: v for k, v in os.environ.items() if k != "PYTHONPATH"}
        os.execve(sys.executable, [sys.executable, "-c", "import os; print(os.environ.get('PYTHONPATH'))"], env)
        """
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
    env["PYTHONPATH"] = SRC
    out = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, timeout=20, env=env)
    assert out.returncode == 0, out.stderr
    assert out.stdout.strip() == "None"


THEIRS_AGAIN = """
import os
here = os.path.dirname(os.path.abspath(__file__))
os.environ["LAUNCHER_SITE"] = "ran"
# As opentelemetry-instrument's initialize() does when it is done.
os.environ["PYTHONPATH"] = os.pathsep.join([here, os.environ.get("PYTHONPATH", "")])
"""

PARENT = """
import os, subprocess, sys
child = "import sys; print('child', 'spul_probe._service' in sys.modules)"
print(subprocess.run([sys.executable, "-c", child], capture_output=True, text=True).stdout.strip())
"""


def test_a_child_the_service_starts_loads_the_probe_after_a_launcher_put_its_directory_first_again(tmp_path):
    launcher = tmp_path / "launcher"
    launcher.mkdir()
    (launcher / "launch.py").write_text(textwrap.dedent(LAUNCHER))
    (launcher / "sitecustomize.py").write_text(textwrap.dedent(THEIRS_AGAIN))
    app = tmp_path / "app.py"
    app.write_text(textwrap.dedent(PARENT))
    env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
    env["PYTHONPATH"] = SRC
    out = subprocess.run(
        [sys.executable, str(launcher / "launch.py"), str(app)], capture_output=True, text=True, timeout=20, env=env
    )
    assert out.returncode == 0, out.stderr
    assert out.stdout.strip() == "child True"
