# Cloudflare Workers AI System One verification

Checked 2026-12-02 against the live Cloudflare Workers AI documentation.

## Sources

- Clef model page: <https://developers.cloudflare.com/workers-ai/models/clef/>
- Clef-flash model page: <https://developers.cloudflare.com/workers-ai/models/clef-flash/>
- Clairic model page: <https://developers.cloudflare.com/workers-ai/models/clairic/>
- Decision models concept guide: <https://developers.cloudflare.com/workers-ai/concepts/decision-models/>
- Workers AI REST API guide: <https://developers.cloudflare.com/workers-ai/get-started/rest-api/>
- Workers AI pricing: <https://developers.cloudflare.com/workers-ai/platform/pricing/>
- Raw Clef JSON schemas:
  - <https://developers.cloudflare.com/workers-ai/models/clef/schema-input.json>
  - <https://developers.cloudflare.com/workers-ai/models/clef/schema-output.json>

## REST `ai/run` endpoint

- `POST https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/run/{model}`
- Headers:
  - `Authorization: Bearer {CLOUDFLARE_API_TOKEN}`
  - `Content-Type: application/json`
- Minimum API token permissions (per Workers AI REST API docs): `Workers AI - Read` and `Workers AI - Edit`.

## Clef & Clef-flash request/response shape

Model IDs:
- `@cf/cloudflare/clef-flash` (9B, 24,576-token context window, fast primary)
- `@cf/cloudflare/clef` (27B, 65,536-token context window, escalation model)

Request body (`schema-input.json`):
```json
{
  "model": "clef-flash",
  "state": "<string, object, or array>",
  "questions": {
    "urgent": {
      "type": "noul",
      "instructions": "Is this support request urgent?"
    },
    "team": {
      "type": "choice",
      "instructions": "Which team should handle this request?",
      "criteria": {
        "billing": "Payments, invoices, and refunds",
        "technical": "Outages, errors, and configuration"
      }
    },
    "severity": {
      "type": "score",
      "instructions": "How severe is the customer impact?",
      "criteria": ["No impact", "Minor", "Major", "Critical"]
    }
  }
}
```

Important schema details:
- `model` in the JSON body must match `^\s*(clef|clef-flash)\s*$` (`"clef-flash"` or `"clef"`), while the URL path uses `@cf/cloudflare/clef-flash` or `@cf/cloudflare/clef`.
- `choice` questions use `"criteria": { "<option>": "<description>" }`. Early blog examples used `"options": [...]`, which the live API rejects with error code `5006`.
- `noul` questions have optional `criteria: { "true": ..., "false": ... }`.
- `score` questions take `criteria: [...]` (2 to 10 ordered levels, indexed from 0).
- `questions` accepts 1 to 64 entries.

Response body (Workers AI REST API envelope):
```json
{
  "result": {
    "model": "clef-flash",
    "answers": {
      "urgent": { "type": "noul", "noul": 0.91 },
      "team": {
        "type": "choice",
        "choice": "technical",
        "probabilities": { "billing": 0.05, "technical": 0.95 },
        "confidence": 0.90
      },
      "severity": {
        "type": "score",
        "score": 2.4,
        "legend": { "0": "No impact", "1": "Minor", "2": "Major", "3": "Critical" },
        "probabilities": { "0": 0.0, "1": 0.1, "2": 0.4, "3": 0.5 },
        "confidence": 0.72
      }
    },
    "usage": {
      "input_tokens": 120,
      "output_tokens": 0
    }
  },
  "success": true,
  "errors": [],
  "messages": []
}
```

Note on `noul` confidence: `noul` answers return a single probability `p` in `[0, 1]` and no separate `confidence` field (`p` near `0.5` indicates uncertainty). `tkm-decide` derives confidence as `|2 * p - 1|`.

## Clairic request/response shape

Model ID: `@cf/cloudflare/clairic` (27B, 65,536-token context window, preview).

Request body:
```json
{
  "model": "clairic",
  "state": "<non-empty text>",
  "fields": {
    "field_name": { "type": "text" }
  }
}
```
Response body (`result`):
- `model`: `"clairic-27b"`
- `answers`: map of field name to typed extracted value with `p_null` and `confidence`
- `truncated`: boolean
- `usage`: `{ "state_tokens", "image_tokens", "schema_tokens", "input_tokens", "output_tokens", "passes" }`

## Pricing (Neurons → USD)

Workers AI bills in Neurons at **$0.011 per 1,000 Neurons** (with a free daily allocation of 10,000 Neurons/day across Workers Free and Workers Paid). Output tokens are unbilled (`$0`) for Clef and Clairic models.

| Model ID | Context | Price per M input tokens | Neurons per M input tokens | Output price |
| --- | --- | --- | --- | --- |
| `@cf/cloudflare/clef-flash` | 24,576 | $0.038 | 3,455 | $0 |
| `@cf/cloudflare/clef` | 65,536 | $0.240 | 21,818 | $0 |
| `@cf/cloudflare/clef-omni` | 64,000 | $0.150 | 13,636 | $0 |
| `@cf/cloudflare/clairic` | 65,536 | $0.240 (from 2026-12-01; $0.100 promo prior) | 21,818 | $0 |
| `@cf/cloudflare/clairic-flash` | 65,536 | $0.100 | 9,091 | $0 |

Because the Workers AI REST response `usage` object does not include a `cost` field, `tkm-decide` computes `cost_usd = input_tokens * per_million_usd / 1_000_000.0` for ledger recording and spend cap enforcement.
