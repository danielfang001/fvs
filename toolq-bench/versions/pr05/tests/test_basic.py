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


def test_pool_runs_many_calls():
    q = ToolQueue(num_workers=4)
    futures = [q.submit(lambda i=i: i * i) for i in range(50)]
    assert [f.result(timeout=5) for f in futures] == [i * i for i in range(50)]
    q.shutdown()


def test_num_workers_must_be_positive():
    with pytest.raises(ValueError):
        ToolQueue(num_workers=0)


def test_flaky_call_succeeds_on_retry():
    q = ToolQueue()
    calls = []

    def flaky():
        calls.append(1)
        if len(calls) < 2:
            raise ConnectionError("try again")
        return "ok"

    assert q.submit(flaky, retries=2).result(timeout=5) == "ok"
    assert len(calls) == 2
    q.shutdown()
