"""The tests of upstream tests/test_routing.py that exercise only the adapter expression
language (`routing/paths.py`). The rest of that file needs the database and the call pipeline."""

import pytest

from treg.domain.catalog.routing import paths as P


def test_expression_language():
    doc = {"data": {"email": "a@x.io", "score": 80, "verification": {"status": "valid"}}, "emails": [{"email": "e", "type": "work"}], "none": []}
    assert P.evaluate("data.email", doc) == "a@x.io"
    assert P.evaluate("data.score / 100", doc) == 0.8
    assert P.evaluate("data.verification.status == 'valid'", doc) is True
    assert P.evaluate("data.email == null", doc) is False and P.evaluate("data.missing == null", doc) is True
    assert P.evaluate("none == []", doc) is True and P.evaluate("emails == []", doc) is False
    assert P.evaluate("emails[0].email", doc) == "e" and P.evaluate("emails[3].email", doc) is None
    assert P.evaluate("coalesce(data.missing, data.email)", doc) == "a@x.io"
    assert P.evaluate("coalesce(none, [])", doc) == [] and P.evaluate("coalesce(data.missing, [])", doc) == []
    assert P.evaluate("coalesce(none, []) == []", doc) is True and P.evaluate("coalesce(emails, []) == []", doc) is False
    assert P.evaluate("coalesce(data.missing, none)", doc) == []
    assert P.evaluate("split_first(data.name)", {"data": {"name": "Patrick Collison"}}) == "Patrick"
    assert P.evaluate("split_last(data.name)", {"data": {"name": "Patrick"}}) is None
    assert P.evaluate("join(a, b)", {"a": "Patrick", "b": "Collison"}) == "Patrick Collison"
    assert P.evaluate("at_most(limit, 10)", {"limit": 3}) == 3
    assert P.evaluate("at_most(limit, 10)", {"limit": 25}) == 10
    assert P.evaluate("at_least(limit, 10)", {"limit": 3}) == 10
    assert P.evaluate("at_least(limit, 10)", {"limit": 25}) == 25
    with pytest.raises(ValueError):
        P.evaluate("nope(a)", doc)


@pytest.mark.parametrize("country, sent", [
    ("United Kingdom", "gb"), ("GB", "gb"), ("uk", "gb"), ("spain", "es"), ("Narnia", "Narnia"), (None, None)])
def test_country_code_turns_a_name_or_code_into_the_iso_code(country, sent):
    """A provider that takes only a two-letter code answers 400 to a country name; a value that names
    no country passes through so the provider still says why."""
    assert P.evaluate("country_code(country)", {"country": country}) == sent


@pytest.mark.parametrize("status, error", [
    (511, True), (404, True), ("503", True), (200, False), (301, False), (600, False), (None, False), ("n/a", False)])
def test_http_error_is_true_only_for_a_4xx_or_5xx_status(status, error):
    assert P.evaluate("http_error(code)", {"code": status}) is error


@pytest.mark.parametrize("q, links, off", [
    ("site:ovhcloud.com vps price", ["https://www.reddit.com/r/x", "https://en.wiktionary.org/wiki/vps"], True),
    ("site:ovhcloud.com vps price", ["https://www.reddit.com/r/x", "https://www.ovhcloud.com/en/vps/"], False),
    ("site:ovhcloud.com vps price", ["https://us.ovhcloud.com/vps"], False),
    ("site:samsung.com/cz/support washer", ["https://www.samsung.com/uk/support/x"], True),
    ("site:samsung.com/cz/support washer", ["https://www.samsung.com/cz/support/washers/"], False),
    ("site:a.com OR site:b.org pricing", ["https://b.org/pricing"], False),
    ("pricing -site:reddit.com", ["https://reddit.com/x"], False),
    ("stripe radar rules", ["https://reddit.com/x"], False),
    ("site:ovhcloud.com vps", [], False),
    ("site:ovhcloud.com vps", [None], False),
])
def test_no_result_on_site_is_true_only_when_every_row_is_off_the_requested_site(q, links, off):
    rows = [{"title": "t"} if u is None else {"url": u} for u in links]
    assert P.evaluate("no_result_on_site(q, results)", {"q": q, "results": rows}) is off


@pytest.mark.parametrize("q, rows, absent", [
    ('"Dolby Family Ventures" digital health', [{"title": "Family - dictionary"}, {"title": "The Family (film)"}], True),
    ('"Dolby Family Ventures" digital health', [{"title": "x"}, {"snippet": "Dolby Family Ventures backs ..."}], False),
    ('"Café Société" menu', [{"title": "Cafe Societe, Paris"}], False),
    ('"4006381333931"', [{"title": "Generic pens"}], True),
    ('"4006381333931"', [{"url": "https://shop.example/p/4006381333931"}], False),
    ('"Acme" OR "Globex" ceo', [{"title": "Globex Corporation leadership"}], False),
    ("\u201cTeleClinic\u201d youtube", [{"title": "Miami Dolphins forum"}], True),
    ("teleclinic youtube", [{"title": "Miami Dolphins forum"}], False),
    ('"ab" x', [], False),
])
def test_quoted_absent_is_true_only_when_no_row_mentions_a_quoted_phrase(q, rows, absent):
    assert P.evaluate("quoted_absent(q, results)", {"q": q, "results": rows}) is absent


@pytest.mark.parametrize("asked, ended, lost", [
    ("https://shop.fr/fr/idees-cadeaux/251-vernis", "https://shop.fr/", True),
    ("https://shop.fr/fr/idees-cadeaux/251-vernis", "https://shop.fr/en-us/", True),
    ("https://shop.fr/p/251", "https://shop.fr/p/251?ref=x", False),
    ("https://shop.fr/p/251", "https://shop.fr/products/251", False),
    ("https://shop.fr/", "https://shop.fr/", False),
    ("https://shop.fr/fr", "https://shop.fr/fr/", False),
    ("https://shop.fr/about", "https://shop.fr/blog", False),
    ("https://shop.fr/p/251", None, False),
])
def test_lost_path_is_true_only_when_a_deep_page_ended_on_the_home_page(asked, ended, lost):
    assert P.evaluate("lost_path(a, b)", {"a": asked, "b": ended}) is lost


@pytest.mark.parametrize("doc, miss", [
    ({"code": 502, "text": "# 502 Bad Gateway"}, True), ({"code": 200, "text": "a page"}, False),
    ({"text": "a page"}, False), ({"code": 200, "text": ""}, True)])
def test_a_miss_rule_can_combine_a_target_error_status_with_an_empty_text(doc, miss):
    """The shape a provider row uses: the target's error status decides first, empty text second."""
    assert P.evaluate("choose(http_error(code), true, coalesce(text, '') == '')", doc) is miss


@pytest.mark.parametrize('value,expected', [
    ({'a.example': {'name': 'A'}, 'b.example': {'name': 'B'}}, [{'name': 'A'}, {'name': 'B'}]),
    ([{'name': 'A'}], [{'name': 'A'}]), ({}, []), ([], []), (None, None), ('bad', None),
])
def test_row_values_and_nested_lookup_expressions(value, expected):
    assert P.evaluate('values(rows)', {'rows': value}) == expected
    assert P.evaluate("get(values(rows), '[0].name')", {'rows': value}) == (
        'A' if expected else None)
