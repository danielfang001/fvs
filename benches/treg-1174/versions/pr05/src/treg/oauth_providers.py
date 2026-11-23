"""Curated OAuth provider registry — the providers treg itself holds an approved app for.

The generic connect flow (`POST /oauth/start`) takes a caller-supplied client_id/secret/URIs —
BYO mode, for any OAuth2 provider. This registry is the OTHER half: providers where **treg** owns
the registered app, so a user picks a provider and consents, supplying nothing.

That asymmetry is the point of a hosted registry. The gating cost on these platforms is not the
OAuth dance, it's the approval behind it — a Google Ads developer token, Meta App Review, the
LinkedIn Marketing Developer Platform. A user cannot self-serve those at any effort level; we
have already cleared them. BYO stays available for anyone who holds better access than we do.

**Scopes are per CAPABILITY, never per provider.** Someone connecting Search Console must never be
shown "See, edit, create, and delete your Google Ads accounts and data" — that consent screen loses
the user, and it asks for authority the capability doesn't need.
"""

from __future__ import annotations

from dataclasses import dataclass, replace
from urllib.parse import urlsplit

from .config import PRIMARY_SLOT, platform_setting_name, get_settings
from .domain.connections import authorization as connection_authorization


# Compatibility name for callers that still import provider definitions from this legacy module.
OAuthAuthorizationMethod = connection_authorization.AuthorizationMethod


@dataclass(frozen=True)
class CatalogTarget:
    """An additional approved upstream root for this provider's catalog endpoints.

    Catalog YAML may select one by exact hostname, but cannot introduce a new credential target.
    Empty auth fields inherit the provider's normal injection profile.
    """

    host: str
    base_url: str
    token_location: str = ""
    token_header: str = ""
    token_param: str = ""
    token_format: str = ""


