"""Regression tests from the fix PR (#1412), as three cases added to the upstream parametrized
`quoted_absent` test. Kept apart from versions/: the buggy PR shipped without them."""

import pytest

from treg.domain.catalog.routing import paths as P


@pytest.mark.parametrize("q, rows, absent", [
    ('Acme pricing -"careers"', [{"title": "Acme pricing plans"}], False),
    ('Acme -intitle:"jobs board"', [{"title": "Acme pricing plans"}], False),
    ('"Acme" -"careers"', [{"title": "Careers at Globex"}], True),
])
def test_an_excluded_quoted_phrase_is_not_asked_for(q, rows, absent):
    assert P.evaluate("quoted_absent(q, results)", {"q": q, "results": rows}) is absent
