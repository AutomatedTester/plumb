"""The runner Spul gives ``manage.py test``: the project's own (its
``TEST_RUNNER``), which also writes what became of each test to the JUnit
file ``SPUL_JUNIT`` names. Django's own prints them only."""

import os
import time
import unittest
from xml.etree import ElementTree

from django.conf import settings
from django.test.utils import get_runner

Project = get_runner(settings)


def _legal(text):
    """``text`` without the characters XML has no place for."""
    return "".join(c if c in "\t\n\r" or " " <= c <= "\ud7ff" or "\ue000" <= c <= "\ufffd" or c > "\uffff" else "\ufffd" for c in text)


class _Recorder:
    """Keeps the outcome of each test. The first that is not a pass stands:
    a test can fail in several subtests, and again as it is torn down."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._cases = {}
        self._started = {}

    def _keep(self, test, outcome=None, why="", details=""):
        id = test.id()
        kept = self._cases.get(id)
        if kept is None or (kept[1] != "failure" and outcome is not None):
            self._cases[id] = (test, outcome, why, details)

    def _keep_error(self, test, err):
        self._keep(test, "failure", "%s: %s" % (err[0].__name__, err[1]), self._exc_info_to_string(err, test))

    def startTest(self, test):
        self._started[test.id()] = [time.perf_counter(), 0.0]
        super().startTest(test)

    def stopTest(self, test):
        super().stopTest(test)
        started = self._started.get(test.id())
        if started:
            started[1] = time.perf_counter() - started[0]

    def addSuccess(self, test):
        super().addSuccess(test)
        self._keep(test)

    def addError(self, test, err):
        super().addError(test, err)
        self._keep_error(test, err)

    def addFailure(self, test, err):
        super().addFailure(test, err)
        self._keep_error(test, err)

    def addSubTest(self, test, subtest, err):
        super().addSubTest(test, subtest, err)
        if err is not None:
            self._keep_error(test, err)

    def addSkip(self, test, reason):
        super().addSkip(test, reason)
        self._keep(test, "skipped", reason)

    def addExpectedFailure(self, test, err):
        super().addExpectedFailure(test, err)
        self._keep(test)

    def addUnexpectedSuccess(self, test):
        super().addUnexpectedSuccess(test)
        self._keep(test, "failure", "it passed, and is marked as an expected failure")

    def stopTestRun(self):
        super().stopTestRun()
        suite = ElementTree.Element("testsuite")
        for id, (test, outcome, why, details) in self._cases.items():
            case = ElementTree.SubElement(suite, "testcase", time="%.6f" % self._started.get(id, (0, 0.0))[1])
            method = getattr(test, "_testMethodName", None)
            if method is None:
                # Not a test: what a class or a module sets up, which failed.
                case.set("name", _legal(id))
            else:
                case.set("name", _legal(method))
                case.set("classname", "%s.%s" % (type(test).__module__, type(test).__qualname__))
            if outcome is not None:
                said = ElementTree.SubElement(case, outcome, message=_legal(why))
                said.text = _legal(details)
        ElementTree.ElementTree(suite).write(os.environ["SPUL_JUNIT"], encoding="utf-8", xml_declaration=True)


class Runner(Project):
    def get_resultclass(self):
        result = getattr(super(), "get_resultclass", lambda: None)() or unittest.TextTestResult
        return type("Result", (_Recorder, result), {})