@dataclass(frozen=True)
class OAuthProvider:
    """One provider treg holds an app for.

    `client_id_setting` / `client_secret_setting` name attributes on Settings rather than raw env
    vars, so the credentials load from `.env` the same way every other treg setting does.
    """

    service: str  # stable id used in URLs and by the CLI
    display_name: str
    auth_uri: str
    token_uri: str

    scopes: dict[str, list[str]]  # capability -> the scopes that capability actually needs
    client_id_setting: str
    client_secret_setting: str
    # Which shelf this sits on in the marketplace. A flat list of eleven providers reads as a pile;
    # grouped, someone connecting a social account never scans past four analytics tools. It lives
    # here rather than in the dashboard so a new provider can't be left silently ungrouped — the
    # default lands it in "Other", which is visible enough to get noticed and fixed.
    # CATEGORY_ORDER below decides the order the shelves appear in.
    category: str = "Other"
    # One line for the marketplace card: what an agent can actually DO with this connected, in
    # plain terms. Not a tagline — someone scanning a grid of twenty is deciding whether this is
    # the thing that answers their question.
    summary: str = ""
    # "oauth"  — treg holds an approved app; the user consents and supplies nothing.
    # "token"  — the user brings their OWN bot/app token. Correct where a workspace-scoped bot
    #            is the natural unit (Slack): our app can't be installed into their workspace on
    #            their behalf, and a shared app would put treg between them and their own data.
    #            Setup is a form, not a redirect, so the provider carries the instructions.
    auth_kind: str = "oauth"
    token_label: str = ""  # "Bot token"
    token_placeholder: str = ""  # "xoxb-…"
    token_header: str = "Authorization"
    token_format: str = "Bearer {secret}"
    # Where the pasted credential rides. "header" (default) injects it as token_header; "query"
    # injects it as the token_param query parameter — Semrush authenticates the classic API with
    # `?key=…`, not a header. Drives both the connect-time probe and the provisioned tool's binding.
    token_location: str = "header"  # "header" | "query" | "json"
    token_param: str = ""  # query/JSON field name outside the default header shape
    # Provider protocol headers that are required on EVERY request but are not credentials. The
    # provisioner turns these into ordinary constant-format bindings, so the generic proxy still
    # only applies bindings and never learns provider-specific behavior. A tuple keeps this frozen
    # dataclass immutable and makes accidental process-wide mutation impossible.
    required_headers: tuple[tuple[str, str], ...] = ()
    # Shown on the provider page and in the capability modal, i.e. everywhere Connect can be
    # clicked, BEFORE the consent popup opens. For providers whose consent screen names something
    # the user has not seen on treg: the Meta app is registered as "Crewlet", a sibling product, so
    # without this the popup asks them to authorize a stranger. Meta Developer Policy 1.6 wants the
    # relationship disclosed at the point of consent, not in a docs link.
    consent_notice: str = ""
    setup_url: str = ""  # one-click app creation, pre-filled where the platform supports it
    setup_action_label: str = ""
    setup_steps: tuple[str, ...] = ()
    setup_note: str = ""
    # Where a token provider reports the scopes it was actually granted. There is no consent
    # response to read them from, so without this a connection claims "0 scopes" while holding a
    # perfectly well-scoped token.
    token_scopes_header: str = ""
    base_url: str = ""  # upstream API root, so a successful connect can auto-provision the tool
    # Earlier base_urls. A team tool registered on one still wins a catalog call (tier 1) and
    # relays to its own base_url; only treg's routing moved.
    legacy_base_urls: tuple[str, ...] = ()
    # A provider's catalog can span additional API roots. These roots are executable policy, not
    # catalog data: a YAML `host` only selects an exact entry from this allow-list, so a catalog
    # edit cannot redirect an injected team or platform credential to an arbitrary host.
    catalog_targets: tuple[CatalogTarget, ...] = ()
    # Copy-paste sample calls stamped onto the provisioned tool's `examples`, surfaced by
    # `tool ls`. The single most useful thing to carry here is the API VERSION: Google's REST APIs
    # version the URL path (v25/...) and a wrong guess returns an HTML 404, not a hint — agents
    # otherwise burn calls guessing. `{resource}` is a placeholder the agent substitutes.
    examples: tuple[dict, ...] = ()
    docs_url: str = ""
    # A cheap authenticated GET on base_url that proves the credential still works, mirroring the
    # env-import catalog's `probe`; without one, health can never say more than "nothing has called
    # this yet". It must live on base_url, NOT discover_base_url: the probe runs against the
    # provisioned tool's own host.
    probe_path: str = ""
    # An ABSOLUTE URL to verify a pasted key against, used only at connect time when the cheapest
    # key-check lives on a DIFFERENT host than base_url — Semrush's free unit-balance endpoint is on
    # www.semrush.com, not the api.semrush.com data host. When empty the connect probe is
    # base_url + probe_path. This does not become the tool's ongoing health probe (that is probe_path).
    probe_url: str = ""
    # A JSON field in the probe response that must be TRUTHY for the key to be valid — for providers
    # that answer HTTP 200 even on a BAD key and signal validity only in the body (Slack: "ok";
    # Apollo: "is_logged_in"). Empty means trust the HTTP status (most providers 401/400 a bad key).
    token_verify_field: str = ""
    # The INVERSE: reject if this JSON field is present/truthy — for providers that answer 200 with an
    # error object on a bad key (Serpstat's JSON-RPC `error`).
    token_reject_field: str = ""
    # POST-style verify probe, for providers whose key-check needs a request body (Serpstat's JSON-RPC
    # limits call). `probe_method` defaults to GET; `probe_json` is sent as the JSON body when set.
    probe_method: str = "GET"
    probe_json: dict | None = None
    # Provider-wallet cost of one successful pasted-key verification. Zero is the normal case.
    # A positive value makes the probe connect-only: it is disclosed from typed data in the UI and
    # is never persisted as a Tool health check, so `health --run` cannot quietly spend BYOK funds.
    probe_cost_micro: int = 0
    # Encode the pasted secret before storing: "base64" turns a pasted `login:password` into the Base64
    # blob HTTP Basic needs (DataForSEO, Moz), so `token_format="Basic {secret}"` renders correctly and
    # the stored value injects the same way on every proxy call.
    token_encode: str = ""
    # Accept only when a JSON field EQUALS a value — for providers that answer 200 with a status
    # string (Majestic: {"Code":"OK"} on success vs {"Code":"FailedRequestViaAPI"} on a bad key).
    token_ok_field: str = ""
    token_ok_value: str = ""
    # Status codes that mean INVALID KEY specifically (default: any >=400 rejects). Coresignal has no
    # free probe, so we POST an empty body: a valid key answers 400/422 (bad request, no charge) while
    # an invalid key answers 401 — so only 401/403 should count as a bad-key rejection there.
    probe_reject_statuses: tuple[int, ...] = ()
    # Some APIs authenticate with a credential pair in the request body. The first connect step
    # cannot prove the primary half until the user supplies the second; these statuses mean
    # "store it as unchecked and continue the pair setup", never "verified".
    probe_deferred_statuses: tuple[int, ...] = ()

    # Per-provider auth quirks. Defaults match Google, which is the common case.
    auth_params: dict[str, str] | None = None  # extra ?query on the consent URL
    pkce: bool = False  # S256 challenge/verifier (X requires it)
    # TikTok treats a localhost redirect as a desktop app and then requires PKCE, with the
    # challenge as hex SHA-256 rather than base64url. A web redirect (treg.to) sends none.
    pkce_loopback_hex: bool = False
    token_endpoint_auth_method: str = "client_secret_post"  # or client_secret_basic (X)
    # OAuth2 says the client identifier is `client_id` and scopes are space-delimited. TikTok obeys
    # neither: it reads `client_key` and splits scopes on commas. Both are snapshotted onto the
    # PendingOAuth so the callback and every later refresh speak the same dialect as the consent URL.
    client_id_param: str = "client_id"  # TikTok: "client_key"
    scope_separator: str = " "  # TikTok: ","
    # Meta hands back a ~1-2 HOUR user token from the authorization-code exchange and never issues
    # a refresh_token. Left alone, every Meta connection would be dead before the user finished
    # reading the success page. A second call — grant_type=fb_exchange_token — swaps it for a
    # ~60-day token, which is the longest Meta will give a user credential. That still can't be
    # renewed unattended, so the connection surfaces through the same `needs_reconnect` path as
    # LinkedIn's non-refreshable tokens rather than pretending it auto-heals.
    long_lived_exchange: bool = False
    # Instagram Login uses a different long-lived exchange and a renewable 60-day access token.
    # Empty keeps the standard provider behavior; "instagram" snapshots that protocol on PendingOAuth.
    long_lived_exchange_style: str = ""
    # One logical catalog provider can expose explicit, separate grants. Each method selects a
    # protocol profile without changing the provider id or duplicating its endpoint catalog.
    authorization_methods: tuple[OAuthAuthorizationMethod, ...] = ()
    default_capability_name: str = ""
    # Optional rollout default for a plain Connect. Keep `default_capability` as the provider's
    # broadest semantic tier; this can point new users at a reviewed subset while wider access is
    # still in provider review.
    connect_default_capability_name: str = ""
    # Method used while the semantic default method is still behind a registry review key.
    review_fallback_authorization_method: str = ""
    # Method assigned to grants created before explicit method identity existed. Empty means the
    # provider's normal default. This keeps compatibility policy in provider metadata.
    legacy_authorization_method: str = ""

    # Some providers need a SECOND credential alongside the user's OAuth token — Google Ads wants a
    # developer-token header from an approved MCC. We can't auto-provision a working tool from the
    # OAuth alone, so we say what's missing and let the user supply it; once they do, the tool is
    # built with BOTH bindings and the connection becomes callable.
    extra_credential_note: str = ""
    extra_credential_label: str = ""  # what to call it in the UI, e.g. "Developer token"
    extra_credential_header: str = ""  # the header it's injected as, e.g. "developer-token"
    extra_credential_location: str = "header"  # "header" | "query" | "json"
    extra_credential_param: str = ""  # query/JSON name; header remains the compatibility default
    # Settings attribute holding TREG's own value for it. When set, users supply nothing and the
    # tool is provisioned with a platform binding; the per-user prompt is only the fallback.
    extra_credential_setting: str = ""
    # TIER 4 ONLY: settings attribute holding treg's own second credential for platform-served
    # calls, when the extra credential is PER-USER (extra_credential_setting stays empty so a
    # user's connect never rides treg's half of the pair — Tomba rejects a mismatched key/secret).
    # `platform_bindings` appends it as a second header binding; user connections are untouched.
    platform_extra_setting: str = ""

    # Some providers bill the OWNER OF THE APP per use, whoever's token made the call - X bills
    # prepaid pay-per-use (per resource read, per post written; no plans). For those,
    # a registry connect rides treg's app and every call spends treg's credits, so the proxy meters
    # it against the org's balance (the same reserve→settle path as tier 4) when the deployment
    # allow-lists the provider (`TREG_OAUTH_BILLED_PROVIDERS` — see config.oauth_billed_set).
    # The rates are the provider-level DEFAULTS, used when the called route has no priced catalog
    # entry; a curated endpoint's own `cost` (catalog/x.yaml) wins when the path matches one.
    platform_billed: bool = False
    billed_read_usd: float = 0.0        # per resource returned, GET routes
    billed_write_usd: float = 0.0       # per request, write routes
    billed_write_link_usd: float = 0.0  # per request when the posted text carries a URL (X: 13x)

    @property
    def needs_extra_credential(self) -> bool:
        return bool(self.extra_credential_header or self.extra_credential_param)

    @property
    def extra_credential_name(self) -> str:
        return self.extra_credential_param or self.extra_credential_header

    @property
    def platform_extra_credential(self) -> str:
        """treg's own value for the second credential, if this deployment has one."""
        if not self.extra_credential_setting:
            return ""
        return getattr(get_settings(), self.extra_credential_setting, "") or ""

    @property
    def extra_credential_is_platform(self) -> bool:
        return bool(self.platform_extra_credential)

    # Resource discovery: after consent, which sites/properties/accounts can this credential act on?
    # `resource_label` is what the thing is CALLED to a human — "site", "property", "account".
    # Never show the user the word "resource"; it means nothing outside this file.
    resource_label: str = "resource"
    resource_label_plural: str = ""  # defaults to label + "s"; set it when that's wrong ("properties")
    # Listing often lives on a different host than the data API (GA4 reports come from
    # analyticsdata, but its properties are listed by analyticsadmin), so discovery can override
    # the base URL. `discover_nested_key` expands a list nested inside each row.
    discover_base_url: str = ""  # defaults to base_url
    discover_path: str = ""
    discover_key: str = ""
    discover_nested_key: str = ""
    discover_id_field: str = "id"
    discover_label_field: str = ""
    # Some providers expose delegated assets through an agency or portfolio endpoint instead of
    # the primary account listing. `discover_extra_path` is a second listing fetched with the same
    # credential. Each row can hold primary-shaped resources at the dotted paths declared in
    # `discover_extra_list_paths`. The picker merges and deduplicates both sources. A failed extra
    # listing is ignored because an older grant can lack its scope while the primary result is valid.
    discover_extra_path: str = ""
    discover_extra_list_paths: tuple[str, ...] = ()
    # An empty successful listing is still non-working for providers whose grant must target one
    # discovered account. The detail is safe user-facing setup guidance.
    discovery_required: bool = False
    empty_resource_detail: str = ""

    # Most OAuth providers call their API with the token returned by the token endpoint. A provider
    # can instead declare a private lookup that derives a resource-scoped call credential after the
    # user selects an asset. The result stays in the encrypted OAuth blob, and the generic binding
    # injects `call_token_field`; neither the picker nor the caller sees the derived credential.
    call_token_field: str = "access_token"
    resource_token_path: str = ""
    resource_token_id_field: str = "id"
    resource_token_value_field: str = "access_token"
    # Extra values that a derived credential needs at call or setup time. Each pair is
    # (encrypted-blob key, dotted path in the matched discovery row). The connection workflow
    # interprets these as opaque provider data; provider names and asset types stay in this registry.
    resource_token_context_fields: tuple[tuple[str, str], ...] = ()
    resource_token_extra_path: str = ""
    resource_token_extra_list_paths: tuple[str, ...] = ()
    # A provider can require one remote setup call after resource selection. The path and payload
    # can use {resource_id} plus any names declared in resource_token_context_fields. This keeps the
    # shared workflow independent of one provider's asset model and setup protocol.
    resource_setup_method: str = ""
    resource_setup_path: str = ""
    resource_setup_scope: str = ""
    resource_setup_payload_location: str = "query"  # query | form | json
    resource_setup_payload: tuple[tuple[str, str], ...] = ()
    resource_setup_token_header: str = "Authorization"
    resource_setup_token_format: str = "Bearer {token}"
    resource_setup_success_field: str = "success"  # blank means any 2xx response is success
    resource_setup_success_value: object = True

    # Some vendors split ONE product across hosts: GA4 runs reports on analyticsdata but lists the
    # properties those reports need on analyticsadmin. The credential already covers both — Google
    # scopes are per-capability, not per-host — but /call/ resolution is per-HOST, so without a
    # second Tool row the agent is trapped: the admin path 404s on the data host (Google) and the
    # admin host 404s in treg ("no registered tool"). Each entry provisions one extra Tool
    # bound to the SAME secret: {"suffix", "base_url", optional "probe_path", optional "examples"}.
    # The suffix names it `<connection>-<suffix>` so a second account's tools stay distinct too.
    extra_tools: tuple = ()

    # Rendered into the DATA tool's examples the moment the user picks their site/property/account
    # (`POST /connections/{id}/resource`). `{resource}` = the picked id (resource_ref) and
    # `{resource_name}` = its human label. This closes the discovery loop from the other side:
    # the agent reads the ready-made call off the tool instead of hunting the admin API for ids.
    resource_example: dict | None = None

    # Some listings return only ids — Google Ads' listAccessibleCustomers gives
    # ["customers/1234567890", …] and nothing else. "1234567890" tells a user nothing about which
    # account they're choosing, so a provider can declare a per-row lookup for the human name.
    # `{id}` is the bare id (the last path segment of the resource id).
    enrich_path: str = ""  # POSTed to discovery_base + this
    enrich_body: dict | None = None
    enrich_label_path: str = ""  # dotted path into the response, e.g. "results.0.customer.name"
    enrich_header_name: str = ""  # optional per-row header, e.g. login-customer-id
    enrich_header_value: str = "{id}"

    @property
    def supports_enrichment(self) -> bool:
        return bool(self.enrich_path and self.enrich_label_path)

    # Some providers have nothing to CHOOSE between — a LinkedIn connection always acts as the one
    # member who consented. But which member that is still matters, so a provider can declare a
    # one-shot identity lookup run at connect time. It also captures the id the API needs (the
    # member URN), sparing the agent a round-trip it would otherwise make on every post.
    identity_path: str = ""
    identity_id_path: str = ""  # dotted path to the id, e.g. "sub"
    identity_label_path: str = ""  # dotted path to the display name, e.g. "name"
    identity_ref_format: str = "{id}"  # e.g. "urn:li:person:{id}"
    # A successful token exchange is not a usable connection when this lookup returns no account.
    identity_required: bool = False
    # Keep a required-identity failure beside the identity protocol. The shared callback must not
    # need provider names to explain why a completed consent did not yield a callable account.
    identity_missing_detail: str = ""

    @property
    def is_token_kind(self) -> bool:
        return self.auth_kind == "token"

    @property
    def uses_pasted_secret(self) -> bool:
        """A provider the user connects by PASTING a credential — a bring-your-own bot token
        (Slack, `auth_kind="token"`) or a plain API key (`auth_kind="key"`). Both share one connect
        path: verify the credential against a probe, store it as an env secret, auto-provision the
        tool. They differ only in the marketplace copy and, for a key, the header/query it rides in.
        `is_token_kind` stays narrower — it gates the Slack-only bot-setup wording."""
        return self.auth_kind in ("token", "key")

    @property
    def has_identity(self) -> bool:
        return bool(self.identity_path and self.identity_id_path)

    @property
    def capabilities(self) -> list[str]:
        return sorted(self.scopes)

    @property
    def default_capability(self) -> str:
        """The capability a plain Connect asks for: the BROADEST one.

        Least-privilege-by-default sounds right but played badly. An agent product is asked to DO
        things, so most users need write eventually, and making them connect twice — once for read,
        once to widen it — is a worse experience than one honest consent screen. Users who want
        read-only can still pick it at connect time; capabilities are cumulative, so the broadest
        one contains the narrower ones."""
        # A token provider has no consent screen to size, so no capabilities — don't max() an
        # empty sequence and take the whole /oauth/providers listing down with it.
        if not self.scopes:
            return ""
        if self.default_capability_name:
            return self.default_capability_name
        return max(self.capabilities, key=lambda c: len(self.scopes[c]))

    @property
    def connect_default_capability(self) -> str:
        if self.connect_default_capability_name:
            return self.connect_default_capability_name
        default = self.default_capability
        pending = get_settings().oauth_review_pending_set
        method = self.authorization_for_capability(default)
        if not method or not method.review_key or method.review_key not in pending:
            return default
        fallback = next(
            (item for item in self.authorization_methods
             if item.name == self.review_fallback_authorization_method),
            None,
        )
        return (
            connection_authorization.method_connect_capability(self, fallback, pending)
            if fallback else default
        )

    def authorization_for_capability(self, capability: str) -> OAuthAuthorizationMethod | None:
        return connection_authorization.method_for_capability(self, capability)

    def profile_for_authorization(self, method: str) -> "OAuthProvider":
        return connection_authorization.provider_profile(self, method)

    def profile_for_catalog_host(self, host: str) -> "OAuthProvider":
        """Select an explicitly approved catalog target and its credential injection profile."""
        wanted = str(host or "").strip().lower()
        matches = [target for target in self.catalog_targets if target.host == wanted]
        if len(matches) != 1:
            raise ValueError(f"catalog host {wanted!r} is not uniquely approved for {self.service}")
        target = matches[0]
        parsed = urlsplit(target.base_url)
        if (parsed.scheme != "https" or parsed.netloc != wanted or parsed.hostname != wanted
                or parsed.username or parsed.password or parsed.query or parsed.fragment):
            raise ValueError(f"catalog target for {wanted!r} is not a safe HTTPS base URL")
        overrides = {"base_url": target.base_url}
        for field in ("token_location", "token_header", "token_param", "token_format"):
            if value := getattr(target, field):
                overrides[field] = value
        return replace(self, **overrides)

    def tool_lookup_urls(self, url: str) -> list[str]:
        """`url`, then the same path on each legacy base: where a team's own tool may be registered."""
        base = self.base_url.rstrip("/")
        if not url.startswith(base + "/"):
            return [url]
        return [url] + [old.rstrip("/") + url[len(base):] for old in self.legacy_base_urls]

    def authorization_method_name(self, stored: str) -> str:
        return connection_authorization.method_name(self, stored)

    @property
    def resource_plural(self) -> str:
        return self.resource_label_plural or f"{self.resource_label}s"

    @property
    def discovery_base(self) -> str:
        return self.discover_base_url or self.base_url

    @property
    def supports_discovery(self) -> bool:
        return bool(self.discover_path and self.discovery_base)

    @property
    def can_autoprovision(self) -> bool:
        """A tool we can build that will actually work with just this credential."""
        return bool(self.base_url) and (
            not self.needs_extra_credential or self.extra_credential_is_platform
        )

    def satisfied_capabilities(self, granted: list[str]) -> list[str]:
        """Which capabilities an existing grant already covers.

        Providers do not backfill scopes onto an issued grant, so adding a capability later means
        re-consenting. Comparing what was granted against what each capability needs is how we know
        to prompt for that instead of letting the call fail with an opaque 403."""
        have = set(granted)
        return [cap for cap, needed in sorted(self.scopes.items()) if set(needed) <= have]

    def scopes_for(self, capability: str) -> list[str]:
        try:
            return self.scopes[capability]
        except KeyError:
            raise ValueError(
                f"{self.service} has no capability {capability!r} "
                f"(known: {', '.join(self.capabilities)})"
            ) from None


