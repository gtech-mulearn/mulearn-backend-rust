# Discord sync messages (`webhook.rs`)

The Discord bot keeps Discord in step with μLearn (roles, karma) by reading messages that the backend posts to a webhook. The message text format is shared with the bot and must not change:

```
{category}<|=|>{action}<|=|>{value1}<|=|>{value2}...
```

Wave 0 sends three:

| Route | Message |
|---|---|
| `PATCH dashboard/profile/` (every successful save, whatever changed) | `user-name<|=|>update<|=|><user_id>` |
| `PATCH dashboard/profile/ig-edit/` | `user<|=|>update<|=|><user_id>` |
| `PUT dashboard/profile/socials/edit/` (one per new karma log; nothing when karma is taken back) | `karma-info<|=|>update<|=|><karma log id>` |

## Delivery

| | Django | Rust |
|---|---|---|
| Where it runs | inside the user's request | a background task |
| Attempts | up to 3, with sleeps on the request thread | up to 3 on HTTP 429, waiting `Retry-After` (at most 5 s) |
| Timeout | none | 8 s per attempt |
| When the bot is down | the request is slow | the request is not affected; the failure is logged and counted |

- `Webhooks::general_update(category, action, values)` only enqueues, into a bounded queue of 4,096 messages.
- A full queue drops the message, logs an error and counts `mulearn_webhook_dropped_total`, rather than slowing requests.
- A bulk job (the organisation import, up to 5,000 communities) calls `Webhooks::queue_all(texts)` instead. A background task feeds the texts, in order, to a second queue of 256 and waits for room, so none is dropped and the request returns at once. The delivery task serves the request queue first, so a bulk job never delays or crowds out request messages.
- Each message carries the tracing span of the request that queued it, and is delivered inside that span. A rejected or failed delivery is logged with the request's id and user id ([ADR 0018](../../adr/0018-request-id-on-every-request.md)).
- Sent, failed and skipped messages are counted too.
- Without `DISCORD_WEBHOOK_LINK`, messages are skipped.

## Known limit

A message is lost if the process stops with messages still queued, or if all attempts fail. The next step is a transactional outbox: write the message in the same database transaction as the change, and deliver it from a table.
