# ADR 0054: Prompt-cache keep-alive and model-routing terms

Status: Proposed (2026-12-01).

## Context

`tkmd` can act as a local pass-through proxy for an agent harness's model API traffic (configured
via `ANTHROPIC_BASE_URL` for Claude Code or `base_url` in `~/.codex/config.toml` for Codex CLI).
For issue #40 (cache keep-alive), `tkmd` would record each session's last request and, while the
session sits idle (up to a 3 h default limit), re-send that same request (same model, same content,
`max_tokens` ~1) shortly before the prompt-cache TTL expires so the cache stays warm. Observed
session data showed 90 cache expiries rewrote 18M tokens ($108 of $551), with 43 occurring after
more than 1 h idle. A related feature (#42) would rewrite the `model` field on routine turns
through the same proxy.

This ADR records the current official terms, policies, and technical constraints for each
provider and login type. Anything not explicitly stated in official sources is marked **Unclear**
("not stated") rather than inferred.

## Findings

| Provider | Login type | Keep-alive allowed? | Works technically? | Model rewrite allowed? (#42) | Evidence |
| --- | --- | --- | --- | --- | --- |
| Anthropic | Console API key | Unclear (not stated) | Yes | Unclear (not stated) | [Anthropic Commercial Terms][1], [Usage Policy][2], [Prompt Caching][3] |
| Anthropic | Claude Pro/Max OAuth | No | No (conflicts with `ANTHROPIC_BASE_URL`) | No | [Anthropic Consumer Terms][4], [Claude Code Docs][5] |
| OpenAI | API key | Unclear (not stated) | Yes (unnecessary for `24h`; machine-local for `in_memory`) | Unclear (not stated) | [OpenAI Service Terms][6], [Prompt Caching][7] |
| OpenAI | ChatGPT plan login | No | No (`base_url` uses custom provider `env_key`) | No | [OpenAI Terms of Use][8], [Codex CLI Docs][9] |

### Key details by question

1. **Anthropic prompt caching.** Supports `5m` (default, 1.25x base input write) and `1h` (2x base
   input write) TTLs; cache reads cost 0.1x base input (0.05x or 0.025x on some models) and
   completely reset the TTL timer at no write cost. Minimum cacheable length varies by model
   (starting around 1,024 tokens on older models). Re-sending a request solely to keep a cache
   warm is **not stated** (neither documented nor explicitly discouraged) in [Prompt Caching][3].
2. **Anthropic API keys (Console).** [Commercial Terms][1] hold customers responsible for all
   traffic from their API keys and proxy layers; [Usage Policy][2] bars abusive or deceptive
   automated activity, but does **not explicitly state** whether a local proxy re-sending a user's
   own session request to keep a cache warm is permitted. Keep-alive requests count toward RPM and
   ITPM token-bucket rate limits (HTTP 429 on bursts).
3. **Claude Pro/Max OAuth (Claude Code).** [Consumer Terms][4] restrict Free/Pro/Max OAuth
   credentials to ordinary individual use via official interfaces (Claude.ai and the unmodified
   Claude Code binary); routing OAuth tokens through automated local proxies or third-party
   middleware is **not allowed**. Technically, setting `ANTHROPIC_BASE_URL` routes Claude Code
   away from `https://api.anthropic.com` and bypasses native OAuth subscription quota.
4. **OpenAI prompt caching.** Automatic caching with `0.1x` (90% discount) on cached input.
   Retention is `in_memory` (5–10 min inactivity, up to 1 h max; default for ZDR orgs) or `24h`
   (up to 24 h; default for non-ZDR orgs on eligible models); newer models (GPT-5.6+) use
   `prompt_cache_options.ttl` (`"30m"` or `"12h"`). `prompt_cache_key` routes identical prefixes
   to the same backend machine. With `24h` retention, keep-alive does not help for 1–3 h idle
   gaps; with `in_memory`, machine-local caching and overflow routing (>15 RPM) limit reliability.
5. **OpenAI API keys.** [Service Terms][6] and [Usage Policies][10] govern API keys; internal/local
   proxies are permitted when complying with credential isolation and rate limits, but automated
   cache-warming requests are **not explicitly addressed**.
6. **ChatGPT plan logins (Codex CLI).** [Terms of Use][8] prohibit automated extraction and
   unofficial proxies/wrappers routing consumer ChatGPT session tokens. Technically, custom
   `base_url` in `~/.codex/config.toml` requires a `[model_providers.<name>]` block with `env_key`
   (or `experimental_bearer_token`), not the native ChatGPT OAuth login.
7. **Per-request `model` rewrite (#42).** Disallowed for subscription logins (proxying OAuth
   traffic is itself disallowed). For API keys, neither provider's terms explicitly state whether a
   local proxy may rewrite `model` per turn (**Unclear**).

## Decision

1. **Default-off for both #40 and #42.** Enable cache keep-alive (#40) and per-request model
   rewriting (#42) **only** for `(provider, login_type)` combinations with an explicit **Yes** for
   both policy and technical support. Disable both features for every **No** and **Unclear**
   combination. Under current official terms, **all four combinations are disabled** by default.
2. **Login-type detection in `tkmd`.** `tkmd` must classify each proxied session before applying
   any proxy-side mutation or keep-alive:
   - **Anthropic:** Inspect request headers (`x-api-key` indicates Console API key; `authorization:
     Bearer ...` without `x-api-key` or Claude Code OAuth credentials indicates subscription
     OAuth).
   - **OpenAI:** Inspect request headers and Codex config (`authorization: Bearer sk-...` from
     `env_key` indicates API key; ChatGPT OAuth session tokens indicate ChatGPT plan login).
   - If login type cannot be determined, treat as **Unclear** and pass traffic through untouched.

## Consequences

- `tkmd` will not send keep-alive requests or rewrite `model` for Claude Pro/Max or ChatGPT plan
  logins, avoiding Consumer Terms / Terms of Use violations.
- API-key users do not get automatic keep-alive until the **Unclear** policy items are resolved
  with the tech lead (or explicit user opt-in is designed).
- OpenAI API-key users on default `24h` retention already avoid 1–3 h cache expiries without
  keep-alive.

## Open questions for the tech lead

1. **Anthropic API keys (keep-alive):** Terms do not explicitly forbid or permit re-sending a
   session's last request with `max_tokens: 1` to refresh prompt-cache TTL. Should we allow an
   explicit opt-in flag for API-key users, or keep it disabled?
2. **OpenAI API keys (keep-alive):** Useful only for ZDR orgs (`in_memory` retention). Worth
   supporting behind opt-in, or skip given `24h` default retention?
3. **API-key `model` rewrite (#42):** Terms do not explicitly address a local proxy rewriting the
   `model` field per turn on API-key requests. Confirm whether #42 can proceed for API keys.

## Sources

Accessed `2026-12-01`:

1. [1]: https://www.anthropic.com/legal/commercial-terms "Anthropic Commercial Terms of Service"
2. [2]: https://www.anthropic.com/legal/aup "Anthropic Usage Policy"
3. [3]: https://platform.claude.com/docs/en/build-with-claude/prompt-caching "Anthropic Prompt Caching Docs"
4. [4]: https://www.anthropic.com/legal/consumer-terms "Anthropic Consumer Terms of Service"
5. [5]: https://docs.claude.com/en/docs/claude-code/overview "Claude Code Docs"
6. [6]: https://openai.com/policies/service-terms "OpenAI Service Terms"
7. [7]: https://platform.openai.com/docs/guides/prompt-caching "OpenAI Prompt Caching Docs"
8. [8]: https://openai.com/policies/terms-of-use "OpenAI Terms of Use"
9. [9]: https://developers.openai.com/codex/cli "OpenAI Codex CLI Docs"
10. [10]: https://openai.com/policies/usage-policies "OpenAI Usage Policies"