# One shared Google OAuth client covers Search Console, Analytics, Business Profile, Tag Manager
# and YouTube — but each is registered separately so a connect only ever requests its own
# capability's scopes. Google Ads is the exception: its developer token is welded to a dedicated
# Cloud project, so GOOGLE_ADS below names the separate google_ads_client_id pair.

GOOGLE_SEARCH_CONSOLE = OAuthProvider(
    service="google-search-console",
    display_name="Google Search Console",
    auth_uri="https://accounts.google.com/o/oauth2/v2/auth",
    token_uri="https://oauth2.googleapis.com/token",
    scopes={
        # webmasters.readonly is NON-SENSITIVE: no Google verification, no OAuth user cap, and no
        # "unverified app" screen. Keep read the default so the common path stays gate-free.
        "read": ["https://www.googleapis.com/auth/webmasters.readonly"],
        # write INCLUDES read: a capability is a superset, never a swap. Requesting only the
        # broader scope would leave a connection that can write but reports "no read".
        "write": [
            "https://www.googleapis.com/auth/webmasters.readonly",
            "https://www.googleapis.com/auth/webmasters",
        ],
    },
    client_id_setting="google_client_id",
    client_secret_setting="google_client_secret",
    category="SEO",
    summary=(
        "Which queries and pages bring you organic traffic, what's indexed, and how rankings move over time."
    ),
    base_url="https://searchconsole.googleapis.com",
    docs_url="https://developers.google.com/webmaster-tools/v1/api_reference_index",
    examples=(
        {"method": "POST", "path": "webmasters/v3/sites/{site_url}/searchAnalytics/query",
         "note": "Search analytics. {site_url} is sc-domain:example.com or https://example.com/. "
                 "Pass {site_url} percent-encoded exactly once (sc-domain%3Aexample.com); never "
                 "re-encode a value read from the sites list. "
                 "Body: {\"startDate\":\"2026-06-01\",\"endDate\":\"2026-06-28\","
                 "\"dimensions\":[\"query\"]}. For a site TOTAL, omit dimensions — summing a "
                 "dimension does NOT equal the total."},
        {"method": "POST", "path": "v1/urlInspection/index:inspect",
         "note": "Index status — note the v1/ prefix, not webmasters/v3/. "
                 "Body: {\"inspectionUrl\":\"https://example.com/page\",\"siteUrl\":\"sc-domain:example.com\"}"},
    ),
    # GSC returns {"siteEntry": [{"siteUrl": "...", "permissionLevel": "..."}]}
    resource_label="site",
    probe_path="/webmasters/v3/sites",
    discover_path="/webmasters/v3/sites",
    discover_key="siteEntry",
    discover_id_field="siteUrl",
    discover_label_field="siteUrl",
)

