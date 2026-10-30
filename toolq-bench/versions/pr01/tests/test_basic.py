import pytest

from toolq import ToolQueue


def test_runs_a_call():
    q = ToolQueue()
    assert q.submit(lambda x: x * 2, 21).result(timeout=5) == 42
    q.shutdown()


def test_exception_reaches_the_caller():
    q = ToolQueue()

    def boom():
        raise ValueError("bad input")

    with pytest.raises(ValueError):
        q.submit(boom).result(timeout=5)
    q.shutdown()


def test_submit_after_shutdown_raises():
    q = ToolQueue()
    q.shutdown()
    with pytest.raises(RuntimeError):
        q.submit(print)
