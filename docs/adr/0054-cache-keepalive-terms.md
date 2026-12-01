# ADR 0054: Prompt-cache keep-alive and model-routing terms

Status: Accepted 2026-12-02.

## Context

`tkmd` can act as a local pass-through proxy for an agent harness's model API traffic (configured
via `ANTHROPIC_BASE_URL` for Claude Code or `base_url` / `openai_base_url` in
`~/.codex/config.toml` for Codex CLI). For issue #40 (cache keep-alive), `tkmd` would record each
session's last request and, while the session sits idle (up to a 3 h default limit), re-send that
same request (same model, same content, `max_tokens` ~1) shortly before the prompt-cache TTL
expires so the cache stays warm. Observed session data showed 90 cache expiries rewrote 18M
tokens ($108 of $551), with 43 occurring after more than 1 h idle. A related feature (#42) would
rewrite the `model` field on routine turns through the same proxy.

This ADR records the current official terms, policies, and technical constraints for each
provider and login type. Anything not explicitly stated in official sources is marked **Unclear**
("not stated") rather than inferred.

## Findings

| Provider | Login type | Keep-alive allowed? | Works technically? | Model rewrite allowed? (#42) | Evidence |
| --- | --- | --- | --- | --- | --- |
| Anthropic | Console API key (direct) | Unclear (not stated) | Yes | Unclear (not stated) | [Anthropic Commercial Terms][1], [Usage Policy][2], [Prompt Caching][3] |
| Anthropic | Console API key (Claude Code via `ANTHROPIC_API_KEY` + `ANTHROPIC_BASE_URL`) | Unclear (not stated) | Yes | Unclear (not stated) | [Claude Code Docs][5], [Anthropic Commercial Terms][1] |
| Anthropic | Claude Pro/Max OAuth | No | No (conflicts with `ANTHROPIC_BASE_URL`) | No | [Anthropic Consumer Terms][4], [Claude Code Docs][5] |
| OpenAI | API key | Unclear (not stated) | Yes (unnecessary for `24h`; machine-local for `in_memory`) | Unclear (not stated) | [OpenAI Service Terms][6], [Prompt Caching][7] |
| OpenAI | ChatGPT plan login | No | No (`base_url` uses custom provider `env_key`) | No | [OpenAI Terms of Use][8], [Codex CLI Docs][9] |

### Key details by question

1. **Anthropic prompt caching ([Prompt Caching][3]).**
   - Supports `5m` (default, 1.25x base input write) and `1h` (2x base input write) TTLs; cache
     reads cost 0.1x base input (0.05x or 0.025x on some models). Minimum cacheable length varies
     by model (starting around 1,024 tokens on older models).
   - > "Every time a cached prefix is successfully read (a cache hit), the TTL timer is
     > completely reset for that cached block at no additional write cost."
   - Re-sending a request solely to keep a cache warm is **not stated** (neither documented nor
     explicitly discouraged).
2. **Anthropic API keys (Console) ([Commercial Terms][1], [Usage Policy][2]).**
   - Commercial Terms hold customers responsible for all traffic originating from their API keys
     and proxy layers; Usage Policy bars abusive or deceptive automated activity, but does **not
     explicitly state** whether a local proxy re-sending a user's own session request to keep a
     cache warm is permitted. Keep-alive requests count toward RPM and ITPM token-bucket rate
     limits (HTTP 429 on bursts).
3. **Anthropic API key in Claude Code (`ANTHROPIC_API_KEY` + `ANTHROPIC_BASE_URL`) ([Claude Code Docs][5]).**
   - Claude Code honors `ANTHROPIC_BASE_URL` with `ANTHROPIC_API_KEY`:
     > "`ANTHROPIC_BASE_URL`: Used to override the default API endpoint (`api.anthropic.com`) so
     > that requests route through your proxy, corporate gateway, or custom endpoint."
4. **Claude Pro/Max OAuth (Claude Code) ([Consumer Terms][4], [Claude Code Docs][5]).**
   - Claude Code "Legal and compliance", section "Authentication and credential use"
     (https://code.claude.com/docs/en/legal-and-compliance, accessed 2026-12-02):
     > "OAuth authentication is intended exclusively for purchasers of Claude Free, Pro, Max,
     > Ultra, Team, and Enterprise subscription plans and is designed to support ordinary use of
     > Claude Code and other native Anthropic applications."

     > "Anthropic does not permit third-party developers to offer Claude.ai login into their own
     > applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on
     > behalf of their users."

     > "Moreover, developers may not collect, store, or intermediate Claude.ai credentials or
     > session tokens"
   - A tkmd proxy that intermediates the OAuth token and sends synthetic keep-alive requests is
     outside "ordinary use", so the answer is No.
   - Setting `ANTHROPIC_BASE_URL` routes Claude Code away from `https://api.anthropic.com` and
     bypasses native OAuth subscription quota.
5. **OpenAI prompt caching ([Prompt Caching][7]).**
   - Automatic caching with `0.1x` (90% discount) on cached input. `prompt_cache_key` routes
     identical prefixes to the same backend machine.
   - `prompt_cache_retention` supports `in_memory` (5–10 min inactivity, up to 1 h max) and `24h`
     (up to 24 h):
     > "Organizations without Zero Data Retention (ZDR) enabled: Default to `24h`. Organizations
     > with Zero Data Retention (ZDR) enabled: Default to `in_memory`."
   - With `24h` default retention, keep-alive does not help for 1–3 h idle gaps; with `in_memory`,
     machine-local caching and overflow routing (>15 RPM) limit reliability.
6. **OpenAI API keys ([Service Terms][6], [Usage Policies][10]).**
   - Governed by Service Terms and Usage Policies; internal/local proxies are permitted when
     complying with credential isolation and rate limits, but automated cache-warming requests
     are **not explicitly addressed**.
7. **ChatGPT plan logins (Codex CLI) ([Terms of Use][8], [Codex CLI Docs][9]).**
   - The automated-access clause of the [Terms of Use][8] could not be quoted (the fetched page
     text was incomplete). The Terms of Use state that "Our Business Terms govern use of ChatGPT
     Enterprise, our APIs, and our other services for businesses and developers", so plan logins
     are consumer use. Treated as **No** (conservative) because no OpenAI feature is built here.
   - In `~/.codex/config.toml`, custom `base_url` requires a `[model_providers.<name>]` block with
     `env_key` (or `openai_base_url`), not the native ChatGPT OAuth login.
8. **Per-request `model` rewrite (#42).**
   - Disallowed for subscription logins (proxying OAuth traffic is itself disallowed). For API
     keys, neither provider's terms explicitly state whether a local proxy may rewrite `model`
     per turn (**Unclear**).

## Decision

1. **API-key logins only, off by default.** `#40` (cache keep-alive) and `#42` (per-request model
   routing) are built for **API-key logins only**, disabled by default in the feature registry, and
   require an explicit per-harness opt-in.
2. **Anthropic first; no OpenAI keep-alive.** Implement `#40` and `#42` for Anthropic API-key
   logins first (targeting Claude Code with `ANTHROPIC_API_KEY` + `ANTHROPIC_BASE_URL`). OpenAI
   keep-alive is **not built** (default `24h` retention already covers 1–3 h idle gaps).
3. **Refuse subscription logins.** `tkmd` detects login type per session before applying any
   keep-alive or `model` rewrite:
   - **Anthropic:** `x-api-key` header indicates Console API key; `authorization: Bearer ...`
     without `x-api-key` indicates subscription OAuth.
   - **OpenAI:** `authorization: Bearer sk-...` (from `env_key`) indicates API key; ChatGPT OAuth
     session tokens indicate ChatGPT plan login.
   - For subscription logins (Claude Pro/Max OAuth, ChatGPT plan) or unknown login types, `tkmd`
     refuses `#40` and `#42` and passes traffic through untouched.
4. **Testing.** E2E testing is mock-upstream only until an Anthropic API key is provided.

## Consequences

- `tkmd` never mutates or sends keep-alive requests for Claude Pro/Max or ChatGPT plan logins.
- API-key users must explicitly opt in per harness, keeping default behavior unchanged.
- OpenAI API-key users rely on OpenAI's built-in `24h` prompt-cache retention.

## Sources

Accessed `2026-12-01` (re-verified `2026-12-02`):

1. [1]: https://www.anthropic.com/legal/commercial-terms "Anthropic Commercial Terms of Service"
2. [2]: https://www.anthropic.com/legal/aup "Anthropic Usage Policy"
3. [3]: https://platform.claude.com/docs/en/build-with-claude/prompt-caching "Anthropic Prompt Caching Docs"
4. [4]: https://www.anthropic.com/legal/consumer-terms "Anthropic Consumer Terms of Service"
5. [5]: https://code.claude.com/docs/en/overview "Claude Code Docs"
6. [6]: https://openai.com/policies/service-terms "OpenAI Service Terms"
7. [7]: https://platform.openai.com/docs/guides/prompt-caching "OpenAI Prompt Caching Docs"
8. [8]: https://openai.com/policies/terms-of-use "OpenAI Terms of Use"
9. [9]: https://developers.openai.com/codex/cli "OpenAI Codex CLI Docs"
10. [10]: https://openai.com/policies/usage-policies "OpenAI Usage Policies"