GOOGLE_ANALYTICS = OAuthProvider(
    service="google-analytics",
    display_name="Google Analytics",
    auth_uri="https://accounts.google.com/o/oauth2/v2/auth",
    token_uri="https://oauth2.googleapis.com/token",
    scopes={"read": ["https://www.googleapis.com/auth/analytics.readonly"]},
    client_id_setting="google_client_id",
    client_secret_setting="google_client_secret",
    category="SEO",
    summary=(
        "Sessions, users, conversions and traffic sources — run any GA4 report your agent can describe."
    ),
    base_url="https://analyticsdata.googleapis.com",
    docs_url="https://developers.google.com/analytics/devguides/reporting/data/v1",
    examples=(
        {"method": "POST", "path": "v1beta/properties/{property_id}:runReport",
         "note": "Data API v1beta. Body: {\"dateRanges\":[{\"startDate\":\"28daysAgo\","
                 "\"endDate\":\"yesterday\"}],\"dimensions\":[{\"name\":\"pagePath\"}],"
                 "\"metrics\":[{\"name\":\"screenPageViews\"}]}. Use 'yesterday', not 'today' "
                 "(today is a partial day). Don't know your property id? The companion "
                 "`google-analytics-admin` tool lists them: GET v1beta/accountSummaries."},
    ),
    # No probe_path: the Data API is POST-only (runReport), and a probe must be a cheap GET on
    # base_url. Don't "fix" this by pointing at analyticsadmin — the probe runs against the
    # provisioned tool's own host, so it would test a host the tool never calls.
    # GA4 reports come from analyticsdata, but the property LIST lives on analyticsadmin, and the
    # properties are nested one level down inside each account summary.
    resource_label="property",
    resource_label_plural="properties",
    discover_base_url="https://analyticsadmin.googleapis.com",
    discover_path="/v1beta/accountSummaries",
    discover_key="accountSummaries",
    discover_nested_key="propertySummaries",
    discover_id_field="property",
    discover_label_field="displayName",
    # The Admin API as a CALLABLE tool, not just connect-time discovery. Agents need it mid-task
    # ("which property id do I report on?"), and analytics.readonly already authorizes its reads —
    # without this row they called admin paths on the data host (Google 404) or the admin host with
    # no tool registered (treg 404). Both doors shut; this opens the correct one.
    extra_tools=(
        {"suffix": "admin",
         "base_url": "https://analyticsadmin.googleapis.com",
         "probe_path": "/v1beta/accountSummaries",
         "examples": [
             {"method": "GET", "path": "v1beta/accountSummaries",
              "note": "Every account and GA4 property this credential can see — the property ids "
                      "that runReport (on the google-analytics tool) needs."},
         ]},
    ),
    resource_example={
        "method": "POST", "path": "v1beta/{resource}:runReport",
        "note": "Your property “{resource_name}”. Body: {\"dateRanges\":[{\"startDate\":"
                "\"28daysAgo\",\"endDate\":\"yesterday\"}],\"dimensions\":[{\"name\":\"pagePath\"}],"
                "\"metrics\":[{\"name\":\"screenPageViews\"}]}",
    },
)

X = OAuthProvider(
    service="x",
    display_name="X (Twitter)",
    auth_uri="https://x.com/i/oauth2/authorize",
    token_uri="https://api.x.com/2/oauth2/token",
    # offline.access is what makes the credential auto-refreshable; without it every connection
    # becomes a manual-reconnect chore in ~2 hours.
    scopes={
        "read": ["tweet.read", "users.read", "offline.access"],
        "write": ["tweet.read", "tweet.write", "users.read", "offline.access"],
    },
    client_id_setting="x_client_id",
    client_secret_setting="x_client_secret",
    category="Social media",
    summary=(
        "Read posts and timelines, and publish as your account."
    ),
    base_url="https://api.x.com",
    docs_url="https://docs.x.com/x-api",
    pkce=True,  # X rejects an authorization code exchanged without a verifier
    token_endpoint_auth_method="client_secret_basic",  # and rejects the secret in the body
    auth_params={},
    resource_label="account",
    # Same path as the identity lookup and the Try-panel sample: cheap, authenticated, and it
    # returns the handle rather than an opaque id.
    probe_path="/2/users/me",
    identity_path="/2/users/me",
    identity_id_path="data.id",
    identity_label_path="data.username",
    # X bills treg's app per use (prepaid credits, no plans — docs.x.com/x-api/getting-started/
    # pricing). The card prices EVERY resource type separately, so these two
    # numbers are only a FALLBACK for a path no catalog entry claims (a route X ships that we have
    # not re-ingested): the post-read rate for a GET, the post-write rate for anything else. Both
    # catalog files now price every known route from the card itself — `catalog_ingest.X_RATES` —
    # so the fallback should be reached rarely, and when it is, it is a signal to re-ingest.
    # Note the exposure it carries: a fallback GET that turns out to have returned USERS was billed
    # at $0.005 and cost us $0.010. Raising it to the dearer rate would over-bill the far more
    # common post read, so the fix is coverage, not a bigger guess.
    # The $0.001 "owned read" rate is deliberately absent: X grants it only to an app's OWN owner,
    # which a registry connect's member never is.
    platform_billed=True,
    billed_read_usd=0.005,
    billed_write_usd=0.015,
    billed_write_link_usd=0.20,
)

# Both Meta providers speak to the same host with the same app; they differ only in which asset the
# connection acts on (a Page vs an Instagram professional account) and therefore which scopes it
# needs. Kept as two providers rather than one with capabilities, because a user connecting
# Instagram must never see "manage your Facebook Pages' posts" on the consent screen.
_META_AUTH = "https://www.facebook.com/v25.0/dialog/oauth"
_META_TOKEN = "https://graph.facebook.com/v25.0/oauth/access_token"
_META_BASE = "https://graph.facebook.com/v25.0"
_INSTAGRAM_AUTH = "https://www.instagram.com/oauth/authorize"
_INSTAGRAM_TOKEN = "https://api.instagram.com/oauth/access_token"
_INSTAGRAM_BASE = "https://graph.instagram.com/v25.0"

# The Meta app behind all three providers is registered as "Crewlet" — a sibling product from the
# same company — and Facebook's consent screen renders only that bare app name, with no parent
# business. Someone who came here for treg would be asked to authorize a product they have never
# heard of. Say so before they click Connect, not after.
_META_CONSENT_NOTICE = (
    "You'll see Crewlet on Facebook: our Meta app by Superdesign Dev Inc, shared with treg."
)

# One request walks the Business graph: each business row holds owned_pages and client_pages
# (the agency case), every entry shaped exactly like a /me/accounts row — so the same
# discover_id_field/label_field read both listings.
_META_BIZ_PAGE_LISTS = ("owned_pages.data", "client_pages.data")

INSTAGRAM = OAuthProvider(
    service="instagram",
    display_name="Instagram",
    auth_uri=_INSTAGRAM_AUTH,
    token_uri=_INSTAGRAM_TOKEN,
    # Direct Instagram scopes are cumulative. `page-tools` is a separate grant, not a wider direct
    # grant: it starts Facebook Login and is stored beside the direct Instagram credential.
    scopes={
        "read": [
            "instagram_business_basic", "instagram_business_manage_insights",
        ],
        "post": [
            "instagram_business_basic", "instagram_business_manage_insights",
            "instagram_business_content_publish",
        ],
        "manage": [
            "instagram_business_basic", "instagram_business_manage_insights",
            "instagram_business_content_publish", "instagram_business_manage_comments",
            "instagram_business_manage_messages",
        ],
        # The ordinary Page connection asks only for permissions that already have Advanced
        # Access. Messaging is a separate widening step while Meta reviews that permission, so an
        # unrelated read, publish, comment, hashtag, mention, or shopping use is never blocked by
        # an unapproved message scope.
        "page-tools": [
            "instagram_basic", "instagram_manage_insights", "instagram_content_publish",
            "instagram_manage_comments",
            "instagram_shopping_tag_products", "pages_show_list", "pages_read_engagement",
            "business_management",
        ],
        "page-messages": [
            "instagram_basic", "instagram_manage_insights", "instagram_content_publish",
            "instagram_manage_comments", "instagram_shopping_tag_products", "pages_show_list",
            "pages_read_engagement", "business_management", "instagram_manage_messages",
            "pages_messaging",
        ],
    },
    client_id_setting="instagram_client_id",
    client_secret_setting="instagram_client_secret",
    category="Social media",
    summary=(
        "Your Instagram media, comments and insights, plus publishing to your account."
    ),
    base_url=_INSTAGRAM_BASE,
    docs_url="https://developers.facebook.com/documentation/instagram-platform/instagram-api-with-instagram-login",
    consent_notice="Instagram will ask you to sign in to the professional account that you want to connect.",
    auth_params={"enable_fb_login": "false"},
    scope_separator=",",
    long_lived_exchange_style="instagram",
    default_capability_name="manage",
    review_fallback_authorization_method="facebook-page",
    legacy_authorization_method="facebook-page",
    authorization_methods=(
        OAuthAuthorizationMethod(
            name="instagram-login", display_name="Instagram Login",
            capabilities=("read", "post", "manage"), connection_name="instagram",
            description=(
                "Connect an Instagram Professional account directly. A Facebook Page is not required."
            ),
            review_key="instagram-login",
            review_notices=((
                "instagram-login",
                "Meta review is not complete, so this method currently works only for accounts with an app role.",
            ),),
        ),
        OAuthAuthorizationMethod(
            name="facebook-page", display_name="Facebook Page tools",
            capabilities=("page-tools", "page-messages"), connection_name="instagram-page-tools",
            description=(
                "Facebook Page tools require an Instagram Professional account that is linked "
                "to a Facebook Page. This authorization is separate from Instagram Login."
            ),
            review_notices=((
                "page-messages",
                "Instagram messaging is an optional permission that Meta is still reviewing.",
            ),),
            review_capability_rollouts=(("page-messages", "page-messages", "page-tools"),),
            action_label="Enable Facebook Page tools",
            missing_message=(
                "This tool requires Facebook Page authorization and an Instagram Professional "
                "account linked to that Page."
            ),
            capability_intros=((
                "page-tools",
                "Also supports core Instagram access through the linked Page. Adds these Page-only tools:",
            ),),
            capability_details=(("page-tools", (
                "Search hashtags and read recent or top hashtag media",
                "Discover another professional account by username",
                "Read media, comments and tags that mention your account",
                "Search the linked product catalog and inspect product appeals",
                "Read this account's recently searched hashtags",
            )), ("page-messages", (
                "Read and reply to Instagram Direct messages",
            ))),
            capability_labels=(
                ("page-tools", "Facebook Page tools"),
                ("page-messages", "Facebook Page tools + messages"),
            ),
            capability_help=(
                ("page-tools", (
                    "Connect with the approved Page permissions. Instagram Direct messages are not included."
                )),
                ("page-messages", (
                    "Connect with Facebook Page tools and Instagram Direct message access."
                )),
            ),
            capability_review_help=(("page-messages", (
                "Also request Instagram Direct message access. Meta review is still in progress, "
                "so normal customer accounts might not be able to grant it yet."
            )),),
            capability_action_labels=(("page-messages", "Enable Instagram messages"),),
            scope_aliases=(
                ("instagram_business_basic", "instagram_basic"),
                ("instagram_business_manage_insights", "instagram_manage_insights"),
                ("instagram_business_content_publish", "instagram_content_publish"),
                ("instagram_business_manage_comments", "instagram_manage_comments"),
                ("instagram_business_manage_messages", "instagram_manage_messages"),
            ),
            scope_riders=("pages_read_engagement",),
            scope_riders_by_scope=(("instagram_business_manage_messages", "pages_messaging"),),
            overrides=(
                ("auth_uri", _META_AUTH), ("token_uri", _META_TOKEN),
                ("client_id_setting", "meta_client_id"),
                ("client_secret_setting", "meta_client_secret"),
                ("base_url", _META_BASE),
                ("docs_url", "https://developers.facebook.com/documentation/instagram-platform/instagram-api-with-facebook-login"),
                ("consent_notice", _META_CONSENT_NOTICE), ("auth_params", {}),
                ("scope_separator", " "), ("long_lived_exchange", True),
                ("long_lived_exchange_style", ""),
                ("identity_path", ""), ("identity_id_path", ""),
                ("identity_label_path", ""), ("identity_required", False),
                ("discover_path", "/me/accounts?fields=instagram_business_account{id,username}"),
                ("discover_key", "data"),
                ("discover_id_field", "instagram_business_account.id"),
                ("discover_label_field", "instagram_business_account.username"),
                ("discover_extra_path", "/me/businesses?fields=owned_pages{instagram_business_account{id,username}},client_pages{instagram_business_account{id,username}}"),
                ("discover_extra_list_paths", _META_BIZ_PAGE_LISTS),
                ("discovery_required", True),
                ("empty_resource_detail", (
                    "No usable Instagram Professional account was returned. Confirm that the "
                    "account is linked to a Facebook Page that you can manage."
                )),
                ("call_token_field", "page_access_token"),
                ("resource_token_path", "/me/accounts?fields=id,access_token,instagram_business_account{id}"),
                ("resource_token_id_field", "instagram_business_account.id"),
                ("resource_token_value_field", "access_token"),
                ("resource_token_context_fields", (("page_id", "id"),)),
                ("resource_token_extra_path", "/me/businesses?fields=owned_pages{id,access_token,instagram_business_account{id}},client_pages{id,access_token,instagram_business_account{id}}"),
                ("resource_token_extra_list_paths", _META_BIZ_PAGE_LISTS),
                ("resource_setup_method", "POST"),
                ("resource_setup_path", "/{page_id}/subscribed_apps"),
                ("resource_setup_scope", "pages_messaging"),
                ("resource_setup_payload", (("subscribed_fields", "messages,messaging_postbacks"),)),
                ("probe_path", "/me?fields=id,name"),
            ),
        ),
    ),
    resource_label="account",
    resource_label_plural="accounts",
    identity_path="/me?fields=user_id,username",
    identity_id_path="user_id",
    identity_label_path="username",
    identity_required=True,
    identity_missing_detail=(
        "No usable Instagram Professional account was returned. Confirm that the account is a "
        "Business or Creator account, then connect again."
    ),
    probe_path="/me?fields=user_id,username",
)

REGISTRY: dict[str, OAuthProvider] = {
    p.service: p
    for p in (
        GOOGLE_SEARCH_CONSOLE, GOOGLE_ANALYTICS, X, INSTAGRAM,  # bench: the other providers are cut
    )
}

DEFAULT_CAPABILITY = "read"


def get(service: str) -> OAuthProvider | None:
    return REGISTRY.get(service)


def credentials(provider: OAuthProvider) -> tuple[str, str]:
    """treg's own client id/secret for this provider. Raises if the deployment hasn't set them —
    a provider without credentials is listed as unconfigured rather than failing mid-consent."""
    s = get_settings()
    client_id = getattr(s, provider.client_id_setting, "") or ""
    client_secret = getattr(s, provider.client_secret_setting, "") or ""
    if not (client_id and client_secret):
        raise ValueError(
            f"{provider.service} is not configured on this server "
            f"(set TREG_{provider.client_id_setting.upper()} and "
            f"TREG_{provider.client_secret_setting.upper()})"
        )
    return client_id, client_secret


def platform_refresh_blob(service: str, method: str, blob: dict) -> dict | None:
    """The blob to refresh one of treg's own connections with: the current client secret, sent only
    to the provider's own token endpoint. None when the connection is not one of treg's apps, or when
    its refresh sends no client secret."""
    provider = REGISTRY.get(service or "")
    if provider is None or not blob.get("refresh_include_client", True):
        return None
    try:
        profile = provider.profile_for_authorization(method or "")
    except ValueError:
        return None
    if not (profile.client_id_setting and profile.client_secret_setting and profile.token_uri):
        return None
    s = get_settings()
    client_id = getattr(s, profile.client_id_setting, "") or ""
    client_secret = getattr(s, profile.client_secret_setting, "") or ""
    if not (client_id and client_secret) or blob.get("client_id") != client_id:
        return None
    return {**blob, "client_secret": client_secret, "token_uri": profile.token_uri}


def is_configured(provider: OAuthProvider) -> bool:
    """Whether THIS deployment can offer the provider. A pasted-secret provider (bot token or API
    key) needs nothing from us — the user brings their own — so it is always offerable."""
    if provider.authorization_methods:
        return any(
            is_configured(provider.profile_for_authorization(method.name))
            for method in provider.authorization_methods
        )
    if provider.uses_pasted_secret:
        return True
    try:
        credentials(provider)
    except ValueError:
        return False
    return True
